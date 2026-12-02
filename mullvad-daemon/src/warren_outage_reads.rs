//! Re-reading the signed exit list while the tunnel the user wants is down.
//!
//! An exit that dies without a drain answers nothing: no refusal asks for the
//! list, and the daemon re-reads it hourly otherwise. The API marks the exit
//! stale 61 to 91 s after it falls silent, and the mark is what moves a pinned
//! client off it (failed dials alone never do). The session-loss guard leaves
//! Connected about 15 s into that silence, so the mark appears 45 to 75 s into
//! the outage. While the user wants a tunnel and none is up, the list is read
//! 15 s and 45 s into the outage, every 15 s from 60 s to 105 s, where the
//! mark is expected, then every 30 s to about 5 min, then every 2 min.
//!
//! Each read is spread by up to 20 % of its gap, so the clients of one dead
//! exit do not all ask in the same second, and a read is skipped when another
//! read of the list (a refusal, a reconnect, the hourly one) was answered less
//! than the read's own gap before. A tunnel that comes up and goes down again
//! within [`HELD_UP`] keeps the outage's schedule; one that stays up ends it.

use std::future::Future;
use std::time::Duration;

use talpid_types::tunnel::TunnelStateTransition;
use tokio::sync::watch;
use tokio::time::Instant;

/// The first read after the tunnel went down.
pub const FIRST_READ: Duration = Duration::from_secs(15);
/// The cadence while the stale mark is not expected yet, and once the window
/// where it is expected is over; also how recent an answer skips a read.
pub const READ_EVERY: Duration = Duration::from_secs(30);
/// The cadence from 60 s to 105 s into the outage, where the mark appears.
pub const READ_EVERY_WHILE_EXPECTED: Duration = Duration::from_secs(15);
/// The cadence of a long outage, after about 5 min.
pub const READ_EVERY_LATER: Duration = Duration::from_secs(120);
/// A tunnel up this long ends the outage.
pub const HELD_UP: Duration = Duration::from_secs(15);
/// How long one read waits for its answer.
pub const READ_WAIT: Duration = Duration::from_secs(10);
/// The share of a read's gap it may move by, either way.
const SPREAD: f64 = 0.2;

/// The gap before the read numbered `read` (0 for the first) of one outage.
pub fn gap_before(read: u32) -> Duration {
    match read {
        0 => FIRST_READ,
        1 => READ_EVERY,
        2..=5 => READ_EVERY_WHILE_EXPECTED,
        6..=12 => READ_EVERY,
        _ => READ_EVERY_LATER,
    }
}

/// When the read numbered `read` is due, from the start of the outage.
/// `jitter`, from -1 to 1, moves it by up to [`SPREAD`] of its gap.
pub fn due(read: u32, jitter: f64) -> Duration {
    let nominal: Duration = (0..=read).map(gap_before).sum();
    let moved = gap_before(read).as_secs_f64() * SPREAD * jitter.clamp(-1.0, 1.0);
    Duration::from_secs_f64((nominal.as_secs_f64() + moved).max(0.0))
}

/// What a tunnel state says of the outage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The user wants a tunnel and none is up.
    Down,
    /// A tunnel is up, or going down to come back.
    Up,
    /// The user does not want a tunnel.
    Unwanted,
}

/// The phase entering `next` puts the outage in, given whether the user wants
/// a tunnel.
pub fn phase_of(secured: bool, next: &TunnelStateTransition) -> Phase {
    match next {
        _ if !secured => Phase::Unwanted,
        TunnelStateTransition::Disconnected { .. } => Phase::Unwanted,
        TunnelStateTransition::Connected(_) | TunnelStateTransition::Disconnecting(_) => Phase::Up,
        TunnelStateTransition::Connecting(_) | TunnelStateTransition::Error(_) => Phase::Down,
    }
}

