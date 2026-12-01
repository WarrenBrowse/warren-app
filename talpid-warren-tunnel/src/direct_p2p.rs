//! Direct peer-to-peer for chosen applications: the UDP sockets an
//! application on the user's list holds get a consenting mapping, within the
//! slots the user's own port-forward rules leave free.
//!
//! A port gets one when, in one reading of the host's tables:
//!
//! - every socket bound on the port is held by one and the same process, and
//!   at least one of them is reachable from the tunnel's IPv4 address (bound
//!   to `0.0.0.0`, the tunnel address, `::`, or the tunnel address mapped
//!   into IPv6). An application listening on `0.0.0.0` and `::` together is
//!   one holder; a socket bound to another IPv6 address alone is not
//!   reachable, and a port shared with another process is refused;
//! - that process runs the very file the list names: the device and inode of
//!   its executable, read through `/proc/<pid>/exe`, equal those of the
//!   listed path resolved in the daemon's own mount namespace, so a process
//!   that mounts another binary over the listed path does not match;
//! - it shares the daemon's mount and network namespaces, and every socket
//!   on the port belongs to its effective uid;
//! - per-app routing does not send it to another exit, and split tunnelling
//!   does not keep it out of the tunnel.
//!
//! A lease is tied to the process by pid and start time and to its sockets
//! by inode: it ends when any of them changes.
//!
//! What the identity does not cover: an interpreter or a virtual machine
//! (Python, the JVM) is the file that runs, so listing it lists every script
//! it runs; a binary replaced by an upgrade is another file until the list
//! is read again (the next scan); Flatpak, snap and AppImage programs run
//! from paths of their own, which are the ones to list. A process holding
//! the socket that is not running a listed file is not seen: it can only
//! hold it because the listed application handed it on.
//!
//! The daemon does not wait for a first packet: every few seconds it reads
//! the tables once and asks a mapping for each port that passes, and the
//! examinations the mapper asks in between answer from that reading when a
//! scan is under way.
//!
//! Linux only for now; elsewhere the host tables answer `Unsupported` and
//! nothing is ever authorised.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use talpid_app_routing::udp_sockets::{FileId, HostUdp, ProcessFacts, UdpBinding};
use tokio::sync::{mpsc, watch};
use warren_standing::entitlements::{RuleCredential, RuleSlots, SlotLease, SlotSource};
use warrenguard_natpmp_consent::{
    Authorizer, ConsentHandle, EntitlementSlot, LeaseTable, LocalPort, Refusal, SlotProvider,
    Trigger,
};

/// Leases the listed applications hold at most.
pub const MAX_APP_LEASES: usize = 2;
/// The subscriber's forwarded ports across the fleet: rules and applications
/// share them.
pub const SLOT_BUDGET: usize = warrenguard_config::NATPMP_QUOTA_PER_CLIENT_IP;
/// An application's mapping is a consenting one, with the same short
/// lifetime as a rule with a stable source port.
pub const APP_LEASE_LIFETIME_SECS: u32 = crate::NatPmpConfig::CONSENTING_LIFETIME_SECS;
/// How often the listed applications' sockets are enumerated.
const ENUMERATE_EVERY: Duration = Duration::from_secs(2);
/// First and longest wait before a refused port is requested again.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// Whether the platform's tables can answer the decision. The setting is
/// offered only where they can and a real machine has validated it.
pub const SUPPORTED: bool = cfg!(target_os = "linux");

/// What the decision knows of the user's choices.
#[derive(Clone, Default)]
pub struct Choices {
    /// The listed applications.
    pub apps: Vec<OsString>,
    /// Internal ports the user's own rules map: never an application's lease
    /// as well, the exit obeys the latest request and the two would flip it.
    pub rule_ports: HashSet<u16>,
}

/// Whether the tunnel's default circuit carries the process's traffic: not
/// routed to another exit, not kept out of the tunnel.
pub type StaysOnMain = Arc<dyn Fn(&ProcessFacts) -> bool + Send + Sync>;

