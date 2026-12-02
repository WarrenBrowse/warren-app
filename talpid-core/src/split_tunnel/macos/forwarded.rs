//! The forwarded ports, so the split tunnel never sends an excluded answer to
//! one out of the physical interface.
//!
//! Inbound traffic nobody asked for reaches a client only on a forwarded
//! port. An excluded process whose socket listens on every address receives
//! it through the tunnel, and its answer carries the tunnel's address, like
//! every packet the split tunnel sees: an excluded process's packets are
//! rewritten to the physical address and sent out of the physical interface,
//! so the peer would get the answer from the user's real address. On that
//! path a packet that carries the tunnel address is dropped when:
//!
//! - its TCP or UDP source port is a forwarded port (a rule's internal port, an
//!   auto rule's sticky port, or the external port an exit granted an auto
//!   rule, which is the port it forwards to), and every later fragment of it;
//! - it is an ICMP error (unreachable, time exceeded, parameter problem, and
//!   ICMPv6 packet too big): the kernel answers a tunnel-delivered packet with
//!   one, and in include-only mode the kernel's packets take this path;
//! - it carries an authentication header, which cannot be tied to a port and
//!   which the source rewrite breaks anyway.
//!
//! The set is the daemon's, written when the rules change and when an exit
//! grants an auto rule its port, and kept in the daemon's cache directory so a
//! crash does not forget a port an exit may still forward to. A port taken
//! out of it stays for the longest lifetime an exit grants a mapping.

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    sync::{OnceLock, RwLock},
    time::{Duration, Instant},
};

use talpid_types::net::TransportProtocol;

const ICMP: u8 = 1;
const TCP: u8 = 6;
const UDP: u8 = 17;
const AUTHENTICATION_HEADER: u8 = 51;
const ICMPV6: u8 = 58;
const IPV6_HOP_BY_HOP: u8 = 0;
const IPV6_ROUTING: u8 = 43;
const IPV6_FRAGMENT: u8 = 44;
const IPV6_DESTINATION_OPTIONS: u8 = 60;

/// The longest lifetime an exit grants a mapping: a port taken out of the set
/// may still be forwarded to for that long.
pub const MAPPING_LIFETIME_MAX: Duration = Duration::from_secs(3600);
/// How long a port an exit granted is kept after its last grant or renewal:
/// a renewal comes every half lifetime, so this outlasts a live mapping by an
/// hour once its renewals stop.
pub const GRANT_HOLD: Duration = Duration::from_secs(2 * 3600);
/// How long the first fragment of a dropped datagram is remembered, so its
/// later fragments are dropped too.
pub const FRAGMENT_MEMORY: Duration = Duration::from_secs(30);
/// Datagrams remembered at most. Full, every later fragment carrying the
/// tunnel address is dropped until the oldest entry lapses: at most
/// [`FRAGMENT_MEMORY`] after the table filled.
///
/// A peer that makes an application send more than `FRAGMENT_CAPACITY`
/// fragmented answers from a forwarded port within [`FRAGMENT_MEMORY`] (about
/// 34 a second) keeps the table full, and with it the drop of every later
/// fragment carrying the tunnel address. That costs only fragmented traffic
/// that already has the tunnel source; each time the table fills a trace line
/// says so.
pub const FRAGMENT_CAPACITY: usize = 1024;
/// Lines read back from the kept set at most.
pub const RESTORED_MAX: usize = 4096;
/// Bytes read from the kept set at most.
pub const STORE_BYTES_MAX: u64 = 64 * 1024;

type Key = (u8, u16);

/// The forwarded ports, by transport.
#[derive(Debug, Default)]
pub struct ForwardedPorts {
    /// The ports of the rules as they stand.
    configured: HashSet<Key>,
    /// Granted ports, and ports a rule no longer names, until they lapse.
    until: HashMap<Key, Instant>,
}

fn protocol_number(protocol: TransportProtocol) -> u8 {
    match protocol {
        TransportProtocol::Udp => UDP,
        TransportProtocol::Tcp => TCP,
    }
}

fn protocol_letter(protocol: u8) -> Option<char> {
    match protocol {
        UDP => Some('u'),
        TCP => Some('t'),
        _ => None,
    }
}

