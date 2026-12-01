//! The tunnel's consent path: the decorator on the default circuit's device,
//! the session and exit it follows, and the transport through which a
//! port-forward rule with a stable source port sends its mapping requests
//! from its own internal port.
//!
//! The decorator sits above the per-app router and writes the rule's
//! requests into the default circuit: the mapping is made on the main
//! session's exit whoever holds the rule's port. An application routed to
//! another exit, or excluded from the tunnel, that binds the port gets the
//! forwarded traffic like with any rule, while its own traffic leaves by
//! another path.

use std::net::Ipv4Addr;
use std::sync::Arc;

use parking_lot::Mutex;
use warrenguard_natpmp_client::GatewayTransport;
use warrenguard_natpmp_consent::{ConsentDevice, ConsentPath, Observations, TunnelSession};
use warrenguard_transport::supervisor::{ClientWatch, PreSwapCheckFn};
use warrenguard_transport_core::PacketDevice;

/// What tells one exit from another.
pub(crate) type ExitKey = [u8; 16];

/// The exit the main session is on right now, `None` while it redials.
pub(crate) type ExitSource = Arc<dyn Fn() -> Option<ExitKey> + Send + Sync>;

/// The NAT-PMP server port, on the tunnel gateway.
const NATPMP_PORT: u16 = 5351;

/// What the consent path has been told of the exits, shared by everything
/// that can see a move first: the pre-swap check, the device the uplink reads
/// from, and the session watch.
struct ExitState {
    follower: SessionFollower,
    /// The exit the last allowed overlap swap is moving to, so whatever sees
    /// that move next does not count it a second time.
    expected: Option<ExitKey>,
}

impl ExitState {
    /// Records that the main session is on `exit` and, when that is a move
    /// nobody announced yet, tells `path` before returning. Done under the
    /// lock, so no other observer can pass a packet on in between.
    fn announce(state: &Mutex<Self>, path: &ConsentPath, exit: Option<ExitKey>) -> bool {
        let mut state = state.lock();
        let Self { follower, expected } = &mut *state;
        let moved = follower.moved(exit, expected);
        if moved {
            path.exit_changed();
        }
        moved
    }
}

/// The consent path of one tunnel. Dropping it ends the session: nothing is
/// injected or taken out afterwards.
pub(crate) struct ConsentSession {
    path: ConsentPath,
    state: Arc<Mutex<ExitState>>,
    /// Reports of new source ports, for the per-application trigger.
    observations: Option<Observations>,
    follower: Option<tokio::task::JoinHandle<()>>,
    /// The per-application trigger's helpers: the enumeration and the
    /// followers. Each holds a handle on the mapper.
    direct_tasks: Vec<tokio::task::JoinHandle<()>>,
    /// The per-application mapper: it deletes its leases and returns once
    /// every handle on it is dropped.
    direct_mapper: Option<tokio::task::JoinHandle<()>>,
    /// The controller's handle on the mapper, taken back at teardown.
    direct_handle: Option<SharedHandle>,
}

/// A handle on the applications' mapper that its owner can drop for everyone.
pub(crate) type SharedHandle = Arc<Mutex<Option<warrenguard_natpmp_consent::ConsentHandle>>>;

impl ConsentSession {
    pub(crate) fn new() -> Self {
        let (path, observations) = ConsentPath::new();
        Self {
            path,
            state: Arc::new(Mutex::new(ExitState {
                follower: SessionFollower::new(None),
                expected: None,
            })),
            observations: Some(observations),
            follower: None,
            direct_tasks: Vec::new(),
            direct_mapper: None,
            direct_handle: None,
        }
    }

