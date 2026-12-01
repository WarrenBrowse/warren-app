//! Where the packets of routed apps leave the main path.
//!
//! The pumps move packets through the [`PacketDevice`] they are handed, so
//! per-app routing sits in two devices over the TUN rather than in the pumps:
//!
//! - [`RoutedTun`] is what the main session's pumps read and write. An uplink
//!   packet of a routed app is taken out of the main path there, translated,
//!   and queued for its route session; everything else is returned untouched.
//! - [`RouteTun`] is what a route session's pumps read and write: they read
//!   the queue of their route, and what they write is translated back and
//!   written to the TUN only when it belongs to a flow of that route.
//!
//! While no app has a route, the main path pays one relaxed atomic load per
//! packet and nothing else: no lock, no clock read, no parse.
//!
//! When an app changes session, the router resets its TCP connections toward
//! it (`talpid_app_routing::router`). Those resets are written to the TUN by
//! whoever changed the policy (the controller), and the ones answering a
//! segment of such a connection by the main session's device, on its next
//! read.
//!
//! Where the owner of a flow costs a platform call (Android), the table runs
//! the lookups on threads of its own ([`RoutingTable::with_owner_workers`]):
//! a new flow's packets are held, never sent anywhere, until its owner is
//! known, and every other flow keeps moving meanwhile. The held packets then
//! go where the router says; the main session's device returns the ones for
//! main before it reads the TUN again.

use std::{
    collections::{HashMap, VecDeque},
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use parking_lot::Mutex;
use talpid_app_routing::{
    flow::FlowKey,
    owner::{OwnerResolver, SocketOwner},
    router::{Counters, Delivery, OwnerQuery, Policy, RouteId, RouteState, Router, Verdict},
};
use tokio::sync::{Notify, mpsc};
use warrenguard_transport_core::PacketDevice;

/// Uplink packets waiting for one route session. A route session that falls
/// behind loses its newest packets, the way a full TUN queue would.
const ROUTE_QUEUE_PACKETS: usize = 1024;

/// New flows whose packets wait for their owner at most, and packets each
/// one keeps: past either, a packet is dropped, as a full TUN queue would
/// drop it.
const HELD_FLOWS: usize = 1024;
const HELD_PACKETS_PER_FLOW: usize = 64;

/// The router between the TUN device and the sessions, shared by the main
/// uplink pump, the route sessions' downlink pumps and the controller.
pub struct RoutingTable<R> {
    /// Whether any packet may need the router. Read on every main packet, so
    /// it is kept outside the lock.
    active: AtomicBool,
    /// Whether resets wait to be written toward the apps.
    resets_pending: AtomicBool,
    /// Whether owners are looked up by the table's own thread.
    deferred: bool,
    /// Whether held packets for main wait in [`Inner::released`].
    released_pending: AtomicBool,
    /// Wakes the main device when held packets for main, or resets, wait.
    wake: Notify,
    inner: Mutex<Inner<R>>,
}

struct Inner<R> {
    router: Router<R>,
    /// The queue of each route session, by route.
    queues: Vec<Option<mpsc::Sender<Vec<u8>>>>,
    /// The packets of each new flow whose owner is being looked up.
    held: HashMap<FlowKey, Vec<Vec<u8>>>,
    /// Held packets the router sent to main, oldest first.
    released: VecDeque<Vec<u8>>,
    /// The owner lookups for the table's own thread.
    lookups: Option<std::sync::mpsc::Sender<OwnerQuery>>,
}

/// Where an uplink packet went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Uplink {
    /// Still in the caller's hands, for the main session.
    Main,
    /// Queued for a route session, or dropped.
    Taken,
}

