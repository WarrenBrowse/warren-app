//! Direct peer-to-peer for chosen applications: the UDP sockets an
//! application on the user's list holds get a consenting mapping, within the
//! slots the user's own port-forward rules leave free.
//!
//! A port gets one when, in one reading of the host's tables taken at most
//! [`FRESH`] earlier:
//!
//! - the wallet has a recorded owner other than root, and every socket
//!   bound on the port belongs to the owner's uid. A socket's uid is fixed
//!   when it is created, so an application that binds as root and then drops
//!   to the owner's uid is refused. Root as the owner is refused: any account
//!   running a setuid-root listed binary would pass as root;
//! - among every process of the owner's uid, exactly one holds those
//!   sockets, whatever file it runs: a helper forked with the socket, or a
//!   parent that keeps it while a listed child is stopped, is a second
//!   holder and the port is refused. Another account's processes cannot hold
//!   a socket of the owner's uid unless the owner handed it over;
//! - that process runs the very file the list names: the device and inode of
//!   its executable, read through `/proc/<pid>/exe`, equal those of the
//!   listed path resolved in the daemon's mount namespace, so a process that
//!   mounts another binary over the listed path does not match. A listed path
//!   that anyone but root and the owner may change, along the way or at its
//!   target, lists nothing;
//! - it shares the host's mount namespace and the daemon's network
//!   namespace, and both its real and its effective uid are the owner's, so
//!   a setuid binary another account starts is refused;
//! - at least one of the sockets is reachable from the tunnel's IPv4 address
//!   (bound to `0.0.0.0`, the tunnel address, `::`, or the tunnel address
//!   mapped into IPv6). An application listening on `0.0.0.0` and `::`
//!   together is one holder; a socket bound to another IPv6 address alone is
//!   not reachable;
//! - per-app routing does not send the process to another exit, and split
//!   tunnelling, as the firewall reads it, leaves every one of its sockets in
//!   the tunnel: the cgroup each socket was created in is not under the
//!   exclusion cgroup and, when only included programs are tunnelled, is
//!   under the inclusion cgroup at the first level; the socket's net_cls
//!   class is not the exclusion's. A socket whose cgroup the kernel does not
//!   report (before Linux 5.7) is refused.
//!
//! A lease is tied to the process by pid and start time and to its sockets
//! by inode: it ends when any of them changes.
//!
//! A socket that closes ends its lease at once, so another account that binds
//! the port next does not inherit the mapping: on the kernel's destroy event
//! (`SKNLGRP_INET_UDP_DESTROY`, which the daemon's `CAP_NET_ADMIN` allows),
//! and on a comparison of each leased port's sockets with those the lease
//! was granted for every [`CLOSE_CHECK_EVERY`], run before any event, at once
//! when the kernel says it dropped events, and alone when the kernel refuses
//! the subscription. Only the owner's close of a leased socket the tunnel
//! reaches counts (a non-zero inode must be the lease's): another account
//! that binds `[::]:P` and closes it ends nothing. The events are read on one
//! thread per session, only while a lease exists, which drops every other
//! close as it reads it, reads at most [`CLOSE_BATCH`] messages per wait and
//! queues at most [`CLOSE_QUEUE`], a full queue becoming one dropped-events
//! notice: a flood of closes from any account grows nothing.
//! What remains: the kernel frees the port when the socket closes and sends
//! the event once the socket is destroyed, after an RCU grace period and a
//! workqueue hop (typically milliseconds, not bounded by the kernel); then the
//! delete takes half a round trip to the exit. For that time a socket another
//! account bound on the port receives what the owner's peers send to the
//! public port, and leaves from the owner's stable port. The comparison bounds
//! the first part at [`CLOSE_CHECK_EVERY`]; a lost delete is sent again within
//! about 2 s.
//!
//! Rules and applications draw from one batch of [`SLOT_BUDGET`] places,
//! the lowest free one first. A rule keeps its place, and with it the
//! entitlement the exit already spent for it, across renewals, and across a
//! reconnect when the rule exists at tunnel start: the applications hear of
//! the list only once every rule holds its place, so they never take one
//! first. A rule added while the applications hold places draws the lowest
//! place they leave; past the budget, it is refused until an application's
//! lease ends, and its next try takes the freed place, which spends one more
//! entitlement. An application's place is never kept: its lease ends with
//! the tunnel.
//!
//! What the identity does not cover: an interpreter or a virtual machine
//! (Python, the JVM) is the file that runs, so listing it lists every script
//! it runs; a binary replaced by an upgrade is another file until the next
//! scan.
//!
//! What cannot be listed:
//!
//! - Flatpak and snap applications run in mount namespaces of their own and
//!   are always refused; an AppImage runs from a FUSE mount under `/tmp`, and
//!   its path is never accepted. Their user gives the port the application
//!   binds a forwarding rule with a stable source port instead, which works
//!   for any application;
//! - a path on a filesystem whose mode bits do not say who may change it
//!   (FUSE, NFS, SMB, FAT, exFAT, NTFS): it can show the owner's uid while
//!   another account changes the file;
//! - a path under a directory its group may write. With per-user groups and
//!   a umask of 002, `~/.local/bin` is 775: whether that group has no member
//!   but the owner cannot be told reliably (the members the name service
//!   knows need not be in `/etc/group`), so the mode bits are taken at their
//!   word. `chmod g-w` on the directory makes it listable.
//!
//! A limit: only the owner's processes are read, so a second holder of the
//! socket whose effective uid is another (a setuid child, or a process of
//! another account the owner's code handed the descriptor to) is not seen.
//! Either needs code the owner runs to give the socket away, and that code
//! could as well relay the traffic itself.
//!
//! The daemon does not wait for a first packet: every few seconds it reads
//! the tables once and asks a mapping for each port that passes. An
//! examination the mapper asks in between waits for a scan under way and
//! answers from a reading no older than [`FRESH`].
//!
//! Linux only for now; elsewhere the host tables answer `Unsupported` and
//! nothing is ever authorised.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
pub use talpid_app_routing::udp_sockets::Closed;
use talpid_app_routing::udp_sockets::{FileId, HostUdp, PathCheck, ProcessFacts, UdpBinding};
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
/// The oldest reading of the host's tables an examination may answer from.
pub const FRESH: Duration = Duration::from_millis(250);
/// How often the listed applications' sockets are enumerated.
const ENUMERATE_EVERY: Duration = Duration::from_secs(2);
/// First and longest wait before a refused port is requested again.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// Whether the platform's tables can answer the decision. The setting is
/// offered only where they can and a real machine has validated it.
pub const SUPPORTED: bool = cfg!(target_os = "linux");

/// Whether this host's kernel is too old for the decision: it does not
/// report the cgroup a socket was created in (before Linux 5.7), so every
/// port would be refused. Read once, with one socket dump.
pub fn needs_newer_kernel() -> bool {
    static ANSWER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ANSWER.get_or_init(|| {
        SUPPORTED && talpid_app_routing::udp_sockets::kernel_reports_socket_cgroups() == Some(false)
    })
}

/// What the decision knows of the user's choices.
#[derive(Clone, Default)]
pub struct Choices {
    /// The listed applications.
    pub apps: Vec<OsString>,
    /// Internal ports the user's own rules map: never an application's lease
    /// as well, the exit obeys the latest request and the two would flip it.
    pub rule_ports: HashSet<u16>,
}