    /// `device`, which announces an exit change to the consent path before
    /// it hands on the first packet read after the move, and drops a NAT-PMP
    /// request to the gateway it holds at that moment: that request was
    /// built for the old exit. The uplink reads the session to send on right
    /// after this device returns, so every path to a new exit (an overlap
    /// swap, a gap-free migration, a plain reconnect) is announced before
    /// the new session carries a packet of this device.
    pub(crate) fn guard<D: PacketDevice>(&self, device: D, exit: ExitSource) -> ExitGuard<D> {
        {
            // The exit the session is on now is where the guard starts from,
            // unless the session watch already set it.
            let mut state = self.state.lock();
            if state.follower.last.is_none() {
                state.follower = SessionFollower::new(exit());
            }
        }
        ExitGuard {
            inner: device,
            exit,
            state: Arc::clone(&self.state),
            path: self.path.clone(),
        }
    }

    /// The default circuit's device, with the consent path on it.
    pub(crate) fn wrap<D: PacketDevice>(&self, device: D) -> ConsentDevice<D> {
        self.path.wrap(device)
    }

    /// Where a stable-source rule sends its requests: from its internal port,
    /// inside this tunnel.
    pub(crate) fn transport(&self) -> Arc<dyn GatewayTransport> {
        self.path.transport()
    }

    /// The tunnel carries packets from `tunnel_ip`.
    pub(crate) fn up(&self, tunnel_ip: Ipv4Addr) {
        self.path.session_up(TunnelSession::new(
            tunnel_ip,
            warrenguard_config::TUNNEL_GATEWAY_IP,
            warrenguard_config::TUNNEL_POOL_PREFIX,
        ));
    }

    /// `inner`, then, when the swap is allowed, the consent path is told the
    /// exit changes before the new session is published: a request queued for
    /// the old exit is never carried to the new one.
    pub(crate) fn pre_swap_check<T: Send + 'static>(
        &self,
        inner: Option<PreSwapCheckFn<T>>,
        exit_of: fn(&T) -> ExitKey,
    ) -> PreSwapCheckFn<T> {
        let path = self.path.clone();
        let state = Arc::clone(&self.state);
        Arc::new(move |candidate: T| {
            let exit = exit_of(&candidate);
            let verdict = inner.as_ref().map(|check| check(candidate));
            let path = path.clone();
            let state = Arc::clone(&state);
            Box::pin(async move {
                let allowed = match verdict {
                    Some(verdict) => verdict.await,
                    None => true,
                };
                if allowed {
                    let mut state = state.lock();
                    state.expected = Some(exit);
                    path.exit_changed();
                }
                allowed
            })
        })
    }

    /// Follows the published sessions for the exit changes no pre-swap check
    /// saw: a lost session, and a reconnect that landed elsewhere.
    pub(crate) fn follow(&mut self, runtime: &tokio::runtime::Handle, mut sessions: ClientWatch) {
        let path = self.path.clone();
        let state = Arc::clone(&self.state);
        let exit_now = sessions
            .borrow_and_update()
            .as_ref()
            .map(|bundle| *bundle.exit_id().as_bytes());
        state.lock().follower = SessionFollower::new(exit_now);
        self.follower = Some(runtime.spawn(async move {
            while sessions.changed().await.is_ok() {
                let exit = sessions
                    .borrow_and_update()
                    .as_ref()
                    .map(|bundle| *bundle.exit_id().as_bytes());
                ExitState::announce(&state, &path, exit);
            }
        }));
    }
}

impl ConsentSession {
    /// Starts the per-application trigger where the platform supports it:
    /// the mapper over the host's socket tables, the enumeration of the listed
    /// applications' sockets, and their lease cap. `None` elsewhere, or once
    /// started.
    pub(crate) fn start_direct_p2p(
        &mut self,
        runtime: &tokio::runtime::Handle,
        tunnel_ip: Ipv4Addr,
        entitlements: Option<warren_standing::entitlements::SlotSource>,
        slots: warren_standing::entitlements::RuleSlots,
        observer: Option<crate::NatPmpMappingObserver>,
        scope: crate::direct_p2p::Scope,
    ) -> Option<crate::DirectP2pControl> {
        if !crate::direct_p2p::SUPPORTED {
            return None;
        }
        self.start_direct_p2p_with(
            talpid_app_routing::udp_sockets::SystemUdp,
            destroyed_sockets(),
            runtime,
            tunnel_ip,
            entitlements,
            slots,
            observer,
            scope,
        )
    }

