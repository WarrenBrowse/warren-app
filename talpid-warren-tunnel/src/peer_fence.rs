//! The firewall opening a gap-free migration needs before it dials.
//!
//! The desktop firewall lets the tunnel reach, outside the tunnel, only the
//! relay it names: the one the tunnel was started with. The overlap dial of a
//! migration (ADR 36) to any other relay is dropped by it, and the session then
//! leaves a draining exit only when that exit closes it, with an outage. So a
//! migration first names its target relay next to the one in use, waits until
//! the firewall took it, and only then dials. Once the session has landed, the
//! relay it left stays named until the supervisor reports the replaced session
//! closed with its close sent: the exit stops sending that session part of the
//! downlink only when the close reaches it, and a firewall that drops the close
//! leaves it doing so until its idle timeout.
//!
//! The opening is the one the relay in use already has: the tunnel's own
//! sockets (root, or the daemon executable on Windows) to a relay of the
//! verified directory. No traffic of the user's leaves outside the tunnel
//! through it.
//!
//! The route sessions of per-app exits dial relays of their own, from the
//! same sockets: the fence names them next to the main session's, whatever
//! the main session migrates to.

use std::sync::{Arc, Weak};

use tokio::sync::mpsc;

use futures::future::BoxFuture;
use talpid_types::net::{Endpoint, TransportProtocol};
use warrenguard_multihop::RelayDescriptorSigned;
use warrenguard_transport::supervisor::{CircuitTarget, OverlapSwapObserver};

use crate::exit_in_use::{CircuitInUse, SessionCircuit};

/// Hands the firewall the complete set of relay endpoints the tunnel may reach
/// outside the tunnel, and resolves once it applied them.
pub(crate) type PeerSink = Arc<dyn Fn(Vec<Endpoint>) -> BoxFuture<'static, ()> + Send + Sync>;

/// The relays the firewall names for this tunnel.
pub(crate) struct PeerFence {
    /// Held until the firewall applied the set computed under it, so the sets
    /// reach the firewall in the order the fence computed them.
    peers: tokio::sync::Mutex<Peers>,
    sink: PeerSink,
    /// The relay address the session entered through at its last swap.
    landed_hop: tokio::sync::watch::Sender<Option<std::net::SocketAddr>>,
}

struct Peers {
    /// The relay the session is on.
    landed: Vec<Endpoint>,
    /// The relays of sessions a swap replaced and that are not retired yet.
    departing: Vec<Endpoint>,
    /// The relays of migrations dialled since it landed there.
    pending: Vec<Endpoint>,
    /// The relays of the route sessions.
    routes: Vec<Endpoint>,
}

impl Peers {
    /// Every endpoint named, each once: a route session may enter through
    /// the main session's relay.
    fn named(&self) -> Vec<Endpoint> {
        let mut named: Vec<Endpoint> = Vec::new();
        for endpoint in self
            .landed
            .iter()
            .chain(&self.pending)
            .chain(&self.departing)
            .chain(&self.routes)
        {
            if !named.contains(endpoint) {
                named.push(*endpoint);
            }
        }
        named
    }
}

impl PeerFence {
    pub(crate) fn new(in_use: &RelayDescriptorSigned, sink: PeerSink) -> Self {
        Self {
            peers: tokio::sync::Mutex::new(Peers {
                landed: relay_endpoints(in_use),
                departing: Vec::new(),
                pending: Vec::new(),
                routes: Vec::new(),
            }),
            sink,
            landed_hop: tokio::sync::watch::channel(None).0,
        }
    }