impl<R: OwnerResolver + Send + 'static> RoutingTable<R> {
    /// An inactive table over `resolver`: every packet stays on the main
    /// path until [`Self::set_policy`] routes an app.
    pub fn new(resolver: R) -> Arc<Self> {
        Arc::new(Self::build(Router::new(resolver), None))
    }

    /// As [`Self::new`], looking the owner of each new flow up on `workers`
    /// threads of its own rather than on the packet path, each with a lookup
    /// from `make_lookup`, so one slow answer holds only its own flow. A
    /// lookup gets the flow and whether it is a TCP connection under way
    /// (see [`OwnerQuery`]). `resolver` still names the program of each
    /// owner, once per process.
    pub fn with_owner_workers<L>(
        resolver: R,
        workers: usize,
        make_lookup: impl Fn() -> L,
    ) -> Arc<Self>
    where
        L: FnMut(&FlowKey, bool) -> SocketOwner + Send + 'static,
    {
        let (queries, answered) = std::sync::mpsc::channel::<OwnerQuery>();
        let answered = Arc::new(parking_lot::Mutex::new(answered));
        let mut router = Router::new(resolver);
        router.defer_owner_lookups();
        let table = Arc::new(Self::build(router, Some(queries)));
        for worker in 0..workers.max(1) {
            // The threads hold the table weakly and end with it: dropping the
            // table drops the sender they read.
            let weak = Arc::downgrade(&table);
            let answered = Arc::clone(&answered);
            let mut lookup = make_lookup();
            let spawned = std::thread::Builder::new()
                .name(format!("app-routes-owner-{worker}"))
                .spawn(move || {
                    loop {
                        let Ok(query) = answered.lock().recv() else {
                            break;
                        };
                        let owner = lookup(&query.flow, query.under_way);
                        let Some(table) = weak.upgrade() else {
                            break;
                        };
                        table.complete(query, owner);
                    }
                });
            if let Err(error) = spawned {
                // With no thread at all, new flows wait for good: blocked,
                // never sent elsewhere.
                log::error!("App routing: an owner lookup thread did not start: {error}");
            }
        }
        table
    }

    fn build(router: Router<R>, lookups: Option<std::sync::mpsc::Sender<OwnerQuery>>) -> Self {
        Self {
            active: AtomicBool::new(false),
            resets_pending: AtomicBool::new(false),
            deferred: lookups.is_some(),
            released_pending: AtomicBool::new(false),
            wake: Notify::new(),
            inner: Mutex::new(Inner {
                router,
                queues: Vec::new(),
                held: HashMap::new(),
                released: VecDeque::new(),
                lookups,
            }),
        }
    }

    /// Decides for the flow of `query`, whose owner is `owner`, and sends its
    /// held packets where the router says.
    fn complete(&self, query: OwnerQuery, owner: SocketOwner) {
        let now = Instant::now();
        let mut inner = self.inner.lock();
        inner.router.complete(query, owner, now);
        for mut packet in inner.held.remove(&query.flow).unwrap_or_default() {
            let verdict = inner.router.uplink(&mut packet, now);
            if let Some(main) = Self::dispatch(&mut inner, verdict, packet) {
                inner.released.push_back(main);
            }
        }
        Self::send_queries(&mut inner);
        self.note_resets(&inner);
        let released = !inner.released.is_empty();
        if released {
            self.released_pending.store(true, Ordering::Release);
        }
        drop(inner);
        if released || self.resets_pending.load(Ordering::Acquire) {
            self.wake.notify_one();
        }
    }

    /// The oldest held packet the router sent to main.
    fn take_released(&self) -> Option<Vec<u8>> {
        if !self.released_pending.load(Ordering::Acquire) {
            return None;
        }
        let mut inner = self.inner.lock();
        let packet = inner.released.pop_front();
        if inner.released.is_empty() {
            self.released_pending.store(false, Ordering::Release);
        }
        packet
    }

    /// Sends a packet where `verdict` says, and returns it when it is for
    /// main.
    fn dispatch(inner: &mut Inner<R>, verdict: Verdict, packet: Vec<u8>) -> Option<Vec<u8>> {
        match verdict {
            Verdict::Main => return Some(packet),
            Verdict::Drop => {}
            Verdict::Route(route) => {
                if let Some(Some(queue)) = inner.queues.get(usize::from(route.0)) {
                    // A full queue drops the packet: the route session is
                    // behind, and main must never carry it instead.
                    let _ = queue.try_send(packet);
                }
            }
            Verdict::Hold(flow) => {
                if inner.held.len() < HELD_FLOWS || inner.held.contains_key(&flow) {
                    let held = inner.held.entry(flow).or_default();
                    if held.len() < HELD_PACKETS_PER_FLOW {
                        held.push(packet);
                    }
                }
            }
        }
        None
    }

    fn send_queries(inner: &mut Inner<R>) {
        let queries = inner.router.take_owner_queries();
        if let Some(lookups) = &inner.lookups {
            for query in queries {
                let _ = lookups.send(query);
            }
        }
    }

    /// Replaces the policy. The connections it resets toward their apps wait
    /// in [`Self::take_resets`].
    /// Whether the policy routes the program at `executable` off the main
    /// session.
    pub fn routes_program(&self, executable: &std::ffi::OsStr) -> bool {
        self.inner.lock().router.routes_program(executable)
    }

    pub fn set_policy(&self, policy: Policy) {
        let mut inner = self.inner.lock();
        inner.router.set_policy(policy);
        self.active
            .store(inner.router.is_active(), Ordering::Release);
        self.note_resets(&inner);
    }

    /// The resets waiting to be written to the TUN, toward the apps.
    pub fn take_resets(&self) -> Vec<Vec<u8>> {
        self.resets_pending.store(false, Ordering::Release);
        self.inner.lock().router.take_resets()
    }

    fn note_resets(&self, inner: &Inner<R>) {
        if inner.router.has_resets() {
            self.resets_pending.store(true, Ordering::Release);
        }
    }

    /// Writes the waiting resets to `device`. A reset that cannot be written
    /// leaves its connection to the app's own timeouts, as before resets.
    async fn write_resets<D: PacketDevice>(&self, device: &D) {
        if !self.resets_pending.load(Ordering::Acquire) {
            return;
        }
        for reset in self.take_resets() {
            let _ = device.send(&reset).await;
        }
    }

    pub fn set_route_state(&self, route: RouteId, state: RouteState) {
        self.inner.lock().router.set_route_state(route, state);
    }

    /// Opens a fresh queue for `route`, replacing any earlier one, whose
    /// reader then sees the queue closed.
    pub fn open_route(&self, route: RouteId) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel(ROUTE_QUEUE_PACKETS);
        let mut inner = self.inner.lock();
        let slot = usize::from(route.0);
        if inner.queues.len() <= slot {
            inner.queues.resize(slot + 1, None);
        }
        inner.queues[slot] = Some(tx);
        rx
    }

    /// Closes the queue of `route`. The route's packets are dropped from now
    /// on, since its state is no longer connected.
    pub fn close_route(&self, route: RouteId) {
        let mut inner = self.inner.lock();
        inner.router.set_route_state(route, RouteState::Unavailable);
        if let Some(slot) = inner.queues.get_mut(usize::from(route.0)) {
            *slot = None;
        }
    }

    pub fn counters(&self) -> Counters {
        self.inner.lock().router.counters()
    }

    fn uplink(&self, packet: &mut Vec<u8>) -> Uplink {
        if !self.active.load(Ordering::Relaxed) {
            return Uplink::Main;
        }
        let arrived = Instant::now();
        let mut inner = self.inner.lock();
        let verdict = inner.router.uplink(packet, arrived);
        if !inner.router.is_active() {
            // The last reset connections are gone and no app is routed.
            self.active.store(false, Ordering::Release);
        }
        self.note_resets(&inner);
        if verdict == Verdict::Main {
            return Uplink::Main;
        }
        let _ = Self::dispatch(&mut inner, verdict, std::mem::take(packet));
        Self::send_queries(&mut inner);
        Uplink::Taken
    }

    fn downlink(&self, route: RouteId, packet: &mut [u8]) -> Delivery {
        self.inner
            .lock()
            .router
            .downlink(route, packet, Instant::now())
    }
}

