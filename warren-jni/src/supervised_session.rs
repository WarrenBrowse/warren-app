//! Supervised multi-hop session driver: the engine supervisor's state,
//! projected onto the polled `i32` the Kotlin layer reads.
//!
//! Android drives the same datapath as the desktop daemon and iOS: a
//! [`MultiHopSupervisor`] owns the session across disconnects and publishes it
//! on a watch channel, and the two [`supervised_pump`] halves pump the TUN
//! against whatever the supervisor currently publishes. This module holds the
//! Android-specific half of that: waiting for the exit-allocated address the
//! NAT remap is built on, running the pumps, and translating the supervisor's
//! session watch into [`crate::redial::SessionStatus`] for
//! `WarrenJni.getTunnelStatus()`.
//!
//! The `i32` contract is unchanged: `Connected` while a session is published,
//! `Reconnecting` while the watch publishes `None`, `Disconnected` once the
//! supervisor stops (or a redial stops being a blip, see [`SESSION_GRACE`]),
//! `Unauthorized` on a policy rejection, `DeviceLimit` when the account already
//! holds its maximum of simultaneous sessions (wallet-signed, or every session
//! token of the wallet in use on its other devices).
//!
//! Everything here is portable, so the real control loop (real supervisor,
//! real pumps, real QUIC) is exercised on the host against a loopback exit;
//! only the `AndroidTun` it wraps is device-bound.
//!
//! [`MultiHopSupervisor`]: warrenguard_transport::supervisor::MultiHopSupervisor
//! [`supervised_pump`]: warrenguard_transport::supervised_pump

#![cfg(any(test, all(target_os = "android", feature = "tunnel")))]

use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use tokio::sync::watch;
use warrenguard_multihop::RejectionReason;
use warrenguard_transport::IpAssignSpec;
use warrenguard_transport::supervised_pump::{
    DaitaShared, ExitDrainingChannel, run_downlink_with_daita, run_uplink_with_daita,
};
use warrenguard_transport::supervisor::ClientWatch;
#[cfg(test)]
use warrenguard_transport::supervisor::ReconnectObserver;
use warrenguard_transport_core::PacketDevice;

use crate::redial::SessionStatus;
use crate::status_watch::StatusCell;

/// How long the datapath may stay without a published session before the
/// Kotlin fail-closed policy is handed back control.
///
/// The supervisor retries forever by design; on Android that would keep
/// `getTunnelStatus()` at `Reconnecting` through a real outage, and the
/// adapter's blocking-mode + connectivity-gated retry would never engage. The
/// bound keeps the pre-supervisor meaning of the contract: a redial is a blip,
/// and past this window "the network is gone" is the honest answer. Sized to
/// cover a handshake plus several redials at the 2 s backoff ceiling.
pub(crate) const SESSION_GRACE: Duration = Duration::from_secs(20);

/// One edge of the supervisor's session watch.
///
/// Mirror of the iOS `watch_transition` rule (`warren-ios`): a reconnection
/// MUST re-emit `Connected`, otherwise the UI stays at `Reconnecting` forever
/// after a handover.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionEdge {
    /// A session became live.
    Connected,
    /// A previously live session dropped; a redial is in flight.
    Reconnecting,
    /// No edge to report (steady state, live or not).
    Idle,
}

/// Pure edge detector for the session watch, extracted so the status ordering
/// is unit-testable without a live supervisor.
pub(crate) fn session_edge(live: bool, was_connected: bool) -> SessionEdge {
    match (live, was_connected) {
        (true, false) => SessionEdge::Connected,
        (false, true) => SessionEdge::Reconnecting,
        _ => SessionEdge::Idle,
    }
}

/// Why the supervised session stopped, from the Kotlin contract's viewpoint.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionEnd {
    /// The supervisor stopped publishing, a reconnect outlived
    /// [`SESSION_GRACE`], or the datapath was declared dead. Kotlin's
    /// fail-closed policy takes over, exactly as it does for any other session
    /// death.
    Down,
    /// The exit refused the setup with a policy rejection.
    Rejected(RejectionReason),
    /// The exit announced a maintenance drain. Changing the exit is Kotlin's
    /// call, so the session ends for it to fail over at once.
    ExitLeaving,
}

/// Bind the supervisor's per-redial observer to a counter standing in for the
/// one Kotlin reads through `getAutoRecoveryCount()`. The engine fires it once
/// per successful reconnect and never on the initial connect, which is exactly
/// the counter's documented meaning (automatic recoveries, never user actions).
/// The production observer lives in `android_jni`, where it also wakes the
/// Kotlin waiter.
#[cfg(test)]
pub(crate) fn reconnect_observer(counter: &'static AtomicI32) -> ReconnectObserver {
    Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    })
}

