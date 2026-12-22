//! When a credential refresh round runs, on which routes and for which
//! wallet: what the session-token and entitlement refresh loops of every
//! client share.

use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::AbortHandle;
use warren_api::{ClientError, TokenClientError};

/// How often a wallet's credentials are topped up.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(600);

/// The first wait after a lost round, doubled each time it runs out up to
/// [`REFRESH_INTERVAL`]. A desktop daemon mints at start, while its kill
/// switch still blocks the API, so its first round is lost by design and must
/// not cost a fresh install ten minutes without credentials.
pub const FIRST_RETRY: Duration = Duration::from_secs(15);

/// The least time between a round that reached no API and the next one an
/// edge asks for, doubled at each such round up to [`EDGE_HOLD_MAX`]: a
/// tunnel that keeps failing to connect moves the routes every few seconds,
/// for as long as the outage lasts, on every client at once.
const FIRST_EDGE_HOLD: Duration = Duration::from_secs(1);

/// See [`FIRST_EDGE_HOLD`].
const EDGE_HOLD_MAX: Duration = Duration::from_secs(60);

/// How one refresh round of a wallet's credentials ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    /// The round went through, or met an answer only time changes (a ban):
    /// the next one runs a whole [`REFRESH_INTERVAL`] later.
    Answered,
    /// The API refused the round or failed at it: it runs again soon, on the
    /// clock alone, since no change of network changes that answer.
    Refused,
    /// The round reached no API: it runs again soon, and sooner when the
    /// network changes.
    Unreachable,
    /// The wallet will never be served again (its device was revoked, its
    /// account moved to another phrase): no round runs again.
    Over,
}

impl Round {
    /// How a round that ended on `error` ended, for an error that is neither
    /// a ban nor the end of the wallet.
    #[must_use]
    pub fn lost_to(error: &TokenClientError) -> Self {
        match error {
            TokenClientError::Api(ClientError::Transport(_) | ClientError::AllHostsBlocked) => {
                Self::Unreachable
            }
            _ => Self::Refused,
        }
    }
}

/// The wait after each refresh round of one wallet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RefreshSchedule {
    retry: Duration,
    hold: Duration,
}

impl Default for RefreshSchedule {
    fn default() -> Self {
        Self {
            retry: FIRST_RETRY,
            hold: FIRST_EDGE_HOLD,
        }
    }
}

impl RefreshSchedule {
    /// Waits as `round` asks for. After a round that reached no API, a move
    /// of `edge` ends the wait, once the hold is over.
    pub(crate) async fn wait_after(
        &mut self,
        round: Round,
        edge: &mut Option<watch::Receiver<u64>>,
    ) {
        match round {
            Round::Answered | Round::Over => {
                *self = Self::default();
                tokio::time::sleep(REFRESH_INTERVAL).await;
            }
            Round::Refused => {
                tokio::time::sleep(self.retry).await;
                self.back_off();
            }
            Round::Unreachable => {
                let ended = tokio::time::Instant::now();
                let hold = self.hold.min(self.retry);
                self.hold = (self.hold * 2).min(EDGE_HOLD_MAX);
                tokio::time::sleep_until(ended + hold).await;
                tokio::select! {
                    // The clock first: a hold as long as the retry leaves both
                    // ready, and the retries must go on spacing out.
                    biased;
                    () = tokio::time::sleep_until(ended + self.retry) => self.back_off(),
                    () = moved(edge) => {}
                }
            }
        }
    }

    fn back_off(&mut self) {
        self.retry = (self.retry * 2).min(REFRESH_INTERVAL);
    }
}

/// Returns when `edge` moves: never without one, nor once its sender is gone.
async fn moved(edge: &mut Option<watch::Receiver<u64>>) {
    let moved = match edge.as_mut() {
        Some(edge) => edge.changed().await.is_ok(),
        None => false,
    };
    if !moved {
        std::future::pending::<()>().await;
    }
}

