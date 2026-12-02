//! Where this process's own requests connect when they leave outside the
//! tunnel.
//!
//! The packet tunnel extension's sockets are not routed through the tunnel it
//! serves, while the tunnel's DNS settings claim every domain
//! (`matchDomains = [""]`). Whether the system answers the extension's own
//! lookups from the tunnel's resolver is not documented, and if it does, an
//! exit could choose the address the phone then connects to from its own
//! address, and choose when by refusing the session. So the rule is built in:
//! an address used by a socket that leaves outside the tunnel is never one
//! that could have been resolved through the tunnel while a better-vouched one
//! works.
//!
//! The extension looks its hosts up once, right before it applies the
//! tunnel's network settings, asking for both address families whatever the
//! network offers. From then on the addresses are frozen: a host is answered
//! from them, a host that was not looked up then is refused, and the system
//! resolver is never asked again in this process until the next tunnel start.
//! A process that never starts a tunnel (the app) is never frozen and resolves
//! as usual.
//!
//! The frozen addresses of a host are handed out in three tiers:
//!
//! 1. the addresses a TLS handshake for the host has proven, saved in the App
//!    Group with the time of the proof, kept 30 days;
//! 2. the addresses baked into the build (the API's bootstrap endpoint);
//! 3. the addresses the start-time lookup returned and nothing has proven.
//!
//! The third tier is handed out only when the first two are empty, or once a
//! request found none of them taking a connection; the first address of any
//! tier that answers is proven and the tiers close again. The baked addresses
//! cover both families (the API's IPv4 and IPv6 endpoints), so an IPv6-only
//! network reaches the API at a baked address too. A start-time lookup could
//! be answered from a system cache filled through an earlier tunnel's
//! resolver; an address planted that way is dialled only once a request found
//! no proven or baked address of either family taking a connection: the
//! network blocks the API on both families, or the API left every one of
//! them. A synthesized NAT64 address (the well-known prefix, or any address
//! embedding one of the host's IPv4 addresses) is used on the network that
//! made it but never saved.
//!
//! An API that moves while a tunnel runs is reached through the widening above
//! when its old addresses refuse connections; one whose old addresses go dark
//! without refusing costs the connect timeout per request until the provider
//! starts again.

use std::collections::BTreeMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The App Group file holding the proven addresses, one `host address
/// unix-seconds` line each.
pub const ADDRESS_FILE: &str = "warren-outside-addresses";

/// How long a proof keeps an address in the first tier.
pub const PROOF_LIFETIME_SECS: u64 = 30 * 24 * 3600;

/// A proof of the address already first in line, younger than this, is not
/// written again: every response proves its address, and the file needs no
/// write per request.
pub const PROOF_REFRESH_SECS: u64 = 3600;

/// How long a tunnel start waits for the lookups before it keeps what it has.
/// A working resolver answers in well under a second.
#[cfg(target_os = "ios")]
const LOOKUP_BOUND: Duration = Duration::from_secs(3);

/// An address family asked of the system resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    /// A records.
    V4,
    /// AAAA records.
    V6,
}

/// How a lookup made by this process is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// No tunnel settings apply: the system resolver.
    System,
    /// The addresses frozen before the tunnel's settings applied, in the
    /// order to dial them.
    Pinned(Vec<SocketAddr>),
    /// A host that was not resolved before the settings applied: no address.
    Refused,
}

/// What this process knows of one host's addresses.
#[derive(Debug, Default, Clone)]
struct Known {
    /// Proven by a TLS handshake for the host, with when, newest first.
    proven: Vec<(SocketAddr, u64)>,
    /// Baked into the build.
    baked: Vec<SocketAddr>,
    /// Returned by the start-time lookup.
    looked_up: Vec<SocketAddr>,
    /// No proven or baked address took the last connection: the looked-up
    /// ones are handed out too, until an address answers.
    widened: bool,
}

impl Known {
    /// The proven then the baked addresses.
    fn vouched(&self) -> Vec<SocketAddr> {
        let mut vouched: Vec<SocketAddr> = self.proven.iter().map(|(addr, _)| *addr).collect();
        for addr in &self.baked {
            if !vouched.contains(addr) {
                vouched.push(*addr);
            }
        }
        vouched
    }

    fn handed_out(&self) -> Vec<SocketAddr> {
        let mut addrs = self.vouched();
        if addrs.is_empty() || self.widened {
            for addr in &self.looked_up {
                if !addrs.contains(addr) {
                    addrs.push(*addr);
                }
            }
        }
        addrs
    }

    fn v4s(&self) -> Vec<Ipv4Addr> {
        self.proven
            .iter()
            .map(|(addr, _)| addr)
            .chain(&self.baked)
            .chain(&self.looked_up)
            .filter_map(|addr| match addr {
                SocketAddr::V4(v4) => Some(*v4.ip()),
                SocketAddr::V6(_) => None,
            })
            .collect()
    }
}

#[derive(Default)]
struct State {
    hosts: BTreeMap<String, Known>,
    frozen: bool,
    dir: Option<PathBuf>,
}