/// The reads of one outage. `read` asks for the list and resolves once it is
/// answered or given up on; `answers` counts the answered reads of the list,
/// anyone's; `up` says whether a tunnel is up; `jitter` draws from -1 to 1.
/// Ends once a tunnel stays up for [`HELD_UP`], or when `up` is dropped.
pub async fn read_through_outage<F: Future<Output = ()>>(
    mut up: watch::Receiver<bool>,
    mut answers: watch::Receiver<u64>,
    mut read: impl FnMut() -> F,
    mut jitter: impl FnMut() -> f64,
) {
    let start = Instant::now();
    answers.borrow_and_update();
    // When a read this loop did not make was last answered.
    let mut other_answered: Option<Instant> = None;
    // This loop's last read gave up before its answer: the next answer is
    // that one, late, and no other read's.
    let mut own_answer_late = false;
    let mut next = 0u32;
    loop {
        // After a tunnel was up, the reads it spanned are one read now.
        while start + due(next + 1, 0.0) <= Instant::now() {
            next += 1;
        }
        let deadline = start + due(next, jitter());
        loop {
            if *up.borrow_and_update() {
                let held_until = Instant::now() + HELD_UP;
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep_until(held_until) => return,
                        changed = up.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            if !*up.borrow_and_update() {
                                break;
                            }
                        }
                        changed = answers.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            if !std::mem::take(&mut own_answer_late) {
                                other_answered = Some(Instant::now());
                            }
                        }
                    }
                }
                continue;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                changed = up.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                changed = answers.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if !std::mem::take(&mut own_answer_late) {
                        other_answered = Some(Instant::now());
                    }
                }
            }
        }
        if other_answered.is_none_or(|at| at.elapsed() >= gap_before(next)) {
            let before = *answers.borrow_and_update();
            read().await;
            // That answer is this loop's own, now or when it comes.
            own_answer_late = *answers.borrow_and_update() == before;
        }
        next += 1;
    }
}

/// How the daemon starts the reads of an outage: through `updater`, waiting
/// [`READ_WAIT`] for each answer, spread at random.
pub fn start_with(
    updater: crate::warren_relay_list_updater::WarrenRelayListUpdaterHandle,
) -> impl FnOnce(watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
    move |up| {
        let answers = updater.answers();
        tokio::spawn(read_through_outage(
            up,
            answers,
            move || {
                let mut updater = updater.clone();
                async move {
                    updater.refresh_and_wait(READ_WAIT).await;
                }
            },
            || rand::random::<f64>() * 2.0 - 1.0,
        ))
    }
}

/// The reads of the outage under way, if any.
#[derive(Debug, Default)]
pub struct OutageReads {
    running: Option<(tokio::task::JoinHandle<()>, watch::Sender<bool>)>,
}