/// The main session's view of the TUN device.
///
/// Its reads are cancel safe: a packet for main already taken off the TUN
/// is held while the resets that answer it are written, and handed to the
/// next read if this one is dropped there.
pub struct RoutedTun<D, R> {
    device: D,
    table: Arc<RoutingTable<R>>,
    held: Arc<Mutex<Option<Vec<u8>>>>,
}

impl<D: Clone, R> Clone for RoutedTun<D, R> {
    fn clone(&self) -> Self {
        Self {
            device: self.device.clone(),
            table: Arc::clone(&self.table),
            held: Arc::clone(&self.held),
        }
    }
}

impl<D, R> RoutedTun<D, R> {
    pub fn new(device: D, table: Arc<RoutingTable<R>>) -> Self {
        Self {
            device,
            table,
            held: Arc::new(Mutex::new(None)),
        }
    }
}

impl<D, R> PacketDevice for RoutedTun<D, R>
where
    D: PacketDevice,
    R: OwnerResolver + Send + 'static,
{
    async fn recv(&self) -> io::Result<Vec<u8>> {
        loop {
            if let Some(packet) = self.held.lock().take() {
                return Ok(packet);
            }
            // Resets answering what `try_recv` took out, or what the owner
            // lookups decided, wait for this read.
            self.table.write_resets(&self.device).await;
            if let Some(packet) = self.table.take_released() {
                return Ok(packet);
            }
            let mut packet = if self.table.deferred {
                // The TUN's read is cancel-safe: a packet is taken off it
                // only once it is ready, never across an await.
                tokio::select! {
                    biased;
                    () = self.table.wake.notified() => continue,
                    packet = self.device.recv() => packet?,
                }
            } else {
                self.device.recv().await?
            };
            if self.table.uplink(&mut packet) == Uplink::Main {
                *self.held.lock() = Some(packet);
                self.table.write_resets(&self.device).await;
                if let Some(packet) = self.held.lock().take() {
                    return Ok(packet);
                }
                continue;
            }
            self.table.write_resets(&self.device).await;
        }
    }

    async fn send(&self, packet: &[u8]) -> io::Result<()> {
        self.device.send(packet).await
    }

    fn try_recv(&self) -> io::Result<Option<Vec<u8>>> {
        if let Some(packet) = self.held.lock().take() {
            return Ok(Some(packet));
        }
        if let Some(packet) = self.table.take_released() {
            return Ok(Some(packet));
        }
        while let Some(mut packet) = self.device.try_recv()? {
            if self.table.uplink(&mut packet) == Uplink::Main {
                return Ok(Some(packet));
            }
        }
        Ok(None)
    }

    async fn send_batch(&self, packets: &mut Vec<Vec<u8>>) -> io::Result<usize> {
        self.device.send_batch(packets).await
    }

    async fn send_batch_bytes(&self, packets: &mut Vec<bytes::Bytes>) -> io::Result<usize> {
        self.device.send_batch_bytes(packets).await
    }
}