    /// [`Self::start_direct_p2p`] over the host tables `host`, told of the
    /// sockets that close by `closes` when it is given.
    #[expect(
        clippy::too_many_arguments,
        reason = "the trigger's wiring, the host included"
    )]
    pub(crate) fn start_direct_p2p_with<H: talpid_app_routing::udp_sockets::HostUdp + 'static>(
        &mut self,
        host: H,
        closes: Option<tokio::sync::mpsc::UnboundedReceiver<crate::direct_p2p::Closed>>,
        runtime: &tokio::runtime::Handle,
        tunnel_ip: Ipv4Addr,
        entitlements: Option<warren_standing::entitlements::SlotSource>,
        slots: warren_standing::entitlements::RuleSlots,
        observer: Option<crate::NatPmpMappingObserver>,
        scope: crate::direct_p2p::Scope,
    ) -> Option<crate::DirectP2pControl> {
        use crate::direct_p2p::{
            AppAuthorizer, Choices, Scanner, SharedSlots, enumerate, release_on_close,
        };
        use warrenguard_natpmp_consent::{ConsentMapper, MapperParts};

        let observations = self.observations.take()?;
        let (choices_tx, choices_rx) = tokio::sync::watch::channel(Choices::default());
        let scanner = Scanner::new(host);
        let authorizer = AppAuthorizer::new(
            Arc::clone(&scanner),
            tunnel_ip,
            choices_rx.clone(),
            scope.clone(),
        );
        let MapperParts {
            mapper,
            handle,
            leases,
            refusals,
            ..
        } = ConsentMapper::new(
            app_mapper_config(),
            &self.path,
            observations,
            authorizer,
            SharedSlots::new(slots, entitlements),
        )
        .ok()?;

        self.direct_mapper = Some(runtime.spawn(mapper.run()));
        let releasing = handle.clone();
        self.direct_tasks.push(runtime.spawn(release_on_close(
            closes,
            Arc::clone(&scanner),
            leases.clone(),
            move |port| {
                let _ = releasing.release(port);
            },
        )));
        self.direct_tasks.push(runtime.spawn(enumerate(
            scanner,
            tunnel_ip,
            choices_rx.clone(),
            scope,
            handle.clone(),
            leases.clone(),
            refusals,
        )));
        let path = self.path.clone();
        let mut observing = choices_rx;
        self.direct_tasks.push(runtime.spawn(async move {
            while observing.changed().await.is_ok() {
                let listed = !observing.borrow_and_update().apps.is_empty();
                path.set_observing(listed);
            }
        }));
        if let Some(observer) = observer {
            self.direct_tasks
                .push(runtime.spawn(report_leases(leases.clone(), observer)));
        }
        let shared: SharedHandle = Arc::new(Mutex::new(Some(handle)));
        self.direct_handle = Some(Arc::clone(&shared));
        Some(crate::DirectP2pControl::new(
            Arc::new(crate::MapperSide {
                choices: choices_tx,
                handle: shared,
            }),
            leases,
        ))
    }

    /// Starts deleting the applications' leases: every handle on their
    /// mapper is dropped, so it releases what it holds. Call it with the
    /// rules' teardown, then [`Self::finish_direct_p2p`].
    pub(crate) fn begin_direct_p2p_shutdown(&mut self) {
        for task in self.direct_tasks.drain(..) {
            task.abort();
        }
        if let Some(shared) = self.direct_handle.take() {
            shared.lock().take();
        }
    }

    /// Waits, up to `bound`, for the applications' deletes to be through,
    /// while the session that carries them is still up.
    pub(crate) fn finish_direct_p2p(
        &mut self,
        runtime: &tokio::runtime::Handle,
        deadline: std::time::Instant,
    ) {
        let bound = deadline.saturating_duration_since(std::time::Instant::now());
        self.begin_direct_p2p_shutdown();
        if let Some(mapper) = self.direct_mapper.take() {
            let finished = runtime.block_on(async {
                let mut mapper = mapper;
                match tokio::time::timeout(bound, &mut mapper).await {
                    Ok(_) => true,
                    Err(_) => {
                        mapper.abort();
                        false
                    }
                }
            });
            if !finished {
                log::debug!("Direct peer-to-peer: deletes unanswered within the teardown bound");
            }
        }
    }
}