/// The wallet owner's uid, read when the tables are: `None` while the wallet
/// has no recorded owner.
pub type OwnerUid = Arc<dyn Fn() -> Option<u32> + Send + Sync>;

/// Whether per-app routing sends a process to another session than the main
/// one.
pub type RoutedOff = Arc<dyn Fn(&ProcessFacts) -> bool + Send + Sync>;

/// What split tunnelling keeps out of the tunnel, as the firewall matches
/// it: the level-1 cgroups v2 it compares a socket's creation cgroup with,
/// and the net_cls class of the cgroup v1 exclusion.
#[derive(Clone, Default)]
pub struct SplitTunnel {
    pub excluded_cgroup: PathBuf,
    pub included_cgroup: PathBuf,
    pub net_cls_classid: Option<u32>,
    /// Only the included programs are tunnelled.
    pub include_only: bool,
}

impl SplitTunnel {
    /// The cgroups the daemon's firewall uses on this host.
    pub fn of_this_host(include_only: bool) -> Self {
        #[cfg(target_os = "linux")]
        {
            let root = std::env::var_os(talpid_cgroup::v2::CGROUP2_OVERRIDE_ENV_VAR)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(talpid_cgroup::v2::CGROUP2_DEFAULT_MOUNT_PATH));
            Self {
                excluded_cgroup: root.join(talpid_cgroup::SPLIT_TUNNEL_CGROUP_NAME),
                included_cgroup: root.join(talpid_cgroup::INCLUDE_CGROUP_NAME),
                net_cls_classid: Some(talpid_cgroup::v1::NET_CLS_CLASSID),
                include_only,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {
                include_only,
                ..Self::default()
            }
        }
    }
}

/// Everything the decision reads besides the host's tables.
#[derive(Clone)]
pub struct Scope {
    pub owner: OwnerUid,
    pub split: SplitTunnel,
    pub routed_off: RoutedOff,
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

/// One reading of the host's tables.
pub struct Snapshot {
    taken_at: Instant,
    owner: Option<u32>,
    listed: HashSet<FileId>,
    sockets: Vec<UdpBinding>,
    /// Every process of the owner's uid.
    processes: Vec<ProcessFacts>,
    excluded: HashSet<u64>,
    included: HashSet<u64>,
    split: SplitTunnel,
}

impl Snapshot {
    fn empty(taken_at: Instant, owner: Option<u32>, split: &SplitTunnel) -> Self {
        Self {
            taken_at,
            owner,
            listed: HashSet::new(),
            sockets: Vec::new(),
            processes: Vec::new(),
            excluded: HashSet::new(),
            included: HashSet::new(),
            split: split.clone(),
        }
    }

    /// Reads the tables for `apps`.
    pub fn take<H: HostUdp + ?Sized>(host: &mut H, apps: &[OsString], scope: &Scope) -> Self {
        Self::take_at(host, apps, scope, Instant::now())
    }

    /// [`Self::take`], started at `taken_at`: a reading is as old as its
    /// first read.
    pub fn take_at<H: HostUdp + ?Sized>(
        host: &mut H,
        apps: &[OsString],
        scope: &Scope,
        taken_at: Instant,
    ) -> Self {
        // Root as the owner would let any account's setuid-root listed
        // binary pass as the owner's.
        let owner = (scope.owner)().filter(|uid| *uid != 0);
        let Some(uid) = owner else {
            return Self::empty(taken_at, None, &scope.split);
        };
        let mut listed: HashSet<FileId> = HashSet::new();
        for path in apps.iter().map(Path::new) {
            if host.path_check(path, uid) == PathCheck::Listable
                && let Some(file) = host.file_id(path)
            {
                listed.insert(file);
            }
        }
        if listed.is_empty() {
            return Self::empty(taken_at, owner, &scope.split);
        }
        let Ok(sockets) = host.sockets() else {
            return Self::empty(taken_at, owner, &scope.split);
        };
        let owned: HashSet<u64> = sockets
            .iter()
            .filter(|s| s.uid == uid)
            .map(|s| s.inode)
            .collect();
        let Ok(processes) = host.processes_of(uid, &owned) else {
            return Self::empty(taken_at, owner, &scope.split);
        };
        let excluded = host.cgroup_subtree(&scope.split.excluded_cgroup);
        let included = if scope.split.include_only {
            host.cgroup_subtree(&scope.split.included_cgroup)
        } else {
            HashSet::new()
        };
        Self {
            taken_at,
            owner,
            listed,
            sockets,
            processes,
            excluded,
            included,
            split: scope.split.clone(),
        }
    }

    /// Whether the firewall leaves `socket`'s traffic in the tunnel.
    fn tunnelled(&self, socket: &UdpBinding) -> bool {
        if self
            .split
            .net_cls_classid
            .is_some_and(|excluded| socket.classid == Some(excluded))
        {
            return false;
        }
        let Some(cgroup) = socket.cgroup else {
            return false;
        };
        !self.excluded.contains(&cgroup)
            && (!self.split.include_only || self.included.contains(&cgroup))
    }