/// The addresses of the hosts this process reaches outside the tunnel.
#[derive(Default)]
pub struct OutsideAddresses {
    state: Mutex<State>,
}

impl OutsideAddresses {
    /// Nothing resolved, nothing frozen.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Looks `hosts` up with `lookup`, both families, right before the
    /// tunnel's network settings are applied, and freezes the answers beside
    /// `baked` and the proofs saved in `dir` (the App Group container).
    pub fn pin_before_tunnel(
        &self,
        hosts: &[String],
        baked: &[(String, SocketAddr)],
        dir: Option<&Path>,
        now_unix: u64,
        mut lookup: impl FnMut(&str, Family) -> io::Result<Vec<SocketAddr>>,
    ) {
        let saved = dir.map(|dir| read_saved(dir, now_unix)).unwrap_or_default();
        let mut state = self.lock();
        for host in hosts {
            let host = host.to_ascii_lowercase();
            let known = state.hosts.entry(host.clone()).or_default();
            for (addr, at) in saved.get(&host).into_iter().flatten() {
                prove(known, *addr, *at);
            }
            known
                .proven
                .retain(|(_, at)| now_unix.saturating_sub(*at) < PROOF_LIFETIME_SECS);
            known.baked = baked
                .iter()
                .filter(|(baked_host, _)| baked_host.eq_ignore_ascii_case(&host))
                .map(|(_, addr)| *addr)
                .collect();
            let mut looked_up = Vec::new();
            for family in [Family::V4, Family::V6] {
                for addr in lookup(&host, family).unwrap_or_default() {
                    if !looked_up.contains(&addr) {
                        looked_up.push(addr);
                    }
                }
            }
            known.looked_up = looked_up;
            known.widened = false;
        }
        state.frozen = true;
        state.dir = dir.map(Path::to_path_buf);
        if let Some(dir) = dir {
            write_saved(dir, &state.hosts);
        }
    }

    /// How a lookup of `host` is answered now.
    pub fn route(&self, host: &str) -> Route {
        let state = self.lock();
        if !state.frozen {
            return Route::System;
        }
        match state
            .hosts
            .get(&host.to_ascii_lowercase())
            .map(Known::handed_out)
        {
            Some(addrs) if !addrs.is_empty() => Route::Pinned(addrs),
            _ => Route::Refused,
        }
    }

    /// The addresses a socket of this process dials for `host`: the frozen
    /// ones once the tunnel's settings apply, `system`'s answer before.
    ///
    /// # Errors
    ///
    /// A host refused while the settings apply, or `system`'s failure.
    pub async fn resolve<F, Fut>(&self, host: &str, system: F) -> io::Result<Vec<SocketAddr>>
    where
        F: FnOnce(String) -> Fut,
        Fut: std::future::Future<Output = io::Result<Vec<SocketAddr>>>,
    {
        match self.route(host) {
            Route::Pinned(addrs) => Ok(addrs),
            Route::System => system(host.to_owned()).await,
            Route::Refused => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "host not resolved before the tunnel started",
            )),
        }
    }

    /// A TLS handshake for `host` succeeded at `addr`: the address is proven,
    /// first in line, and saved unless it is a synthesized NAT64 one.
    pub fn reached(&self, host: &str, addr: SocketAddr, now_unix: u64) {
        let mut state = self.lock();
        if !state.frozen {
            return;
        }
        let Some(known) = state.hosts.get_mut(&host.to_ascii_lowercase()) else {
            return;
        };
        known.widened = false;
        let fresh_first = known.proven.first().is_some_and(|(first, at)| {
            *first == addr && now_unix.saturating_sub(*at) < PROOF_REFRESH_SECS
        });
        if fresh_first {
            return;
        }
        prove(known, addr, now_unix);
        if let Some(dir) = state.dir.clone() {
            write_saved(&dir, &state.hosts);
        }
    }

    /// No address handed out for `host` took a connection: the looked-up
    /// ones are handed out too, until one answers.
    pub fn unreachable(&self, host: &str) {
        let mut state = self.lock();
        if !state.frozen {
            return;
        }
        if let Some(known) = state.hosts.get_mut(&host.to_ascii_lowercase()) {
            known.widened = true;
        }
    }
}

/// `addr` proven at `at`: first in line, once.
fn prove(known: &mut Known, addr: SocketAddr, at: u64) {
    let at = known
        .proven
        .iter()
        .find(|(proven, _)| *proven == addr)
        .map_or(at, |(_, earlier)| at.max(*earlier));
    known.proven.retain(|(proven, _)| *proven != addr);
    known.proven.insert(0, (addr, at));
}