impl ForwardedPorts {
    /// The rules now forward to `ports`. A port no longer among them is kept
    /// until `linger` has passed, since its mapping may outlive the rule.
    pub fn set_configured(
        &mut self,
        ports: &[(TransportProtocol, u16)],
        linger: Duration,
        now: Instant,
    ) {
        let next: HashSet<Key> = ports
            .iter()
            .filter(|(_, port)| *port != 0)
            .map(|(protocol, port)| (protocol_number(*protocol), *port))
            .collect();
        let gone: Vec<Key> = self.configured.difference(&next).copied().collect();
        for key in gone {
            self.hold(key, now + linger);
        }
        self.configured = next;
        self.until.retain(|_, until| *until > now);
    }

    /// An exit granted `port`: it forwards there for at least `hold` more.
    pub fn grant(&mut self, protocol: TransportProtocol, port: u16, hold: Duration, now: Instant) {
        if port != 0 {
            self.hold((protocol_number(protocol), port), now + hold);
        }
    }

    fn hold(&mut self, key: Key, until: Instant) {
        let entry = self.until.entry(key).or_insert(until);
        *entry = (*entry).max(until);
    }

    fn contains(&self, protocol: u8, port: u16, now: Instant) -> bool {
        self.configured.contains(&(protocol, port))
            || self
                .until
                .get(&(protocol, port))
                .is_some_and(|until| *until > now)
    }

    /// The set as lines `<u|t> <port> <expiry>`, the expiry in Unix seconds
    /// so a restart cannot extend a hold: a configured port with the linger it
    /// would get, a held one with what is left of it.
    pub fn to_lines(&self, now: Instant, now_unix: u64) -> String {
        let mut entries: HashMap<Key, Duration> = self
            .until
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(key, until)| (*key, *until - now))
            .collect();
        for key in &self.configured {
            let left = entries.entry(*key).or_insert(MAPPING_LIFETIME_MAX);
            *left = (*left).max(MAPPING_LIFETIME_MAX);
        }
        let mut lines: Vec<String> = entries
            .into_iter()
            .filter_map(|((protocol, port), left)| {
                Some(format!(
                    "{} {port} {}\n",
                    protocol_letter(protocol)?,
                    now_unix.saturating_add(left.as_secs())
                ))
            })
            .collect();
        lines.sort();
        lines.concat()
    }

    /// Ports read back from [`Self::to_lines`], each held until its expiry,
    /// and never longer than [`GRANT_HOLD`] from now whatever the file says.
    /// A line that does not parse is skipped, and so is every line past
    /// [`RESTORED_MAX`].
    pub fn restore_lines(&mut self, lines: &str, now: Instant, now_unix: u64) {
        for line in lines.lines().take(RESTORED_MAX) {
            let mut fields = line.split_whitespace();
            let protocol = match fields.next() {
                Some("u") => UDP,
                Some("t") => TCP,
                _ => continue,
            };
            let (Some(Ok(port)), Some(Ok(expiry))) = (
                fields.next().map(str::parse::<u16>),
                fields.next().map(str::parse::<u64>),
            ) else {
                continue;
            };
            let left = Duration::from_secs(expiry.saturating_sub(now_unix)).min(GRANT_HOLD);
            if port != 0
                && !left.is_zero()
                && let Some(until) = now.checked_add(left)
            {
                self.hold((protocol, port), until);
            }
        }
    }

    /// When the last port held lapses, if no rule names one: the kept set
    /// is empty from then on.
    pub fn lapses_at(&self, now: Instant) -> Option<Instant> {
        if !self.configured.is_empty() {
            return None;
        }
        self.until
            .values()
            .filter(|until| **until > now)
            .max()
            .copied()
    }

    /// Whether nothing is forwarded, now or for a while yet.
    pub fn is_empty(&self, now: Instant) -> bool {
        self.configured.is_empty() && self.until.values().all(|until| *until <= now)
    }
}

/// The first fragments of datagrams dropped for a forwarded port, so their
/// later fragments are dropped too.
#[derive(Debug, Default)]
pub struct DroppedFragments {
    datagrams: HashMap<(IpAddr, IpAddr, u32), Instant>,
    /// Set when the table filled: until then every later fragment carrying
    /// the tunnel address is dropped, which errs toward the leak's side only
    /// for traffic that already has the tunnel source.
    full_until: Option<Instant>,
    /// How many times the table filled.
    full_events: u64,
}