/// Whether split tunnelling leaves a process in the tunnel, from its cgroup
/// paths: not under `excluded`, and under `included` when only included
/// programs are tunnelled.
pub fn tunnelled_by_cgroups(
    cgroups: &[String],
    excluded: &str,
    included: &str,
    include_only: bool,
) -> bool {
    let under = |name: &str| {
        cgroups
            .iter()
            .any(|path| path.split('/').any(|component| component == name))
    };
    !under(excluded) && (!include_only || under(included))
}

/// Whether split tunnelling leaves `process` in the tunnel.
pub fn tunnelled_by_split_tunnelling(process: &ProcessFacts, include_only: bool) -> bool {
    #[cfg(target_os = "linux")]
    {
        tunnelled_by_cgroups(
            &process.cgroups,
            talpid_cgroup::SPLIT_TUNNEL_CGROUP_NAME,
            talpid_cgroup::INCLUDE_CGROUP_NAME,
            include_only,
        )
    }
    // Nothing is authorised elsewhere: no reading of the tables to judge.
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (process, include_only);
        false
    }
}

/// The holder of the sockets a lease was granted for.
#[derive(Clone, PartialEq, Eq)]
pub struct SocketOwner {
    pid: u32,
    start_time: u64,
    exe: FileId,
    inodes: Vec<u64>,
}

// A pid and inodes tie a mapping to a process: never rendered.
impl std::fmt::Debug for SocketOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SocketOwner(..)")
    }
}

fn reachable_from_the_tunnel(ip: IpAddr, tunnel_ip: Ipv4Addr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_unspecified() || v4 == tunnel_ip,
        IpAddr::V6(v6) => v6.is_unspecified() || v6.to_ipv4_mapped() == Some(tunnel_ip),
    }
}

/// One reading of the host's tables: the bound sockets, and the processes
/// running a listed file.
#[derive(Default)]
pub struct Snapshot {
    bindings: Vec<UdpBinding>,
    processes: Vec<ProcessFacts>,
}

impl Snapshot {
    /// Reads the tables for `apps`. A path that names no file lists nothing.
    pub fn take<H: HostUdp + ?Sized>(host: &mut H, apps: &[OsString]) -> Self {
        let listed: HashSet<FileId> = apps
            .iter()
            .filter_map(|app| host.file_id(Path::new(app)))
            .collect();
        if listed.is_empty() {
            return Self::default();
        }
        let (Ok(bindings), Ok(processes)) = (host.bindings(), host.processes_running(&listed))
        else {
            return Self::default();
        };
        Self {
            bindings,
            processes,
        }
    }

    /// The owner of `port` when it may have a consenting mapping.
    pub fn decide(
        &self,
        port: u16,
        tunnel_ip: Ipv4Addr,
        choices: &Choices,
        stays: &StaysOnMain,
    ) -> Option<SocketOwner> {
        if port == 0 || choices.apps.is_empty() || choices.rule_ports.contains(&port) {
            return None;
        }
        let on_port: Vec<&UdpBinding> = self
            .bindings
            .iter()
            .filter(|b| b.local.port() == port)
            .collect();
        if !on_port
            .iter()
            .any(|b| reachable_from_the_tunnel(b.local.ip(), tunnel_ip))
        {
            return None;
        }
        let mut holder: Option<&ProcessFacts> = None;
        for binding in &on_port {
            let mut holders = self
                .processes
                .iter()
                .filter(|p| p.sockets.contains(&binding.inode));
            let (Some(this), None) = (holders.next(), holders.next()) else {
                return None;
            };
            match holder {
                Some(held) if held.pid != this.pid => return None,
                _ => holder = Some(this),
            }
        }
        let holder = holder?;
        if !holder.own_namespaces || on_port.iter().any(|b| b.uid != holder.euid) || !stays(holder)
        {
            return None;
        }
        let mut inodes: Vec<u64> = on_port.iter().map(|b| b.inode).collect();
        inodes.sort_unstable();
        inodes.dedup();
        Some(SocketOwner {
            pid: holder.pid,
            start_time: holder.start_time,
            exe: holder.exe,
            inodes,
        })
    }

