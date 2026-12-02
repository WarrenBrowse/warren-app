//! Session-loss backstop: keeps the UI honest when the supervisor's
//! transparent redial does not succeed.
//!
//! The multi-hop supervisor absorbs QUIC disconnects by design: it
//! publishes `None`, redials with backoff, and republishes, all without
//! touching the tunnel state machine. That is the right behavior for a
//! blip (a redial lands in seconds and the user never notices), but it
//! has no exit: on a network that is dead yet still routed (a hotspot
//! that walked away keeps its interface associated, IP and default
//! route intact), no route event fires, the offline monitor still sees
//! routes, the migration watchdog never wakes, and the UI shows
//! "Connected" on a dead tunnel forever.
//!
//! This guard watches the supervisor's published-session channel
//! directly: when no session has been published for
//! [`SESSION_LOSS_ESCALATE`], it surfaces a pump error so `wait()`
//! returns `BackendTransient` and the state machine leaves Connected
//! for its normal reconnect cycle (which blocks with `IsOffline` if the
//! offline monitor agrees, or keeps retrying under the flap detector
//! otherwise). Recovery stays automatic either way; only the displayed
//! state stops lying.

use std::sync::Arc;

use std::time::Duration;

use warrenguard_transport::bundle::MultiHopBundle;

/// How long the supervisor may stay without a published session before
/// the guard escalates. Redials after a transient blip land within a
/// couple of backoff laps (300 ms / 2 s), so 15 s of continuous
/// no-session means the network is not coming back on its own; this
/// also matches the Connected state's offline grace, so both honest
/// exits from Connected trigger on the same horizon.
pub(crate) const SESSION_LOSS_ESCALATE: Duration = Duration::from_secs(15);

/// IO surface consumed by [`run_session_liveness`]; mocked in tests.
pub(crate) trait LivenessIo {
    /// Resolves on the next published-session change. Returns `false`
    /// when the channel is gone (teardown): the guard exits.
    async fn session_changed(&mut self) -> bool;

    /// `true` when a live session is currently published.
    fn has_session(&mut self) -> bool;

    /// Report the dead session to the tunnel monitor (surfaces as
    /// `BackendTransient` through the pump-error channel).
    fn escalate(&mut self, msg: String);

    /// While the session is lost: resolves on the next published-session
    /// change or, when `refusals` is set, on the next redial a drained node
    /// refused with no other entry to retarget onto.
    async fn while_lost(&mut self, refusals: bool) -> WhileLost;

    /// Forget the refusals reported so far: one from before the session was
    /// lost says nothing about the redial.
    fn forget_refusals(&mut self);
}

/// What ended a wait while the session is lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WhileLost {
    /// The published session changed; `false` when the channel is gone.
    SessionChanged(bool),
    /// A drained node refused the redial, and no other entry fronts the exit.
    Refused,
    /// Nothing reports refusals any more.
    RefusalsGone,
}

/// Guard main loop: arm a deadline whenever the published session
/// disappears, disarm it when one comes back, escalate when it expires.
pub(crate) async fn run_session_liveness<I: LivenessIo>(io: &mut I) {
    let mut refusals = true;
    loop {
        while io.has_session() {
            if !io.session_changed().await {
                return;
            }
        }
        io.forget_refusals();
        let deadline = tokio::time::sleep(SESSION_LOSS_ESCALATE);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = &mut deadline => {
                    // Re-check: a republish and the timer can race.
                    if io.has_session() {
                        break;
                    }
                    io.escalate(format!(
                        "tunnel session lost and not re-established within \
                         {SESSION_LOSS_ESCALATE:?}; leaving Connected"
                    ));
                    return;
                }
                event = io.while_lost(refusals) => match event {
                    WhileLost::SessionChanged(false) => return,
                    WhileLost::SessionChanged(true) => {
                        if io.has_session() {
                            break;
                        }
                    }
                    WhileLost::RefusalsGone => refusals = false,
                    // A drained node refused the redial and no other entry
                    // fronts this exit: the supervisor would redial it until
                    // the deadline. Leaving Connected now is what lets the
                    // signed roster be read (the tunnel carries nothing, and
                    // only the connecting state opens the API endpoint
                    // outside it) and the pin policy move the circuit, as a
                    // fresh connect does in under two seconds. The refusal is
                    // not authenticated: it moves nothing itself, it only
                    // ends the wait for a session that is not coming.
                    WhileLost::Refused => {
                        if io.has_session() {
                            break;
                        }
                        io.escalate(
                            "a drained node refused the redial and no other entry fronts \
                             this exit; leaving Connected to read the signed roster"
                                .to_owned(),
                        );
                        return;
                    }
                },
            }
        }
    }
}