/// Whether `addr` is an IPv6 address a NAT64 network synthesized: the
/// well-known prefix (RFC 6052) or the local-use one (RFC 8215), or one
/// embedding any of `v4s` at a position RFC 6052 defines.
#[must_use]
pub fn synthesized(addr: &SocketAddr, v4s: &[Ipv4Addr]) -> bool {
    let SocketAddr::V6(v6) = addr else {
        return false;
    };
    let octets = v6.ip().octets();
    if octets[..12] == [0, 0x64, 0xff, 0x9b, 0, 0, 0, 0, 0, 0, 0, 0]
        || octets[..6] == [0, 0x64, 0xff, 0x9b, 0, 1]
    {
        return true;
    }
    v4s.iter().any(|v4| {
        let v4 = v4.octets();
        [4usize, 5, 6, 7, 8, 12].iter().any(|&prefix| {
            (prefix..16)
                .filter(|&at| at != 8)
                .take(4)
                .zip(v4)
                .all(|(at, byte)| octets[at] == byte)
        })
    })
}

/// The host of an `https://host[:port]/path` URL, lowercased.
#[must_use]
pub fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// One lookup of a host and family.
pub type Lookup = std::sync::Arc<dyn Fn(&str, Family) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

/// Looks every host up in both families at once, and keeps what answered
/// within `bound`: a network resolver that does not answer holds the tunnel
/// start no longer than that. A lookup left running ends on its own.
#[must_use]
pub fn lookups_within(
    hosts: &[String],
    bound: Duration,
    lookup: &Lookup,
) -> BTreeMap<(String, Family), Vec<SocketAddr>> {
    let deadline = std::time::Instant::now() + bound;
    let (answer, answers) = std::sync::mpsc::channel();
    let mut asked = 0;
    for host in hosts {
        for family in [Family::V4, Family::V6] {
            let answer = answer.clone();
            let lookup = std::sync::Arc::clone(lookup);
            let host = host.to_ascii_lowercase();
            let spawned = std::thread::Builder::new()
                .name("warren-outside-lookup".into())
                .spawn(move || {
                    let found = lookup(&host, family);
                    let _ = answer.send(((host, family), found));
                });
            if spawned.is_ok() {
                asked += 1;
            }
        }
    }
    let mut found = BTreeMap::new();
    for _ in 0..asked {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match answers.recv_timeout(left) {
            Ok((key, Ok(addrs))) => {
                found.insert(key, addrs);
            }
            Ok((_, Err(_))) => {}
            Err(_) => break,
        }
    }
    found
}

/// The system resolver's answer for `host` in `family`, on port 443. The
/// family is asked explicitly and without `AI_ADDRCONFIG`, so a network of
/// the other family does not filter it out.
///
/// # Errors
///
/// The resolver found nothing.
#[cfg(unix)]
pub fn system_lookup(host: &str, family: Family) -> io::Result<Vec<SocketAddr>> {
    let name = std::ffi::CString::new(host).map_err(|_| io::Error::other("bad host"))?;
    // SAFETY: an all-zero `addrinfo` is a valid "no hints" value.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = match family {
        Family::V4 => libc::AF_INET,
        Family::V6 => libc::AF_INET6,
    };
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut list: *mut libc::addrinfo = std::ptr::null_mut();
    // SAFETY: `name` is a valid C string, `hints` a valid addrinfo, `list` a
    // valid out pointer.
    let rc = unsafe {
        libc::getaddrinfo(
            name.as_ptr(),
            std::ptr::null(),
            &raw const hints,
            &raw mut list,
        )
    };
    if rc != 0 {
        return Err(io::Error::other("lookup failed"));
    }
    let mut addrs = Vec::new();
    let mut at = list;
    while !at.is_null() {
        // SAFETY: `at` walks the list getaddrinfo returned, freed below.
        let info = unsafe { &*at };
        let addr = match info.ai_family {
            libc::AF_INET if !info.ai_addr.is_null() => {
                // SAFETY: an AF_INET entry carries a sockaddr_in.
                let raw = unsafe { &*info.ai_addr.cast::<libc::sockaddr_in>() };
                Some(SocketAddr::from((
                    Ipv4Addr::from(u32::from_be(raw.sin_addr.s_addr)),
                    443,
                )))
            }
            libc::AF_INET6 if !info.ai_addr.is_null() => {
                // SAFETY: an AF_INET6 entry carries a sockaddr_in6.
                let raw = unsafe { &*info.ai_addr.cast::<libc::sockaddr_in6>() };
                Some(SocketAddr::from((
                    std::net::Ipv6Addr::from(raw.sin6_addr.s6_addr),
                    443,
                )))
            }
            _ => None,
        };
        if let Some(addr) = addr
            && !addrs.contains(&addr)
        {
            addrs.push(addr);
        }
        at = info.ai_next;
    }
    // SAFETY: `list` came from a successful getaddrinfo and is freed once.
    unsafe { libc::freeaddrinfo(list) };
    if addrs.is_empty() {
        return Err(io::Error::other("lookup found nothing"));
    }
    Ok(addrs)
}