/// Runs `refresh` now and after each wait: [`REFRESH_INTERVAL`] once a round
/// is answered, from [`FIRST_RETRY`] doubling up to the interval after a lost
/// one, until a round is [`Round::Over`].
///
/// A round that reached no API also ends its wait when `edge` moves, which
/// counts the times the API may answer again (the host came online, the
/// tunnel moved the routes). A desktop daemon's first round runs before the
/// host has a route, so it always fails, and the network typically comes up
/// seconds later: without the edge, the first tunnel waited out the whole
/// [`FIRST_RETRY`] for its tokens on every start. A round that was answered
/// never runs early, so minting keeps its coarse timer.
pub async fn refresh_forever<F, R>(mut refresh: F, mut edge: Option<watch::Receiver<u64>>)
where
    F: FnMut() -> R,
    R: Future<Output = Round>,
{
    let mut schedule = RefreshSchedule::default();
    loop {
        // What moved before a round started is no news after it.
        if let Some(edge) = edge.as_mut() {
            edge.borrow_and_update();
        }
        let round = refresh().await;
        if round == Round::Over {
            return;
        }
        schedule.wait_after(round, &mut edge).await;
    }
}

/// Runs `round`, and runs it again from the start, once, when `routes` moves
/// before it ends.
///
/// `routes` counts the times the tunnel took the host's routes or gave them
/// back. A request in flight across such a move gets no answer: the firewall
/// that comes with it was not there when the connection opened, so it knows no
/// state for it and drops the server's segments, and the connection may sit on
/// a path that is gone. Left alone the request hangs for its whole time
/// budget, 15 s, and the round of a daemon's first connection is always in
/// that case: the connection is what asks for the round. Once per round, so a
/// connection retried faster than a round takes still lets one end.
///
/// `round` must be safe to abandon and run again: a refresh is, since the
/// batch is derived from the wallet and the issuer serves it again.
pub async fn on_current_routes<F, R>(
    routes: Option<watch::Receiver<u64>>,
    mut round: F,
) -> R::Output
where
    F: FnMut() -> R,
    R: Future,
{
    let mut routes = routes;
    if let Some(routes) = routes.as_mut() {
        routes.borrow_and_update();
    }
    // Dropped at the end of the block: the requests of before are closed
    // before the round starts again.
    let answered = {
        let first = round();
        tokio::pin!(first);
        tokio::select! {
            biased;
            answer = &mut first => Some(answer),
            () = moved(&mut routes) => None,
        }
    };
    match answered {
        Some(answer) => answer,
        None => round().await,
    }
}

/// The one wallet a client keeps credentials for, with the task that
/// refreshes them.
///
/// Another wallet takes the place of the one held, whose refresh stops
/// there: left running, it would go on signing for an account nobody is
/// logged in to, beside the new one and from the same address, until the
/// process ends. What the old wallet had in stock goes with it: its batches
/// are derived from it, so the issuer serves them again if it comes back.
pub struct CurrentWallet<K, W>(Mutex<Option<Held<K, W>>>);

struct Held<K, W> {
    key: K,
    wallet: W,
    refresh: AbortHandle,
}

impl<K, W> Default for CurrentWallet<K, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, W> CurrentWallet<K, W> {
    /// Holds no wallet yet.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }
}