impl OutageReads {
    /// Follows the outage into `phase`: starts the reads with `start` when an
    /// outage begins (it is handed whether a tunnel is up), tells them when a
    /// tunnel comes up or goes down again, and stops them when the user no
    /// longer wants a tunnel.
    pub fn follow(
        &mut self,
        phase: Phase,
        start: impl FnOnce(watch::Receiver<bool>) -> tokio::task::JoinHandle<()>,
    ) {
        if self
            .running
            .as_ref()
            .is_some_and(|(task, _)| task.is_finished())
        {
            self.running = None;
        }
        match (phase, &self.running) {
            (Phase::Down, Some((_, up))) => {
                up.send_replace(false);
            }
            (Phase::Down, None) => {
                let (up, watched) = watch::channel(false);
                self.running = Some((start(watched), up));
            }
            (Phase::Up, Some((_, up))) => {
                up.send_replace(true);
            }
            (Phase::Up, None) => {}
            (Phase::Unwanted, _) => {
                if let Some((task, _)) = self.running.take() {
                    task.abort();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use talpid_types::tunnel::ErrorStateCause;

    fn endpoint() -> talpid_types::net::TunnelEndpoint {
        talpid_types::net::TunnelEndpoint {
            endpoint: talpid_types::net::Endpoint::new(
                std::net::Ipv4Addr::new(198, 51, 100, 9),
                443,
                talpid_types::net::TransportProtocol::Udp,
            ),
            quantum_resistant: false,
            entry_endpoint: None,
            tunnel_interface: None,
            daita: false,
            effective_mtu: None,
            legs_bonded: 0,
            legs_not_delivering: 0,
            tunnel_type: talpid_types::net::TunnelType::Warren,
        }
    }

    #[test]
    fn a_tunnel_the_user_wants_and_does_not_have_is_an_outage() {
        assert_eq!(
            phase_of(true, &TunnelStateTransition::Connecting(endpoint())),
            Phase::Down
        );
        let error = TunnelStateTransition::Error(talpid_types::tunnel::ErrorState::new(
            ErrorStateCause::StartTunnelError,
            None,
        ));
        assert_eq!(phase_of(true, &error), Phase::Down);
        assert_eq!(
            phase_of(true, &TunnelStateTransition::Connected(endpoint())),
            Phase::Up
        );
        assert_eq!(
            phase_of(
                true,
                &TunnelStateTransition::Disconnected { locked_down: false }
            ),
            Phase::Unwanted
        );
        // The user disconnected: a read would tell the API which country the
        // pin names, from the user's own address.
        assert_eq!(
            phase_of(false, &TunnelStateTransition::Connecting(endpoint())),
            Phase::Unwanted
        );
    }

    #[test]
    fn the_list_is_read_every_15_s_where_the_stale_mark_is_expected() {
        let at: Vec<u64> = (0..15).map(|read| due(read, 0.0).as_secs()).collect();
        assert_eq!(
            at,
            vec![
                15, 45, 60, 75, 90, 105, 135, 165, 195, 225, 255, 285, 315, 435, 555
            ]
        );
    }

    #[test]
    fn a_read_moves_by_at_most_a_fifth_of_its_gap() {
        assert_eq!(due(0, 1.0), Duration::from_secs(18));
        assert_eq!(due(0, -1.0), Duration::from_secs(12));
        assert_eq!(due(2, 1.0), Duration::from_secs(63));
        assert_eq!(due(13, -5.0), Duration::from_secs(435 - 24));
    }

    type Shared<T> = Arc<watch::Sender<T>>;

    /// Runs the reads of an outage for `until`, with no spread, while `drive`
    /// moves the tunnel up and down and answers reads of others; returns the
    /// seconds into the outage of each read, and whether the reads ended.
    async fn reads_driven_by<D: Future<Output = ()>>(
        drive: impl FnOnce(Shared<bool>, Shared<u64>) -> D,
        until: Duration,
    ) -> (Vec<u64>, bool) {
        reads_answered_after(Duration::ZERO, drive, until).await
    }

    /// [`reads_driven_by`], each read of the loop answered `late` after it
    /// gave up on its answer.
    async fn reads_answered_after<D: Future<Output = ()>>(
        late: Duration,
        drive: impl FnOnce(Shared<bool>, Shared<u64>) -> D,
        until: Duration,
    ) -> (Vec<u64>, bool) {
        let start = Instant::now();
        let (up, up_rx) = watch::channel(false);
        let (answers, answers_rx) = watch::channel(0u64);
        let (up, answers) = (Arc::new(up), Arc::new(answers));
        let reads = Arc::new(Mutex::new(Vec::new()));
        let (recorded, own) = (reads.clone(), answers.clone());
        let task = tokio::spawn(read_through_outage(
            up_rx,
            answers_rx,
            move || {
                recorded
                    .lock()
                    .unwrap()
                    .push((Instant::now() - start).as_secs());
                if late.is_zero() {
                    own.send_modify(|n| *n += 1);
                } else {
                    let own = own.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(late).await;
                        own.send_modify(|n| *n += 1);
                    });
                }
                async {}
            },
            || 0.0,
        ));
        let _ = tokio::time::timeout(until, drive(up.clone(), answers.clone())).await;
        tokio::time::sleep_until(start + until).await;
        let ended = task.is_finished();
        task.abort();
        let reads = reads.lock().unwrap().clone();
        (reads, ended)
    }

    async fn at(secs: u64) {
        // Relative to the paused clock's start of the test.
        tokio::time::sleep(Duration::from_secs(secs)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_outage_is_read_on_its_schedule() {
        let (reads, ended) = reads_driven_by(|_, _| async {}, Duration::from_secs(440)).await;
        assert_eq!(
            reads,
            vec![
                15, 45, 60, 75, 90, 105, 135, 165, 195, 225, 255, 285, 315, 435
            ]
        );
        assert!(!ended);
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_is_skipped_when_another_was_answered_within_its_gap() {
        let (reads, _) = reads_driven_by(
            |_, answers| async move {
                at(35).await;
                answers.send_modify(|n| *n += 1);
                at(30).await;
                answers.send_modify(|n| *n += 1);
            },
            Duration::from_secs(100),
        )
        .await;
        // 45 comes 10 s after the first answer, under its 30 s gap; 60 comes
        // 25 s after it, over its 15 s gap; 75 comes 10 s after the second.
        assert_eq!(reads, vec![15, 60, 90]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_loops_own_answer_that_comes_late_skips_no_read() {
        // The read gives up after its wait; its answer lands 12 s later.
        let (reads, _) = reads_answered_after(
            Duration::from_secs(12),
            |_, _| async {},
            Duration::from_secs(100),
        )
        .await;
        assert_eq!(reads, vec![15, 45, 60, 75, 90]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_tunnel_up_for_less_than_15_s_keeps_the_schedule() {
        let (reads, ended) = reads_driven_by(
            |up, _| async move {
                at(40).await;
                up.send_replace(true);
                at(10).await;
                up.send_replace(false);
            },
            Duration::from_secs(80),
        )
        .await;
        // The read due at 45 comes as the tunnel goes down again, at 50.
        assert_eq!(reads, vec![15, 50, 60, 75]);
        assert!(!ended);
    }

    #[tokio::test(start_paused = true)]
    async fn a_tunnel_that_stays_up_ends_the_outage() {
        let (reads, ended) = reads_driven_by(
            |up, _| async move {
                at(20).await;
                up.send_replace(true);
            },
            Duration::from_secs(100),
        )
        .await;
        assert_eq!(reads, vec![15]);
        assert!(ended);
    }

    #[tokio::test(start_paused = true)]
    async fn the_daemon_reads_the_list_through_its_updater_when_an_outage_begins() {
        let (_answers, answers_rx) = watch::channel(0u64);
        let (updater, mut asked) =
            crate::warren_relay_list_updater::WarrenRelayListUpdaterHandle::for_test(answers_rx);
        let mut outage = OutageReads::default();

        outage.follow(Phase::Down, start_with(updater));

        let request = tokio::time::timeout(
            Duration::from_secs(19),
            futures::StreamExt::next(&mut asked),
        )
        .await
        .expect("a read about 15 s into the outage");
        assert!(
            matches!(request, Some(Some(_))),
            "a read that waits for its answer"
        );
        outage.follow(Phase::Unwanted, |_| unreachable!());
    }

    #[tokio::test]
    async fn the_reads_start_once_follow_the_tunnel_and_stop_when_unwanted() {
        let mut outage = OutageReads::default();
        let started = Arc::new(Mutex::new(Vec::<watch::Receiver<bool>>::new()));
        let start = |started: Arc<Mutex<Vec<watch::Receiver<bool>>>>| {
            move |up: watch::Receiver<bool>| {
                started.lock().unwrap().push(up);
                tokio::spawn(std::future::pending::<()>())
            }
        };

        outage.follow(Phase::Down, start(started.clone()));
        outage.follow(Phase::Down, start(started.clone()));
        assert_eq!(started.lock().unwrap().len(), 1, "one outage, one loop");

        outage.follow(Phase::Up, start(started.clone()));
        assert!(*started.lock().unwrap()[0].borrow());
        outage.follow(Phase::Down, start(started.clone()));
        assert!(!*started.lock().unwrap()[0].borrow());

        let (task, _) = outage.running.as_ref().unwrap();
        let aborted = task.abort_handle();
        outage.follow(Phase::Unwanted, start(started.clone()));
        tokio::task::yield_now().await;
        assert!(aborted.is_finished(), "the user no longer wants a tunnel");
        assert!(outage.running.is_none());

        outage.follow(Phase::Down, start(started.clone()));
        assert_eq!(started.lock().unwrap().len(), 2, "a new outage, a new loop");
    }
}