/// The kernel's destroy events of UDP sockets, read on a thread of their
/// own; `None` when the kernel refuses them, and the leases are then
/// compared with their sockets every
/// [`crate::direct_p2p::CLOSE_CHECK_EVERY`] alone. The thread ends within
/// one wait once the receiver is gone.
fn destroyed_sockets() -> Option<tokio::sync::mpsc::UnboundedReceiver<crate::direct_p2p::Closed>> {
    use talpid_app_routing::udp_sockets::DestroyEvents;
    let mut events = match DestroyEvents::subscribe() {
        Ok(events) => events,
        Err(error) => {
            log::warn!(
                "Direct peer-to-peer: no socket destroy events ({}), comparing the leased sockets every {} ms",
                error.kind(),
                crate::direct_p2p::CLOSE_CHECK_EVERY.as_millis()
            );
            return None;
        }
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let spawned = std::thread::Builder::new()
        .name("direct-p2p-closes".to_owned())
        .spawn(move || {
            while !tx.is_closed() {
                match events.wait(crate::direct_p2p::CLOSE_CHECK_EVERY) {
                    Ok(closed) => {
                        for event in closed {
                            if tx.send(event).is_err() {
                                return;
                            }
                        }
                    }
                    // Dropping `tx` leaves the comparisons alone.
                    Err(error) => {
                        log::warn!(
                            "Direct peer-to-peer: socket destroy events stopped ({})",
                            error.kind()
                        );
                        return;
                    }
                }
            }
        });
    spawned.is_ok().then_some(rx)
}

/// The applications' mapper: at most [`crate::direct_p2p::MAX_APP_LEASES`]
/// leases, each with the short lifetime of a consenting mapping.
pub(crate) fn app_mapper_config() -> warrenguard_natpmp_consent::ConsentConfig {
    warrenguard_natpmp_consent::ConsentConfig::default()
        .with_max_leases(crate::direct_p2p::MAX_APP_LEASES)
        .with_lifetime_secs(crate::direct_p2p::APP_LEASE_LIFETIME_SECS)
}

/// Shows the applications' leases in the daemon's port-forward status, keyed
/// by their internal port like a UDP rule (no rule ever holds one of those
/// ports: the decision refuses them).
async fn report_leases(
    mut leases: tokio::sync::watch::Receiver<warrenguard_natpmp_consent::LeaseTable>,
    observer: crate::NatPmpMappingObserver,
) {
    use warrenguard_natpmp_consent::LeaseState;
    let mut shown: std::collections::HashMap<u16, u16> = std::collections::HashMap::new();
    while leases.changed().await.is_ok() {
        let table = leases.borrow_and_update().clone();
        let id = |port: u16| crate::NatPmpRuleId {
            internal_port: port,
            protocol: crate::NatPmpProto::Udp,
        };
        for (port, state) in &table.leases {
            if let LeaseState::Mapped { external_port } = *state
                && shown.get(&port.get()) != Some(&external_port)
            {
                shown.insert(port.get(), external_port);
                observer(
                    id(port.get()),
                    crate::NatPmpRuleEvent::Application(crate::ApplicationMapping::Mapped {
                        external_port,
                    }),
                );
            }
        }
        let gone: Vec<u16> = shown
            .keys()
            .copied()
            .filter(|port| {
                warrenguard_natpmp_consent::LocalPort::new(*port)
                    .is_none_or(|p| !table.leases.contains_key(&p))
            })
            .collect();
        for port in gone {
            shown.remove(&port);
            observer(
                id(port),
                crate::NatPmpRuleEvent::Application(crate::ApplicationMapping::Ended),
            );
        }
    }
}

impl Drop for ConsentSession {
    fn drop(&mut self) {
        if let Some(follower) = self.follower.take() {
            follower.abort();
        }
        for task in self.direct_tasks.drain(..) {
            task.abort();
        }
        if let Some(mapper) = self.direct_mapper.take() {
            mapper.abort();
        }
        self.path.session_down();
    }
}

/// Which session changes mean the consent path must be told of a new exit.
pub(crate) struct SessionFollower {
    last: Option<ExitKey>,
}

impl SessionFollower {
    pub(crate) fn new(current: Option<ExitKey>) -> Self {
        Self { last: current }
    }

    /// Whether the session now on `exit` is a move the path has not been told
    /// of. A lost session is one (whatever comes next may be another exit);
    /// the session that follows a loss is not a second one; a move a pre-swap
    /// check announced (`expected`) is not either.
    pub(crate) fn moved(&mut self, exit: Option<ExitKey>, expected: &mut Option<ExitKey>) -> bool {
        let moved = match exit {
            None => self.last.is_some(),
            Some(exit) if *expected == Some(exit) => {
                *expected = None;
                false
            }
            Some(exit) => {
                // Any other exit: the announced move did not happen, or not
                // yet, and the next sight of that exit is a move of its own.
                if self.last != Some(exit) {
                    *expected = None;
                }
                self.last.is_some_and(|last| last != exit)
            }
        };
        self.last = exit;
        moved
    }
}

/// Whether `packet` is a UDP datagram to the NAT-PMP server on the tunnel
/// gateway.
fn is_gateway_request(packet: &[u8]) -> bool {
    let Some(&first) = packet.first() else {
        return false;
    };
    let header = usize::from(first & 0x0f) * 4;
    first >> 4 == 4
        && header >= 20
        && packet.len() >= header + 4
        && packet[9] == 17
        && packet[16..20] == warrenguard_config::TUNNEL_GATEWAY_IP.octets()
        && packet[header + 2..header + 4] == NATPMP_PORT.to_be_bytes()
}

/// The default circuit's device as the uplink reads it: see
/// [`ConsentSession::guard`].
pub(crate) struct ExitGuard<D> {
    inner: D,
    exit: ExitSource,
    state: Arc<Mutex<ExitState>>,
    path: ConsentPath,
}

impl<D: Clone> Clone for ExitGuard<D> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            exit: Arc::clone(&self.exit),
            state: Arc::clone(&self.state),
            path: self.path.clone(),
        }
    }
}