impl<K: PartialEq, W: Clone> CurrentWallet<K, W> {
    /// The wallet of `key`: the one held, or the one `start` builds in its
    /// place, with the task that refreshes it.
    pub fn get_or_start(&self, key: K, start: impl FnOnce() -> (W, AbortHandle)) -> W {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = held.as_ref().filter(|held| held.key == key) {
            return held.wallet.clone();
        }
        let (wallet, refresh) = start();
        let replaced = held.replace(Held {
            key,
            wallet: wallet.clone(),
            refresh,
        });
        if let Some(replaced) = replaced {
            replaced.refresh.abort();
        }
        wallet
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::mpsc::UnboundedReceiver;
    use tokio::task::JoinHandle;
    use warren_api::TransportError;

    use super::Round::{Answered, Over, Refused, Unreachable};
    use super::*;

    /// Runs [`refresh_forever`] over `outcomes` (then answers), with `edge`,
    /// reporting when each round starts, in seconds.
    fn rounds(
        outcomes: &[Round],
        edge: Option<watch::Receiver<u64>>,
    ) -> (UnboundedReceiver<u64>, JoinHandle<()>) {
        let start = tokio::time::Instant::now();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut outcomes = Vec::from(outcomes).into_iter();
        let task = tokio::spawn(refresh_forever(
            move || {
                let _ = tx.send(start.elapsed().as_secs());
                let outcome = outcomes.next().unwrap_or(Answered);
                async move { outcome }
            },
            edge,
        ));
        (rx, task)
    }

    async fn take(rounds: &mut UnboundedReceiver<u64>, n: usize) -> Vec<u64> {
        let mut starts = Vec::new();
        while starts.len() < n {
            starts.push(rounds.recv().await.expect("the task runs"));
        }
        starts
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_round_is_retried_soon_and_an_answer_starts_the_backoff_over() {
        for lost in [Refused, Unreachable] {
            let (mut rx, task) = rounds(&[lost, lost, Answered, lost, Answered], None);

            assert_eq!(take(&mut rx, 5).await, [0, 15, 45, 645, 660], "{lost:?}");
            task.abort();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retries_back_off_up_to_the_interval() {
        let (mut rx, task) = rounds(&[Refused; 9], None);

        let starts = take(&mut rx, 9).await;

        let waits: Vec<u64> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert_eq!(waits, [15, 30, 60, 120, 240, 480, 600, 600]);
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_that_reached_no_api_runs_again_as_soon_as_the_edge_moves() {
        let (moves, edge) = watch::channel(0u64);
        let (mut rx, task) = rounds(&[Unreachable], Some(edge));
        assert_eq!(rx.recv().await, Some(0));

        tokio::time::sleep(Duration::from_secs(4)).await;
        moves.send_modify(|n| *n += 1);

        assert_eq!(rx.recv().await, Some(4));
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_or_a_refusal_waits_its_time_whatever_the_network_does() {
        for (outcome, next) in [(Answered, 600), (Refused, 15)] {
            let (moves, edge) = watch::channel(0u64);
            let (mut rx, task) = rounds(&[outcome], Some(edge));
            assert_eq!(rx.recv().await, Some(0));

            tokio::time::sleep(Duration::from_secs(4)).await;
            moves.send_modify(|n| *n += 1);

            assert_eq!(rx.recv().await, Some(next), "{outcome:?}");
            task.abort();
        }
    }

    /// An outage with a tunnel wanted: each failed connection moves the
    /// routes, every second here.
    #[tokio::test(start_paused = true)]
    async fn an_edge_that_never_rests_brings_at_most_a_round_a_minute() {
        let (moves, edge) = watch::channel(0u64);
        let (mut rx, task) = rounds(&[Unreachable; 100], Some(edge));
        let flapping = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(900)).await;
                moves.send_modify(|n| *n += 1);
            }
        });

        let starts = take(&mut rx, 10).await;

        let waits: Vec<u64> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
        // The seconds are whole and the edge moves between them.
        assert!(waits[..5].iter().all(|wait| *wait <= 17), "{waits:?}");
        assert!(waits[6..].iter().all(|wait| *wait >= 60), "{waits:?}");
        task.abort();
        flapping.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_from_before_the_round_brings_no_other_round_early() {
        let (moves, edge) = watch::channel(0u64);
        moves.send_modify(|n| *n += 1);
        let (mut rx, task) = rounds(&[Unreachable], Some(edge));

        assert_eq!(take(&mut rx, 2).await, [0, 15]);
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_closed_edge_leaves_the_retries_on_the_clock() {
        let (moves, edge) = watch::channel(0u64);
        drop(moves);
        let (mut rx, task) = rounds(&[Unreachable, Unreachable], Some(edge));

        assert_eq!(take(&mut rx, 3).await, [0, 15, 45]);
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_that_ends_the_wallet_is_the_last() {
        let (mut rx, task) = rounds(&[Refused, Over], None);

        assert_eq!(take(&mut rx, 2).await, [0, 15]);
        let later = tokio::time::timeout(REFRESH_INTERVAL * 3, rx.recv()).await;
        assert_eq!(later, Ok(None), "the loop ended and dropped its refresh");
        task.await.expect("the loop returns");
    }

    #[test]
    fn only_a_request_that_reached_no_api_waits_for_the_network() {
        let transport = ClientError::Transport(TransportError::Io("cut".to_owned()));

        assert_eq!(
            Round::lost_to(&TokenClientError::Api(transport)),
            Unreachable
        );
        assert_eq!(
            Round::lost_to(&TokenClientError::Api(ClientError::AllHostsBlocked)),
            Unreachable
        );
        assert_eq!(
            Round::lost_to(&TokenClientError::Api(ClientError::NotSubscribed)),
            Refused
        );
        assert_eq!(
            Round::lost_to(&TokenClientError::BadDirectoryPolicy),
            Refused
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_in_flight_when_the_routes_move_runs_again_on_the_routes_of_now() {
        let (moves, routes) = watch::channel(0u64);
        let rounds = AtomicUsize::new(0);
        let run = on_current_routes(Some(routes), || {
            let first = rounds.fetch_add(1, Ordering::SeqCst) == 0;
            async move {
                if first {
                    pending::<()>().await;
                }
                "answered"
            }
        });

        let (answer, ()) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(run, async {
                tokio::task::yield_now().await;
                moves.send_modify(|n| *n += 1);
            })
        })
        .await
        .expect("the round is not left on the routes of before");

        assert_eq!(answer, "answered");
        assert_eq!(rounds.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_runs_again_once_however_often_the_routes_move() {
        let (moves, routes) = watch::channel(0u64);
        let rounds = AtomicUsize::new(0);
        let run = on_current_routes(Some(routes), || {
            rounds.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(5))
        });

        tokio::time::timeout(Duration::from_secs(20), async {
            tokio::select! {
                () = run => {}
                () = async {
                    loop {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        moves.send_modify(|n| *n += 1);
                    }
                } => {}
            }
        })
        .await
        .expect("a round ends whatever the routes do");

        assert_eq!(rounds.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn routes_nobody_reports_any_more_leave_the_round_alone() {
        let (moves, routes) = watch::channel(0u64);
        drop(moves);
        let rounds = AtomicUsize::new(0);

        on_current_routes(Some(routes), || {
            rounds.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(5))
        })
        .await;

        assert_eq!(rounds.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_from_before_the_round_does_not_run_it_twice() {
        let (moves, routes) = watch::channel(0u64);
        moves.send_modify(|n| *n += 1);
        let rounds = AtomicUsize::new(0);

        on_current_routes(Some(routes), || {
            rounds.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(5))
        })
        .await;

        assert_eq!(rounds.load(Ordering::SeqCst), 1);
    }

    /// A wallet's refresh that counts its rounds, one a second.
    fn ticking(rounds: &Arc<AtomicUsize>) -> AbortHandle {
        let rounds = Arc::clone(rounds);
        tokio::spawn(async move {
            loop {
                rounds.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        })
        .abort_handle()
    }

    #[tokio::test(start_paused = true)]
    async fn a_wallet_is_started_once_and_its_refresh_goes_on() {
        let current = CurrentWallet::new();
        let rounds = Arc::new(AtomicUsize::new(0));
        current.get_or_start("a", || ("first", ticking(&rounds)));

        let again = current.get_or_start("a", || panic!("already started"));
        tokio::time::sleep(Duration::from_millis(2500)).await;

        assert_eq!(again, "first");
        assert_eq!(rounds.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_wallet_that_takes_the_place_of_another_ends_its_refresh() {
        let current = CurrentWallet::new();
        let (old, new) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        current.get_or_start("a", || ("a", ticking(&old)));
        tokio::time::sleep(Duration::from_millis(500)).await;

        let wallet = current.get_or_start("b", || ("b", ticking(&new)));
        tokio::time::sleep(Duration::from_secs(10)).await;

        assert_eq!(wallet, "b");
        assert_eq!(old.load(Ordering::SeqCst), 1, "nothing asked for it since");
        assert!(new.load(Ordering::SeqCst) >= 10);
    }
}