    /// The owner of `port` when it may have a consenting mapping.
    pub fn decide(
        &self,
        port: u16,
        tunnel_ip: Ipv4Addr,
        choices: &Choices,
        routed_off: &RoutedOff,
    ) -> Option<SocketOwner> {
        let owner = self.owner?;
        if port == 0 || choices.apps.is_empty() || choices.rule_ports.contains(&port) {
            return None;
        }
        let on_port: Vec<&UdpBinding> = self
            .sockets
            .iter()
            .filter(|b| b.local.port() == port)
            .collect();
        if !on_port
            .iter()
            .any(|b| reachable_from_the_tunnel(b.local.ip(), tunnel_ip))
        {
            return None;
        }
        if on_port.iter().any(|b| b.uid != owner || !self.tunnelled(b)) {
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
        if !self.listed.contains(&holder.exe)
            || !holder.host_namespaces
            || holder.euid != owner
            || holder.ruid != owner
            || routed_off(holder)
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

    /// Every port a listed application holds that may have a mapping.
    pub fn ports(
        &self,
        tunnel_ip: Ipv4Addr,
        choices: &Choices,
        routed_off: &RoutedOff,
    ) -> HashSet<u16> {
        let held: HashSet<u64> = self
            .processes
            .iter()
            .filter(|p| self.listed.contains(&p.exe))
            .flat_map(|p| p.sockets.iter().copied())
            .collect();
        self.sockets
            .iter()
            .filter(|b| held.contains(&b.inode))
            .map(|b| b.local.port())
            .collect::<HashSet<u16>>()
            .into_iter()
            .filter(|port| self.decide(*port, tunnel_ip, choices, routed_off).is_some())
            .collect()
    }
}

/// Reads the host's tables, one reading at a time, and keeps the latest.
pub struct Scanner<H> {
    host: Mutex<H>,
    latest: Mutex<Option<Arc<Snapshot>>>,
    /// The sockets on each port when its lease was last granted.
    granted: Mutex<HashMap<u16, Vec<u64>>>,
    clock: Clock,
}

/// What time it is, for the freshness of a reading.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

impl<H: HostUdp> Scanner<H> {
    pub fn new(host: H) -> Arc<Self> {
        Self::with_clock(host, Arc::new(Instant::now))
    }

    /// [`Self::new`], telling the time by `clock`.
    pub fn with_clock(host: H, clock: Clock) -> Arc<Self> {
        Arc::new(Self {
            host: Mutex::new(host),
            latest: Mutex::new(None),
            granted: Mutex::new(HashMap::new()),
            clock,
        })
    }

    /// The sockets each of `leased` was granted with.
    fn granted_for(&self, leased: &[LocalPort]) -> HashMap<u16, Vec<u64>> {
        let granted = self.granted.lock();
        leased
            .iter()
            .filter_map(|port| {
                granted
                    .get(&port.get())
                    .map(|inodes| (port.get(), inodes.clone()))
            })
            .collect()
    }

    /// Records that `port` was granted while `inodes` were the sockets on it.
    fn record_grant(&self, port: u16, inodes: Vec<u64>) {
        self.granted.lock().insert(port, inodes);
    }

    /// The leased ports whose sockets are no longer the ones their lease was
    /// granted for: closed, or closed and bound again by another socket.
    /// Every one of them when the sockets cannot be read. Blocking.
    pub fn changed_leases(&self, leased: &[LocalPort]) -> Vec<LocalPort> {
        // An interrupted dump is read again: it says nothing of the leases.
        let mut sockets = self.host.lock().sockets();
        for _ in 0..3 {
            match &sockets {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                    sockets = self.host.lock().sockets();
                }
                _ => break,
            }
        }
        let Ok(sockets) = sockets else {
            return leased.to_vec();
        };
        let granted = self.granted.lock();
        leased
            .iter()
            .copied()
            .filter(|port| {
                let mut now: Vec<u64> = sockets
                    .iter()
                    .filter(|b| b.local.port() == port.get())
                    .map(|b| b.inode)
                    .collect();
                now.sort_unstable();
                now.dedup();
                granted.get(&port.get()) != Some(&now)
            })
            .collect()
    }

    /// A fresh reading. Blocking.
    pub fn scan(&self, apps: &[OsString], scope: &Scope) -> Arc<Snapshot> {
        let mut host = self.host.lock();
        self.read(&mut host, apps, scope)
    }

    /// A reading no older than [`FRESH`]: the one a scan under way is taking
    /// when it ends in time, a new one otherwise. Blocking.
    pub fn current(&self, apps: &[OsString], scope: &Scope) -> Arc<Snapshot> {
        let mut host = self.host.lock();
        if let Some(latest) = self.latest.lock().as_ref()
            && (self.clock)().saturating_duration_since(latest.taken_at) <= FRESH
        {
            return Arc::clone(latest);
        }
        self.read(&mut host, apps, scope)
    }

    fn read(&self, host: &mut H, apps: &[OsString], scope: &Scope) -> Arc<Snapshot> {
        let snapshot = Arc::new(Snapshot::take_at(host, apps, scope, (self.clock)()));
        *self.latest.lock() = Some(Arc::clone(&snapshot));
        snapshot
    }
}

/// The consent decision over the host's tables, for the engine's mapper.
pub struct AppAuthorizer<H> {
    scanner: Arc<Scanner<H>>,
    tunnel_ip: Ipv4Addr,
    choices: watch::Receiver<Choices>,
    scope: Scope,
}

impl<H> AppAuthorizer<H> {
    pub fn new(
        scanner: Arc<Scanner<H>>,
        tunnel_ip: Ipv4Addr,
        choices: watch::Receiver<Choices>,
        scope: Scope,
    ) -> Self {
        Self {
            scanner,
            tunnel_ip,
            choices,
            scope,
        }
    }