    /// Every port the listed applications hold that may have a mapping.
    pub fn ports(
        &self,
        tunnel_ip: Ipv4Addr,
        choices: &Choices,
        stays: &StaysOnMain,
    ) -> HashSet<u16> {
        let held: HashSet<u64> = self
            .processes
            .iter()
            .flat_map(|p| p.sockets.iter().copied())
            .collect();
        self.bindings
            .iter()
            .filter(|b| held.contains(&b.inode))
            .map(|b| b.local.port())
            .collect::<HashSet<u16>>()
            .into_iter()
            .filter(|port| self.decide(*port, tunnel_ip, choices, stays).is_some())
            .collect()
    }
}

/// Reads the host's tables, one reading at a time, and keeps the latest.
pub struct Scanner<H> {
    host: Mutex<H>,
    latest: Mutex<Arc<Snapshot>>,
}

impl<H: HostUdp> Scanner<H> {
    pub fn new(host: H) -> Arc<Self> {
        Arc::new(Self {
            host: Mutex::new(host),
            latest: Mutex::new(Arc::new(Snapshot::default())),
        })
    }

    /// A fresh reading. Blocking.
    pub fn scan(&self, apps: &[OsString]) -> Arc<Snapshot> {
        let snapshot = Arc::new(Snapshot::take(&mut *self.host.lock(), apps));
        *self.latest.lock() = Arc::clone(&snapshot);
        snapshot
    }

    /// A fresh reading, or the latest one while another is under way, so
    /// examinations never queue behind a scan. Blocking.
    pub fn current(&self, apps: &[OsString]) -> Arc<Snapshot> {
        match self.host.try_lock() {
            Some(mut host) => {
                let snapshot = Arc::new(Snapshot::take(&mut *host, apps));
                *self.latest.lock() = Arc::clone(&snapshot);
                snapshot
            }
            None => Arc::clone(&self.latest.lock()),
        }
    }
}

/// The consent decision over the host's tables, for the engine's mapper.
pub struct AppAuthorizer<H> {
    scanner: Arc<Scanner<H>>,
    tunnel_ip: Ipv4Addr,
    choices: watch::Receiver<Choices>,
    stays: StaysOnMain,
}

impl<H> AppAuthorizer<H> {
    pub fn new(
        scanner: Arc<Scanner<H>>,
        tunnel_ip: Ipv4Addr,
        choices: watch::Receiver<Choices>,
        stays: StaysOnMain,
    ) -> Self {
        Self {
            scanner,
            tunnel_ip,
            choices,
            stays,
        }
    }

    fn examine(&self, port: u16) -> impl Future<Output = Option<SocketOwner>> + Send + use<H>
    where
        H: HostUdp + 'static,
    {
        let scanner = Arc::clone(&self.scanner);
        let tunnel_ip = self.tunnel_ip;
        let choices = self.choices.borrow().clone();
        let stays = Arc::clone(&self.stays);
        async move {
            tokio::task::spawn_blocking(move || {
                scanner
                    .current(&choices.apps)
                    .decide(port, tunnel_ip, &choices, &stays)
            })
            .await
            .ok()
            .flatten()
        }
    }
}

impl<H: HostUdp + 'static> Authorizer for AppAuthorizer<H> {
    type Owner = SocketOwner;

    fn authorize(
        &self,
        port: LocalPort,
        _trigger: Trigger,
    ) -> impl Future<Output = Option<SocketOwner>> + Send {
        self.examine(port.get())
    }

    fn still_owned(
        &self,
        port: LocalPort,
        owner: &SocketOwner,
    ) -> impl Future<Output = bool> + Send {
        let owner = owner.clone();
        let decision = self.examine(port.get());
        async move { decision.await.is_some_and(|now| now == owner) }
    }
}

/// Slots from the subscriber's batch, shared with the user's rules: never
/// past the budget, whoever holds the others.
pub struct SharedSlots {
    slots: RuleSlots,
    source: Option<SlotSource>,
}

impl SharedSlots {
    pub fn new(slots: RuleSlots, source: Option<SlotSource>) -> Self {
        Self { slots, source }
    }
}

/// One application lease's slot and its entitlement.
pub struct AppSlot {
    _lease: SlotLease,
    credential: Option<RuleCredential>,
}

impl EntitlementSlot for AppSlot {
    fn credential(&self) -> Option<Vec<u8>> {
        self.credential.as_ref().and_then(|c| (c.provider())())
    }