fn read_saved(dir: &Path, now_unix: u64) -> BTreeMap<String, Vec<(SocketAddr, u64)>> {
    let mut saved: BTreeMap<String, Vec<(SocketAddr, u64)>> = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(dir.join(ADDRESS_FILE)) else {
        return saved;
    };
    for line in text.lines() {
        let mut fields = line.split(' ');
        let (Some(host), Some(addr), Some(at), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (Ok(addr), Ok(at)) = (addr.parse::<SocketAddr>(), at.parse::<u64>()) else {
            continue;
        };
        if at <= now_unix && now_unix - at < PROOF_LIFETIME_SECS {
            saved.entry(host.to_owned()).or_default().push((addr, at));
        }
    }
    saved
}

fn write_saved(dir: &Path, hosts: &BTreeMap<String, Known>) {
    let mut text = String::new();
    for (host, known) in hosts {
        let v4s = known.v4s();
        for (addr, at) in &known.proven {
            if !synthesized(addr, &v4s) {
                text.push_str(&format!("{host} {addr} {at}\n"));
            }
        }
    }
    let path = dir.join(ADDRESS_FILE);
    let staged = dir.join(format!("{ADDRESS_FILE}.staged"));
    if std::fs::write(&staged, text).is_ok() && std::fs::rename(&staged, &path).is_err() {
        let _ = std::fs::remove_file(&staged);
    }
}

/// Stops a request of [`warren_outside_get`] from another thread.
#[derive(Default)]
pub struct WarrenOutsideCancel {
    cancelled: AtomicBool,
    notify: tokio::sync::Notify,
}

impl WarrenOutsideCancel {
    /// Not cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Ends the request at once, or the next one started with this token.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
}

/// `work`'s output, or `None` once `cancel` is cancelled (before or during).
pub async fn until_cancelled<F: std::future::Future>(
    work: F,
    cancel: &WarrenOutsideCancel,
) -> Option<F::Output> {
    let notified = cancel.notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if cancel.cancelled.load(Ordering::SeqCst) {
        return None;
    }
    tokio::select! {
        biased;
        () = &mut notified => None,
        out = work => Some(out),
    }
}

/// The addresses of this process.
#[cfg(target_os = "ios")]
fn outside() -> &'static OutsideAddresses {
    static OUTSIDE: std::sync::OnceLock<OutsideAddresses> = std::sync::OnceLock::new();
    OUTSIDE.get_or_init(OutsideAddresses::new)
}

#[cfg(target_os = "ios")]
fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// reqwest's resolver for every request of this crate: the frozen addresses
/// once a tunnel's settings apply, the system resolver before. It hears which
/// address answered, and when none did.
#[cfg(target_os = "ios")]
struct FrozenResolver;

#[cfg(target_os = "ios")]
impl reqwest::dns::Resolve for FrozenResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = outside()
                .resolve(&host, |host| async move {
                    tokio::net::lookup_host((host.as_str(), 443))
                        .await
                        .map(Iterator::collect)
                })
                .await?;
            let addrs: reqwest::dns::Addrs = Box::new(addrs.into_iter());
            Ok(addrs)
        })
    }
}

#[cfg(target_os = "ios")]
impl warren_api::reqwest_transport::AddressBook for FrozenResolver {
    fn reached(&self, host: &str, addr: SocketAddr) {
        outside().reached(host, addr, now_unix());
    }

    fn unreachable(&self, host: &str) {
        outside().unreachable(host);
    }
}