    fn examine(&self, port: u16) -> impl Future<Output = Option<SocketOwner>> + Send + use<H>
    where
        H: HostUdp + 'static,
    {
        let scanner = Arc::clone(&self.scanner);
        let tunnel_ip = self.tunnel_ip;
        let choices = self.choices.borrow().clone();
        let scope = self.scope.clone();
        async move {
            tokio::task::spawn_blocking(move || {
                let owner = scanner.current(&choices.apps, &scope).decide(
                    port,
                    tunnel_ip,
                    &choices,
                    &scope.routed_off,
                );
                if let Some(owner) = &owner {
                    scanner.record_grant(port, owner.inodes.clone());
                }
                owner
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
    scope: Scope,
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
            let scope = scope.clone();
            tokio::task::spawn_blocking(move || {
                scanner
                    .scan(&current.apps, &scope)
                    .ports(tunnel_ip, &current, &scope.routed_off)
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

/// How often the leased ports' sockets are compared with those their lease
/// was granted for. It bounds how long a lease outlives its socket when no
/// destroy event says so first.
pub const CLOSE_CHECK_EVERY: Duration = Duration::from_millis(250);

/// Ends a lease as soon as a socket on its port closes, so another account
/// that binds the port next never gets the owner's mapping: on the kernel's
/// destroy event when `events` carries them, and on a comparison of the
/// leased ports' sockets every [`CLOSE_CHECK_EVERY`], and at once when the
/// kernel says it dropped events.
pub async fn release_on_close<H: HostUdp + 'static>(
    feed: CloseFeed,
    scanner: Arc<Scanner<H>>,
    mut leases: watch::Receiver<LeaseTable>,
    holder: CloseHolder,
    release: impl Fn(LocalPort) + Send + 'static,
) {
    let filter = Arc::new(Mutex::new(CloseFilter::default()));
    let (reader, mut events) = match feed {
        CloseFeed::None => (None, None),
        CloseFeed::Reader(reader) => (Some(reader), None),
        #[cfg(test)]
        CloseFeed::Channel(events) => (None, Some(CloseEvents::Channel(events))),
    };
    // A reader that could not be opened, or that stopped, is not opened
    // again: the comparisons go on alone.
    let mut reader_failed = false;
    // The first comparison one period in: a lease is compared with the
    // sockets it was just granted for.
    let mut check = tokio::time::interval_at(
        tokio::time::Instant::now() + CLOSE_CHECK_EVERY,
        CLOSE_CHECK_EVERY,
    );
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let leased: Vec<LocalPort> = leases.borrow_and_update().leases.keys().copied().collect();
        {
            let mut filter = filter.lock();
            filter.owner = (holder.owner)().filter(|uid| *uid != 0);
            filter.tunnel_ip = Some(holder.tunnel_ip);
            filter.leased = scanner.granted_for(&leased);
        }
        // The reader runs only while a lease exists: with an empty list, or
        // no lease, nothing is subscribed.
        if let Some(reader) = &reader {
            let subscribed = matches!(events, Some(CloseEvents::Subscription(_)));
            if leased.is_empty() {
                if subscribed {
                    events = None;
                }
            } else if !subscribed && !reader_failed {
                let reader = Arc::clone(reader);
                let shared = Arc::clone(&filter);
                match tokio::task::spawn_blocking(move || reader.subscribe(shared))
                    .await
                    .ok()
                    .flatten()
                {
                    Some(subscription) => events = Some(CloseEvents::Subscription(subscription)),
                    None => reader_failed = true,
                }
            }
        }
        let compare = match next_step(&mut check, &mut leases, &mut events).await {
            Step::Compare => true,
            Step::LeasesChanged => false,
            Step::LeasesGone => return,
            Step::Event(Closed::Socket(socket)) => {
                if closes_a_lease(&filter.lock(), &socket)
                    && let Some(port) = LocalPort::new(socket.local.port())
                {
                    release(port);
                }
                false
            }
            Step::Event(Closed::Lost) => true,
            // The reader stopped: the comparisons go on alone.
            Step::EventsEnded => {
                events = None;
                reader_failed = true;
                false
            }
        };
        if !compare || leased.is_empty() {
            continue;
        }
        let scanner = Arc::clone(&scanner);
        let changed = tokio::task::spawn_blocking(move || scanner.changed_leases(&leased))
            .await
            .unwrap_or_default();
        for port in changed {
            release(port);
        }
    }
}

/// What the lease watcher does next.
enum Step {
    Compare,
    LeasesChanged,
    LeasesGone,
    Event(Closed),
    EventsEnded,
}

/// The watcher's next step. The comparison first: a steady
/// stream of events, or one already waiting, never holds it off.
async fn next_step(
    check: &mut tokio::time::Interval,
    leases: &mut watch::Receiver<LeaseTable>,
    events: &mut Option<CloseEvents>,
) -> Step {
    tokio::select! {
        biased;
        _ = check.tick() => Step::Compare,
        changed = leases.changed() => {
            if changed.is_err() { Step::LeasesGone } else { Step::LeasesChanged }
        }
        event = next_event(events) => match event {
            Some(event) => Step::Event(event),
            None => Step::EventsEnded,
        },
    }
}

async fn next_event(events: &mut Option<CloseEvents>) -> Option<Closed> {
    match events {
        Some(CloseEvents::Subscription(subscription)) => subscription.events.recv().await,
        #[cfg(test)]
        Some(CloseEvents::Channel(events)) => events.recv().await,
        None => std::future::pending().await,
    }
}

/// Where a session's lease watcher hears of closed sockets.
pub enum CloseFeed {
    /// Nowhere: the comparisons every [`CLOSE_CHECK_EVERY`] alone.
    None,
    /// The kernel's destroy events, read on a thread while a lease exists.
    Reader(Arc<CloseReader>),
    /// Events a test hands over.
    #[cfg(test)]
    Channel(mpsc::Receiver<Closed>),
}

enum CloseEvents {
    Subscription(Subscription),
    #[cfg(test)]
    Channel(mpsc::Receiver<Closed>),
}

/// Whose closes end a lease: the wallet owner's, on an address the tunnel
/// reaches.
#[derive(Clone)]
pub struct CloseHolder {
    pub owner: OwnerUid,
    pub tunnel_ip: Ipv4Addr,
}

/// What a destroy event must be to end a lease, shared with the reader
/// thread, which drops every other event as it reads it.
#[derive(Clone, Debug, Default)]
pub struct CloseFilter {
    pub owner: Option<u32>,
    pub tunnel_ip: Option<Ipv4Addr>,
    /// Each leased port, with the socket inodes it was granted with.
    pub leased: HashMap<u16, Vec<u64>>,
}

/// Whether the destroyed `socket` ends a lease.
pub fn closes_a_lease(filter: &CloseFilter, socket: &UdpBinding) -> bool {
    let (Some(owner), Some(tunnel_ip)) = (filter.owner, filter.tunnel_ip) else {
        return false;
    };
    socket.uid == owner
        && reachable_from_the_tunnel(socket.local.ip(), tunnel_ip)
        && filter
            .leased
            .get(&socket.local.port())
            // The kernel may already read the inode as 0 when it destroys
            // the socket; a non-zero one must be the lease's.
            .is_some_and(|inodes| socket.inode == 0 || inodes.contains(&socket.inode))
}

/// A destroy-event reader: [`talpid_app_routing::udp_sockets::DestroyEvents`]
/// on a real host.
pub trait DestroyReader: Send {
    /// See [`talpid_app_routing::udp_sockets::DestroyEvents::wait`].
    fn wait(
        &mut self,
        timeout: Duration,
        max: usize,
        keep: &mut dyn FnMut(&UdpBinding) -> bool,
    ) -> std::io::Result<Vec<Closed>>;
}

impl DestroyReader for talpid_app_routing::udp_sockets::DestroyEvents {
    fn wait(
        &mut self,
        timeout: Duration,
        max: usize,
        keep: &mut dyn FnMut(&UdpBinding) -> bool,
    ) -> std::io::Result<Vec<Closed>> {
        talpid_app_routing::udp_sockets::DestroyEvents::wait(self, timeout, max, keep)
    }
}

/// Opens a destroy-event reader.
pub type ReaderFactory = Arc<dyn Fn() -> std::io::Result<Box<dyn DestroyReader>> + Send + Sync>;

/// Messages a reader keeps per wait, at most.
pub const CLOSE_BATCH: usize = 256;
/// Events queued for the lease watcher, at most; past that, one `Lost`.
pub const CLOSE_QUEUE: usize = 64;
/// How long the reader waits for events before it looks whether to end.
pub const CLOSE_READ_WAIT: Duration = Duration::from_millis(100);

/// The reader thread's loop: it keeps only the closes `filter` says end a
/// lease, at most [`CLOSE_BATCH`] messages per wait, queues them without
/// waiting, a full queue becoming one `Lost`, and ends as soon as it is told
/// or its receiver is gone.
fn read_closes(
    mut reader: Box<dyn DestroyReader>,
    filter: &Mutex<CloseFilter>,
    tx: &mpsc::Sender<Closed>,
    stop: &std::sync::atomic::AtomicBool,
) {
    let ended = || stop.load(std::sync::atomic::Ordering::Acquire) || tx.is_closed();
    let mut lost = false;
    while !ended() {
        let mut keep = |socket: &UdpBinding| closes_a_lease(&filter.lock(), socket);
        let Ok(batch) = reader.wait(CLOSE_READ_WAIT, CLOSE_BATCH, &mut keep) else {
            log::warn!("Direct peer-to-peer: socket destroy events stopped");
            return;
        };
        for event in batch {
            if ended() {
                return;
            }
            match tx.try_send(event) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => lost = true,
                Err(mpsc::error::TrySendError::Closed(_)) => return,
            }
        }
        if lost && tx.try_send(Closed::Lost).is_ok() {
            lost = false;
        }
    }
}

/// The destroy-event reader thread of one session: at most one at a time,
/// joined at teardown.
pub struct CloseReader {
    factory: ReaderFactory,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    stop: Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>,
}

/// A reader thread's events while its holder keeps it; dropping it ends the
/// thread within [`CLOSE_READ_WAIT`].
pub struct Subscription {
    events: mpsc::Receiver<Closed>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}

impl CloseReader {
    pub fn new(factory: ReaderFactory) -> Arc<Self> {
        Arc::new(Self {
            factory,
            thread: Mutex::new(None),
            stop: Mutex::new(None),
        })
    }

    /// Starts a reader thread keeping the events `filter` lets through, once
    /// the previous one ended. `None` when no reader can be opened. Blocking.
    pub fn subscribe(&self, filter: Arc<Mutex<CloseFilter>>) -> Option<Subscription> {
        // The previous thread was told to end when its subscription went:
        // it ends within one wait, and only then does another start.
        if let Some(previous) = self.thread.lock().take() {
            let _ = previous.join();
        }
        let reader = match (self.factory)() {
            Ok(reader) => reader,
            Err(error) => {
                log::warn!(
                    "Direct peer-to-peer: no socket destroy events ({}), comparing the leased sockets every {} ms",
                    error.kind(),
                    CLOSE_CHECK_EVERY.as_millis()
                );
                return None;
            }
        };
        let (tx, events) = mpsc::channel(CLOSE_QUEUE);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("direct-p2p-closes".to_owned())
            .spawn(move || read_closes(reader, &filter, &tx, &thread_stop))
            .ok()?;
        *self.thread.lock() = Some(thread);
        *self.stop.lock() = Some(Arc::clone(&stop));
        Some(Subscription { events, stop })
    }

    /// Ends the reader thread and waits for it. Blocking.
    pub fn shutdown(&self) {
        if let Some(stop) = self.stop.lock().take() {
            stop.store(true, std::sync::atomic::Ordering::Release);
        }
        if let Some(thread) = self.thread.lock().take() {
            let _ = thread.join();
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

    const TUNNEL: Ipv4Addr = Ipv4Addr::new(10, 66, 3, 7);
    const APP: &str = "/usr/bin/sendme";
    const SENDME: FileId = FileId { dev: 1, ino: 100 };
    const OTHER: FileId = FileId { dev: 1, ino: 200 };
    const OWNER: u32 = 1000;
    const STRANGER: u32 = 1001;
    /// The cgroup an ordinary session's sockets are created in.
    const SESSION: u64 = 50;
    const EXCLUDED: u64 = 60;
    const INCLUDED: u64 = 70;
    const DELEGATED_INCLUDE: u64 = 80;
    const EXCLUSION_CLASS: u32 = 0x4d6c_7c6f;

    /// A host as the tables describe it. Its shapes follow what the kernel
    /// reports; see the report for the capture that will check them.
    struct FakeHost {
        files: HashMap<PathBuf, FileId>,
        /// Paths someone other than root or the owner may change.
        loose: HashSet<PathBuf>,
        sockets: Vec<UdpBinding>,
        processes: Vec<ProcessFacts>,
        cgroups: HashMap<PathBuf, HashSet<u64>>,
        /// The uids whose processes were read.
        read_uids: Vec<u32>,
        /// Reports every socket a process holds, not only those asked for.
        reports_all: bool,
        /// How long a socket dump takes, on the test's clock.
        slow: Option<(Arc<Mutex<Instant>>, Duration)>,
        /// Dumps interrupted before one goes through.
        interrupt_next: u32,
        /// Paths on a filesystem whose mode bits say nothing.
        foreign: HashSet<PathBuf>,
    }

    impl FakeHost {
        fn listed() -> Self {
            Self {
                files: HashMap::from([(PathBuf::from(APP), SENDME)]),
                loose: HashSet::new(),
                sockets: Vec::new(),
                processes: Vec::new(),
                cgroups: HashMap::from([
                    (PathBuf::from("/cg/excluded"), HashSet::from([EXCLUDED])),
                    (PathBuf::from("/cg/included"), HashSet::from([INCLUDED])),
                ]),
                read_uids: Vec::new(),
                reports_all: false,
                slow: None,
                interrupt_next: 0,
                foreign: HashSet::new(),
            }
        }

        fn bind(&mut self, local: &str, inode: u64, uid: u32) -> &mut UdpBinding {
            self.sockets.push(UdpBinding {
                local: local.parse::<SocketAddr>().expect("addr"),
                inode,
                uid,
                cgroup: Some(SESSION),
                classid: None,
            });
            self.sockets.last_mut().expect("pushed")
        }

        fn run(&mut self, pid: u32, exe: FileId, uid: u32, sockets: &[u64]) -> &mut ProcessFacts {
            self.processes.push(ProcessFacts {
                pid,
                start_time: 77,
                exe,
                exe_path: PathBuf::from(APP),
                ruid: uid,
                euid: uid,
                host_namespaces: true,
                sockets: sockets.to_vec(),
            });
            self.processes.last_mut().expect("pushed")
        }
    }

    impl HostUdp for FakeHost {
        fn sockets(&mut self) -> io::Result<Vec<UdpBinding>> {
            if self.interrupt_next > 0 {
                self.interrupt_next -= 1;
                return Err(io::ErrorKind::Interrupted.into());
            }
            if let Some((time, slow)) = &self.slow {
                *time.lock() += *slow;
            }
            Ok(self.sockets.clone())
        }

        fn file_id(&mut self, path: &Path) -> Option<FileId> {
            self.files.get(path).copied()
        }

        fn path_check(&mut self, path: &Path, _owner: u32) -> PathCheck {
            if self.foreign.contains(path) {
                PathCheck::ForeignFilesystem
            } else if self.loose.contains(path) {
                PathCheck::OthersMayChange
            } else if self.files.contains_key(path) {
                PathCheck::Listable
            } else {
                PathCheck::NotFound
            }
        }

        fn processes_of(
            &mut self,
            uid: u32,
            sockets: &HashSet<u64>,
        ) -> io::Result<Vec<ProcessFacts>> {
            self.read_uids.push(uid);
            Ok(self
                .processes
                .iter()
                .filter(|p| p.euid == uid)
                .map(|p| ProcessFacts {
                    sockets: p
                        .sockets
                        .iter()
                        .copied()
                        .filter(|s| self.reports_all || sockets.contains(s))
                        .collect(),
                    ..p.clone()
                })
                .collect())
        }

        fn cgroup_subtree(&mut self, dir: &Path) -> HashSet<u64> {
            self.cgroups.get(dir).cloned().unwrap_or_default()
        }
    }

    fn listing() -> Choices {
        Choices {
            apps: vec![OsString::from(APP)],
            rule_ports: HashSet::new(),
        }
    }

    fn scope(owner: Option<u32>, include_only: bool) -> Scope {
        Scope {
            owner: Arc::new(move || owner),
            split: SplitTunnel {
                excluded_cgroup: PathBuf::from("/cg/excluded"),
                included_cgroup: PathBuf::from("/cg/included"),
                net_cls_classid: Some(EXCLUSION_CLASS),
                include_only,
            },
            routed_off: Arc::new(|_| false),
        }
    }

    fn decide_in(host: &mut FakeHost, port: u16, scope: &Scope) -> Option<SocketOwner> {
        Snapshot::take(host, &listing().apps, scope).decide(
            port,
            TUNNEL,
            &listing(),
            &scope.routed_off,
        )
    }

    fn decide(host: &mut FakeHost, port: u16) -> Option<SocketOwner> {
        decide_in(host, port, &scope(Some(OWNER), false))
    }

    /// The owner's listed application, alone on its port.
    fn sendme() -> FakeHost {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, OWNER);
        host.run(500, SENDME, OWNER, &[11]);
        host
    }

    #[test]
    fn the_owners_listed_application_alone_on_its_port_is_allowed() {
        assert!(decide(&mut sendme(), 47_001).is_some());
    }

    #[test]
    fn nothing_is_allowed_without_a_recorded_owner() {
        let mut host = sendme();
        assert!(decide_in(&mut host, 47_001, &scope(None, false)).is_none());
        assert!(host.read_uids.is_empty(), "and nothing is read");
    }

    // The puppet: another account binds the port, forks, the child execs
    // the listed binary and is stopped. The socket is the stranger's.
    #[test]
    fn a_socket_of_another_account_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, STRANGER);
        host.run(500, SENDME, OWNER, &[11]);
        assert!(decide(&mut host, 47_001).is_none());
    }

    // The socket's uid is checked by itself, not only by which sockets the
    // host is asked about.
    #[test]
    fn a_socket_of_another_account_is_refused_whatever_the_host_reports() {
        let mut host = FakeHost::listed();
        host.reports_all = true;
        host.bind("0.0.0.0:47001", 11, STRANGER);
        host.run(500, SENDME, OWNER, &[11]);
        assert!(decide(&mut host, 47_001).is_none());
    }

    // Another account simply running the listed binary.
    #[test]
    fn another_account_running_the_listed_binary_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, STRANGER);
        host.run(500, SENDME, STRANGER, &[11]);
        assert!(decide(&mut host, 47_001).is_none());
        assert_eq!(
            host.read_uids,
            vec![OWNER],
            "only the owner's processes are read"
        );
    }

    // The owner's own puppet, or a helper forked with the socket: a second
    // holder running another file is seen.
    #[test]
    fn a_second_holder_running_another_file_is_refused() {
        let mut host = sendme();
        host.run(501, OTHER, OWNER, &[11]);
        assert!(decide(&mut host, 47_001).is_none());
    }

    // The `unshare -Urm` forgery: another binary mounted over the listed
    // path is another file, whatever path its namespace shows.
    #[test]
    fn another_file_under_the_listed_path_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, OWNER);
        host.run(500, OTHER, OWNER, &[11]);
        assert!(decide(&mut host, 47_001).is_none());
    }