    fn refused(&self) {
        if let Some(credential) = &self.credential {
            let _ = credential.on_refused();
        }
    }
}

impl SlotProvider for SharedSlots {
    type Slot = AppSlot;

    fn acquire(&self) -> Option<AppSlot> {
        let lease = self.slots.acquire();
        // The lowest free slot past the budget means every slot is taken.
        if lease.slot() >= SLOT_BUDGET {
            return None;
        }
        let credential = self
            .source
            .as_ref()
            .map(|source| RuleCredential::new(source.clone(), lease.slot()));
        Some(AppSlot {
            _lease: lease,
            credential,
        })
    }
}

/// The lease cap the applications get: at most [`MAX_APP_LEASES`], never
/// more than the rules leave free.
#[must_use]
pub fn app_lease_cap(rules: usize) -> usize {
    MAX_APP_LEASES.min(SLOT_BUDGET.saturating_sub(rules))
}

/// A slot inside the budget for a rule that holds one past it, when one is
/// free again; `None` when the rule's slot is fine or none came back.
pub fn lower_slot(slots: &RuleSlots, held: &SlotLease) -> Option<SlotLease> {
    if held.slot() < SLOT_BUDGET {
        return None;
    }
    let candidate = slots.acquire();
    (candidate.slot() < SLOT_BUDGET).then_some(candidate)
}

/// Requests a mapping for every port the listed applications hold, waits
/// before asking again for a refused one, and releases a lease whose socket
/// is gone.
pub async fn enumerate<H: HostUdp + 'static>(
    scanner: Arc<Scanner<H>>,
    tunnel_ip: Ipv4Addr,
    mut choices: watch::Receiver<Choices>,
    stays: StaysOnMain,
    handle: ConsentHandle,
    leases: watch::Receiver<LeaseTable>,
    mut refusals: mpsc::Receiver<Refusal>,
) {
    let mut retry: HashMap<u16, (tokio::time::Instant, Duration)> = HashMap::new();
    let mut tick = tokio::time::interval(ENUMERATE_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            changed = choices.changed() => if changed.is_err() { return },
            refusal = refusals.recv() => match refusal {
                None => return,
                // Whatever the reason, asking again at once would only be
                // refused again.
                Some(Refusal { port, .. }) => {
                    back_off(&mut retry, port.get(), tokio::time::Instant::now());
                    continue;
                }
            },
        }
        let current = choices.borrow().clone();
        let ports = if current.apps.is_empty() {
            HashSet::new()
        } else {
            let scanner = Arc::clone(&scanner);
            let stays = Arc::clone(&stays);
            tokio::task::spawn_blocking(move || {
                scanner
                    .scan(&current.apps)
                    .ports(tunnel_ip, &current, &stays)
            })
            .await
            .unwrap_or_default()
        };
        let held: Vec<LocalPort> = leases.borrow().leases.keys().copied().collect();
        let round = Round::plan(&ports, &held, &mut retry, tokio::time::Instant::now());
        for port in round.release {
            let _ = handle.release(port);
        }
        for port in round.request {
            if handle.request(port).is_err() {
                break;
            }
        }
    }
}

/// When a refused port is asked for again: after `RETRY_FIRST`, then twice
/// as long each time, up to `RETRY_MAX`.
fn back_off(
    retry: &mut HashMap<u16, (tokio::time::Instant, Duration)>,
    port: u16,
    now: tokio::time::Instant,
) {
    let wait = retry
        .get(&port)
        .map_or(RETRY_FIRST, |(_, w)| (*w * 2).min(RETRY_MAX));
    retry.insert(port, (now + wait, wait));
}

/// What one enumeration does with the ports the applications hold now.
#[derive(Debug, Default, PartialEq, Eq)]
struct Round {
    /// Leases whose socket closed, or whose application left the list.
    release: Vec<LocalPort>,
    /// Ports to ask a mapping for.
    request: Vec<LocalPort>,
}