/// The transport of every API request this crate sends: one SDK transport
/// for the process, asking [`FrozenResolver`] for its addresses, so its
/// clients and their connection pools are built once.
#[cfg(target_os = "ios")]
#[derive(Clone, Copy)]
pub(crate) struct OutsideTransport(&'static warren_api::reqwest_transport::ReqwestTransport);

#[cfg(target_os = "ios")]
impl warren_api::transport::HttpTransport for OutsideTransport {
    fn execute(
        &self,
        request: warren_api::transport::HttpRequest,
    ) -> impl std::future::Future<
        Output = Result<warren_api::transport::HttpResponse, warren_api::transport::TransportError>,
    > + Send {
        self.0.execute(request)
    }
}

/// The process's [`OutsideTransport`].
#[cfg(target_os = "ios")]
pub(crate) fn transport() -> OutsideTransport {
    static TRANSPORT: std::sync::OnceLock<warren_api::reqwest_transport::ReqwestTransport> =
        std::sync::OnceLock::new();
    OutsideTransport(TRANSPORT.get_or_init(|| {
        warren_api::reqwest_transport::ReqwestTransport::try_with_address_book(std::sync::Arc::new(
            FrozenResolver,
        ))
        .expect("reqwest client builds with a working TLS backend")
    }))
}

/// Reads a null or valid null-terminated string.
///
/// # Safety
/// `ptr` is null or a valid null-terminated string.
#[cfg(target_os = "ios")]
unsafe fn read_c_str(ptr: *const std::ffi::c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller guarantees a valid null-terminated string.
    unsafe { std::ffi::CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

/// Looks the API host and `extra_hosts` (newline-separated, may be null) up
/// in both families and freezes the answers beside `baked_api` (the build's
/// API endpoints, `address:port` newline-separated, may be null) and the
/// proofs saved in `state_dir` (the App Group container, may be null). Called
/// by the packet tunnel provider right before it applies the tunnel's network
/// settings, on a thread that may block.
///
/// # Safety
/// `state_dir`, `extra_hosts` and `baked_api` are null or valid
/// null-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_outside_pin_before_tunnel(
    state_dir: *const std::ffi::c_char,
    extra_hosts: *const std::ffi::c_char,
    baked_api: *const std::ffi::c_char,
) {
    crate::ffi_guard((), || {
        #[cfg(target_os = "ios")]
        {
            // SAFETY: caller guarantees null or valid null-terminated strings.
            let (dir, extra, baked) = unsafe {
                (
                    read_c_str(state_dir),
                    read_c_str(extra_hosts),
                    read_c_str(baked_api),
                )
            };
            let dir = dir.map(std::path::PathBuf::from);
            let api = host_of(warren_product_env::API_URL);
            let mut hosts: Vec<String> = api.iter().cloned().collect();
            if let Some(extra) = extra {
                hosts.extend(extra.lines().filter_map(host_of));
            }
            let baked: Vec<(String, SocketAddr)> = api
                .iter()
                .flat_map(|api| {
                    baked
                        .iter()
                        .flat_map(|baked| baked.lines())
                        .filter_map(|line| line.trim().parse::<SocketAddr>().ok())
                        .map(|addr| (api.clone(), addr))
                })
                .collect();
            let lookup: Lookup = std::sync::Arc::new(system_lookup);
            let found = lookups_within(&hosts, LOOKUP_BOUND, &lookup);
            outside().pin_before_tunnel(
                &hosts,
                &baked,
                dir.as_deref(),
                now_unix(),
                |host, family| {
                    found
                        .get(&(host.to_owned(), family))
                        .cloned()
                        .ok_or_else(|| io::Error::other("no answer"))
                },
            );
        }
        #[cfg(not(target_os = "ios"))]
        {
            let _ = (state_dir, extra_hosts, baked_api);
        }
    });
}

/// A token that cancels [`warren_outside_get`] calls made with it. Free it
/// with [`warren_outside_cancel_free`] once no call uses it.
#[unsafe(no_mangle)]
pub extern "C" fn warren_outside_cancel_new() -> *mut WarrenOutsideCancel {
    crate::ffi_guard(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(WarrenOutsideCancel::new()))
    })
}

/// Cancels the calls made with `cancel`: they return at once, as failed.
///
/// # Safety
/// `cancel` is null or a live pointer from [`warren_outside_cancel_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_outside_cancel(cancel: *const WarrenOutsideCancel) {
    crate::ffi_guard((), || {
        // SAFETY: caller guarantees null or a live token.
        if let Some(cancel) = unsafe { cancel.as_ref() } {
            cancel.cancel();
        }
    });
}

/// Frees a token from [`warren_outside_cancel_new`].
///
/// # Safety
/// `cancel` is null or a pointer from [`warren_outside_cancel_new`], freed
/// once, with no call using it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_outside_cancel_free(cancel: *mut WarrenOutsideCancel) {
    crate::ffi_guard((), || {
        if !cancel.is_null() {
            // SAFETY: caller guarantees a pointer from Box::into_raw, freed once.
            drop(unsafe { Box::from_raw(cancel) });
        }
    });
}

/// GETs `url` on the transport of [`transport`] and returns the body,
/// `null` on a transport failure, a cancellation through `cancel` (may be
/// null) or a body that is not text; the HTTP status goes to `out_status` (0
/// on failure). Blocking. Free the result with [`warren_outside_get_free`].
///
/// # Safety
/// `url` is a valid null-terminated string; `cancel` is null or a live token
/// for the whole call; `out_status` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_outside_get(
    url: *const std::ffi::c_char,
    cancel: *const WarrenOutsideCancel,
    out_status: *mut i32,
) -> *mut std::ffi::c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        #[cfg(target_os = "ios")]
        let (status, body) = {
            // SAFETY: caller guarantees a valid null-terminated string and
            // null or a live token.
            let (url, cancel) = unsafe { (read_c_str(url), cancel.as_ref()) };
            let mut status = 0;
            let mut body = std::ptr::null_mut();
            if let (Some(url), Ok(runtime)) = (url, crate::warren_ios_runtime()) {
                use warren_api::transport::{HttpRequest, HttpTransport, Method};
                let request = HttpRequest {
                    method: Method::Get,
                    url,
                    headers: Vec::new(),
                    body: Vec::new(),
                    use_sni: true,
                };
                let transport = transport();
                let sent = transport.execute(request);
                let outcome = match cancel {
                    Some(cancel) => runtime.block_on(until_cancelled(sent, cancel)),
                    None => Some(runtime.block_on(sent)),
                };
                if let Some(Ok(response)) = outcome {
                    status = i32::from(response.status);
                    body = String::from_utf8(response.body)
                        .ok()
                        .and_then(|text| std::ffi::CString::new(text).ok())
                        .map_or(std::ptr::null_mut(), std::ffi::CString::into_raw);
                }
            }
            (status, body)
        };
        #[cfg(not(target_os = "ios"))]
        let (status, body) = {
            let _ = (url, cancel);
            (0, std::ptr::null_mut())
        };
        if !out_status.is_null() {
            // SAFETY: caller guarantees a writable i32.
            unsafe { *out_status = status };
        }
        body
    })
}