    #[test]
    fn a_process_outside_the_hosts_namespaces_is_refused() {
        let mut host = sendme();
        host.processes[0].host_namespaces = false;
        assert!(decide(&mut host, 47_001).is_none());
    }

    #[test]
    fn a_listed_path_others_may_change_lists_nothing() {
        let mut host = sendme();
        host.loose.insert(PathBuf::from(APP));
        assert!(decide(&mut host, 47_001).is_none());
    }

    // A FUSE, network or FAT mount can show the owner's uid on a file
    // another account changes.
    #[test]
    fn a_listed_path_on_a_foreign_filesystem_lists_nothing() {
        let mut host = sendme();
        host.foreign.insert(PathBuf::from(APP));
        assert!(decide(&mut host, 47_001).is_none());
    }

    // A wallet recorded for root: any account running a setuid-root listed
    // binary would hold a root socket in a root process.
    #[test]
    fn a_root_owner_lists_nothing() {
        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47001", 11, 0);
        host.run(500, SENDME, 0, &[11]);
        assert!(decide_in(&mut host, 47_001, &scope(Some(0), false)).is_none());
    }

    // A setuid-owner binary started by another account runs with the
    // owner's effective uid and the other account's real one.
    #[test]
    fn a_holder_another_account_started_is_refused() {
        let mut host = sendme();
        host.processes[0].ruid = STRANGER;
        assert!(decide(&mut host, 47_001).is_none());
    }