impl DroppedFragments {
    fn remember(&mut self, datagram: (IpAddr, IpAddr, u32), now: Instant) {
        self.datagrams
            .retain(|_, at| now.saturating_duration_since(*at) < FRAGMENT_MEMORY);
        if self.datagrams.len() >= FRAGMENT_CAPACITY && !self.datagrams.contains_key(&datagram) {
            if self.full_until.is_none_or(|until| until <= now) {
                self.full_events += 1;
                log::trace!(
                    "Fragment table full ({} times): dropping every later fragment of the tunnel \
                     address for {}s",
                    self.full_events,
                    FRAGMENT_MEMORY.as_secs()
                );
            }
            self.full_until = Some(now + FRAGMENT_MEMORY);
            return;
        }
        self.datagrams.insert(datagram, now);
    }

    fn covers(&self, datagram: (IpAddr, IpAddr, u32), now: Instant) -> bool {
        self.full_until.is_some_and(|until| until > now)
            || self
                .datagrams
                .get(&datagram)
                .is_some_and(|at| now.saturating_duration_since(*at) < FRAGMENT_MEMORY)
    }
}

/// What decides an excluded packet: its ends, and what its transport says.
struct Parsed {
    source: IpAddr,
    destination: IpAddr,
    /// The fragment it is, when it is one: its identification, and whether it
    /// comes after the first.
    fragment: Option<(u32, bool)>,
    /// Whether more fragments follow it.
    more_fragments: bool,
    kind: Kind,
}

enum Kind {
    /// TCP or UDP, from this port.
    Port(u8, u16),
    /// An ICMP or ICMPv6 error, which quotes the packet it answers.
    IcmpError,
    /// Nothing to tie it to: an authentication header, a header cut short, or
    /// a later fragment.
    Unattributable,
    /// Anything else: ICMP echo, other transports.
    Other,
}

fn parse(packet: &[u8]) -> Option<Parsed> {
    match packet.first()? >> 4 {
        4 => {
            let header_len = usize::from(packet.first()? & 0x0f) * 4;
            if header_len < 20 || packet.len() < header_len {
                return None;
            }
            let source = IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(&packet[12..16]).ok()?));
            let destination =
                IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(&packet[16..20]).ok()?));
            let id = u32::from(u16::from_be_bytes([packet[4], packet[5]]));
            let flags_offset = u16::from_be_bytes([packet[6], packet[7]]);
            let later = flags_offset & 0x1fff != 0;
            let more_fragments = flags_offset & 0x2000 != 0;
            let fragment = (later || more_fragments).then_some((id, later));
            let kind = if later {
                Kind::Unattributable
            } else {
                kind_of(packet[9], &packet[header_len..])
            };
            Some(Parsed {
                source,
                destination,
                fragment,
                more_fragments,
                kind,
            })
        }
        6 => {
            if packet.len() < 40 {
                return None;
            }
            let source = IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&packet[8..24]).ok()?));
            let destination =
                IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&packet[24..40]).ok()?));
            let mut fragment = None;
            let mut more_fragments = false;
            let mut next = packet[6];
            let mut rest = &packet[40..];
            let kind = loop {
                match next {
                    IPV6_FRAGMENT => {
                        if rest.len() < 8 {
                            break Kind::Unattributable;
                        }
                        let offset_flags = u16::from_be_bytes([rest[2], rest[3]]);
                        let id = u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]);
                        let later = offset_flags >> 3 != 0;
                        more_fragments = offset_flags & 1 != 0;
                        fragment = Some((id, later));
                        if later {
                            break Kind::Unattributable;
                        }
                        next = rest[0];
                        rest = &rest[8..];
                    }
                    IPV6_HOP_BY_HOP | IPV6_ROUTING | IPV6_DESTINATION_OPTIONS => {
                        if rest.len() < 2 || rest.len() < (usize::from(rest[1]) + 1) * 8 {
                            break Kind::Unattributable;
                        }
                        let len = (usize::from(rest[1]) + 1) * 8;
                        next = rest[0];
                        rest = &rest[len..];
                    }
                    protocol => break kind_of(protocol, rest),
                }
            };
            Some(Parsed {
                source,
                destination,
                fragment,
                more_fragments,
                kind,
            })
        }
        _ => None,
    }
}

fn kind_of(protocol: u8, header: &[u8]) -> Kind {
    match protocol {
        TCP | UDP if header.len() >= 2 => {
            Kind::Port(protocol, u16::from_be_bytes([header[0], header[1]]))
        }
        TCP | UDP | AUTHENTICATION_HEADER => Kind::Unattributable,
        ICMP => match header.first() {
            Some(3 | 11 | 12) => Kind::IcmpError,
            _ => Kind::Other,
        },
        ICMPV6 => match header.first() {
            Some(1..=4) => Kind::IcmpError,
            _ => Kind::Other,
        },
        _ => Kind::Other,
    }
}