impl Round {
    fn plan(
        ports: &HashSet<u16>,
        held: &[LocalPort],
        retry: &mut HashMap<u16, (tokio::time::Instant, Duration)>,
        now: tokio::time::Instant,
    ) -> Self {
        let mut round = Self::default();
        for port in held {
            if !ports.contains(&port.get()) {
                round.release.push(*port);
            }
        }
        retry.retain(|port, _| ports.contains(port));
        let mut wanted: Vec<u16> = ports.iter().copied().collect();
        wanted.sort_unstable();
        for port in wanted {
            let Some(local) = LocalPort::new(port) else {
                continue;
            };
            let waiting = retry.get(&port).is_some_and(|(at, _)| *at > now);
            if !held.contains(&local) && !waiting {
                round.request.push(local);
            }
        }
        round
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::net::SocketAddr;
    use std::path::PathBuf;

    const TUNNEL: Ipv4Addr = Ipv4Addr::new(10, 66, 3, 7);
    const APP: &str = "/usr/bin/sendme";
    const SENDME: FileId = FileId { dev: 1, ino: 100 };
    const OTHER: FileId = FileId { dev: 1, ino: 200 };
    const USER: u32 = 1000;

    #[derive(Default)]
    struct FakeHost {
        files: HashMap<PathBuf, FileId>,
        bindings: Vec<UdpBinding>,
        processes: Vec<ProcessFacts>,
        /// How many processes had their descriptors read.
        read: usize,
    }

    impl FakeHost {
        fn listed() -> Self {
            let mut host = Self::default();
            host.files.insert(PathBuf::from(APP), SENDME);
            host
        }

        fn bind(&mut self, local: &str, inode: u64, uid: u32) {
            self.bindings.push(UdpBinding {
                local: local.parse::<SocketAddr>().expect("addr"),
                inode,
                uid,
            });
        }

        fn run(&mut self, pid: u32, exe: FileId, sockets: &[u64]) -> &mut ProcessFacts {
            self.processes.push(ProcessFacts {
                pid,
                start_time: 77,
                exe,
                exe_path: PathBuf::from(APP),
                euid: USER,
                own_namespaces: true,
                cgroups: vec!["/user.slice".to_owned()],
                sockets: sockets.to_vec(),
            });
            self.processes.last_mut().expect("pushed")
        }
    }

    impl HostUdp for FakeHost {
        fn bindings(&mut self) -> io::Result<Vec<UdpBinding>> {
            Ok(self.bindings.clone())
        }

        fn file_id(&mut self, path: &Path) -> Option<FileId> {
            self.files.get(path).copied()
        }

        fn processes_running(
            &mut self,
            executables: &HashSet<FileId>,
        ) -> io::Result<Vec<ProcessFacts>> {
            let running: Vec<ProcessFacts> = self
                .processes
                .iter()
                .filter(|p| executables.contains(&p.exe))
                .cloned()
                .collect();
            self.read += running.len();
            Ok(running)
        }
    }

    fn listing() -> Choices {
        Choices {
            apps: vec![OsString::from(APP)],
            rule_ports: HashSet::new(),
        }
    }

    fn anywhere() -> StaysOnMain {
        Arc::new(|_| true)
    }

    fn decide(host: &mut FakeHost, port: u16) -> Option<SocketOwner> {
        decide_with(host, port, &anywhere())
    }

    fn decide_with(host: &mut FakeHost, port: u16, stays: &StaysOnMain) -> Option<SocketOwner> {
        Snapshot::take(host, &listing().apps).decide(port, TUNNEL, &listing(), stays)
    }

    #[test]
    fn a_listed_applications_sole_socket_is_allowed() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.run(500, SENDME, &[11]);
        assert!(decide(&mut host, 47_001).is_some());
    }