/// Frees a body returned by [`warren_outside_get`].
///
/// # Safety
/// `ptr` is null or a pointer returned by [`warren_outside_get`], freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_outside_get_free(ptr: *mut std::ffi::c_char) {
    crate::ffi_guard((), || {
        if !ptr.is_null() {
            // SAFETY: caller guarantees the pointer came from CString::into_raw.
            drop(unsafe { std::ffi::CString::from_raw(ptr) });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv6Addr;
    use std::sync::atomic::AtomicUsize;

    const API: &str = "api.example.test";
    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 24 * 3600;

    fn addr(last: u8) -> SocketAddr {
        SocketAddr::from(([192, 0, 2, last], 443))
    }

    fn addr6(last: u16) -> SocketAddr {
        SocketAddr::from((Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, last), 443))
    }

    fn hosts() -> Vec<String> {
        vec![API.to_owned()]
    }

    /// A lookup answering `v4` to A and `v6` to AAAA.
    fn answering(
        v4: Vec<SocketAddr>,
        v6: Vec<SocketAddr>,
    ) -> impl FnMut(&str, Family) -> io::Result<Vec<SocketAddr>> {
        move |_, family| match family {
            Family::V4 => Ok(v4.clone()),
            Family::V6 => Ok(v6.clone()),
        }
    }

    fn failing(_: &str, _: Family) -> io::Result<Vec<SocketAddr>> {
        Err(io::Error::other("no network yet"))
    }

    fn saved_text(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(ADDRESS_FILE)).unwrap_or_default()
    }

    /// A system resolver that counts its calls and answers `addr(99)`, the
    /// address a tunnel's resolver could have planted.
    struct System {
        calls: AtomicUsize,
    }

    impl System {
        fn new() -> Self {
            Self {
                calls: AtomicUsize::new(0),
            }
        }

        fn lookup(&self, _host: String) -> std::future::Ready<io::Result<Vec<SocketAddr>>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Ok(vec![addr(99)]))
        }
    }

    #[tokio::test]
    async fn a_lookup_while_the_tunnel_settings_apply_never_reaches_the_system_resolver() {
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(&hosts(), &[], None, NOW, answering(vec![addr(1)], vec![]));
        let system = System::new();

        let api = outside.resolve(API, |h| system.lookup(h)).await;
        let other = outside
            .resolve("elsewhere.example.test", |h| system.lookup(h))
            .await;

        assert_eq!(api.expect("pinned"), vec![addr(1)]);
        assert!(other.is_err(), "a host not resolved before is refused");
        assert_eq!(system.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn the_addresses_resolved_before_the_settings_are_the_ones_dialled() {
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(
            &hosts(),
            &[],
            None,
            NOW,
            answering(vec![addr(1), addr(2)], vec![]),
        );
        let system = System::new();

        assert_eq!(
            outside
                .resolve(API, |h| system.lookup(h))
                .await
                .expect("pinned"),
            vec![addr(1), addr(2)]
        );
    }

    #[tokio::test]
    async fn a_dead_address_is_not_replaced_while_the_settings_apply() {
        // The requests to it fail and fail again; nothing asks the system.
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(&hosts(), &[], None, NOW, answering(vec![addr(1)], vec![]));
        let system = System::new();

        for _ in 0..10 {
            outside.unreachable(API);
            assert_eq!(
                outside
                    .resolve(API, |h| system.lookup(h))
                    .await
                    .expect("pinned"),
                vec![addr(1)]
            );
        }

        assert_eq!(system.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_start_on_a_v4_only_path_still_freezes_the_aaaa() {
        // An address-configuration filter would drop the AAAA on a network
        // with no IPv6: both families are asked explicitly instead.
        let outside = OutsideAddresses::new();

        outside.pin_before_tunnel(
            &hosts(),
            &[],
            None,
            NOW,
            answering(vec![addr(1)], vec![addr6(1)]),
        );

        assert_eq!(outside.route(API), Route::Pinned(vec![addr(1), addr6(1)]));
    }

    #[test]
    fn only_an_address_a_handshake_proved_is_saved_with_its_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(
            &hosts(),
            &[],
            Some(dir.path()),
            NOW,
            answering(vec![addr(1), addr(2)], vec![]),
        );
        assert_eq!(saved_text(dir.path()), "");

        outside.reached(API, addr(2), NOW + 5);

        assert_eq!(
            saved_text(dir.path()),
            format!("{API} {} {}\n", addr(2), NOW + 5)
        );
    }

    #[test]
    fn a_proof_renewed_within_the_hour_is_not_written_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(
            &hosts(),
            &[],
            Some(dir.path()),
            NOW,
            answering(vec![addr(1)], vec![]),
        );
        outside.reached(API, addr(1), NOW);
        std::fs::write(dir.path().join(ADDRESS_FILE), "untouched").expect("write");

        outside.reached(API, addr(1), NOW + PROOF_REFRESH_SECS - 1);
        assert_eq!(saved_text(dir.path()), "untouched");

        outside.reached(API, addr(1), NOW + PROOF_REFRESH_SECS);
        assert_eq!(
            saved_text(dir.path()),
            format!("{API} {} {}\n", addr(1), NOW + PROOF_REFRESH_SECS)
        );
    }

    #[test]
    fn a_synthesized_address_is_never_saved() {
        let dir = tempfile::tempdir().expect("tempdir");
        let well_known =
            SocketAddr::from((Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0xc000, 0x201), 443));
        // A network-specific /96 prefix embedding the host's own A record.
        let embedding = SocketAddr::from((
            Ipv6Addr::new(0x2001, 0xdb8, 0x64, 0, 0, 0, 0xc000, 0x201),
            443,
        ));
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(
            &hosts(),
            &[],
            Some(dir.path()),
            NOW,
            answering(vec![addr(1)], vec![well_known, embedding, addr6(7)]),
        );

        outside.reached(API, well_known, NOW);
        outside.reached(API, embedding, NOW);
        outside.reached(API, addr6(7), NOW);

        assert_eq!(
            saved_text(dir.path()),
            format!("{API} {} {NOW}\n", addr6(7))
        );
    }

    #[test]
    fn a_start_whose_lookup_fails_uses_the_addresses_a_handshake_proved() {
        let dir = tempfile::tempdir().expect("tempdir");
        let earlier = OutsideAddresses::new();
        earlier.pin_before_tunnel(
            &hosts(),
            &[],
            Some(dir.path()),
            NOW,
            answering(vec![addr(1)], vec![]),
        );
        earlier.reached(API, addr(1), NOW);

        let later = OutsideAddresses::new();
        later.pin_before_tunnel(&hosts(), &[], Some(dir.path()), NOW + DAY, failing);

        assert_eq!(later.route(API), Route::Pinned(vec![addr(1)]));
    }

    #[test]
    fn a_proof_older_than_thirty_days_is_dropped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let earlier = OutsideAddresses::new();
        earlier.pin_before_tunnel(
            &hosts(),
            &[],
            Some(dir.path()),
            NOW,
            answering(vec![addr(1)], vec![]),
        );
        earlier.reached(API, addr(1), NOW);

        let later = OutsideAddresses::new();
        later.pin_before_tunnel(&hosts(), &[], Some(dir.path()), NOW + 30 * DAY, failing);

        assert_eq!(later.route(API), Route::Refused);
        assert_eq!(saved_text(dir.path()), "");
    }

    #[test]
    fn a_first_start_with_no_proof_and_a_failed_lookup_has_the_baked_address() {
        let outside = OutsideAddresses::new();

        outside.pin_before_tunnel(&hosts(), &[(API.to_owned(), addr(50))], None, NOW, failing);

        assert_eq!(outside.route(API), Route::Pinned(vec![addr(50)]));
    }

    #[test]
    fn a_looked_up_address_waits_behind_the_proven_and_baked_ones_until_they_fail() {
        let dir = tempfile::tempdir().expect("tempdir");
        let earlier = OutsideAddresses::new();
        earlier.pin_before_tunnel(
            &hosts(),
            &[],
            Some(dir.path()),
            NOW,
            answering(vec![addr(1)], vec![]),
        );
        earlier.reached(API, addr(1), NOW);
        // The next start's lookup is answered with an address nothing proved,
        // as a cache filled through an earlier tunnel's resolver could.
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(
            &hosts(),
            &[(API.to_owned(), addr(50))],
            Some(dir.path()),
            NOW + 1,
            answering(vec![addr(99)], vec![]),
        );
        assert_eq!(outside.route(API), Route::Pinned(vec![addr(1), addr(50)]));

        outside.unreachable(API);
        assert_eq!(
            outside.route(API),
            Route::Pinned(vec![addr(1), addr(50), addr(99)])
        );

        outside.reached(API, addr(99), NOW + 2);
        assert_eq!(
            outside.route(API),
            Route::Pinned(vec![addr(99), addr(1), addr(50)])
        );
    }

    #[test]
    fn on_a_v6_only_path_with_nothing_proven_the_baked_v6_address_opens_no_lookup() {
        let baked_v6 = SocketAddr::from((Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0x50), 443));
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(
            &hosts(),
            &[(API.to_owned(), addr(50)), (API.to_owned(), baked_v6)],
            None,
            NOW,
            answering(vec![], vec![addr6(99)]),
        );
        assert_eq!(outside.route(API), Route::Pinned(vec![addr(50), baked_v6]));

        // The IPv4 seed fails on this path and the IPv6 one answers: no
        // request found every vouched address dead.
        outside.reached(API, baked_v6, NOW);

        assert_eq!(outside.route(API), Route::Pinned(vec![baked_v6, addr(50)]));
    }

    #[test]
    fn a_resolver_that_hangs_holds_the_tunnel_start_no_longer_than_the_bound() {
        let bound = Duration::from_millis(200);
        let lookup: Lookup = std::sync::Arc::new(|_, _| {
            std::thread::sleep(Duration::from_secs(3));
            Ok(vec![addr(2)])
        });
        let started = std::time::Instant::now();

        let found = lookups_within(
            &[API.to_owned(), "itunes.example.test".to_owned()],
            bound,
            &lookup,
        );

        // Four lookups, run at once: one bound, not four.
        assert!(started.elapsed() < Duration::from_millis(600));
        assert!(found.is_empty());
    }

    #[test]
    fn every_lookup_that_answers_within_the_bound_is_kept() {
        let lookup: Lookup = std::sync::Arc::new(|_, family| match family {
            Family::V4 => Ok(vec![addr(1)]),
            Family::V6 => Ok(vec![addr6(1)]),
        });

        let found = lookups_within(&hosts(), Duration::from_secs(2), &lookup);

        assert_eq!(
            found.get(&(API.to_owned(), Family::V4)),
            Some(&vec![addr(1)])
        );
        assert_eq!(
            found.get(&(API.to_owned(), Family::V6)),
            Some(&vec![addr6(1)])
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_system_lookup_answers_only_the_family_asked() {
        for (family, v4) in [(Family::V4, true), (Family::V6, false)] {
            if let Ok(addrs) = system_lookup("localhost", family) {
                assert!(addrs.iter().all(|addr| addr.is_ipv4() == v4), "{family:?}");
            }
        }
        assert!(system_lookup("localhost", Family::V4).is_ok());
    }

    #[test]
    fn the_next_tunnel_start_resolves_again() {
        // Between two tunnels no tunnel settings apply: the start is the one
        // moment an API that moved is learned.
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(&hosts(), &[], None, NOW, answering(vec![addr(1)], vec![]));

        outside.pin_before_tunnel(&hosts(), &[], None, NOW, answering(vec![addr(2)], vec![]));

        assert_eq!(outside.route(API), Route::Pinned(vec![addr(2)]));
    }

    #[test]
    fn a_url_names_its_host() {
        assert_eq!(
            host_of("https://API.Example.test/v2/exits").as_deref(),
            Some("api.example.test")
        );
        assert_eq!(
            host_of("https://api.example.test:8443").as_deref(),
            Some("api.example.test")
        );
        assert_eq!(
            host_of("https://itunes.apple.com/lookup?bundleId=x").as_deref(),
            Some("itunes.apple.com")
        );
        assert_eq!(host_of("https:///path"), None);
    }

    #[tokio::test]
    async fn a_process_that_never_starts_a_tunnel_resolves_as_usual() {
        let outside = OutsideAddresses::new();
        let system = System::new();

        let resolved = outside.resolve(API, |h| system.lookup(h)).await;

        assert_eq!(resolved.expect("system"), vec![addr(99)]);
        assert_eq!(system.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_request_cancelled_while_on_the_network_returns_at_once() {
        let cancel = std::sync::Arc::new(WarrenOutsideCancel::new());
        let canceller = std::sync::Arc::clone(&cancel);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            canceller.cancel();
        });

        let out = tokio::time::timeout(
            Duration::from_secs(1),
            until_cancelled(std::future::pending::<()>(), &cancel),
        )
        .await;

        assert_eq!(out, Ok(None));
    }

    #[tokio::test]
    async fn a_request_started_after_its_cancel_returns_at_once() {
        let cancel = WarrenOutsideCancel::new();
        cancel.cancel();

        let out = tokio::time::timeout(
            Duration::from_secs(1),
            until_cancelled(std::future::pending::<()>(), &cancel),
        )
        .await;

        assert_eq!(out, Ok(None));
        assert_eq!(
            until_cancelled(std::future::ready(1), &WarrenOutsideCancel::new()).await,
            Some(1)
        );
    }

    /// Every request this crate sends leaves through [`transport`]: no other
    /// HTTP client is built here, except the forum's, which only the app
    /// calls (the extension's sources are checked for that on the Swift side).
    #[test]
    fn no_request_of_this_crate_builds_its_own_client() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut builders = Vec::new();
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("src") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") {
                    continue;
                }
                let name = path
                    .strip_prefix(&src)
                    .expect("under src")
                    .to_string_lossy()
                    .into_owned();
                if name == "warren_outside_tunnel.rs" || name == "warren_forum_ffi.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("source");
                for needle in [
                    "ReqwestTransport::new",
                    "ReqwestTransport::try_new",
                    "ReqwestTransport::default",
                    "ReqwestTransport::try_with_resolver",
                    "reqwest::Client::new",
                    "reqwest::Client::builder",
                    "ClientBuilder::new",
                ] {
                    if text.contains(needle) {
                        builders.push(format!("{name}: {needle}"));
                    }
                }
            }
        }

        assert_eq!(builders, Vec::<String>::new());
    }
}