/// The excluded packets of one egress task that must not leave the physical
/// interface.
#[derive(Debug)]
pub struct ExcludedEgress {
    tunnel_addresses: Vec<IpAddr>,
    fragments: DroppedFragments,
}

impl ExcludedEgress {
    /// The addresses of the tunnel this egress task serves.
    pub fn tunnel_addresses(&self) -> &[IpAddr] {
        &self.tunnel_addresses
    }

    pub fn new(tunnel_addresses: Vec<IpAddr>) -> Self {
        Self {
            tunnel_addresses,
            fragments: DroppedFragments::default(),
        }
    }

    /// Whether an excluded process's `packet`, about to leave the physical
    /// interface, must be dropped: see the module docs.
    pub fn must_not_leave(
        &mut self,
        packet: &[u8],
        forwarded: &ForwardedPorts,
        now: Instant,
    ) -> bool {
        let Some(parsed) = parse(packet) else {
            return false;
        };
        if !self.tunnel_addresses.contains(&parsed.source) {
            return false;
        }
        match parsed.kind {
            Kind::Port(protocol, port) if forwarded.contains(protocol, port, now) => {
                if let Some((id, _)) = parsed.fragment
                    && parsed.more_fragments
                {
                    self.fragments
                        .remember((parsed.source, parsed.destination, id), now);
                }
                true
            }
            Kind::Port(..) | Kind::Other => false,
            Kind::IcmpError => true,
            Kind::Unattributable => match parsed.fragment {
                Some((id, true)) => self
                    .fragments
                    .covers((parsed.source, parsed.destination, id), now),
                _ => true,
            },
        }
    }
}

struct Shared {
    ports: RwLock<ForwardedPorts>,
    writer: OnceLock<StoreWriter>,
    /// Bumped under the `ports` lock with each change; the writer drops a
    /// state older than the one it last wrote.
    generation: std::sync::atomic::AtomicU64,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| Shared {
        ports: RwLock::default(),
        writer: OnceLock::new(),
        generation: std::sync::atomic::AtomicU64::new(0),
    })
}

const STORE_FILE: &str = "forwarded-ports";

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The kept set at `path`, when it can be trusted: a regular file, not
/// reached through a symbolic link, owned by `owner` (root for the daemon).
/// The cache directory of a build can belong to a user, who could otherwise
/// plant ports there. At most [`STORE_BYTES_MAX`] bytes are read.
fn read_store(path: &Path, owner: u32) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.uid() != owner {
        return None;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let opened = file.metadata().ok()?;
    if opened.ino() != metadata.ino() || opened.uid() != owner {
        return None;
    }
    let mut lines = String::new();
    file.take(STORE_BYTES_MAX).read_to_string(&mut lines).ok()?;
    Some(lines)
}

/// Replace the kept set at `path` with `lines`, or remove it when the set is
/// empty. The file is created mode 0600 under a name nothing else holds, and
/// renamed into place, so it is never readable by others and never written
/// through a link a user planted.
fn write_store(path: &Path, lines: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if lines.is_empty() {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    let temporary = path.with_extension("tmp");
    match std::fs::remove_file(&temporary) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    file.write_all(lines.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)
}

/// Keep the set in `cache_dir`, and take back what a previous run left there:
/// its ports may still be forwarded to. A file whose ports have all lapsed is
/// removed now, and one whose ports are still held is removed when they
/// lapse.
pub fn keep_forwarded_ports_in(cache_dir: &Path) {
    let path = cache_dir.join(STORE_FILE);
    let (now, now_unix) = (Instant::now(), unix_now());
    let mut ports = shared()
        .ports
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(lines) = read_store(&path, 0) {
        ports.restore_lines(&lines, now, now_unix);
    }
    if ports.is_empty(now)
        && let Err(error) = write_store(&path, "")
    {
        log::warn!("Failed to remove the lapsed forwarded ports: {error}");
    }
    drop(ports);
    let writer = StoreWriter::spawn(
        move |lines: &str| {
            if let Err(error) = write_store(&path, lines) {
                log::warn!("Failed to keep the forwarded ports: {error}");
            }
        },
        current_snapshot,
    );
    let _ = shared().writer.set(writer);
    // Arms the removal of what was taken back, once it lapses.
    if let Some(writer) = shared().writer.get() {
        writer.submit(current_snapshot());
    }
}

fn changed(update: impl FnOnce(&mut ForwardedPorts, Instant)) {
    use std::sync::atomic::Ordering;
    let snapshot = {
        let mut ports = shared()
            .ports
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        update(&mut ports, Instant::now());
        snapshot_of(
            &ports,
            shared().generation.fetch_add(1, Ordering::SeqCst) + 1,
        )
    };
    if let Some(writer) = shared().writer.get() {
        writer.submit(snapshot);
    }
}

/// One state of the kept set, as the writer puts it on disk.
#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    /// Bumped under the set's lock with each change.
    generation: u64,
    lines: String,
    lapses_at: Option<Instant>,
}

