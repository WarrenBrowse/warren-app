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
//! that could have been resolved through the tunnel.
//!
//! The extension resolves its hosts once, right before it applies the
//! tunnel's network settings, when no tunnel resolver exists: the desktop
//! daemon resolves its API address the same way, at start, before any tunnel.
//! From then on the addresses are frozen: a host is answered from them, a host
//! that was not resolved then is refused, and the system resolver is never
//! asked again in this process until the next tunnel start, which is again
//! before any tunnel settings apply. The addresses are kept in the App Group so
//! a start whose lookup fails still has the last ones. A process that never
//! starts a tunnel (the app) is never frozen and resolves as usual.
//!
//! Cost: an API that moves while a tunnel runs is unreachable from the
//! extension until the provider starts again (the user disconnects and
//! connects, or the system stops it and an on-demand rule starts it); a
//! reconnect inside the running provider resolves nothing. Its requests fail,
//! the token stock and the reads of the exit list with them, but none of them
//! is answered through the tunnel's resolver. A network change keeps the
//! addresses: the host's addresses of both families are kept, and the client
//! tries each.

use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Mutex;

/// The App Group file holding the hosts' addresses, one `host address` line
/// each.
pub const ADDRESS_FILE: &str = "warren-outside-addresses";

/// How long a tunnel start waits for one host's lookup before it keeps the
/// persisted addresses. A working resolver answers in well under a second.
#[cfg(target_os = "ios")]
const LOOKUP_BOUND: std::time::Duration = std::time::Duration::from_secs(3);

/// How a lookup made by this process is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// No tunnel settings apply: the system resolver.
    System,
    /// The addresses frozen before the tunnel's settings applied.
    Pinned(Vec<SocketAddr>),
    /// A host that was not resolved before the settings applied: no address.
    Refused,
}

#[derive(Default)]
struct State {
    addresses: BTreeMap<String, Vec<SocketAddr>>,
    frozen: bool,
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

    /// Resolves `hosts` with `lookup`, right before the tunnel's network
    /// settings are applied, and freezes the answers. A host whose lookup
    /// fails keeps the addresses persisted in `dir` by an earlier start, or
    /// the ones this process already holds.
    pub fn pin_before_tunnel(
        &self,
        hosts: &[String],
        dir: Option<&Path>,
        mut lookup: impl FnMut(&str) -> io::Result<Vec<SocketAddr>>,
    ) {
        let persisted = dir.map(read_persisted).unwrap_or_default();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for host in hosts {
            let host = host.to_ascii_lowercase();
            let resolved = lookup(&host).ok().filter(|addrs| !addrs.is_empty());
            let addrs = resolved
                .or_else(|| persisted.get(&host).cloned())
                .or_else(|| state.addresses.get(&host).cloned());
            if let Some(addrs) = addrs {
                state.addresses.insert(host, addrs);
            }
        }
        state.frozen = true;
        if let Some(dir) = dir {
            write_persisted(dir, &state.addresses);
        }
    }

    /// How a lookup of `host` is answered now.
    pub fn route(&self, host: &str) -> Route {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.frozen {
            return Route::System;
        }
        match state.addresses.get(&host.to_ascii_lowercase()) {
            Some(addrs) if !addrs.is_empty() => Route::Pinned(addrs.clone()),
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

/// `lookup(host)`, given up after `bound`: a network resolver that does not
/// answer holds the tunnel start no longer than that, and the start keeps the
/// persisted addresses. The lookup left running ends on its own.
pub fn within(
    bound: std::time::Duration,
    host: &str,
    lookup: impl FnOnce(&str) -> io::Result<Vec<SocketAddr>> + Send + 'static,
) -> io::Result<Vec<SocketAddr>> {
    let (answer, answered) = std::sync::mpsc::sync_channel(1);
    let host = host.to_owned();
    std::thread::Builder::new()
        .name("warren-outside-lookup".into())
        .spawn(move || {
            let _ = answer.send(lookup(&host));
        })?;
    answered
        .recv_timeout(bound)
        .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "lookup timed out")))
}

fn read_persisted(dir: &Path) -> BTreeMap<String, Vec<SocketAddr>> {
    let mut persisted: BTreeMap<String, Vec<SocketAddr>> = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(dir.join(ADDRESS_FILE)) else {
        return persisted;
    };
    for line in text.lines() {
        if let Some((host, addr)) = line.split_once(' ')
            && let Ok(addr) = addr.trim().parse::<SocketAddr>()
        {
            persisted.entry(host.to_owned()).or_default().push(addr);
        }
    }
    persisted
}

fn write_persisted(dir: &Path, addresses: &BTreeMap<String, Vec<SocketAddr>>) {
    let mut text = String::new();
    for (host, addrs) in addresses {
        for addr in addrs {
            text.push_str(&format!("{host} {addr}\n"));
        }
    }
    let path = dir.join(ADDRESS_FILE);
    let staged = dir.join(format!("{ADDRESS_FILE}.staged"));
    if std::fs::write(&staged, text).is_ok() && std::fs::rename(&staged, &path).is_err() {
        let _ = std::fs::remove_file(&staged);
    }
}