    /// A clock the test moves by hand.
    fn manual_clock() -> (Arc<Mutex<Instant>>, Clock) {
        let time = Arc::new(Mutex::new(Instant::now()));
        let read = Arc::clone(&time);
        (time, Arc::new(move || *read.lock()))
    }

    // A reading is as old as its start: a slow one is not fresh for longer
    // than `FRESH` from when its data was read.
    #[test]
    fn a_slow_reading_is_as_old_as_its_start() {
        let (time, clock) = manual_clock();
        let mut host = sendme();
        host.slow = Some((Arc::clone(&time), FRESH + Duration::from_millis(50)));
        let scanner = Scanner::with_clock(host, clock);
        let scope = scope(Some(OWNER), false);
        let first = scanner.scan(&listing().apps, &scope);
        assert!(
            !Arc::ptr_eq(&first, &scanner.current(&listing().apps, &scope)),
            "its data was older than FRESH when the reading ended"
        );
    }

    fn leased(ports: &[u16]) -> LeaseTable {
        let mut table = LeaseTable::default();
        for port in ports {
            table.leases.insert(
                local(*port),
                warrenguard_natpmp_consent::LeaseState::Mapped {
                    external_port: 61_000,
                },
            );
        }
        table
    }

    fn binding(local: &str, uid: u32, inode: u64) -> UdpBinding {
        UdpBinding {
            local: local.parse::<SocketAddr>().expect("addr"),
            inode,
            uid,
            cgroup: None,
            classid: None,
        }
    }

    fn closed(local: &str) -> Closed {
        Closed::Socket(binding(local, OWNER, 0))
    }

    type Released = Arc<Mutex<Vec<(u16, tokio::time::Instant)>>>;

    fn recorder() -> (Released, impl Fn(LocalPort) + Send + 'static) {
        let released: Released = Arc::default();
        let sink = Arc::clone(&released);
        (released, move |port: LocalPort| {
            sink.lock().push((port.get(), tokio::time::Instant::now()));
        })
    }

    /// The owner's application holding 47001 with a lease granted on it.
    fn leased_sendme() -> Arc<Scanner<FakeHost>> {
        let scanner = Scanner::new(sendme());
        scanner.record_grant(47_001, vec![11]);
        scanner
    }

    fn holder() -> CloseHolder {
        CloseHolder {
            owner: Arc::new(|| Some(OWNER)),
            tunnel_ip: TUNNEL,
        }
    }

    // Only a close of the owner's own leased socket, on an address the
    // tunnel reaches, ends a lease. Another account that binds `[::]:P` or
    // another address on P, then closes it, ends nothing.
    #[test]
    fn only_the_owners_close_of_a_leased_socket_ends_its_lease() {
        let filter = CloseFilter {
            owner: Some(OWNER),
            tunnel_ip: Some(TUNNEL),
            leased: HashMap::from([(47_001, vec![11])]),
        };
        let ends = |local: &str, uid: u32, inode: u64| {
            closes_a_lease(&filter, &binding(local, uid, inode))
        };
        assert!(ends("0.0.0.0:47001", OWNER, 0), "its inode already 0");
        assert!(ends("0.0.0.0:47001", OWNER, 11));
        assert!(ends("10.66.3.7:47001", OWNER, 0), "the tunnel address");
        assert!(!ends("[::]:47001", STRANGER, 0), "another account's socket");
        assert!(
            !ends("192.168.1.4:47001", OWNER, 0),
            "an address the tunnel does not reach"
        );
        assert!(
            !ends("0.0.0.0:47001", OWNER, 12),
            "another socket on the port"
        );
        assert!(!ends("0.0.0.0:47002", OWNER, 0), "a port with no lease");
        let no_owner = CloseFilter {
            owner: None,
            ..filter.clone()
        };
        assert!(!closes_a_lease(
            &no_owner,
            &binding("0.0.0.0:47001", OWNER, 0)
        ));
    }

    // The leased socket closes: the release is asked in the very tick its
    // destroy event arrives. An event of another port, or of another
    // account on the same port, releases nothing.
    #[tokio::test(start_paused = true)]
    async fn a_closed_leased_socket_is_released_in_the_tick_its_event_arrives() {
        let (released, release) = recorder();
        let (_table, leases) = watch::channel(leased(&[47_001]));
        let (events, rx) = mpsc::channel(CLOSE_QUEUE);
        let task = tokio::spawn(release_on_close(
            CloseFeed::Channel(rx),
            leased_sendme(),
            leases,
            holder(),
            release,
        ));
        tokio::task::yield_now().await;

        let sent = tokio::time::Instant::now();
        events.send(closed("0.0.0.0:47002")).await.expect("send");
        events
            .send(Closed::Socket(binding("[::]:47001", STRANGER, 0)))
            .await
            .expect("send");
        events.send(closed("[::]:47001")).await.expect("send");
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert_eq!(*released.lock(), vec![(47_001, sent)]);
        task.abort();
    }