    // The `unshare -Urm` forgery: another binary mounted over the listed
    // path is another file, whatever path its namespace shows.
    #[test]
    fn another_file_under_the_listed_path_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.run(500, OTHER, &[11]);
        assert!(decide(&mut host, 47_001).is_none());
    }

    #[test]
    fn a_process_in_other_namespaces_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.run(500, SENDME, &[11]).own_namespaces = false;
        assert!(decide(&mut host, 47_001).is_none());
    }

    #[test]
    fn a_socket_of_another_uid_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER + 1);
        host.run(500, SENDME, &[11]);
        assert!(decide(&mut host, 47_001).is_none());
    }

    // An application routed to another exit, or kept out of the tunnel:
    // its replies would not leave by the exit holding the mapping.
    #[test]
    fn a_process_off_the_default_circuit_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.run(500, SENDME, &[11]);
        let nowhere: StaysOnMain = Arc::new(|_| false);
        assert!(decide_with(&mut host, 47_001, &nowhere).is_none());
    }

    #[test]
    fn split_tunnelling_cgroups_say_who_stays_in_the_tunnel() {
        let paths = |p: &str| vec![p.to_owned()];
        assert!(tunnelled_by_cgroups(
            &paths("/user.slice"),
            "excl",
            "incl",
            false
        ));
        assert!(!tunnelled_by_cgroups(
            &paths("/excl"),
            "excl",
            "incl",
            false
        ));
        assert!(!tunnelled_by_cgroups(
            &paths("/user.slice"),
            "excl",
            "incl",
            true
        ));
        assert!(tunnelled_by_cgroups(
            &paths("/incl/locked"),
            "excl",
            "incl",
            true
        ));
        assert!(
            tunnelled_by_cgroups(&paths("/user.slice/excluded"), "excl", "incl", false),
            "a component, not a prefix"
        );
    }

    // libp2p listens on `0.0.0.0` and `::` with one port: one holder.
    #[test]
    fn one_process_on_both_families_is_one_holder() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.bind("[::]:47001", 12, USER);
        host.run(500, SENDME, &[11, 12]);
        assert!(decide(&mut host, 47_001).is_some());
    }

    #[test]
    fn a_port_the_tunnel_does_not_reach_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("[2001:db8::1]:47001", 11, USER);
        host.bind("192.168.1.4:47002", 12, USER);
        host.run(500, SENDME, &[11, 12]);
        assert!(decide(&mut host, 47_001).is_none(), "an IPv6 address alone");
        assert!(decide(&mut host, 47_002).is_none(), "another interface");
    }

    #[test]
    fn a_shared_port_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.run(500, SENDME, &[11]);
        host.run(501, SENDME, &[11]);
        assert!(
            decide(&mut host, 47_001).is_none(),
            "one socket, two holders"
        );

        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47002", 21, USER);
        host.bind("[::]:47002", 22, USER);
        host.run(500, SENDME, &[21]);
        host.run(501, SENDME, &[22]);
        assert!(
            decide(&mut host, 47_002).is_none(),
            "two sockets, two holders"
        );

        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47003", 31, USER);
        host.bind("[::]:47003", 32, USER);
        host.run(500, SENDME, &[31]);
        assert!(
            decide(&mut host, 47_003).is_none(),
            "a socket no listed process holds"
        );
    }

    #[test]
    fn an_application_off_the_list_or_a_rules_port_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.run(500, SENDME, &[11]);
        let stays = anywhere();
        let snapshot = Snapshot::take(&mut host, &listing().apps);
        let mut rules = listing();
        rules.rule_ports.insert(47_001);
        assert!(snapshot.decide(47_001, TUNNEL, &rules, &stays).is_none());
        assert!(
            Snapshot::take(&mut host, &[OsString::from("/usr/bin/other")])
                .decide(47_001, TUNNEL, &listing(), &stays)
                .is_none()
        );
    }

    // A pid reused by a new process, or a socket rebound, is another owner.
    #[test]
    fn an_owner_changes_with_its_start_time_or_its_sockets() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.run(500, SENDME, &[11]);
        let owner = decide(&mut host, 47_001).expect("allowed");

        host.processes[0].start_time = 78;
        assert_ne!(
            decide(&mut host, 47_001),
            Some(owner.clone()),
            "a reused pid"
        );
        host.processes[0].start_time = 77;
        host.bindings[0].inode = 12;
        host.processes[0].sockets = vec![12];
        assert_ne!(decide(&mut host, 47_001), Some(owner), "a rebound socket");
    }

    // Only the listed program's processes have their descriptors read: a
    // process of another user with many descriptors costs nothing.
    #[test]
    fn only_listed_processes_are_read() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, USER);
        host.run(500, SENDME, &[11]);
        host.run(900, OTHER, &(0..500).collect::<Vec<_>>());
        let snapshot = Snapshot::take(&mut host, &listing().apps);
        assert_eq!(host.read, 1);
        assert_eq!(
            snapshot.ports(TUNNEL, &listing(), &anywhere()),
            HashSet::from([47_001])
        );
    }

    fn local(port: u16) -> LocalPort {
        LocalPort::new(port).expect("port")
    }

    #[test]
    fn a_round_releases_closed_sockets_and_asks_for_new_ones() {
        let now = tokio::time::Instant::now();
        let mut retry = HashMap::new();
        let round = Round::plan(
            &HashSet::from([47_001, 47_003]),
            &[local(47_001), local(47_002)],
            &mut retry,
            now,
        );
        assert_eq!(round.release, vec![local(47_002)], "its socket closed");
        assert_eq!(round.request, vec![local(47_003)], "a new one");
    }

    #[test]
    fn an_emptied_list_releases_every_lease() {
        let round = Round::plan(
            &HashSet::new(),
            &[local(47_001), local(47_002)],
            &mut HashMap::new(),
            tokio::time::Instant::now(),
        );
        assert_eq!(round.release, vec![local(47_001), local(47_002)]);
        assert!(round.request.is_empty());
    }

    #[test]
    fn a_refused_port_waits_longer_each_time_then_is_forgotten_with_its_socket() {
        let now = tokio::time::Instant::now();
        let mut retry = HashMap::new();
        back_off(&mut retry, 47_001, now);
        assert_eq!(retry[&47_001].1, RETRY_FIRST);
        back_off(&mut retry, 47_001, now);
        assert_eq!(retry[&47_001].1, RETRY_FIRST * 2);
        for _ in 0..10 {
            back_off(&mut retry, 47_001, now);
        }
        assert_eq!(retry[&47_001].1, RETRY_MAX);

        let ports = HashSet::from([47_001]);
        assert!(
            Round::plan(&ports, &[], &mut retry, now).request.is_empty(),
            "waiting"
        );
        assert_eq!(
            Round::plan(&ports, &[], &mut retry, now + RETRY_MAX).request,
            vec![local(47_001)],
            "asked again once the wait is over"
        );
        Round::plan(&HashSet::new(), &[], &mut retry, now);
        assert!(retry.is_empty(), "a closed socket's wait goes with it");
    }

    #[test]
    fn applications_get_at_most_two_leases_and_never_more_than_rules_leave() {
        assert_eq!(app_lease_cap(0), 2);
        assert_eq!(app_lease_cap(3), 2);
        assert_eq!(app_lease_cap(4), 1);
        assert_eq!(app_lease_cap(5), 0);
        assert_eq!(app_lease_cap(9), 0);
    }

    // A rule that got a slot past the budget while the applications held
    // the others moves to one of theirs once it is back, at its next retry.
    #[test]
    fn a_rule_past_the_budget_moves_to_a_slot_that_came_back() {
        let slots = RuleSlots::new();
        let mut held: Vec<SlotLease> = (0..SLOT_BUDGET).map(|_| slots.acquire()).collect();
        let rule = slots.acquire();
        assert_eq!(rule.slot(), SLOT_BUDGET);
        assert!(lower_slot(&slots, &rule).is_none(), "nothing came back yet");

        let freed = held.remove(3).slot();
        let moved = lower_slot(&slots, &rule).expect("a slot came back");
        assert_eq!(moved.slot(), freed);

        let inside = held.remove(0);
        assert!(
            lower_slot(&slots, &inside).is_none(),
            "a rule inside the budget keeps its slot"
        );
    }

    #[test]
    fn the_shared_slots_stop_at_the_budget() {
        let slots = RuleSlots::new();
        let rules: Vec<SlotLease> = (0..SLOT_BUDGET - 1).map(|_| slots.acquire()).collect();
        let shared = SharedSlots::new(slots.clone(), None);
        let last = shared.acquire().expect("one slot left");
        assert!(shared.acquire().is_none(), "the budget is spent");
        drop(last);
        assert!(shared.acquire().is_some(), "a freed slot comes back");
        drop(rules);
    }
}