/// Watch receiver over the supervisor's published session.
type ClientWatch = tokio::sync::watch::Receiver<Option<Arc<MultiHopBundle>>>;
use crate::reconnect_signal::PumpErrorTx;

/// Production bindings for [`LivenessIo`].
pub(crate) struct RealLivenessIo {
    pub client_rx: ClientWatch,
    pub pump_error_tx: PumpErrorTx,
    /// Counts the redials a drained node refused with no retarget.
    pub refusals_rx: tokio::sync::watch::Receiver<u64>,
}

impl LivenessIo for RealLivenessIo {
    async fn session_changed(&mut self) -> bool {
        self.client_rx.changed().await.is_ok()
    }

    fn has_session(&mut self) -> bool {
        self.client_rx.borrow_and_update().is_some()
    }

    fn escalate(&mut self, msg: String) {
        log::warn!("Warren session liveness: escalating to the state machine: {msg}");
        crate::reconnect_signal::escalate(&self.pump_error_tx, msg);
    }

    async fn while_lost(&mut self, refusals: bool) -> WhileLost {
        tokio::select! {
            changed = self.client_rx.changed() => WhileLost::SessionChanged(changed.is_ok()),
            refused = self.refusals_rx.changed(), if refusals => match refused {
                Ok(()) => WhileLost::Refused,
                Err(_) => WhileLost::RefusalsGone,
            },
        }
    }