    // An event already waiting when the comparison is due does not go first:
    // a steady stream of events never holds the comparison off.
    #[tokio::test(start_paused = true)]
    async fn a_due_comparison_goes_before_a_waiting_event() {
        let mut check = tokio::time::interval_at(
            tokio::time::Instant::now() + CLOSE_CHECK_EVERY,
            CLOSE_CHECK_EVERY,
        );
        let (_table, mut leases) = watch::channel(leased(&[47_001]));
        leases.borrow_and_update();
        let (events_tx, rx) = mpsc::channel(4);
        events_tx.send(closed("0.0.0.0:47002")).await.expect("send");
        let mut events = Some(CloseEvents::Channel(rx));
        tokio::time::advance(CLOSE_CHECK_EVERY).await;

        assert!(matches!(
            next_step(&mut check, &mut leases, &mut events).await,
            Step::Compare
        ));
        assert!(
            matches!(
                next_step(&mut check, &mut leases, &mut events).await,
                Step::Event(_)
            ),
            "and the event right after"
        );
    }

    /// Waits up to `limit` for a release.
    async fn first_release(released: &Released, limit: Duration) -> Option<Duration> {
        let start = std::time::Instant::now();
        while start.elapsed() < limit {
            if !released.lock().is_empty() {
                return Some(start.elapsed());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        None
    }

    /// Waits, on the paused clock, up to `limit` for a release, and says how
    /// long it took. The comparison's blocking read holds the clock still.
    async fn paused_release(released: &Released, limit: Duration) -> Option<Duration> {
        let start = tokio::time::Instant::now();
        while start.elapsed() < limit {
            if !released.lock().is_empty() {
                return Some(start.elapsed());
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        None
    }

    // Without events: the port closed and bound again by another account is
    // released at the next check.
    #[tokio::test(start_paused = true)]
    async fn without_events_a_port_bound_again_is_released_within_one_check() {
        let (released, release) = recorder();
        let (_table, leases) = watch::channel(leased(&[47_001]));
        let scanner = leased_sendme();
        let task = tokio::spawn(release_on_close(
            CloseFeed::None,
            Arc::clone(&scanner),
            leases,
            holder(),
            release,
        ));
        assert_eq!(
            paused_release(&released, CLOSE_CHECK_EVERY * 2).await,
            None,
            "the socket is still the leased one"
        );

        {
            let mut host = scanner.host.lock();
            host.sockets.clear();
            host.bind("0.0.0.0:47001", 13, STRANGER);
        }
        let took = paused_release(&released, CLOSE_CHECK_EVERY * 4).await;
        assert!(
            took.is_some_and(|took| took <= CLOSE_CHECK_EVERY + Duration::from_millis(2)),
            "{took:?}"
        );
        assert_eq!(released.lock()[0].0, 47_001);
        task.abort();
    }

    // Events the kernel dropped: the leased sockets are compared at once,
    // not at the next check.
    #[tokio::test(start_paused = true)]
    async fn lost_events_compare_the_leased_sockets_at_once() {
        let (released, release) = recorder();
        let (_table, leases) = watch::channel(leased(&[47_001]));
        let scanner = leased_sendme();
        let (events, rx) = mpsc::channel(CLOSE_QUEUE);
        let task = tokio::spawn(release_on_close(
            CloseFeed::Channel(rx),
            Arc::clone(&scanner),
            leases,
            holder(),
            release,
        ));
        tokio::time::sleep(Duration::from_millis(20)).await;
        scanner.host.lock().sockets.clear();
        events.send(Closed::Lost).await.expect("send");
        let took = paused_release(&released, CLOSE_CHECK_EVERY).await;
        assert!(
            took.is_some_and(|took| took <= Duration::from_millis(2)),
            "{took:?}"
        );
        task.abort();
    }

    // An interrupted dump is read again: it ends no lease.
    #[test]
    fn an_interrupted_dump_is_read_again_and_ends_nothing() {
        let scanner = leased_sendme();
        scanner.host.lock().interrupt_next = 1;
        assert!(scanner.changed_leases(&[local(47_001)]).is_empty());
    }

    /// A destroy-event reader under a flood of other accounts' closes, and
    /// the leased socket's close once told.
    #[derive(Clone, Default)]
    struct Flood {
        opened: Arc<std::sync::atomic::AtomicUsize>,
        produced: Arc<std::sync::atomic::AtomicUsize>,
        kept: Arc<std::sync::atomic::AtomicUsize>,
        leased_close: Arc<std::sync::atomic::AtomicBool>,
        dropped: Arc<std::sync::atomic::AtomicUsize>,
    }

    struct FloodReader(Flood);

    impl DestroyReader for FloodReader {
        fn wait(
            &mut self,
            _timeout: Duration,
            max: usize,
            keep: &mut dyn FnMut(&UdpBinding) -> bool,
        ) -> io::Result<Vec<Closed>> {
            use std::sync::atomic::Ordering::SeqCst;
            let mut out = Vec::new();
            for n in 0..max {
                let port = 30_000 + u16::try_from(n % 1_000).expect("small");
                let foreign = binding(&format!("0.0.0.0:{port}"), STRANGER, 0);
                self.0.produced.fetch_add(1, SeqCst);
                if keep(&foreign) {
                    self.0.kept.fetch_add(1, SeqCst);
                    out.push(Closed::Socket(foreign));
                }
                let squatter = binding("[::]:47001", STRANGER, 0);
                if keep(&squatter) {
                    self.0.kept.fetch_add(1, SeqCst);
                    out.push(Closed::Socket(squatter));
                }
            }
            if self.0.leased_close.swap(false, SeqCst) {
                let own = binding("0.0.0.0:47001", OWNER, 0);
                if keep(&own) {
                    self.0.kept.fetch_add(1, SeqCst);
                    out.push(Closed::Socket(own));
                }
            }
            std::thread::yield_now();
            Ok(out)
        }
    }

    impl Drop for FloodReader {
        fn drop(&mut self) {
            self.0
                .dropped
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl Flood {
        fn reader(&self) -> Arc<CloseReader> {
            let flood = self.clone();
            CloseReader::new(Arc::new(move || {
                flood
                    .opened
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(Box::new(FloodReader(flood.clone())) as Box<dyn DestroyReader>)
            }))
        }

        fn count(counter: &std::sync::atomic::AtomicUsize) -> usize {
            counter.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    async fn until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < limit {
            if done() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        done()
    }

    // An unprivileged loop of `socket(UDP)` and `close` floods the destroy
    // events: none of it is kept, so nothing grows, and the leased socket's
    // own close is still released well inside the comparison period.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_flood_of_other_closes_keeps_nothing_and_the_leased_close_still_releases() {
        let flood = Flood::default();
        let reader = flood.reader();
        let (released, release) = recorder();
        let (_table, leases) = watch::channel(leased(&[47_001]));
        let task = tokio::spawn(release_on_close(
            CloseFeed::Reader(Arc::clone(&reader)),
            leased_sendme(),
            leases,
            holder(),
            release,
        ));
        assert!(
            until(Duration::from_secs(3), || Flood::count(&flood.produced)
                >= 100_000)
            .await
        );
        assert_eq!(
            Flood::count(&flood.kept),
            0,
            "every other close dropped as read"
        );
        assert!(released.lock().is_empty());

        flood
            .leased_close
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let took = first_release(&released, CLOSE_CHECK_EVERY).await;
        assert!(
            took.is_some_and(|took| took < Duration::from_millis(150)),
            "{took:?}"
        );
        assert_eq!(released.lock()[0].0, 47_001);

        task.abort();
        reader.shutdown();
        assert_eq!(Flood::count(&flood.opened), 1, "one reader for the session");
        assert_eq!(Flood::count(&flood.dropped), 1, "and it ended with it");
    }

    // The reader exists only while a lease does: nothing is subscribed with
    // no lease, and the thread ends when the last lease goes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_reader_runs_only_while_a_lease_exists() {
        let flood = Flood::default();
        let reader = flood.reader();
        let (released, release) = recorder();
        let (table, leases) = watch::channel(LeaseTable::default());
        let task = tokio::spawn(release_on_close(
            CloseFeed::Reader(Arc::clone(&reader)),
            leased_sendme(),
            leases,
            holder(),
            release,
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(Flood::count(&flood.opened), 0, "no lease, no reader");

        table.send_replace(leased(&[47_001]));
        assert!(until(Duration::from_secs(1), || Flood::count(&flood.opened) == 1).await);

        table.send_replace(LeaseTable::default());
        assert!(
            until(Duration::from_secs(1), || Flood::count(&flood.dropped) == 1).await,
            "the thread ended with the last lease"
        );
        task.abort();
        reader.shutdown();
        assert!(released.lock().is_empty());
    }

    // Excluded when it opened its socket, un-excluded since: the socket keeps
    // the cgroup it was created in, and the firewall reads that one.
    #[test]
    fn a_socket_created_in_the_exclusion_cgroup_is_refused() {
        let mut host = sendme();
        host.sockets[0].cgroup = Some(EXCLUDED);
        assert!(decide(&mut host, 47_001).is_none());
    }

    #[test]
    fn a_socket_of_the_net_cls_exclusion_is_refused() {
        let mut host = sendme();
        host.sockets[0].classid = Some(EXCLUSION_CLASS);
        assert!(decide(&mut host, 47_001).is_none());
    }

    #[test]
    fn a_socket_whose_cgroup_the_kernel_does_not_say_is_refused() {
        let mut host = sendme();
        host.sockets[0].cgroup = None;
        assert!(decide(&mut host, 47_001).is_none());
    }

    // Include-only: the included cgroup at the first level, not a
    // delegated cgroup of the same name deeper down.
    #[test]
    fn include_only_wants_the_first_level_inclusion_cgroup() {
        let include_only = scope(Some(OWNER), true);
        let mut host = sendme();
        assert!(
            decide_in(&mut host, 47_001, &include_only).is_none(),
            "not included"
        );
        host.sockets[0].cgroup = Some(DELEGATED_INCLUDE);
        assert!(
            decide_in(&mut host, 47_001, &include_only).is_none(),
            "a delegated cgroup of the same name"
        );
        host.sockets[0].cgroup = Some(INCLUDED);
        assert!(decide_in(&mut host, 47_001, &include_only).is_some());
    }

    #[test]
    fn a_process_routed_to_another_exit_is_refused() {
        let mut host = sendme();
        let routed = Scope {
            routed_off: Arc::new(|_| true),
            ..scope(Some(OWNER), false)
        };
        assert!(decide_in(&mut host, 47_001, &routed).is_none());
    }

    // libp2p listens on `0.0.0.0` and `::` with one port: one holder.
    #[test]
    fn one_process_on_both_families_is_one_holder() {
        let mut host = sendme();
        host.bind("[::]:47001", 12, OWNER);
        host.processes[0].sockets.push(12);
        assert!(decide(&mut host, 47_001).is_some());
    }

    #[test]
    fn a_port_the_tunnel_does_not_reach_is_refused() {
        let mut host = FakeHost::listed();
        host.bind("[2001:db8::1]:47001", 11, OWNER);
        host.bind("192.168.1.4:47002", 12, OWNER);
        host.run(500, SENDME, OWNER, &[11, 12]);
        assert!(decide(&mut host, 47_001).is_none(), "an IPv6 address alone");
        assert!(decide(&mut host, 47_002).is_none(), "another interface");
    }

    #[test]
    fn a_shared_port_is_refused() {
        let mut host = sendme();
        host.run(501, SENDME, OWNER, &[11]);
        assert!(
            decide(&mut host, 47_001).is_none(),
            "one socket, two holders"
        );

        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47002", 21, OWNER);
        host.bind("[::]:47002", 22, OWNER);
        host.run(500, SENDME, OWNER, &[21]);
        host.run(501, SENDME, OWNER, &[22]);
        assert!(
            decide(&mut host, 47_002).is_none(),
            "two sockets, two holders"
        );

        let mut host = FakeHost::listed();
        host.bind("0.0.0.0:47003", 31, OWNER);
        host.bind("[::]:47003", 32, OWNER);
        host.run(500, SENDME, OWNER, &[31]);
        assert!(decide(&mut host, 47_003).is_none(), "a socket nobody holds");
    }

    #[test]
    fn an_application_off_the_list_or_a_rules_port_is_refused() {
        let mut host = sendme();
        let scope = scope(Some(OWNER), false);
        let snapshot = Snapshot::take(&mut host, &listing().apps, &scope);
        let mut rules = listing();
        rules.rule_ports.insert(47_001);
        assert!(
            snapshot
                .decide(47_001, TUNNEL, &rules, &scope.routed_off)
                .is_none()
        );
        assert!(
            Snapshot::take(&mut host, &[OsString::from("/usr/bin/other")], &scope)
                .decide(47_001, TUNNEL, &listing(), &scope.routed_off)
                .is_none()
        );
    }

    // A pid reused by a new process, or a socket rebound, is another owner.
    #[test]
    fn an_owner_changes_with_its_start_time_or_its_sockets() {
        let mut host = sendme();
        let owner = decide(&mut host, 47_001).expect("allowed");

        host.processes[0].start_time = 78;
        assert_ne!(
            decide(&mut host, 47_001),
            Some(owner.clone()),
            "a reused pid"
        );
        host.processes[0].start_time = 77;
        host.sockets[0].inode = 12;
        host.processes[0].sockets = vec![12];
        assert_ne!(decide(&mut host, 47_001), Some(owner), "a rebound socket");
    }

    // An examination answers from a reading no older than `FRESH`.
    #[test]
    fn an_examination_never_answers_from_a_stale_reading() {
        let (time, clock) = manual_clock();
        let scanner = Scanner::with_clock(sendme(), clock);
        let scope = scope(Some(OWNER), false);
        let first = scanner.current(&listing().apps, &scope);
        assert!(
            Arc::ptr_eq(&first, &scanner.current(&listing().apps, &scope)),
            "fresh"
        );
        *time.lock() += FRESH + Duration::from_millis(20);
        assert!(
            !Arc::ptr_eq(&first, &scanner.current(&listing().apps, &scope)),
            "read again once stale"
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