impl<D> ExitGuard<D> {
    /// Whether the main session moved since the last look; the path has been
    /// told when this returns.
    fn moved(&self) -> bool {
        ExitState::announce(&self.state, &self.path, (self.exit)())
    }
}

impl<D: PacketDevice> PacketDevice for ExitGuard<D> {
    async fn recv(&self) -> std::io::Result<Vec<u8>> {
        loop {
            let packet = self.inner.recv().await?;
            if self.moved() && is_gateway_request(&packet) {
                continue;
            }
            return Ok(packet);
        }
    }

    async fn send(&self, packet: &[u8]) -> std::io::Result<()> {
        self.inner.send(packet).await
    }

    fn try_recv(&self) -> std::io::Result<Option<Vec<u8>>> {
        loop {
            let Some(packet) = self.inner.try_recv()? else {
                return Ok(None);
            };
            if self.moved() && is_gateway_request(&packet) {
                continue;
            }
            return Ok(Some(packet));
        }
    }

    async fn recv_batch(&self, max: usize, out: &mut Vec<Vec<u8>>) -> std::io::Result<usize> {
        loop {
            let start = out.len();
            let read = self.inner.recv_batch(max, out).await?;
            if self.moved() {
                let mut kept = start;
                for i in start..out.len() {
                    if !is_gateway_request(&out[i]) {
                        out.swap(kept, i);
                        kept += 1;
                    }
                }
                out.truncate(kept);
            }
            let kept = out.len() - start;
            if kept > 0 || read == 0 {
                return Ok(kept);
            }
        }
    }