/// The terminal status an account refusal leaves for Kotlin, `None` for a
/// refusal that is not a standing verdict on the account and so ends as a
/// plain teardown.
///
/// A ban is `None` here on purpose: its path records the verdict in the
/// standing store before it stores [`SessionStatus::Banned`].
pub(crate) fn account_refusal_status(reason: RejectionReason) -> Option<SessionStatus> {
    match reason {
        RejectionReason::NotAllowlisted | RejectionReason::TokensRefusedWithoutReason => {
            Some(SessionStatus::Unauthorized)
        }
        RejectionReason::DeviceLimit | RejectionReason::SerialInUse => {
            Some(SessionStatus::DeviceLimit)
        }
        // A replayed setup and a refused clock end the attempt only: the
        // redial sends a fresh, freshly dated setup. A seal suite below the
        // exit's floor has no update-required status here: a plain teardown.
        RejectionReason::Banned(_)
        | RejectionReason::IpExhausted
        | RejectionReason::PolicyRefused
        | RejectionReason::SetupReplayed
        | RejectionReason::ClockSkew
        | RejectionReason::SealSuiteBelowFloor => None,
    }
}

/// The terminal status a refusal by `exit` leaves once the clock rule is
/// applied through `tally`: [`SessionStatus::ClockSkew`] when a second,
/// different exit refused this device's time, `None` otherwise (one exit
/// alone may be the wrong one, so that attempt only ends for a redial).
pub(crate) fn clock_refusal_status(
    tally: &mut warrenguard_multihop::ClockSkewTally,
    reason: RejectionReason,
    exit: warrenguard_multihop::ExitId,
) -> Option<SessionStatus> {
    if reason != RejectionReason::ClockSkew {
        return None;
    }
    match tally.record(exit) {
        warrenguard_transport::Retryability::Fatal(_) => Some(SessionStatus::ClockSkew),
        _ => None,
    }
}

/// The terminal status a supervisor that stopped with `error` leaves for
/// Kotlin, `None` for a stop the fail-closed drop policy handles as a plain
/// teardown. A tokens-only session whose every token the exit said is in use
/// elsewhere is the device limit; one that found no token for any other
/// reason is [`SessionStatus::NoSessionToken`]. An exit below the seal floor
/// is [`SessionStatus::ExitBelowFloor`]: the engine stops on it once the
/// retarget hook, which owns the entry only, names no other exit, and Kotlin
/// owns the exit choice.
pub(crate) fn supervisor_stop_status(
    error: &warrenguard_transport::multihop::MultiHopError,
) -> Option<SessionStatus> {
    use warrenguard_transport::multihop::{MultiHopError, NoSessionTokenCause};
    match error {
        MultiHopError::NoReachableEntry => Some(SessionStatus::NoReachableEntry),
        // Below the TLS key-exchange floor, the user verdict is the seal
        // floor's: this exit must be updated.
        MultiHopError::PostQuantumUnavailable | MultiHopError::TlsKeyExchangeBelowFloor => {
            Some(SessionStatus::ExitBelowFloor)
        }
        MultiHopError::NoSessionToken(NoSessionTokenCause::AllInUse) => {
            Some(SessionStatus::DeviceLimit)
        }
        MultiHopError::NoSessionToken(_) => Some(SessionStatus::NoSessionToken),
        _ => None,
    }
}

/// The supervisor-side channels this driver consumes.
pub(crate) struct SupervisedInputs {
    /// Live session watch (`Some` = connected, `None` = redial in flight).
    pub sessions: ClientWatch,
    /// Terminal policy rejection published by the supervisor.
    pub fatal: watch::Receiver<Option<RejectionReason>>,
    /// Latched `true` once consecutive redials each carried zero application
    /// downlink: the tunnel keeps establishing while the user's traffic goes
    /// nowhere. Without it a redial loop would keep republishing `Connected`
    /// over a dead datapath, which is exactly the masquerade the pre-supervisor
    /// Android path could not produce (a dead pump surfaced `Disconnected`).
    pub datapath_dead: watch::Receiver<bool>,
    /// Exit-allocated inner addresses, published on every (re)connect.
    pub assigns: watch::Receiver<Option<IpAssignSpec>>,
    /// Latched `true` once the migration watchdog gave up on a network change
    /// (`crate::migration`): the path could be neither migrated nor redialed
    /// within the engine's escalation window. The session ends on it, which is
    /// the only way an unrecoverable path stops reporting `Connected` while the
    /// supervisor still holds a session it cannot use.
    pub escalated: watch::Receiver<bool>,
    /// Latched `true` once the in-tunnel egress probe (`crate::egress_probe`)
    /// declared the exit dead: the QUIC session is alive, the client to exit
    /// datapath answers, and the exit forwards nothing to the internet. Neither
    /// `datapath_dead` nor the goodput prober can see that class, so without it
    /// the driver would keep publishing `Connected` over a tunnel with no
    /// egress. Ending the session is how Android escalates a reconnect: the
    /// Kotlin fail-closed policy blocks traffic and redials onto a fresh
    /// circuit, the same recovery the desktop daemon reaches through its shared
    /// reconnect channel.
    pub egress_dead: watch::Receiver<bool>,
    /// Latched `true` by the drain reactor once the exit is leaving (see
    /// [`SessionEnd::ExitLeaving`]).
    pub leaving: watch::Receiver<bool>,
}