    /// The relay address the session enters through since its last swap,
    /// `None` until a swap lands.
    pub(crate) fn landed_hop_rx(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<std::net::SocketAddr>> {
        self.landed_hop.subscribe()
    }

    /// The session a swap replaced on `relay` is closed and its close sent:
    /// `relay` stops being named, unless the session is on it again.
    pub(crate) async fn retired(&self, relay: &RelayDescriptorSigned) {
        let mut peers = self.peers.lock().await;
        let gone = relay_endpoints(relay);
        peers.departing.retain(|endpoint| !gone.contains(endpoint));
        (self.sink)(peers.named()).await;
    }

    /// Name `target` too, and resolve once the firewall took it. A migration
    /// requested before an earlier one landed keeps that one's relay named:
    /// the supervisor may still be dialling it.
    pub(crate) async fn open_for(&self, target: &RelayDescriptorSigned) {
        let mut peers = self.peers.lock().await;
        for endpoint in relay_endpoints(target) {
            if !peers.landed.contains(&endpoint) && !peers.pending.contains(&endpoint) {
                peers.pending.push(endpoint);
            }
        }
        (self.sink)(peers.named()).await;
    }

    /// The session landed on `relay`: name it, and keep the relay it left
    /// named until [`Self::retired`].
    pub(crate) async fn landed_on(&self, relay: &RelayDescriptorSigned) {
        let mut peers = self.peers.lock().await;
        let landed = relay_endpoints(relay);
        let left = std::mem::replace(&mut peers.landed, landed);
        for endpoint in left {
            if !peers.landed.contains(&endpoint) && !peers.departing.contains(&endpoint) {
                peers.departing.push(endpoint);
            }
        }
        let landed = peers.landed.clone();
        peers
            .departing
            .retain(|endpoint| !landed.contains(endpoint));
        peers.pending.clear();
        self.landed_hop.send_replace(Some(relay.endpoint));
        (self.sink)(peers.named()).await;
    }

    /// Name the relays of the route sessions, in place of the ones named
    /// before, and resolve once the firewall took them.
    pub(crate) async fn name_routes(&self, relays: &[RelayDescriptorSigned]) {
        let mut peers = self.peers.lock().await;
        peers.routes = relays.iter().flat_map(relay_endpoints).collect();
        (self.sink)(peers.named()).await;
    }
}

/// Every endpoint the tunnel dials `relay` on: both address families it
/// publishes, over the UDP carrier and the TCP fallback.
pub(crate) fn relay_endpoints(relay: &RelayDescriptorSigned) -> Vec<Endpoint> {
    std::iter::once(relay.endpoint)
        .chain(relay.endpoint_v6)
        .flat_map(|addr| {
            [TransportProtocol::Udp, TransportProtocol::Tcp]
                .into_iter()
                .map(move |proto| Endpoint::from_socket_address(addr, proto))
        })
        .collect()
}

/// Lets go of the relay of each session the supervisor reports retired.
pub(crate) async fn retire_on(
    fence: Weak<PeerFence>,
    mut retired: tokio::sync::watch::Receiver<Option<CircuitTarget>>,
) {
    while retired.changed().await.is_ok() {
        let Some(target) = retired.borrow_and_update().clone() else {
            continue;
        };
        let Some(fence) = fence.upgrade() else {
            return;
        };
        fence.retired(&target.relay).await;
    }
}

/// The supervisor's swap observer: name the relay the session landed on,
/// then hand the swap to `then` (the daemon's observer).
pub(crate) fn swap_observer(
    fence: Arc<PeerFence>,
    runtime: tokio::runtime::Handle,
    then: Option<OverlapSwapObserver>,
) -> OverlapSwapObserver {
    Arc::new(move |landed: &CircuitTarget| {
        let fence = Arc::clone(&fence);
        let relay = Arc::clone(&landed.relay);
        runtime.spawn(async move { fence.landed_on(&relay).await });
        if let Some(then) = then.as_ref() {
            then(landed);
        }
    })
}

/// Whether the tunnel may move its session to another relay.
///
/// Only the Connected state names a migration's relay in the firewall: while
/// connecting, the policy names the relay of the tunnel's parameters alone, so
/// a migration dialled then is dropped by the firewall until the first-dial
/// bound expires (150 s measured on a real exit, 2026-12-01). The gate opens
/// once the state machine took the tunnel's `Up`, and closes at teardown.
#[derive(Clone, Default)]
pub(crate) struct MigrationGate(Arc<std::sync::atomic::AtomicBool>);

impl MigrationGate {
    pub(crate) fn open(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn is_open(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Closes the gate when the tunnel it belongs to goes away.
    pub(crate) fn closed_on_drop(&self) -> MigrationGateGuard {
        MigrationGateGuard(self.clone())
    }
}

/// Tells the state machine the tunnel is up, then lets migrations through.
/// `on_event` returns once the state machine handled `Up`, so from then on a
/// migration's relay reaches the Connected firewall policy.
pub(crate) async fn announce_up(
    event_hook: &mut talpid_tunnel::EventHook,
    metadata: talpid_tunnel::TunnelMetadata,
    gate: &MigrationGate,
) {
    event_hook
        .on_event(talpid_tunnel::TunnelEvent::Up(metadata))
        .await;
    gate.open();
}

/// Closes the gate, then tells the state machine the tunnel is down: a
/// migration requested from then on must not count as moving this tunnel.
pub(crate) async fn announce_down(
    event_hook: &mut talpid_tunnel::EventHook,
    gate: MigrationGateGuard,
) {
    drop(gate);
    event_hook.on_event(talpid_tunnel::TunnelEvent::Down).await;
}

/// Closes its [`MigrationGate`] when dropped: the daemon keeps a migrate
/// handle across tunnels, and one of a torn-down tunnel must say it moved
/// nothing, or the caller skips the reconnect it owes.
pub(crate) struct MigrationGateGuard(MigrationGate);

impl Drop for MigrationGateGuard {
    fn drop(&mut self) {
        (self.0).0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The supervisor's migrate handle behind the [`PeerFence`]: every migration,
/// whether off a draining exit or off a refusing entry, opens the firewall for
/// its target before the overlap dial starts.
///
/// Migrations run one at a time, in the order they were asked for: the
/// supervisor dials the last target it was handed, so an older one reaching
/// it last would win.
///
/// The daemon keeps the handle across tunnels, so the fence is held weakly:
/// it carries the tunnel's event sender, and the state machine reads the end
/// of that channel as the tunnel going down.
#[derive(Clone)]
pub struct WarrenMigrateHandle {
    queue: mpsc::UnboundedSender<CircuitTarget>,
    gate: MigrationGate,
    circuit_in_use: CircuitInUse,
}

impl WarrenMigrateHandle {
    pub(crate) fn new(
        fence: &Arc<PeerFence>,
        gate: MigrationGate,
        circuit_in_use: CircuitInUse,
        migrate: Arc<dyn Fn(CircuitTarget) + Send + Sync>,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        let (queue, mut targets) = mpsc::unbounded_channel::<CircuitTarget>();
        let fence: Weak<PeerFence> = Arc::downgrade(fence);
        runtime.spawn(async move {
            while let Some(target) = targets.recv().await {
                let Some(fence) = fence.upgrade() else {
                    return;
                };
                fence.open_for(&target.relay).await;
                migrate(target);
            }
        });
        Self {
            queue,
            gate,
            circuit_in_use,
        }
    }

    /// Gap-free migration onto `target` (`MigrateHandle::migrate_to`), once
    /// the firewall names its relay. Returns at once; the dial starts on the
    /// tunnel's runtime.
    ///
    /// `false` when nothing was dispatched: the tunnel is not Connected yet,
    /// or is gone. The caller then rebuilds the tunnel onto `target` instead.
    pub fn migrate_to(&self, target: CircuitTarget) -> bool {
        self.gate.is_open() && self.queue.send(target).is_ok()
    }

    /// The circuit the tunnel this handle moves carries traffic on: the one
    /// of the session its supervisor publishes, whether a committed swap or
    /// a cold redial put it there. `None` unless the tunnel is Connected and
    /// a session is up: a Connected tunnel whose supervisor is redialling
    /// carries nothing.
    #[must_use]
    pub fn circuit_in_use(&self) -> Option<SessionCircuit> {
        if self.gate.is_open() {
            (self.circuit_in_use)()
        } else {
            None
        }
    }

    /// A handle over no tunnel, for the daemon's tests: what it would dial
    /// arrives on the receiver, `connected` says whether it takes any, and
    /// the [`TestSessions`] publish the sessions its supervisor would, read
    /// through the same follower a real tunnel uses.
    #[doc(hidden)]
    #[must_use]
    pub fn for_test(
        connected: bool,
    ) -> (Self, mpsc::UnboundedReceiver<CircuitTarget>, TestSessions) {
        let (queue, targets) = mpsc::unbounded_channel();
        let gate = MigrationGate::default();
        if connected {
            gate.open();
        }
        let (publisher, sessions) = tokio::sync::watch::channel(None);
        (
            Self {
                queue,
                gate: gate.clone(),
                circuit_in_use: crate::exit_in_use::circuit_following(sessions),
            },
            targets,
            TestSessions { publisher, gate },
        )
    }
}

/// For the daemon's tests: what the supervisor of a [`WarrenMigrateHandle`]
/// built by [`WarrenMigrateHandle::for_test`] publishes, and its tunnel's
/// lifetime.
#[doc(hidden)]
pub struct TestSessions {
    publisher: tokio::sync::watch::Sender<Option<Arc<TestSession>>>,
    gate: MigrationGate,
}

#[doc(hidden)]
pub struct TestSession(SessionCircuit);

impl crate::exit_in_use::SessionExit for TestSession {
    fn exit_id_bytes(&self) -> [u8; 16] {
        self.0.exit_id
    }

    fn relay_id_bytes(&self) -> Option<[u8; 16]> {
        self.0.relay_id
    }
}

impl TestSessions {
    /// A session on `relay_id` to `exit_id` is published: a cold dial or a
    /// committed swap.
    pub fn publish(&self, relay_id: [u8; 16], exit_id: [u8; 16]) {
        self.publisher
            .send_replace(Some(Arc::new(TestSession(SessionCircuit {
                relay_id: Some(relay_id),
                exit_id,
            }))));
    }

    /// The session closed and the supervisor redials.
    pub fn redialling(&self) {
        self.publisher.send_replace(None);
    }

    /// The tunnel went away, as its gate guard closes the gate when dropped.
    pub fn torn_down(&self) {
        drop(self.gate.closed_on_drop());
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Mutex;

    use super::*;

    fn relay(v4: &str, v6: Option<&str>) -> RelayDescriptorSigned {
        RelayDescriptorSigned {
            relay_id: [0x11; 16],
            relay_ed25519_pubkey: [0x22; 32],
            endpoint: v4.parse().unwrap(),
            endpoint_v6: v6.map(|v6| v6.parse().unwrap()),
            signature: [0x33; 64],
            cover_domain: None,
            tcp_fallback: false,
        }
    }

    fn target(relay: RelayDescriptorSigned) -> CircuitTarget {
        CircuitTarget {
            relay: Arc::new(relay),
            exit_id: warrenguard_multihop::ExitId::from_bytes([0x44; 16]),
            exit_x25519_multihop_pubkey: [0x55; 32],
            exit_mlkem768_pubkey: None,
        }
    }

    fn udp_and_tcp(addr: &str) -> Vec<Endpoint> {
        let addr: SocketAddr = addr.parse().unwrap();
        vec![
            Endpoint::from_socket_address(addr, TransportProtocol::Udp),
            Endpoint::from_socket_address(addr, TransportProtocol::Tcp),
        ]
    }

    fn open_gate() -> MigrationGate {
        let gate = MigrationGate::default();
        gate.open();
        gate
    }

    /// What reached the firewall and the supervisor, in order.
    #[derive(Debug, PartialEq, Eq)]
    enum Step {
        Named(Vec<Endpoint>),
        Applied,
        Dialled,
    }

    type Log = Arc<Mutex<Vec<Step>>>;

    /// A firewall that takes a scheduling round to apply what it is handed.
    fn firewall(log: &Log) -> PeerSink {
        let log = Arc::clone(log);
        Arc::new(move |peers| {
            let log = Arc::clone(&log);
            Box::pin(async move {
                log.lock().unwrap().push(Step::Named(peers));
                tokio::task::yield_now().await;
                log.lock().unwrap().push(Step::Applied);
            })
        })
    }

    #[tokio::test]
    async fn a_migration_dials_only_once_the_firewall_names_its_target() {
        let log: Log = Arc::default();
        let fence = Arc::new(PeerFence::new(
            &relay("198.51.100.1:443", None),
            firewall(&log),
        ));
        let (dialled, dial) = tokio::sync::oneshot::channel();
        let dialled = Mutex::new(Some(dialled));
        let dial_log = Arc::clone(&log);
        let handle = WarrenMigrateHandle::new(
            &fence,
            open_gate(),
            no_session(),
            Arc::new(move |_target| {
                dial_log.lock().unwrap().push(Step::Dialled);
                if let Some(done) = dialled.lock().unwrap().take() {
                    let _ = done.send(());
                }
            }),
            tokio::runtime::Handle::current(),
        );

        handle.migrate_to(target(relay("198.51.100.2:443", None)));
        dial.await.expect("the migration dials");

        let mut both = udp_and_tcp("198.51.100.1:443");
        both.extend(udp_and_tcp("198.51.100.2:443"));
        assert_eq!(
            *log.lock().unwrap(),
            vec![Step::Named(both), Step::Applied, Step::Dialled]
        );
    }

    /// The session a swap replaced closes through the relay it was on, and
    /// its exit stops sending it the session's downlink only once that close
    /// arrives. Narrowed at the swap, the firewall dropped the close and the
    /// exit kept the old connections for its 25 s idle timeout, half the
    /// pings lost (bench of 2026-12-04).
    #[tokio::test]
    async fn the_relay_a_swap_left_stays_named_until_its_session_is_retired() {
        let log: Log = Arc::default();
        let first = relay("198.51.100.1:443", None);
        let fence = PeerFence::new(&first, firewall(&log));
        let second = relay("198.51.100.2:443", None);
        fence.open_for(&second).await;
        log.lock().unwrap().clear();

        fence.landed_on(&second).await;
        let mut both = udp_and_tcp("198.51.100.2:443");
        both.extend(udp_and_tcp("198.51.100.1:443"));
        assert_eq!(*log.lock().unwrap(), vec![Step::Named(both), Step::Applied]);
        log.lock().unwrap().clear();

        fence.retired(&first).await;
        assert_eq!(
            *log.lock().unwrap(),
            vec![Step::Named(udp_and_tcp("198.51.100.2:443")), Step::Applied]
        );
    }

    /// A session retired off a relay the tunnel landed back on in the
    /// meantime leaves that relay named: the live session is on it.
    #[tokio::test]
    async fn retiring_a_session_off_the_relay_landed_back_on_keeps_it_named() {
        let log: Log = Arc::default();
        let first = relay("198.51.100.1:443", None);
        let second = relay("198.51.100.2:443", None);
        let fence = PeerFence::new(&first, firewall(&log));
        fence.landed_on(&second).await;
        fence.landed_on(&first).await;
        fence.retired(&second).await;
        log.lock().unwrap().clear();

        fence.retired(&first).await;

        assert_eq!(
            *log.lock().unwrap(),
            vec![Step::Named(udp_and_tcp("198.51.100.1:443")), Step::Applied]
        );
    }

    /// The supervisor reports each replaced session once its close was sent;
    /// the fence lets go of that session's relay on the report.
    #[tokio::test]
    async fn a_retired_report_from_the_supervisor_narrows_the_fence() {
        let log: Log = Arc::default();
        let first = relay("198.51.100.1:443", None);
        let fence = Arc::new(PeerFence::new(&first, firewall(&log)));
        fence.landed_on(&relay("198.51.100.2:443", None)).await;
        let (report, retired) = tokio::sync::watch::channel(None);
        tokio::spawn(retire_on(Arc::downgrade(&fence), retired));
        log.lock().unwrap().clear();

        report.send_replace(Some(target(first)));

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while log.lock().unwrap().last() != Some(&Step::Applied) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the report must narrow the fence");
        assert_eq!(
            *log.lock().unwrap(),
            vec![Step::Named(udp_and_tcp("198.51.100.2:443")), Step::Applied]
        );
    }

    /// What the tunnel reports as its entry follows the relay a swap landed
    /// on: the tunnel parameters keep naming the one it started with.
    #[tokio::test]
    async fn the_landed_hop_follows_the_relay_a_swap_landed_on() {
        let log: Log = Arc::default();
        let fence = PeerFence::new(&relay("198.51.100.1:443", None), firewall(&log));
        let landed = fence.landed_hop_rx();
        assert_eq!(
            *landed.borrow(),
            None,
            "no swap yet: the parameters name it"
        );

        fence.landed_on(&relay("198.51.100.2:443", None)).await;

        assert_eq!(
            *landed.borrow(),
            Some("198.51.100.2:443".parse::<SocketAddr>().unwrap())
        );
    }

    #[tokio::test]
    async fn a_migration_requested_before_the_last_one_landed_keeps_it_reachable() {
        // The supervisor dials the last target it was given, and may already
        // be dialling the previous one.
        let log: Log = Arc::default();
        let fence = PeerFence::new(&relay("198.51.100.1:443", None), firewall(&log));
        fence.open_for(&relay("198.51.100.2:443", None)).await;
        log.lock().unwrap().clear();

        fence.open_for(&relay("198.51.100.3:443", None)).await;

        let mut all = udp_and_tcp("198.51.100.1:443");
        all.extend(udp_and_tcp("198.51.100.2:443"));
        all.extend(udp_and_tcp("198.51.100.3:443"));
        assert_eq!(*log.lock().unwrap(), vec![Step::Named(all), Step::Applied]);
    }

    #[tokio::test]
    async fn a_committed_swap_names_the_relay_it_landed_on_and_still_reaches_the_daemon() {
        let log: Log = Arc::default();
        let fence = Arc::new(PeerFence::new(
            &relay("198.51.100.1:443", None),
            firewall(&log),
        ));
        let (seen, observed) = tokio::sync::oneshot::channel();
        let seen = Mutex::new(Some(seen));
        let daemon: OverlapSwapObserver = Arc::new(move |landed: &CircuitTarget| {
            if let Some(seen) = seen.lock().unwrap().take() {
                let _ = seen.send(landed.relay.endpoint);
            }
        });
        let observer = swap_observer(
            Arc::clone(&fence),
            tokio::runtime::Handle::current(),
            Some(daemon),
        );

        observer(&target(relay("198.51.100.2:443", None)));

        let landed = tokio::time::timeout(std::time::Duration::from_secs(5), observed)
            .await
            .expect("the daemon's observer must run")
            .unwrap();
        assert_eq!(landed, "198.51.100.2:443".parse::<SocketAddr>().unwrap());
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while log.lock().unwrap().last() != Some(&Step::Applied) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the firewall must take the relay landed on");
        let mut both = udp_and_tcp("198.51.100.2:443");
        both.extend(udp_and_tcp("198.51.100.1:443"));
        assert_eq!(*log.lock().unwrap(), vec![Step::Named(both), Step::Applied]);
    }

    fn no_session() -> CircuitInUse {
        Arc::new(|| None)
    }

    #[tokio::test]
    async fn the_handle_names_the_circuit_of_the_published_session_while_connected() {
        // The daemon judges whether a return to the pin landed on this. A
        // cold redial after a retarget moves the session with no swap to
        // report, so it is read off the session the supervisor publishes.
        let log: Log = Arc::default();
        let fence = Arc::new(PeerFence::new(
            &relay("198.51.100.1:443", None),
            firewall(&log),
        ));
        let gate = MigrationGate::default();
        let guard = gate.closed_on_drop();
        struct Session(SessionCircuit);
        impl crate::exit_in_use::SessionExit for Session {
            fn exit_id_bytes(&self) -> [u8; 16] {
                self.0.exit_id
            }
            fn relay_id_bytes(&self) -> Option<[u8; 16]> {
                self.0.relay_id
            }
        }
        let on = |relay: u8, exit: u8| {
            Some(Arc::new(Session(SessionCircuit {
                relay_id: Some([relay; 16]),
                exit_id: [exit; 16],
            })))
        };
        let (publisher, sessions) = tokio::sync::watch::channel(on(1, 2));
        let handle = WarrenMigrateHandle::new(
            &fence,
            gate.clone(),
            crate::exit_in_use::circuit_following(sessions),
            Arc::new(|_target| {}),
            tokio::runtime::Handle::current(),
        );
        assert_eq!(handle.circuit_in_use(), None, "not up yet");

        gate.open();
        assert_eq!(handle.circuit_in_use().map(|c| c.exit_id), Some([2; 16]));
        publisher.send_replace(on(3, 4));
        assert_eq!(
            handle.circuit_in_use(),
            Some(SessionCircuit {
                relay_id: Some([3; 16]),
                exit_id: [4; 16]
            }),
            "a redial onto another circuit"
        );
        publisher.send_replace(None);
        assert_eq!(
            handle.circuit_in_use(),
            None,
            "a Connected tunnel whose supervisor redials carries nothing"
        );

        publisher.send_replace(on(3, 4));
        drop(guard);
        assert_eq!(handle.circuit_in_use(), None, "torn down");
    }

    #[tokio::test]
    async fn a_handle_the_daemon_keeps_holds_nothing_of_a_torn_down_tunnel() {
        // The fence holds the tunnel's event sender: kept alive by the handle,
        // the state machine would never see the tunnel's events end.
        let events_sender = Arc::new(());
        let held = Arc::clone(&events_sender);
        let fence = Arc::new(PeerFence::new(
            &relay("198.51.100.1:443", None),
            Arc::new(move |_peers| {
                let _held = &held;
                Box::pin(async {})
            }),
        ));
        let dialled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let dial = Arc::clone(&dialled);
        let handle = WarrenMigrateHandle::new(
            &fence,
            open_gate(),
            no_session(),
            Arc::new(move |_target| dial.store(true, std::sync::atomic::Ordering::SeqCst)),
            tokio::runtime::Handle::current(),
        );

        drop(fence);
        assert_eq!(Arc::strong_count(&events_sender), 1);
        handle.migrate_to(target(relay("198.51.100.2:443", None)));
        tokio::task::yield_now().await;

        assert!(!dialled.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// A handle on a tunnel whose dials are recorded, with its gate.
    fn recorded_handle(log: &Log, gate: MigrationGate) -> (Arc<PeerFence>, WarrenMigrateHandle) {
        let fence = Arc::new(PeerFence::new(
            &relay("198.51.100.1:443", None),
            firewall(log),
        ));
        let dial_log = Arc::clone(log);
        let handle = WarrenMigrateHandle::new(
            &fence,
            gate,
            no_session(),
            Arc::new(move |_target| dial_log.lock().unwrap().push(Step::Dialled)),
            tokio::runtime::Handle::current(),
        );
        (fence, handle)
    }

    #[tokio::test]
    async fn a_tunnel_still_connecting_refuses_a_migration_and_names_nothing() {
        // While connecting, the state machine's policy names only the relay
        // being dialled and ignores the fence: a migration dialled then is
        // dropped by the firewall until the first-dial bound (150 s on a real
        // exit, 2026-12-01). The caller must rebuild instead.
        let log: Log = Arc::default();
        let (_fence, handle) = recorded_handle(&log, MigrationGate::default());

        let dispatched = handle.migrate_to(target(relay("198.51.100.2:443", None)));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert!(!dispatched, "a migration before Connected must be refused");
        assert_eq!(*log.lock().unwrap(), Vec::<Step>::new());
    }

    #[tokio::test]
    async fn a_torn_down_tunnel_refuses_a_migration() {
        let log: Log = Arc::default();
        let gate = MigrationGate::default();
        let guard = gate.closed_on_drop();
        gate.open();
        let (_fence, handle) = recorded_handle(&log, gate);

        drop(guard);

        assert!(!handle.migrate_to(target(relay("198.51.100.2:443", None))));
    }

    fn metadata() -> talpid_tunnel::TunnelMetadata {
        talpid_tunnel::TunnelMetadata {
            interface: "utun7".to_owned(),
            ips: vec!["10.66.1.2".parse().unwrap()],
            ipv4_gateway: "10.66.0.1".parse().unwrap(),
            ipv6_gateway: None,
            daita_active: false,
            effective_mtu: None,
            legs_bonded: 0,
            legs_not_delivering: 0,
            landed_next_hop: None,
            over_carrier: false,
        }
    }

    /// Each event the state machine handled, with whether the gate was open.
    type Seen = Arc<Mutex<Vec<(&'static str, bool)>>>;

    /// A state machine that records, for each event, whether the gate was
    /// open when it handled it.
    fn state_machine(gate: &MigrationGate) -> (talpid_tunnel::EventHook, Seen) {
        use futures::StreamExt;
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let seen: Seen = Arc::default();
        let (gate, record) = (gate.clone(), Arc::clone(&seen));
        tokio::spawn(async move {
            while let Some((event, _handled)) = rx.next().await {
                let name = match event {
                    talpid_tunnel::TunnelEvent::Up(_) => "up",
                    talpid_tunnel::TunnelEvent::Down => "down",
                    _ => "other",
                };
                record.lock().unwrap().push((name, gate.is_open()));
            }
        });
        (talpid_tunnel::EventHook::new(tx), seen)
    }

    #[tokio::test]
    async fn the_gate_opens_once_the_state_machine_took_up_and_closes_before_down() {
        let gate = MigrationGate::default();
        let guard = gate.closed_on_drop();
        let (mut hook, seen) = state_machine(&gate);

        announce_up(&mut hook, metadata(), &gate).await;
        assert!(gate.is_open(), "a Connected tunnel takes migrations");
        announce_down(&mut hook, guard).await;

        assert!(!gate.is_open());
        assert_eq!(*seen.lock().unwrap(), vec![("up", false), ("down", false)]);
    }

    #[tokio::test]
    async fn a_connected_tunnel_dispatches_a_migration() {
        let log: Log = Arc::default();
        let (_fence, handle) = recorded_handle(&log, open_gate());

        assert!(handle.migrate_to(target(relay("198.51.100.2:443", None))));
    }

    /// A firewall that takes a while to apply the first set it is handed, and
    /// applies the next ones at once.
    fn slow_first_firewall(log: &Log) -> PeerSink {
        let log = Arc::clone(log);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        Arc::new(move |peers| {
            let log = Arc::clone(&log);
            let first = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            Box::pin(async move {
                log.lock().unwrap().push(Step::Named(peers));
                if first {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                log.lock().unwrap().push(Step::Applied);
            })
        })
    }

    #[tokio::test(start_paused = true)]
    async fn migrations_dial_in_the_order_they_were_asked_for() {
        // The supervisor dials the last target it was handed: an older one
        // reaching it last would win.
        let log: Log = Arc::default();
        let fence = Arc::new(PeerFence::new(
            &relay("198.51.100.1:443", None),
            slow_first_firewall(&log),
        ));
        let dialled: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
        let dials = Arc::clone(&dialled);
        let handle = WarrenMigrateHandle::new(
            &fence,
            open_gate(),
            no_session(),
            Arc::new(move |target: CircuitTarget| {
                dials.lock().unwrap().push(target.relay.endpoint);
            }),
            tokio::runtime::Handle::current(),
        );

        handle.migrate_to(target(relay("198.51.100.2:443", None)));
        handle.migrate_to(target(relay("198.51.100.3:443", None)));
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;

        assert_eq!(
            *dialled.lock().unwrap(),
            vec![
                "198.51.100.2:443".parse::<SocketAddr>().unwrap(),
                "198.51.100.3:443".parse::<SocketAddr>().unwrap(),
            ]
        );
    }

    #[tokio::test]
    async fn the_route_sessions_relays_are_named_next_to_the_main_one() {
        let log: Log = Arc::default();
        let fence = PeerFence::new(&relay("198.51.100.1:443", None), firewall(&log));

        fence.name_routes(&[relay("198.51.100.5:443", None)]).await;

        let mut both = udp_and_tcp("198.51.100.1:443");
        both.extend(udp_and_tcp("198.51.100.5:443"));
        assert_eq!(*log.lock().unwrap(), vec![Step::Named(both), Step::Applied]);
    }

    #[tokio::test]
    async fn a_main_migration_keeps_the_route_sessions_relays_named() {
        let log: Log = Arc::default();
        let fence = PeerFence::new(&relay("198.51.100.1:443", None), firewall(&log));
        fence.name_routes(&[relay("198.51.100.5:443", None)]).await;
        log.lock().unwrap().clear();

        fence.landed_on(&relay("198.51.100.2:443", None)).await;
        log.lock().unwrap().clear();
        fence.retired(&relay("198.51.100.1:443", None)).await;

        let mut both = udp_and_tcp("198.51.100.2:443");
        both.extend(udp_and_tcp("198.51.100.5:443"));
        assert_eq!(*log.lock().unwrap(), vec![Step::Named(both), Step::Applied]);
    }

    #[tokio::test]
    async fn route_relays_named_again_replace_the_previous_ones() {
        let log: Log = Arc::default();
        let fence = PeerFence::new(&relay("198.51.100.1:443", None), firewall(&log));
        fence.name_routes(&[relay("198.51.100.5:443", None)]).await;
        log.lock().unwrap().clear();

        fence.name_routes(&[relay("198.51.100.6:443", None)]).await;

        let mut both = udp_and_tcp("198.51.100.1:443");
        both.extend(udp_and_tcp("198.51.100.6:443"));
        assert_eq!(*log.lock().unwrap(), vec![Step::Named(both), Step::Applied]);
    }

    #[tokio::test]
    async fn a_route_entering_through_the_main_relay_names_it_once() {
        let log: Log = Arc::default();
        let fence = PeerFence::new(&relay("198.51.100.1:443", None), firewall(&log));

        fence.name_routes(&[relay("198.51.100.1:443", None)]).await;

        assert_eq!(
            *log.lock().unwrap(),
            vec![Step::Named(udp_and_tcp("198.51.100.1:443")), Step::Applied]
        );
    }

    #[test]
    fn a_relay_is_reached_on_both_families_and_both_carriers() {
        let mut expected = udp_and_tcp("198.51.100.1:443");
        expected.extend(udp_and_tcp("[2001:db8::1]:443"));

        assert_eq!(
            relay_endpoints(&relay("198.51.100.1:443", Some("[2001:db8::1]:443"))),
            expected
        );
    }
}