    async fn recv_batch_into(&self, bufs: &mut [Vec<u8>]) -> std::io::Result<usize> {
        loop {
            let read = self.inner.recv_batch_into(bufs).await?;
            let mut kept = read;
            if self.moved() {
                kept = 0;
                for i in 0..read {
                    if !is_gateway_request(&bufs[i]) {
                        bufs.swap(kept, i);
                        kept += 1;
                    }
                }
            }
            if kept > 0 || read == 0 {
                return Ok(kept);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: ExitKey = [1; 16];
    const B: ExitKey = [2; 16];
    const C: ExitKey = [3; 16];

    #[test]
    fn a_session_follower_signals_each_move_once() {
        let mut follower = SessionFollower::new(Some(A));
        let mut expected = None;
        assert!(
            !follower.moved(Some(A), &mut expected),
            "same exit, nothing moved"
        );
        assert!(
            follower.moved(Some(B), &mut expected),
            "a reconnect elsewhere"
        );
        assert!(follower.moved(None, &mut expected), "a lost session");
        assert!(
            !follower.moved(Some(A), &mut expected),
            "the session after a loss was already announced by the loss"
        );
    }

    #[test]
    fn a_move_a_pre_swap_check_announced_is_not_announced_again() {
        let mut follower = SessionFollower::new(Some(A));
        let mut expected = Some(B);
        assert!(!follower.moved(Some(B), &mut expected));
        assert_eq!(expected, None, "consumed");
        assert!(
            follower.moved(Some(A), &mut expected),
            "a later move counts"
        );
    }

    // A pre-swap check that allowed a move to B, followed by a session on C:
    // the expectation is stale, and keeping it would hide the later move to B.
    #[test]
    fn a_follower_that_sees_another_exit_forgets_the_expected_one() {
        let mut follower = SessionFollower::new(Some(A));
        let mut expected = Some(B);
        assert!(follower.moved(Some(C), &mut expected), "a move to C");
        assert_eq!(expected, None, "B is no longer expected");
        assert!(
            follower.moved(Some(B), &mut expected),
            "the move to B counts"
        );
    }

    /// A device whose uplink yields the queued packets, then waits.
    #[derive(Default)]
    struct QueuedDevice {
        uplink: Mutex<std::collections::VecDeque<Vec<u8>>>,
    }

    impl QueuedDevice {
        fn with(packets: Vec<Vec<u8>>) -> Self {
            Self {
                uplink: Mutex::new(packets.into()),
            }
        }
    }

    impl PacketDevice for QueuedDevice {
        async fn recv(&self) -> std::io::Result<Vec<u8>> {
            let next = self.uplink.lock().pop_front();
            match next {
                Some(packet) => Ok(packet),
                None => std::future::pending().await,
            }
        }

        async fn send(&self, _packet: &[u8]) -> std::io::Result<()> {
            Ok(())
        }

        fn try_recv(&self) -> std::io::Result<Option<Vec<u8>>> {
            Ok(self.uplink.lock().pop_front())
        }
    }

    /// A UDP datagram from the tunnel address to `dst:dst_port`.
    fn udp(dst: Ipv4Addr, dst_port: u16) -> Vec<u8> {
        let mut packet = vec![0u8; 28];
        packet[0] = 0x45;
        packet[2..4].copy_from_slice(&28u16.to_be_bytes());
        packet[8] = 64;
        packet[9] = 17;
        packet[12..16].copy_from_slice(&TUNNEL.octets());
        packet[16..20].copy_from_slice(&dst.octets());
        packet[20..22].copy_from_slice(&47_001u16.to_be_bytes());
        packet[22..24].copy_from_slice(&dst_port.to_be_bytes());
        packet[24..26].copy_from_slice(&8u16.to_be_bytes());
        packet
    }

    const TUNNEL: Ipv4Addr = Ipv4Addr::new(10, 66, 3, 7);

    fn host_packet() -> Vec<u8> {
        udp(Ipv4Addr::new(192, 0, 2, 1), 443)
    }

    fn gateway_request() -> Vec<u8> {
        udp(warrenguard_config::TUNNEL_GATEWAY_IP, NATPMP_PORT)
    }

    struct Guarded {
        session: ConsentSession,
        exit: Arc<Mutex<Option<ExitKey>>>,
        device: ExitGuard<QueuedDevice>,
    }

    fn guarded(packets: Vec<Vec<u8>>) -> Guarded {
        let session = ConsentSession::new();
        session.up(TUNNEL);
        let exit = Arc::new(Mutex::new(Some(A)));
        let source = Arc::clone(&exit);
        let device = session.guard(
            QueuedDevice::with(packets),
            Arc::new(move || *source.lock()),
        );
        Guarded {
            session,
            exit,
            device,
        }
    }

    // A reconnect that lands on another exit without a lost session in
    // between, and without a pre-swap check: the path hears of it before the
    // first packet leaves for the new session.
    #[tokio::test]
    async fn a_reconnect_elsewhere_is_announced_before_the_next_packet_leaves() {
        let g = guarded(vec![host_packet()]);
        let mut flow = g.session.transport().open(47_001).await.expect("open");
        *g.exit.lock() = Some(B);

        assert_eq!(g.device.recv().await.expect("recv"), host_packet());
        assert!(
            flow.send(b"\x00\x01old exit").await.is_err(),
            "the old exit's exchange ended before the packet was handed on"
        );
    }

    #[tokio::test]
    async fn a_gateway_request_in_hand_when_the_exit_moves_is_dropped() {
        let g = guarded(vec![gateway_request(), host_packet()]);
        *g.exit.lock() = Some(B);
        assert_eq!(
            g.device.recv().await.expect("recv"),
            host_packet(),
            "the request was built for the old exit"
        );
        assert_eq!(
            g.device.try_recv().expect("try_recv"),
            None,
            "nothing else queued"
        );
    }

    #[tokio::test]
    async fn a_gateway_request_on_the_same_exit_goes_through() {
        let g = guarded(vec![gateway_request()]);
        assert_eq!(g.device.recv().await.expect("recv"), gateway_request());
    }

    #[tokio::test]
    async fn a_batch_loses_only_its_gateway_requests_when_the_exit_moves() {
        let g = guarded(vec![gateway_request()]);
        *g.exit.lock() = Some(B);
        let mut out = Vec::new();
        assert_eq!(
            g.device.try_recv().expect("try_recv"),
            None,
            "the queued request was for the old exit"
        );
        g.device.inner.uplink.lock().push_back(host_packet());
        let n = g.device.recv_batch(8, &mut out).await.expect("batch");
        assert_eq!((n, out), (1, vec![host_packet()]));
    }

    // The pump reads the device with `recv_batch_into` only: the gateway
    // request in hand when the exit moves is dropped there too.
    #[tokio::test]
    async fn a_gateway_request_read_into_a_buffer_when_the_exit_moves_is_dropped() {
        let g = guarded(vec![gateway_request(), host_packet()]);
        *g.exit.lock() = Some(B);
        let mut bufs = vec![Vec::new(); 4];
        let n = g.device.recv_batch_into(&mut bufs).await.expect("batch");
        assert_eq!(n, 1);
        assert_eq!(
            bufs[0],
            host_packet(),
            "the request was built for the old exit"
        );
    }

    // An overlap swap the pre-swap check announced is not announced again by
    // the guard: an exchange opened on the new exit survives the first packet.
    #[tokio::test]
    async fn a_move_announced_by_the_pre_swap_check_is_not_announced_twice() {
        let g = guarded(vec![host_packet()]);
        let allowing = g.session.pre_swap_check(None, |exit: &u8| [*exit; 16]);
        assert!(allowing(2).await);
        let mut flow = g.session.transport().open(47_001).await.expect("open");
        *g.exit.lock() = Some(B);

        assert_eq!(g.device.recv().await.expect("recv"), host_packet());
        assert!(
            flow.send(b"\x00\x01new exit").await.is_ok(),
            "the new exit's exchange is left alone"
        );
    }

    #[tokio::test]
    async fn an_allowed_swap_ends_the_old_exits_exchanges_and_a_refused_one_does_not() {
        let session = ConsentSession::new();
        session.up(Ipv4Addr::new(10, 66, 3, 7));
        let transport = session.transport();
        let refuse: PreSwapCheckFn<u8> = Arc::new(|_| Box::pin(async { false }));
        let refusing = session.pre_swap_check(Some(refuse), |exit| [*exit; 16]);
        let allowing = session.pre_swap_check(None, |exit| [*exit; 16]);

        let mut flow = transport.open(47_001).await.expect("open");
        assert!(!refusing(2).await);
        assert!(
            flow.send(b"\x00\x01still this exit").await.is_ok(),
            "a refused swap leaves the exit, and its exchanges, alone"
        );

        assert!(allowing(2).await);
        assert!(
            flow.send(b"\x00\x01old exit").await.is_err(),
            "after an allowed swap nothing of the old exit may be sent"
        );
        assert_eq!(session.state.lock().expected, Some([2; 16]));
    }

    // An application's lease reaches the daemon as an application mapping,
    // never as a rule's event: no log line names it, and no port of it is
    // carried to another exit.
    #[tokio::test]
    async fn an_applications_lease_is_reported_as_an_application_mapping_until_it_ends() {
        use warrenguard_natpmp_consent::{LeaseState, LeaseTable, LocalPort};
        let (table_tx, table) = tokio::sync::watch::channel(LeaseTable::default());
        let seen: Arc<Mutex<Vec<(u16, crate::NatPmpRuleEvent)>>> = Arc::default();
        let sink = Arc::clone(&seen);
        let observer: crate::NatPmpMappingObserver =
            Arc::new(move |id, event| sink.lock().push((id.internal_port, event)));
        let task = tokio::spawn(report_leases(table, observer));
        let port = LocalPort::new(47_001).expect("port");

        table_tx.send_modify(|t| {
            t.leases.insert(
                port,
                LeaseState::Mapped {
                    external_port: 61_000,
                },
            );
            t.version += 1;
        });
        for _ in 0..50 {
            if !seen.lock().is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        table_tx.send_modify(|t| {
            t.leases.clear();
            t.version += 1;
        });
        for _ in 0..50 {
            if seen.lock().len() == 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
        task.abort();

        assert_eq!(
            *seen.lock(),
            vec![
                (
                    47_001,
                    crate::NatPmpRuleEvent::Application(crate::ApplicationMapping::Mapped {
                        external_port: 61_000
                    })
                ),
                (
                    47_001,
                    crate::NatPmpRuleEvent::Application(crate::ApplicationMapping::Ended)
                ),
            ]
        );
    }

    #[tokio::test]
    async fn dropping_the_session_stops_following_the_sessions() {
        let (sessions_tx, sessions) = tokio::sync::watch::channel(None);
        let mut session = ConsentSession::new();
        session.up(TUNNEL);
        session.follow(&tokio::runtime::Handle::current(), sessions);
        assert_eq!(sessions_tx.receiver_count(), 1, "the follower watches");

        drop(session);
        for _ in 0..50 {
            if sessions_tx.receiver_count() == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(sessions_tx.receiver_count(), 0, "the follower is gone");
    }

    #[tokio::test]
    async fn dropping_the_session_refuses_every_exchange() {
        let session = ConsentSession::new();
        session.up(Ipv4Addr::new(10, 66, 3, 7));
        let transport = session.transport();
        drop(session);
        assert!(transport.open(47_001).await.is_err());
    }
}