/// The addresses of this process.
#[cfg(target_os = "ios")]
fn outside() -> &'static OutsideAddresses {
    static OUTSIDE: std::sync::OnceLock<OutsideAddresses> = std::sync::OnceLock::new();
    OUTSIDE.get_or_init(OutsideAddresses::new)
}

/// reqwest's resolver for every request of this crate: the frozen addresses
/// once a tunnel's settings apply, the system resolver before.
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

/// The transport of every API request this crate sends: the SDK's, asking
/// [`FrozenResolver`] for its addresses.
#[cfg(target_os = "ios")]
pub(crate) fn transport() -> warren_api::reqwest_transport::ReqwestTransport {
    warren_api::reqwest_transport::ReqwestTransport::try_with_resolver(std::sync::Arc::new(
        FrozenResolver,
    ))
    .expect("reqwest client builds with a working TLS backend")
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

/// Resolves the API host and `extra_hosts` (newline-separated, may be null)
/// on the system resolver and freezes the answers, keeping them in
/// `state_dir` (the App Group container, may be null). Called by the packet
/// tunnel provider right before it applies the tunnel's network settings, on
/// a thread that may block.
///
/// # Safety
/// `state_dir` and `extra_hosts` are null or valid null-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_outside_pin_before_tunnel(
    state_dir: *const std::ffi::c_char,
    extra_hosts: *const std::ffi::c_char,
) {
    crate::ffi_guard((), || {
        #[cfg(target_os = "ios")]
        {
            // SAFETY: caller guarantees null or valid null-terminated strings.
            let (dir, extra) = unsafe { (read_c_str(state_dir), read_c_str(extra_hosts)) };
            let dir = dir.map(std::path::PathBuf::from);
            let mut hosts: Vec<String> = host_of(warren_product_env::API_URL).into_iter().collect();
            if let Some(extra) = extra {
                hosts.extend(extra.lines().filter_map(host_of));
            }
            outside().pin_before_tunnel(&hosts, dir.as_deref(), |host| {
                within(LOOKUP_BOUND, host, |host| {
                    use std::net::ToSocketAddrs;
                    (host, 443).to_socket_addrs().map(Iterator::collect)
                })
            });
        }
        #[cfg(not(target_os = "ios"))]
        {
            let _ = (state_dir, extra_hosts);
        }
    });
}

/// GETs `url` on the transport of [`transport`] and returns the body,
/// `null` on a transport failure or a body that is not text; the HTTP status
/// goes to `out_status` (0 on failure). Blocking. Free the result with
/// [`warren_outside_get_free`].
///
/// # Safety
/// `url` is a valid null-terminated string; `out_status` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_outside_get(
    url: *const std::ffi::c_char,
    out_status: *mut i32,
) -> *mut std::ffi::c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        #[cfg(target_os = "ios")]
        let (status, body) = {
            // SAFETY: caller guarantees a valid null-terminated string.
            let url = unsafe { read_c_str(url) };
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
                if let Ok(response) = runtime.block_on(transport().execute(request)) {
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
            let _ = url;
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    const API: &str = "api.example.test";

    fn addr(last: u8) -> SocketAddr {
        SocketAddr::from(([192, 0, 2, last], 443))
    }

    fn hosts() -> Vec<String> {
        vec![API.to_owned()]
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
        outside.pin_before_tunnel(&hosts(), None, |_| Ok(vec![addr(1)]));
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
        outside.pin_before_tunnel(&hosts(), None, |_| Ok(vec![addr(1), addr(2)]));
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
        outside.pin_before_tunnel(&hosts(), None, |_| Ok(vec![addr(1)]));
        let system = System::new();

        for _ in 0..10 {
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
    fn a_start_whose_lookup_fails_uses_the_addresses_an_earlier_start_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        OutsideAddresses::new()
            .pin_before_tunnel(&hosts(), Some(dir.path()), |_| Ok(vec![addr(1)]));

        let later = OutsideAddresses::new();
        later.pin_before_tunnel(&hosts(), Some(dir.path()), |_| {
            Err(io::Error::other("no network yet"))
        });

        assert_eq!(later.route(API), Route::Pinned(vec![addr(1)]));
    }

    #[test]
    fn a_resolver_that_hangs_holds_the_tunnel_start_no_longer_than_the_bound() {
        let dir = tempfile::tempdir().expect("tempdir");
        OutsideAddresses::new()
            .pin_before_tunnel(&hosts(), Some(dir.path()), |_| Ok(vec![addr(1)]));
        let bound = std::time::Duration::from_millis(100);
        let started = std::time::Instant::now();

        let later = OutsideAddresses::new();
        later.pin_before_tunnel(&hosts(), Some(dir.path()), |host| {
            within(bound, host, |_| {
                std::thread::sleep(std::time::Duration::from_secs(3));
                Ok(vec![addr(2)])
            })
        });

        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(later.route(API), Route::Pinned(vec![addr(1)]));
    }

    #[test]
    fn the_next_tunnel_start_resolves_again() {
        // Between two tunnels no tunnel settings apply: the start is the one
        // moment an API that moved is learned.
        let outside = OutsideAddresses::new();
        outside.pin_before_tunnel(&hosts(), None, |_| Ok(vec![addr(1)]));

        outside.pin_before_tunnel(&hosts(), None, |_| Ok(vec![addr(2)]));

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
}