/// Puts the kept set on disk from a thread of its own, so a change never
/// waits for the disk: the changes come from the daemon's async runtime.
/// Each state is built under the set's lock and sent after it is released,
/// so two changes may arrive out of order: a state older than the one last
/// written is dropped. When the last port held lapses, the writer reads the
/// set again, which then writes nothing and removes the file.
struct StoreWriter {
    states: std::sync::mpsc::Sender<Snapshot>,
}

impl StoreWriter {
    /// `write` puts lines on disk, an empty set meaning none; `current` is
    /// the set's state now.
    fn spawn(
        write: impl FnMut(&str) + Send + 'static,
        current: impl Fn() -> Snapshot + Send + 'static,
    ) -> Self {
        let (states, received) = std::sync::mpsc::channel();
        if let Err(error) = std::thread::Builder::new()
            .name("forwarded-ports-store".to_owned())
            .spawn(move || write_states(&received, write, current))
        {
            log::warn!("Failed to start keeping the forwarded ports: {error}");
        }
        Self { states }
    }

    fn submit(&self, snapshot: Snapshot) {
        // A writer that could not start: the set is kept in memory only.
        let _ = self.states.send(snapshot);
    }
}

fn write_states(
    received: &std::sync::mpsc::Receiver<Snapshot>,
    mut write: impl FnMut(&str),
    current: impl Fn() -> Snapshot,
) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut written = 0;
    let mut lapses_at = None;
    loop {
        let next = match lapses_at {
            Some(at) => {
                match received.recv_timeout(Instant::saturating_duration_since(&at, Instant::now()))
                {
                    Ok(snapshot) => snapshot,
                    Err(RecvTimeoutError::Timeout) => current(),
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            None => match received.recv() {
                Ok(snapshot) => snapshot,
                Err(_) => return,
            },
        };
        let latest = received.try_iter().fold(next, |latest, snapshot| {
            if snapshot.generation > latest.generation {
                snapshot
            } else {
                latest
            }
        });
        if latest.generation < written {
            continue;
        }
        write(&latest.lines);
        written = latest.generation;
        lapses_at = latest.lapses_at;
    }
}

/// The set's state now, as [`changed`] would hand it to the writer.
fn snapshot_of(ports: &ForwardedPorts, generation: u64) -> Snapshot {
    let (now, now_unix) = (Instant::now(), unix_now());
    Snapshot {
        generation,
        lines: if ports.is_empty(now) {
            String::new()
        } else {
            ports.to_lines(now, now_unix)
        },
        lapses_at: ports.lapses_at(now),
    }
}

fn current_snapshot() -> Snapshot {
    use std::sync::atomic::Ordering;
    let ports = shared()
        .ports
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    snapshot_of(&ports, shared().generation.load(Ordering::SeqCst))
}

/// The daemon's port-forward rules now forward to `ports`.
pub fn set_forwarded_ports(ports: &[(TransportProtocol, u16)]) {
    changed(|forwarded, now| forwarded.set_configured(ports, MAPPING_LIFETIME_MAX, now));
}

/// An exit granted an auto rule `port`, or renewed it.
pub fn grant_forwarded_port(protocol: TransportProtocol, port: u16) {
    changed(|forwarded, now| forwarded.grant(protocol, port, GRANT_HOLD, now));
}

/// [`ExcludedEgress::must_not_leave`] against the daemon's current set.
pub(super) fn must_not_leave(egress: &mut ExcludedEgress, packet: &[u8]) -> bool {
    let forwarded = shared()
        .ports
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    egress.must_not_leave(packet, &forwarded, Instant::now())
}

#[cfg(test)]
mod tests;