    fn forget_refusals(&mut self) {
        self.refusals_rx.borrow_and_update();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scripted mock driven by a watch channel of bools (session
    /// present / absent); escalations are recorded.
    struct MockIo {
        session_rx: tokio::sync::watch::Receiver<bool>,
        refusals_rx: tokio::sync::watch::Receiver<u64>,
        escalations: Vec<(Duration, String)>,
        started: tokio::time::Instant,
    }

    fn mock() -> (MockIo, tokio::sync::watch::Sender<bool>) {
        let (io, tx, _refusals) = mock_refused();
        (io, tx)
    }

    /// As [`mock`], with the sender of refused redials.
    fn mock_refused() -> (
        MockIo,
        tokio::sync::watch::Sender<bool>,
        tokio::sync::watch::Sender<u64>,
    ) {
        let (tx, rx) = tokio::sync::watch::channel(true);
        let (refusals_tx, refusals_rx) = tokio::sync::watch::channel(0);
        (
            MockIo {
                session_rx: rx,
                refusals_rx,
                escalations: Vec::new(),
                started: tokio::time::Instant::now(),
            },
            tx,
            refusals_tx,
        )
    }

    impl LivenessIo for MockIo {
        async fn session_changed(&mut self) -> bool {
            self.session_rx.changed().await.is_ok()
        }
        fn has_session(&mut self) -> bool {
            *self.session_rx.borrow_and_update()
        }
        fn escalate(&mut self, msg: String) {
            self.escalations.push((self.started.elapsed(), msg));
        }
        async fn while_lost(&mut self, refusals: bool) -> WhileLost {
            tokio::select! {
                changed = self.session_rx.changed() => WhileLost::SessionChanged(changed.is_ok()),
                refused = self.refusals_rx.changed(), if refusals => match refused {
                    Ok(()) => WhileLost::Refused,
                    Err(_) => WhileLost::RefusalsGone,
                },
            }
        }
        fn forget_refusals(&mut self) {
            self.refusals_rx.borrow_and_update();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_redial_refused_by_a_drained_node_leaves_connected_at_once() {
        // Bench 2026-12-02 (scenario idle): the exit the client stayed on was
        // drained, then restarted. Its redials were refused every second, yet
        // Connected held for the full 15 s, and with it the tunnel that kept
        // the signed roster out of reach.
        let (mut io, tx, refusals) = mock_refused();
        let driver = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            tx.send(false).expect("guard alive");
            tokio::time::sleep(Duration::from_millis(600)).await;
            refusals.send_modify(|n| *n += 1);
            tokio::time::sleep(SESSION_LOSS_ESCALATE * 3).await;
            drop((tx, refusals));
        });
        run_session_liveness(&mut io).await;
        driver.abort();

        assert_eq!(io.escalations.len(), 1, "{:?}", io.escalations);
        assert!(
            io.escalations[0].0 < Duration::from_secs(2),
            "left Connected at {:?}",
            io.escalations[0].0
        );
        assert!(io.escalations[0].1.contains("drained node"));
    }

    #[tokio::test(start_paused = true)]
    async fn the_real_io_leaves_connected_on_a_refusal_while_the_session_is_lost() {
        // The production bindings, not a mock: no session published, then one
        // redial refused with no retarget.
        let (session_tx, client_rx) = tokio::sync::watch::channel(None);
        let (refusals_tx, refusals_rx) = tokio::sync::watch::channel(0u64);
        let (pump_error_tx, pump_error) = tokio::sync::oneshot::channel();
        let mut io = RealLivenessIo {
            client_rx,
            pump_error_tx: Arc::new(std::sync::Mutex::new(Some(pump_error_tx))),
            refusals_rx,
        };
        let guard = tokio::spawn(async move { run_session_liveness(&mut io).await });
        tokio::time::sleep(Duration::from_millis(500)).await;

        refusals_tx.send_modify(|n| *n += 1);

        let reason = tokio::time::timeout(Duration::from_secs(1), pump_error)
            .await
            .expect("left Connected at once")
            .unwrap();
        assert!(reason.contains("drained node"), "{reason}");
        guard.await.unwrap();
        drop(session_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_from_before_the_loss_ends_nothing() {
        let (mut io, tx, refusals) = mock_refused();
        let driver = tokio::spawn(async move {
            refusals.send_modify(|n| *n += 1);
            tokio::time::sleep(Duration::from_secs(1)).await;
            tx.send(false).expect("guard alive");
            tokio::time::sleep(Duration::from_secs(2)).await;
            tx.send(true).expect("guard alive");
            tokio::time::sleep(SESSION_LOSS_ESCALATE * 3).await;
            drop((tx, refusals));
        });
        run_session_liveness(&mut io).await;
        driver.await.expect("driver task");

        assert!(io.escalations.is_empty(), "{:?}", io.escalations);
    }

    #[tokio::test(start_paused = true)]
    async fn escalates_when_session_stays_lost_past_the_deadline() {
        let (mut io, tx) = mock();
        let driver = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            tx.send(false).expect("guard alive");
            // Keep the sender alive well past the escalation deadline.
            tokio::time::sleep(SESSION_LOSS_ESCALATE * 3).await;
            drop(tx);
        });
        run_session_liveness(&mut io).await;
        driver.await.expect("driver task");
        assert_eq!(io.escalations.len(), 1, "one escalation exactly");
        assert!(io.escalations[0].1.contains("not re-established"));
    }

    #[tokio::test(start_paused = true)]
    async fn republish_before_the_deadline_disarms_the_guard() {
        let (mut io, tx) = mock();
        let driver = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            tx.send(false).expect("guard alive");
            // Redial lands well inside the escalation window.
            tokio::time::sleep(SESSION_LOSS_ESCALATE / 3).await;
            tx.send(true).expect("guard alive");
            // Stay connected long past the old deadline, then tear down.
            tokio::time::sleep(SESSION_LOSS_ESCALATE * 3).await;
            drop(tx);
        });
        run_session_liveness(&mut io).await;
        driver.await.expect("driver task");
        assert!(
            io.escalations.is_empty(),
            "a recovered session must never escalate"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_short_losses_never_escalate() {
        let (mut io, tx) = mock();
        let driver = tokio::spawn(async move {
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_secs(2)).await;
                tx.send(false).expect("guard alive");
                tokio::time::sleep(Duration::from_secs(2)).await;
                tx.send(true).expect("guard alive");
            }
            drop(tx);
        });
        run_session_liveness(&mut io).await;
        driver.await.expect("driver task");
        assert!(io.escalations.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn teardown_while_lost_exits_without_escalating() {
        let (mut io, tx) = mock();
        let driver = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            tx.send(false).expect("guard alive");
            // Channel closes (monitor teardown) before the deadline.
            tokio::time::sleep(Duration::from_secs(2)).await;
            drop(tx);
        });
        run_session_liveness(&mut io).await;
        driver.await.expect("driver task");
        assert!(io.escalations.is_empty());
    }
}