/// Abort a spawned task when its owner returns, so a session that ends never
/// leaves a pump holding a watch receiver (which would keep the supervisor
/// dialing for a tunnel nobody reads).
pub(crate) struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl AbortOnDrop {
    pub(crate) fn spawn<F>(task: F) -> Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        Self(tokio::spawn(task))
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Run one supervised session to its end: wait for the exit-allocated address,
/// wrap the TUN with it, pump both directions against the supervisor's live
/// session, and publish the Kotlin-facing status (waking its waiter on every
/// edge) until something ends it.
///
/// `wrap_tun` receives the first [`IpAssignSpec`] and returns the packet device
/// the pumps drive (on Android, the 1:1 NAT remap onto the exit-assigned
/// source). It is called at most once: no assignment means no datapath, which
/// fails closed rather than pumping packets the exit would drop. `readdress`
/// receives every later assignment that moves the session to another inner
/// address (a setup made again make before break lands on a new one), for the
/// device to present that address from then on: the session goes on, where
/// the exit's anti-spoof gate would drop every packet still carrying the old
/// one.
///
/// `drain` receives the exit's in-band maintenance-drain advisory from the
/// downlink, for the reactor that ends the session before the exit's deadline.
pub(crate) async fn run_supervised<T, F, R>(
    mut inputs: SupervisedInputs,
    wrap_tun: F,
    readdress: R,
    daita: DaitaShared,
    drain: Option<ExitDrainingChannel>,
    status: &StatusCell,
    grace: Duration,
) -> SessionEnd
where
    T: PacketDevice + Clone,
    F: FnOnce(IpAssignSpec) -> T,
    R: Fn(IpAssignSpec),
{
    let pinned = match await_first_assign(&mut inputs, grace).await {
        Ok(spec) => spec,
        Err(end) => return end,
    };
    let tun = wrap_tun(pinned);

    // One shared DAITA state across both halves, and the cross-pump wake-up
    // the downlink uses when it schedules a closer action timer.
    let state_changed = Arc::new(tokio::sync::Notify::new());
    let _uplink = AbortOnDrop::spawn({
        let rx = inputs.sessions.clone();
        let tun = tun.clone();
        let daita = daita.clone();
        let notify = state_changed.clone();
        async move {
            if let Err(e) = run_uplink_with_daita(rx, tun, daita, notify).await {
                let class = crate::dial_facts::class_of_error(e.as_ref());
                log::warn!("multi-hop uplink terminated ({})", class.word());
            }
        }
    });
    let _downlink = AbortOnDrop::spawn({
        let rx = inputs.sessions.clone();
        let notify = state_changed.clone();
        async move {
            if let Err(e) = run_downlink_with_daita(rx, tun, daita, notify, None, drain).await {
                let class = crate::dial_facts::class_of_error(e.as_ref());
                log::warn!("multi-hop downlink terminated ({})", class.word());
            }
        }
    });

    drive_status(inputs, pinned, readdress, status, grace).await
}

/// Wait for the exit's first `IpAssign`. Bounded: without it the data plane
/// has no source address the exit accepts, so a silent wait would be a
/// blackhole, not a connection.
async fn await_first_assign(
    inputs: &mut SupervisedInputs,
    grace: Duration,
) -> Result<IpAssignSpec, SessionEnd> {
    loop {
        if let Some(reason) = *inputs.fatal.borrow_and_update() {
            return Err(SessionEnd::Rejected(reason));
        }
        if *inputs.leaving.borrow_and_update() {
            return Err(SessionEnd::ExitLeaving);
        }
        if let Some(spec) = *inputs.assigns.borrow_and_update() {
            return Ok(spec);
        }
        let changed = async {
            tokio::select! {
                r = inputs.assigns.changed() => r.is_ok(),
                r = inputs.fatal.changed() => r.is_ok(),
                // Guarded like in `drive_status`: a closed channel says
                // nothing about the exit.
                Ok(()) = inputs.leaving.changed() => true,
            }
        };
        match tokio::time::timeout(grace, changed).await {
            Ok(true) => {}
            Ok(false) => return Err(terminal_end(inputs)),
            Err(_) => return Err(SessionEnd::Down),
        }
    }
}

/// Publish `SessionStatus` from the supervisor's session watch until the
/// session ends.
async fn drive_status(
    mut inputs: SupervisedInputs,
    mut pinned: IpAssignSpec,
    readdress: impl Fn(IpAssignSpec),
    status: &StatusCell,
    grace: Duration,
) -> SessionEnd {
    let mut was_connected = false;
    loop {
        // A definitive rejection wins over every other signal: a redial hits
        // the same refusal, so it must not read as a reconnect.
        if let Some(reason) = *inputs.fatal.borrow_and_update() {
            return SessionEnd::Rejected(reason);
        }
        // A tunnel that establishes but carries nothing must never keep
        // reporting Connected.
        if *inputs.datapath_dead.borrow_and_update() {
            log::warn!("multi-hop datapath dead across consecutive redials; ending the session");
            return SessionEnd::Down;
        }
        // A network change the watchdog could neither migrate nor redial: the
        // supervisor may still hold a session, so nothing else here would ever
        // stop reporting Connected over it.
        if *inputs.escalated.borrow_and_update() {
            log::warn!("multi-hop migration watchdog escalated; ending the session");
            return SessionEnd::Down;
        }
        // The exit answers the client but forwards nothing: every other signal
        // here reads that circuit as healthy, so this is the only thing that
        // can stop it from being reported as Connected.
        if *inputs.egress_dead.borrow_and_update() {
            log::warn!(
                "multi-hop in-tunnel egress probe declared the exit dead; ending the session"
            );
            return SessionEnd::Down;
        }
        if *inputs.leaving.borrow_and_update() {
            log::info!("multi-hop exit is leaving; ending the session for a failover");
            return SessionEnd::ExitLeaving;
        }
        if let Some(spec) = *inputs.assigns.borrow_and_update()
            && remap_moved(spec, pinned)
        {
            // No-logs: the inner addresses are user-linkable.
            log::info!("multi-hop: the exit moved the session to another inner address");
            readdress(spec);
            pinned = spec;
        }
        let live = inputs.sessions.borrow_and_update().is_some();
        match session_edge(live, was_connected) {
            SessionEdge::Connected => {
                was_connected = true;
                status.store(SessionStatus::Connected as i32);
            }
            SessionEdge::Reconnecting => {
                was_connected = false;
                status.store(SessionStatus::Reconnecting as i32);
            }
            SessionEdge::Idle => {}
        }

        let changed = async {
            tokio::select! {
                r = inputs.sessions.changed() => r.is_ok(),
                r = inputs.fatal.changed() => r.is_ok(),
                r = inputs.datapath_dead.changed() => r.is_ok(),
                r = inputs.assigns.changed() => r.is_ok(),
                r = inputs.escalated.changed() => r.is_ok(),
                // Pattern-guarded, unlike the others: those channels belong to
                // the supervisor, so losing one means the supervisor is gone
                // and the session with it. The probe is optional (a disable
                // knob, and it returns once it has escalated), so its channel
                // closing says nothing about the exit; the branch is dropped
                // and the wait continues on the signals that do mean something.
                Ok(()) = inputs.egress_dead.changed() => true,
                // Guarded for the same reason: the drain reactor returns once
                // it latched.
                Ok(()) = inputs.leaving.changed() => true,
            }
        };
        // Without a live session the wait is bounded: past the grace a redial
        // is no longer a blip (see [`SESSION_GRACE`]).
        let alive = if live {
            changed.await
        } else {
            match tokio::time::timeout(grace, changed).await {
                Ok(alive) => alive,
                Err(_) => return SessionEnd::Down,
            }
        };
        if !alive {
            return terminal_end(&mut inputs);
        }
    }
}

/// Whether a fresh assignment moves the NAT remap. Only the two
/// addresses the remap rewrites matter; a change in prefix or gateway is
/// nothing the Android datapath carries (the interface's own addressing is
/// fixed by `VpnService.Builder`).
fn remap_moved(fresh: IpAssignSpec, pinned: IpAssignSpec) -> bool {
    fresh.assigned != pinned.assigned || fresh.assigned_v6 != pinned.assigned_v6
}

/// The end to report once a watch sender is gone: a rejection published just
/// before the supervisor returned still outranks a plain teardown.
fn terminal_end(inputs: &mut SupervisedInputs) -> SessionEnd {
    match *inputs.fatal.borrow_and_update() {
        Some(reason) => SessionEnd::Rejected(reason),
        None => SessionEnd::Down,
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use ed25519_dalek::SigningKey;
    use warrenguard_daita::DaitaState;
    use warrenguard_multihop::ExitId;
    use warrenguard_transport::IpAssignChannel;
    use warrenguard_transport::supervisor::MultiHopSupervisor;
    use warrenguard_transport_core::FakeTun;

    use super::*;
    use crate::loopback_exit::{ASSIGNED_V4, LoopbackExit, config_for};

    /// Recovery counter the supervisor's redial observer feeds, standing in
    /// for the JNI layer's `AUTO_RECOVERY_COUNT` static.
    static RECOVERIES: AtomicI32 = AtomicI32::new(0);

    /// Await `status` reaching `want` (or fail the test) the way Kotlin does:
    /// woken by the cell on every edge, never by a timer.
    async fn await_status(status: &StatusCell, want: SessionStatus, what: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut seen = 0;
        while status.load() != want as i32 {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, status.changed_since(seen)).await {
                Ok(generation) => seen = generation,
                Err(_) => panic!(
                    "{what}: status stayed {} instead of reaching {want:?}",
                    status.load()
                ),
            }
        }
    }

    /// Await the recovery counter reaching `at_least` (or fail the test). The
    /// engine publishes the new session before it fires the redial observer,
    /// so `Connected` can be observed while the bump is still in flight: a
    /// single read right after the status edge is a race, which CI lost once.
    async fn await_recoveries(at_least: i32, what: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while RECOVERIES.load(Ordering::Relaxed) < at_least {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{what}: the recovery counter stayed {}",
                RECOVERIES.load(Ordering::Relaxed)
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The Kotlin-facing status must walk Connected -> Reconnecting ->
    /// Connected across an exit that dies and comes back, driven by the real
    /// supervisor and the real supervised pumps: that IS the contract Kotlin
    /// polls, and the redial must never surface as `Disconnected` (which would
    /// engage the fail-closed teardown for a blip).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn supervised_session_publishes_reconnecting_then_connected() {
        let operational = SigningKey::from_bytes(&[0x42; 32]);
        let exit = LoopbackExit::spawn(&operational, ExitId::from_bytes([0x51; 16]));
        let assigns = IpAssignChannel::new();
        let (supervisor, sessions) = MultiHopSupervisor::new(config_for(
            &exit,
            &operational,
            &assigns,
            Some(reconnect_observer(&RECOVERIES)),
        ));
        let supervisor = supervisor.with_session_admission(
            warrenguard_transport::supervisor::SessionAdmission::TokensOrWallet,
        );
        let fatal = supervisor.fatal_rx();
        let (_escalated_tx, escalated) = watch::channel(false);
        let (_egress_tx, egress_dead) = watch::channel(false);
        let (_leaving_tx, leaving) = watch::channel(false);
        let inputs = SupervisedInputs {
            sessions,
            fatal,
            datapath_dead: supervisor.datapath_dead_rx(),
            assigns: assigns.subscribe(),
            escalated,
            egress_dead,
            leaving,
        };
        drop(assigns);
        let supervisor_task = tokio::spawn(supervisor.run());

        RECOVERIES.store(0, Ordering::Relaxed);
        static STATUS: StatusCell = StatusCell::new(SessionStatus::Connecting as i32);
        STATUS.store(SessionStatus::Connecting as i32);
        let daita: DaitaShared = Arc::new(parking_lot::Mutex::new(DaitaState::disabled()));
        let driver = tokio::spawn(async move {
            run_supervised(
                inputs,
                |spec| {
                    assert_eq!(
                        spec.assigned,
                        Ipv4Addr::from(ASSIGNED_V4),
                        "the NAT remap must be built on the exit-allocated address"
                    );
                    FakeTun::new()
                },
                |_| {},
                daita,
                None,
                &STATUS,
                SESSION_GRACE,
            )
            .await
        });

        await_status(&STATUS, SessionStatus::Connected, "initial connect").await;
        assert_eq!(
            RECOVERIES.load(Ordering::Relaxed),
            0,
            "the initial connect is not an automatic recovery"
        );

        exit.kill();
        await_status(&STATUS, SessionStatus::Reconnecting, "exit killed").await;

        exit.restart();
        await_status(&STATUS, SessionStatus::Connected, "exit restarted").await;
        await_recoveries(
            1,
            "the redial that landed must bump the auto-recovery counter",
        )
        .await;
        assert!(
            exit.accepted.load(Ordering::Relaxed) >= 2,
            "the supervisor must have dialed the exit again, not reused the dead session"
        );

        driver.abort();
        supervisor_task.abort();
    }

    #[test]
    fn a_reconnection_re_emits_connected() {
        assert_eq!(session_edge(true, false), SessionEdge::Connected);
        assert_eq!(session_edge(false, true), SessionEdge::Reconnecting);
        assert_eq!(
            session_edge(true, true),
            SessionEdge::Idle,
            "a steady live session publishes no edge"
        );
        assert_eq!(
            session_edge(false, false),
            SessionEdge::Idle,
            "before the first session there is nothing to report: the JNI entry \
             already published Connecting"
        );
    }

    fn spec(v4: [u8; 4]) -> IpAssignSpec {
        IpAssignSpec {
            assigned: Ipv4Addr::from(v4),
            prefix_len: 24,
            gateway: Ipv4Addr::new(10, 77, 0, 1),
            assigned_v6: None,
            prefix_len_v6: 0,
            gateway_v6: None,
        }
    }

    /// Channels shaped like the supervisor's, so the driver's end conditions
    /// are exercised without standing up a session. The senders are kept alive
    /// by the caller: dropping one is itself an end condition.
    struct Scripted {
        inputs: SupervisedInputs,
        _sessions: watch::Sender<Option<Arc<warrenguard_transport::bundle::MultiHopBundle>>>,
        fatal: watch::Sender<Option<RejectionReason>>,
        datapath_dead: watch::Sender<bool>,
        assigns: watch::Sender<Option<IpAssignSpec>>,
        escalated: watch::Sender<bool>,
        egress_dead: watch::Sender<bool>,
        leaving: watch::Sender<bool>,
    }

    fn scripted() -> Scripted {
        let (sessions_tx, sessions) = watch::channel(None);
        let (fatal_tx, fatal) = watch::channel(None);
        let (dead_tx, datapath_dead) = watch::channel(false);
        let (assigns_tx, assigns) = watch::channel(Some(spec([10, 77, 0, 2])));
        let (escalated_tx, escalated) = watch::channel(false);
        let (egress_tx, egress_dead) = watch::channel(false);
        let (leaving_tx, leaving) = watch::channel(false);
        Scripted {
            inputs: SupervisedInputs {
                sessions,
                fatal,
                datapath_dead,
                assigns,
                escalated,
                egress_dead,
                leaving,
            },
            _sessions: sessions_tx,
            fatal: fatal_tx,
            datapath_dead: dead_tx,
            assigns: assigns_tx,
            escalated: escalated_tx,
            egress_dead: egress_tx,
            leaving: leaving_tx,
        }
    }

    /// A probe that is not running (the disable knob, or one that already
    /// escalated and returned) closes its channel. That says nothing about the
    /// exit, so it must never end a session: treating it like a gone supervisor
    /// would tear the tunnel down the moment the probe was switched off.
    #[tokio::test]
    async fn a_closed_egress_channel_never_ends_a_session() {
        let scripted = scripted();
        drop(scripted.egress_dead);
        let status = StatusCell::new(SessionStatus::Connected as i32);
        // The grace is out of reach, so returning at all within the timeout can
        // only be the closed channel being mistaken for a terminal signal.
        let outcome = tokio::time::timeout(
            Duration::from_millis(500),
            drive_status(
                scripted.inputs,
                spec([10, 77, 0, 2]),
                |_| {},
                &status,
                Duration::from_secs(600),
            ),
        )
        .await;
        assert!(
            outcome.is_err(),
            "a closed probe channel must not end the session, got {outcome:?}"
        );
    }

    /// An exit that keeps the QUIC session alive while forwarding nothing to
    /// the internet must stop reading as `Connected`: the in-tunnel egress
    /// probe is the only signal that sees that class, so the driver has to end
    /// the session on it exactly as it does for a dead datapath.
    #[tokio::test]
    async fn an_egress_dead_verdict_hands_back_to_the_fail_closed_policy() {
        let scripted = scripted();
        scripted.egress_dead.send(true).expect("receiver alive");
        let status = StatusCell::new(SessionStatus::Connected as i32);
        // The grace is deliberately out of reach: only the verdict itself can
        // end this session, so a driver that ignored it would hang here instead
        // of quietly passing on the timeout.
        let end = tokio::time::timeout(
            Duration::from_secs(2),
            drive_status(
                scripted.inputs,
                spec([10, 77, 0, 2]),
                |_| {},
                &status,
                Duration::from_secs(600),
            ),
        )
        .await
        .expect("the egress-dead verdict must end the session on its own");
        assert_eq!(end, SessionEnd::Down);
    }

    /// An exit that announced a drain ends the session with its own reason:
    /// Kotlin fails over to another exit at once instead of treating it as a
    /// drop.
    #[tokio::test]
    async fn a_leaving_exit_ends_the_session_for_kotlin_to_fail_over() {
        let scripted = scripted();
        scripted.leaving.send(true).expect("receiver alive");
        let status = StatusCell::new(SessionStatus::Connected as i32);
        let end = tokio::time::timeout(
            Duration::from_secs(2),
            drive_status(
                scripted.inputs,
                spec([10, 77, 0, 2]),
                |_| {},
                &status,
                Duration::from_secs(600),
            ),
        )
        .await
        .expect("a leaving exit must end the session on its own");
        assert_eq!(end, SessionEnd::ExitLeaving);
    }

    /// A drain latched before the exit assigned an address ends the wait for
    /// one: the session would otherwise sit out the whole grace and reach
    /// Kotlin as an ordinary drop instead of a failover.
    #[tokio::test]
    async fn an_exit_leaving_before_any_assignment_ends_the_wait_for_one() {
        let mut scripted = scripted();
        scripted.assigns.send(None).expect("receiver alive");
        scripted.leaving.send(true).expect("receiver alive");

        let end = tokio::time::timeout(
            Duration::from_secs(2),
            await_first_assign(&mut scripted.inputs, Duration::from_secs(600)),
        )
        .await
        .expect("a leaving exit must end the wait on its own");

        assert_eq!(end, Err(SessionEnd::ExitLeaving));
    }

    /// The drain reactor returns once it latched, so a closed channel says
    /// nothing about the exit and must never end a session on its own.
    #[tokio::test]
    async fn a_closed_leaving_channel_never_ends_a_session() {
        let scripted = scripted();
        drop(scripted.leaving);
        let status = StatusCell::new(SessionStatus::Connected as i32);
        let outcome = tokio::time::timeout(
            Duration::from_millis(500),
            drive_status(
                scripted.inputs,
                spec([10, 77, 0, 2]),
                |_| {},
                &status,
                Duration::from_secs(600),
            ),
        )
        .await;
        assert!(
            outcome.is_err(),
            "a closed leaving channel must not end the session, got {outcome:?}"
        );
    }

    /// A tunnel that keeps establishing while carrying zero downlink must not
    /// masquerade as Connected: the supervisor's escalation ends the session so
    /// the Kotlin fail-closed policy runs, as a dead pump did before.
    #[tokio::test]
    async fn a_dead_datapath_hands_back_to_the_fail_closed_policy() {
        let scripted = scripted();
        scripted.datapath_dead.send(true).expect("receiver alive");
        let status = StatusCell::new(SessionStatus::Connecting as i32);
        // The grace is deliberately out of reach: only the escalation itself
        // can end this session, so a driver that ignored the signal would hang
        // here instead of quietly passing on the timeout.
        let end = tokio::time::timeout(
            Duration::from_secs(2),
            drive_status(
                scripted.inputs,
                spec([10, 77, 0, 2]),
                |_| {},
                &status,
                Duration::from_secs(600),
            ),
        )
        .await
        .expect("the dead-datapath escalation must end the session on its own");
        assert_eq!(end, SessionEnd::Down);
    }

    /// A path the migration watchdog could neither migrate nor redial must end
    /// the session: that is what publishes `Disconnected` to Kotlin, and the
    /// adapter's handover fallback (blackhole interface FIRST, teardown after)
    /// runs off it. Without this the supervisor still holds a session it cannot
    /// use and `getTunnelStatus()` would keep answering `Connected`.
    #[tokio::test]
    async fn a_watchdog_escalation_hands_back_to_the_fail_closed_policy() {
        let scripted = scripted();
        scripted.escalated.send(true).expect("receiver alive");
        let status = StatusCell::new(SessionStatus::Connected as i32);
        // The grace is deliberately out of reach: only the escalation itself
        // can end this session, so a driver that ignored the signal would hang
        // here instead of quietly passing on the timeout.
        let end = tokio::time::timeout(
            Duration::from_secs(2),
            drive_status(
                scripted.inputs,
                spec([10, 77, 0, 2]),
                |_| {},
                &status,
                Duration::from_secs(600),
            ),
        )
        .await
        .expect("the watchdog escalation must end the session on its own");
        assert_eq!(end, SessionEnd::Down);
    }

    /// A redial that never lands must stop reading as a blip: past the grace
    /// the driver hands back to the Kotlin fail-closed policy instead of
    /// leaving `getTunnelStatus()` at `Reconnecting` for a dead network.
    #[tokio::test]
    async fn a_session_that_never_returns_hands_back_to_the_fail_closed_policy() {
        let scripted = scripted();
        let status = StatusCell::new(SessionStatus::Connecting as i32);
        let end = drive_status(
            scripted.inputs,
            spec([10, 77, 0, 2]),
            |_| {},
            &status,
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(end, SessionEnd::Down);
        assert_eq!(
            status.load(),
            SessionStatus::Connecting as i32,
            "a session that never came up must not be reported as a reconnect"
        );
    }

    /// A policy rejection is terminal: it must surface as `Rejected` (which the
    /// caller maps to `Unauthorized`), never as a plain teardown that Kotlin
    /// would retry into the same refusal.
    #[tokio::test]
    async fn a_policy_rejection_outranks_a_teardown() {
        let scripted = scripted();
        scripted
            .fatal
            .send(Some(RejectionReason::NotAllowlisted))
            .expect("receiver alive");
        let status = StatusCell::new(SessionStatus::Connecting as i32);
        let end = drive_status(
            scripted.inputs,
            spec([10, 77, 0, 2]),
            |_| {},
            &status,
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(end, SessionEnd::Rejected(RejectionReason::NotAllowlisted));
    }

    /// A device limit holds until another of the account's devices
    /// disconnects, so it must end on its own terminal status (Kotlin maps
    /// code 7 to "too many connections" and stops redialling), never on the
    /// expired-subscription one nor on a teardown Kotlin would retry.
    #[test]
    fn a_device_limit_is_its_own_terminal_status() {
        // The engine ends a token walk with `DeviceLimit` once every token was
        // refused as in use; a lone `SerialInUse` means the same thing.
        for reason in [RejectionReason::DeviceLimit, RejectionReason::SerialInUse] {
            assert_eq!(
                account_refusal_status(reason),
                Some(SessionStatus::DeviceLimit),
                "{reason:?}"
            );
        }
        assert_eq!(
            SessionStatus::DeviceLimit as i32,
            7,
            "WarrenQuinnAdapter.STATUS_DEVICE_LIMIT mirrors this code"
        );
    }

    #[test]
    fn a_supervisor_stopped_for_want_of_a_token_names_why() {
        use warrenguard_transport::multihop::{MultiHopError, NoSessionTokenCause};

        assert_eq!(
            supervisor_stop_status(&MultiHopError::NoSessionToken(
                NoSessionTokenCause::AllInUse
            )),
            Some(SessionStatus::DeviceLimit),
            "every token held elsewhere is the device limit"
        );
        for cause in [NoSessionTokenCause::Empty, NoSessionTokenCause::AllRefused] {
            assert_eq!(
                supervisor_stop_status(&MultiHopError::NoSessionToken(cause)),
                Some(SessionStatus::NoSessionToken),
                "{cause:?}"
            );
        }
        assert_eq!(
            supervisor_stop_status(&MultiHopError::NoReachableEntry),
            Some(SessionStatus::NoReachableEntry)
        );
        assert_eq!(supervisor_stop_status(&MultiHopError::NoSession), None);
        assert_eq!(
            supervisor_stop_status(&MultiHopError::TlsKeyExchangeBelowFloor),
            Some(SessionStatus::ExitBelowFloor),
            "a TLS key-exchange floor refusal says what a seal floor refusal says: \
             this exit must be updated"
        );
        assert_eq!(
            SessionStatus::NoSessionToken as i32,
            9,
            "WarrenQuinnAdapter.STATUS_NO_SESSION_TOKEN mirrors this code"
        );
    }

    /// A lapsed subscription stays `Unauthorized`, and a refusal that says
    /// nothing about the account (a full address pool, a cut detail) stays a
    /// teardown the fail-closed policy retries.
    #[test]
    fn only_an_account_verdict_is_a_terminal_refusal() {
        for reason in [
            RejectionReason::NotAllowlisted,
            RejectionReason::TokensRefusedWithoutReason,
        ] {
            assert_eq!(
                account_refusal_status(reason),
                Some(SessionStatus::Unauthorized),
                "{reason:?}"
            );
        }
        for reason in [
            RejectionReason::IpExhausted,
            RejectionReason::PolicyRefused,
            RejectionReason::SetupReplayed,
            RejectionReason::ClockSkew,
        ] {
            assert_eq!(account_refusal_status(reason), None, "{reason:?}");
        }
    }

    /// One exit refusing this device's time may be that exit's clock, so the
    /// attempt ends for a redial; a second, different exit names the device
    /// clock on its own terminal status, until a setup is admitted again.
    #[test]
    fn the_device_clock_is_blamed_only_once_two_exits_refused_it() {
        let mut tally = warrenguard_multihop::ClockSkewTally::default();
        let first = warrenguard_multihop::ExitId::from_bytes([1; 16]);
        let second = warrenguard_multihop::ExitId::from_bytes([2; 16]);

        assert_eq!(
            clock_refusal_status(&mut tally, RejectionReason::ClockSkew, first),
            None,
            "one exit alone may be wrong"
        );
        assert_eq!(
            clock_refusal_status(&mut tally, RejectionReason::ClockSkew, first),
            None,
            "the same exit twice is still one exit"
        );
        assert_eq!(
            clock_refusal_status(&mut tally, RejectionReason::SetupReplayed, second),
            None,
            "only a clock refusal counts"
        );
        assert_eq!(
            clock_refusal_status(&mut tally, RejectionReason::ClockSkew, second),
            Some(SessionStatus::ClockSkew)
        );
        tally.admitted();
        assert_eq!(
            clock_refusal_status(&mut tally, RejectionReason::ClockSkew, second),
            None,
            "an admitted setup clears the earlier refusals"
        );
        assert_eq!(
            SessionStatus::ClockSkew as i32,
            11,
            "WarrenQuinnAdapter.STATUS_CLOCK_SKEW mirrors this code"
        );
    }

    /// A setup made again make before break (a wallet session set up again on
    /// a token) lands on another inner address: the remap follows it and the
    /// session goes on, where ending it would hand a planned setup to Kotlin's
    /// drop policy.
    #[tokio::test]
    async fn a_moved_inner_address_is_followed_and_the_session_goes_on() {
        let scripted = scripted();
        scripted
            .assigns
            .send(Some(spec([10, 77, 0, 9])))
            .expect("receiver alive");
        let status = StatusCell::new(SessionStatus::Connecting as i32);
        let followed = parking_lot::Mutex::new(Vec::new());
        let refused = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            scripted
                .fatal
                .send(Some(RejectionReason::PolicyRefused))
                .expect("receiver alive");
        };

        let (end, ()) = tokio::join!(
            drive_status(
                scripted.inputs,
                spec([10, 77, 0, 2]),
                |spec| followed.lock().push(spec.assigned),
                &status,
                Duration::from_secs(10),
            ),
            refused,
        );

        assert_eq!(*followed.lock(), [Ipv4Addr::new(10, 77, 0, 9)]);
        assert_eq!(
            end,
            SessionEnd::Rejected(RejectionReason::PolicyRefused),
            "only what came after the move ended the session"
        );
    }

    #[test]
    fn only_the_remapped_addresses_decide_a_move() {
        let pinned = spec([10, 77, 0, 2]);
        let mut same_address_other_gateway = pinned;
        same_address_other_gateway.gateway = Ipv4Addr::new(10, 77, 0, 254);
        assert!(
            !remap_moved(same_address_other_gateway, pinned),
            "the Android interface addressing is fixed by VpnService.Builder: \
             only the rewritten addresses can invalidate the remap"
        );
        assert!(remap_moved(spec([10, 77, 0, 3]), pinned));
    }
}