/// A route session's view of the TUN device.
pub struct RouteTun<D, R> {
    device: D,
    table: Arc<RoutingTable<R>>,
    route: RouteId,
    queue: Arc<tokio::sync::Mutex<mpsc::Receiver<Vec<u8>>>>,
}

impl<D: Clone, R> Clone for RouteTun<D, R> {
    fn clone(&self) -> Self {
        Self {
            device: self.device.clone(),
            table: Arc::clone(&self.table),
            route: self.route,
            queue: Arc::clone(&self.queue),
        }
    }
}

impl<D, R> RouteTun<D, R> {
    /// The device of `route`, reading `queue` (from
    /// [`RoutingTable::open_route`]) and writing to `device`.
    pub fn new(
        device: D,
        table: Arc<RoutingTable<R>>,
        route: RouteId,
        queue: mpsc::Receiver<Vec<u8>>,
    ) -> Self {
        Self {
            device,
            table,
            route,
            queue: Arc::new(tokio::sync::Mutex::new(queue)),
        }
    }
}

impl<D, R> PacketDevice for RouteTun<D, R>
where
    D: PacketDevice,
    R: OwnerResolver + Send + 'static,
{
    async fn recv(&self) -> io::Result<Vec<u8>> {
        self.queue
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "the route's queue is closed"))
    }

    async fn send(&self, packet: &[u8]) -> io::Result<()> {
        let mut packet = packet.to_vec();
        match self.table.downlink(self.route, &mut packet) {
            Delivery::Deliver => self.device.send(&packet).await,
            Delivery::Drop => Ok(()),
        }
    }

    fn try_recv(&self) -> io::Result<Option<Vec<u8>>> {
        let Ok(mut queue) = self.queue.try_lock() else {
            return Ok(None);
        };
        match queue.try_recv() {
            Ok(packet) => Ok(Some(packet)),
            Err(mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(mpsc::error::TryRecvError::Disconnected) => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the route's queue is closed",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::atomic::Ordering, time::Duration};

    use talpid_app_routing::{owner::OwnerResolver, router::SessionAddresses};
    use warrenguard_transport_core::FakeTun;

    use super::*;
    use crate::test_support::*;

    const ROUTE_0: RouteId = RouteId(0);

    fn addresses(v4: std::net::Ipv4Addr) -> SessionAddresses {
        SessionAddresses {
            v4: Some(v4),
            v6: None,
        }
    }

    /// The browser's connection, past its opening.
    fn browser_data() -> Vec<u8> {
        tcp(MAIN, REMOTE, BROWSER_PORT, 443, 0x10)
    }

    fn browser_on_route(state: RouteState) -> Policy {
        Policy::new(addresses(MAIN), [(BROWSER, ROUTE_0)], vec![state]).unwrap()
    }

    fn table() -> (Arc<RoutingTable<TwoApps>>, TwoApps) {
        let os = TwoApps::default();
        (RoutingTable::new(os.clone()), os)
    }

    async fn within_a_second<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(1), future)
            .await
            .expect("completed within a second")
    }

    async fn nothing_within_a_moment<D: PacketDevice>(device: &D) -> bool {
        tokio::time::timeout(Duration::from_millis(50), device.recv())
            .await
            .is_err()
    }

    #[tokio::test]
    async fn an_inactive_table_hands_every_packet_to_main_without_asking_the_os() {
        let (table, os) = table();
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), table);
        let packet = syn(BROWSER_PORT);

        tun.inject_inbound(packet.clone());

        assert_eq!(within_a_second(routed.recv()).await.unwrap(), packet);
        assert_eq!(os.calls.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_routed_apps_packet_leaves_main_for_its_route_queue_translated() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        let queue = table.open_route(ROUTE_0);
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), Arc::clone(&table));
        let route = RouteTun::new(tun.clone(), table, ROUTE_0, queue);

        tun.inject_inbound(syn(BROWSER_PORT));

        assert!(nothing_within_a_moment(&routed).await);
        let queued = tokio::time::timeout(Duration::from_secs(2), route.recv())
            .await
            .expect("the route queue received the packet")
            .unwrap();
        assert_eq!(source(&queued), ROUTE);
    }

    #[tokio::test]
    async fn an_unrouted_apps_packet_stays_on_main_untouched() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), table);
        let packet = syn(EDITOR_PORT);

        tun.inject_inbound(packet.clone());

        assert_eq!(within_a_second(routed.recv()).await.unwrap(), packet);
    }

    #[tokio::test]
    async fn a_routed_apps_packet_is_dropped_while_its_route_is_connecting() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connecting));
        let queue = table.open_route(ROUTE_0);
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), Arc::clone(&table));
        let route = RouteTun::new(tun.clone(), Arc::clone(&table), ROUTE_0, queue);

        tun.inject_inbound(syn(BROWSER_PORT));

        assert!(nothing_within_a_moment(&routed).await);
        assert!(route.try_recv().unwrap().is_none());
        assert_eq!(table.counters().dropped_packets, 1);
    }

    #[tokio::test]
    async fn a_closed_route_drops_its_apps_packets_instead_of_handing_them_to_main() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        let _queue = table.open_route(ROUTE_0);
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), Arc::clone(&table));

        table.close_route(ROUTE_0);
        tun.inject_inbound(syn(BROWSER_PORT));

        assert!(nothing_within_a_moment(&routed).await);
        assert_eq!(table.counters().dropped_packets, 1);
    }

    #[tokio::test]
    async fn a_route_answer_is_translated_back_and_written_to_the_tun() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        let queue = table.open_route(ROUTE_0);
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), Arc::clone(&table));
        let route = RouteTun::new(tun.clone(), table, ROUTE_0, queue);
        tun.inject_inbound(syn(BROWSER_PORT));
        assert!(nothing_within_a_moment(&routed).await);

        route.send(&syn_ack_to(ROUTE, BROWSER_PORT)).await.unwrap();

        let written = tun.take_outbound();
        assert_eq!(written.len(), 1);
        assert_eq!(destination(&written[0]), MAIN);
    }

    #[tokio::test]
    async fn a_route_cannot_write_to_the_tun_what_is_not_one_of_its_flows() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        let queue = table.open_route(ROUTE_0);
        let tun = FakeTun::new();
        let route = RouteTun::new(tun.clone(), table, ROUTE_0, queue);

        route.send(&syn_ack_to(ROUTE, BROWSER_PORT)).await.unwrap();

        assert!(tun.take_outbound().is_empty());
    }

    #[tokio::test]
    async fn a_connection_reset_by_a_new_policy_is_answered_in_the_tun_and_never_reaches_main() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        let _queue = table.open_route(ROUTE_0);
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), Arc::clone(&table));
        tun.inject_inbound(syn(BROWSER_PORT));
        assert!(nothing_within_a_moment(&routed).await);

        table.set_policy(Policy::inactive());
        let resets = table.take_resets();
        tun.inject_inbound(browser_data());

        assert_eq!(resets.len(), 1);
        assert_eq!(destination(&resets[0]), MAIN);
        assert!(nothing_within_a_moment(&routed).await);
        let answers = tun.take_outbound();
        assert_eq!(answers.len(), 1);
        assert_eq!(
            (source(&answers[0]), destination(&answers[0])),
            (REMOTE, MAIN)
        );
        assert_eq!(answers[0][20 + 13] & 0x04, 0x04, "a reset");
    }

    /// A device whose read changes the routing policy as it hands over a
    /// packet, so resets wait while that packet is in hand, and whose writes
    /// never complete: the shape in which a dropped read loses its packet.
    struct PolicyFlipOnRead {
        tun: FakeTun,
        table: Arc<RoutingTable<TwoApps>>,
        reads: std::sync::atomic::AtomicUsize,
    }

    impl PacketDevice for PolicyFlipOnRead {
        async fn recv(&self) -> io::Result<Vec<u8>> {
            let packet = self.tun.recv().await?;
            if self.reads.fetch_add(1, Ordering::SeqCst) == 1 {
                self.table.set_policy(Policy::inactive());
            }
            Ok(packet)
        }

        async fn send(&self, _packet: &[u8]) -> io::Result<()> {
            std::future::pending().await
        }

        fn try_recv(&self) -> io::Result<Option<Vec<u8>>> {
            self.tun.try_recv()
        }
    }

    #[tokio::test]
    async fn a_read_dropped_while_its_resets_are_written_keeps_its_packet() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        let _queue = table.open_route(ROUTE_0);
        let tun = FakeTun::new();
        let routed = RoutedTun::new(
            PolicyFlipOnRead {
                tun: tun.clone(),
                table: Arc::clone(&table),
                reads: std::sync::atomic::AtomicUsize::new(0),
            },
            Arc::clone(&table),
        );
        // The browser opened a connection on its route; the second read
        // flips the policy, which resets it while the editor's packet is in
        // hand.
        tun.inject_inbound(syn(BROWSER_PORT));
        assert!(nothing_within_a_moment(&routed).await);
        let packet = syn(EDITOR_PORT);
        tun.inject_inbound(packet.clone());

        // A caller racing the read against something else drops it there.
        assert!(nothing_within_a_moment(&routed).await);

        let resumed = tokio::time::timeout(Duration::from_millis(50), async { routed.try_recv() })
            .await
            .expect("try_recv never waits");
        assert_eq!(
            resumed.expect("no device error"),
            Some(packet),
            "a packet read before the drop must come out of the next read"
        );
    }

    /// A table whose owner lookups run on its own thread, answering from
    /// [`TwoApps`], the browser's only once `gate` lets it.
    fn deferred_table() -> (Arc<RoutingTable<TwoApps>>, std::sync::mpsc::Sender<()>) {
        let (gate, opened) = std::sync::mpsc::channel::<()>();
        let opened = Arc::new(parking_lot::Mutex::new(opened));
        let table = RoutingTable::with_owner_workers(TwoApps::default(), 2, || {
            let opened = Arc::clone(&opened);
            let mut answers = TwoApps::default();
            move |flow: &FlowKey, _| {
                if flow.local.port() == BROWSER_PORT {
                    let _ = opened.lock().recv();
                }
                answers
                    .socket_owner(flow)
                    .map_or(SocketOwner::Unknown, SocketOwner::Process)
            }
        });
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        (table, gate)
    }

    #[tokio::test]
    async fn a_new_flow_for_main_comes_out_of_the_main_device_once_its_owner_is_known() {
        let (table, _gate) = deferred_table();
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), Arc::clone(&table));
        let packet = syn(EDITOR_PORT);

        tun.inject_inbound(packet.clone());

        assert_eq!(within_a_second(routed.recv()).await.unwrap(), packet);
    }

    #[tokio::test]
    async fn a_slow_owner_lookup_holds_its_flow_and_no_other() {
        let (table, gate) = deferred_table();
        let queue = table.open_route(ROUTE_0);
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), Arc::clone(&table));
        let route = RouteTun::new(tun.clone(), Arc::clone(&table), ROUTE_0, queue);
        let editor = syn(EDITOR_PORT);

        tun.inject_inbound(syn(BROWSER_PORT));
        tun.inject_inbound(editor.clone());
        let meanwhile = within_a_second(routed.recv()).await.unwrap();
        let held = route.try_recv().unwrap();
        gate.send(()).unwrap();
        let released = within_a_second(route.recv()).await.unwrap();

        assert_eq!(meanwhile, editor, "the other flow was not held");
        assert!(
            held.is_none(),
            "nothing of the browser went anywhere before its owner was known"
        );
        assert_eq!(source(&released), ROUTE);
    }

    #[tokio::test]
    async fn the_main_downlink_is_written_to_the_tun_untouched() {
        let (table, _os) = table();
        table.set_policy(browser_on_route(RouteState::Connected(addresses(ROUTE))));
        let tun = FakeTun::new();
        let routed = RoutedTun::new(tun.clone(), table);
        let answer = syn_ack_to(MAIN, EDITOR_PORT);

        routed.send(&answer).await.unwrap();

        assert_eq!(tun.take_outbound(), vec![answer]);
    }
}
