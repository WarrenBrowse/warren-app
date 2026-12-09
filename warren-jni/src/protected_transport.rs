//! VpnService-protected HTTP transport for the v7 token mint.
//!
//! On Android every socket the app opens is subject to the VPN routes the
//! VpnService installed, so a mint request issued while the tunnel is coming
//! up gets routed into the not-yet-passing TUN and black-holes: the
//! connect-time immediate mint tick always lost that race and the first
//! session per process was v6. `VpnService.protect` is the platform fix, and
//! the engine already applies it to the Quinn and multihop sockets it binds
//! itself ([`warrenguard_transport::socket_protect`]); reqwest exposes no
//! pre-connect fd seam, so the mint client cannot. This transport creates its
//! own TCP socket, runs the process-wide protector on the fd BEFORE connect
//! (fail-closed: a refused protect never egresses), then speaks HTTP/1.1 over
//! rustls, mirroring the desktop daemon whose API traffic is likewise
//! excluded from its own tunnel.
//!
//! Trust model and behavior match the SDK's reqwest transport: webpki roots,
//! standard certificate verification even with SNI disabled (the
//! [`HttpRequest::use_sni`] anti-censorship fallback), 5 s connect / 15 s
//! total timeouts, and address-free error strings (no-log discipline). The
//! host name is still resolved by the system resolver, which the protector
//! cannot cover. Once the Android service registers its physical resolver,
//! the host is resolved on the physical network under every tunnel instead
//! ([`PhysicalResolver`]): a protected socket never dials an address a lookup
//! answered through a tunnel, where the exit's resolver could have chosen it.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::os::raw::c_int;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpSocket;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls;
use warren_api::transport::{HttpRequest, HttpResponse, HttpTransport, Method, TransportError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(15);

/// Protects a raw socket fd (routes it onto the physical network). `c_int`
/// rather than `RawFd` so the crate still compiles on non-unix hosts.
type ProtectFn = Arc<dyn Fn(c_int) -> bool + Send + Sync>;

/// Whether a socket may connect now, asked just before each connect.
pub(crate) type ConnectGate = Arc<dyn Fn() -> bool + Send + Sync>;

/// The [`TransportError::Connect`] message of a request whose gate refused
/// the connect: nothing was dialled, so its addresses were not tried. The
/// SDK's transport error carries a message, so this one constant is what
/// the transport matches on.
const GATE_REFUSED: &str = "connect not allowed now";

pub(crate) struct ProtectedTransport {
    tls: Arc<rustls::ClientConfig>,
    tls_no_sni: Arc<rustls::ClientConfig>,
    protect: ProtectFn,
    /// Where the host resolutions this transport reuses are kept: the
    /// process's ([`mint_resolutions`]) in production, so the host is resolved
    /// on the physical network once the service registers its resolver.
    resolutions: Arc<ResolveCache>,
    /// Asked before each connect; a refusal fails the request unsent.
    may_connect: Option<ConnectGate>,
}

/// How long a protected transport reuses a host's resolution.
pub(crate) const RESOLVED_FOR: Duration = Duration::from_secs(300);

/// Requests in a row in which none of a resolution's addresses connected,
/// after which the resolution is dropped and the next request resolves again.
pub(crate) const DROP_AFTER_FAILED: u8 = 3;

/// Resolves a host on the physical network under every tunnel, never through
/// one: the Android service's `ConnectivityManager`, across JNI. While this
/// app's VPN is up the system resolver answers it through that VPN (the
/// exit's resolver, or a custom DNS sent through the exit), so an address it
/// gives could be the exit's choice; a protected socket, which leaves from
/// the phone's real address, must never dial one.
pub(crate) struct PhysicalResolver {
    /// The physical network protected sockets leave on now, by its handle;
    /// `None` when there is none.
    pub network: Arc<dyn Fn() -> Option<i64> + Send + Sync>,
    /// A host resolved on the physical network of that handle; `None` when
    /// it answered nothing.
    pub lookup: PhysicalLookup,
}

/// `host` resolved on the physical network of a handle ([`PhysicalResolver`]).
pub(crate) type PhysicalLookup = Arc<dyn Fn(i64, &str) -> Option<Vec<IpAddr>> + Send + Sync>;

/// Host resolutions kept for [`RESOLVED_FOR`], per physical network, and
/// dropped after [`DROP_AFTER_FAILED`] requests in a row that connected to
/// none of their addresses. A mint round makes several requests while a
/// tunnel connects; resolved once, the host is not looked up again for each.
#[derive(Default)]
pub(crate) struct ResolveCache {
    /// Set once the service registered it: from then on every lookup runs on
    /// the physical network. Before it, no Warren interface exists in this
    /// process, so the system resolver answers from the physical network.
    physical: parking_lot::RwLock<Option<Arc<PhysicalResolver>>>,
    /// Set once the service asked for its resolver to be registered: from
    /// then on an interface of this app may exist, and the system resolver
    /// would answer through it, so a lookup with no physical resolver (its
    /// registration failed) fails closed rather than fall back to it.
    physical_required: std::sync::atomic::AtomicBool,
    entries: parking_lot::Mutex<HashMap<ResolveKey, Resolved>>,
}

/// The physical network a resolution was made on (`None`: by the system
/// resolver, before any physical resolver was registered), the host and the
/// port.
pub(crate) type ResolveKey = (Option<i64>, String, u16);

/// When a host was resolved, to what, and how many requests in a row since
/// connected to none of it.
struct Resolved {
    at: tokio::time::Instant,
    addrs: Vec<SocketAddr>,
    failed: u8,
}

impl ResolveCache {
    /// A lookup with no physical resolver fails from now on.
    pub(crate) fn require_physical(&self) {
        self.physical_required
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Every lookup from now on runs on the physical network ([`PhysicalResolver`]).
    pub(crate) fn set_physical(&self, resolver: PhysicalResolver) {
        *self.physical.write() = Some(Arc::new(resolver));
    }

    /// The addresses of `host` on `network`: those resolved there less than
    /// [`RESOLVED_FOR`] ago, else `lookup`'s, kept when it names any.
    ///
    /// # Errors
    ///
    /// `lookup`'s failure, which is not kept.
    pub(crate) async fn resolve<F, Fut>(
        &self,
        network: Option<i64>,
        host: &str,
        port: u16,
        lookup: F,
    ) -> std::io::Result<Vec<SocketAddr>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = std::io::Result<Vec<SocketAddr>>>,
    {
        let key = (network, host.to_owned(), port);
        if let Some(entry) = self.entries.lock().get(&key)
            && entry.at.elapsed() < RESOLVED_FOR
        {
            return Ok(entry.addrs.clone());
        }
        let addrs = lookup().await?;
        if !addrs.is_empty() {
            self.entries.lock().insert(
                key,
                Resolved {
                    at: tokio::time::Instant::now(),
                    addrs: addrs.clone(),
                    failed: 0,
                },
            );
        }
        Ok(addrs)
    }

    /// The addresses a protected socket may dial for `host`, with the key
    /// they are kept under: resolved on the physical network once a physical
    /// resolver is registered, by the system resolver before.
    ///
    /// # Errors
    ///
    /// No physical network, or a lookup that answered nothing.
    pub(crate) async fn resolve_protected(
        &self,
        host: &str,
        port: u16,
    ) -> std::io::Result<(ResolveKey, Vec<SocketAddr>)> {
        let physical = self.physical.read().clone();
        let Some(physical) = physical else {
            if self
                .physical_required
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err(std::io::Error::other("no physical resolver registered"));
            }
            let addrs = self
                .resolve(None, host, port, || system_lookup(host, port))
                .await?;
            return Ok(((None, host.to_owned(), port), addrs));
        };
        let network =
            (physical.network)().ok_or_else(|| std::io::Error::other("no physical network"))?;
        let addrs = self
            .resolve(Some(network), host, port, || {
                let owned = host.to_owned();
                async move {
                    let answer =
                        tokio::task::spawn_blocking(move || (physical.lookup)(network, &owned))
                            .await
                            .map_err(std::io::Error::other)?;
                    let ips = answer.unwrap_or_default();
                    if ips.is_empty() {
                        return Err(std::io::Error::other("no answer on the physical network"));
                    }
                    Ok(ips
                        .into_iter()
                        .map(|ip| SocketAddr::new(ip, port))
                        .collect())
                }
            })
            .await?;
        Ok(((Some(network), host.to_owned(), port), addrs))
    }

    /// A request connected to one of the addresses kept under `key`.
    pub(crate) fn connected(&self, key: &ResolveKey) {
        if let Some(entry) = self.entries.lock().get_mut(key) {
            entry.failed = 0;
        }
    }

    /// A request connected to none of the addresses kept under `key`: the
    /// [`DROP_AFTER_FAILED`]th in a row drops them, so the next request
    /// resolves again (a dead or moved address is not dialled for ever).
    pub(crate) fn failed(&self, key: &ResolveKey) {
        let mut entries = self.entries.lock();
        let drop = entries.get_mut(key).is_some_and(|entry| {
            entry.failed = entry.failed.saturating_add(1);
            entry.failed >= DROP_AFTER_FAILED
        });
        if drop {
            entries.remove(key);
        }
    }

    /// Resolves the host of `url` for the requests that follow, a failure
    /// included (they will ask again).
    pub(crate) async fn prime(&self, url: &str) {
        let Some(url) = parse_url(url) else {
            return;
        };
        let _ = self.resolve_protected(&url.host, url.port).await;
    }
}

/// The resolutions every protected transport of the process shares, primed
/// before each tunnel's TUN is established.
pub(crate) fn mint_resolutions() -> Arc<ResolveCache> {
    static RESOLUTIONS: OnceLock<Arc<ResolveCache>> = OnceLock::new();
    Arc::clone(RESOLUTIONS.get_or_init(Arc::default))
}

/// Registers the service's physical resolver for every protected transport
/// of the process ([`PhysicalResolver`]).
#[cfg_attr(
    not(all(target_os = "android", feature = "tunnel")),
    expect(dead_code, reason = "only the Android connect registers it")
)]
pub(crate) fn set_physical_resolver(resolver: PhysicalResolver) {
    mint_resolutions().set_physical(resolver);
}

/// The service is registering its resolver: from now on no protected request
/// resolves through the system resolver, whether the registration succeeds or
/// not ([`ResolveCache::require_physical`]).
#[cfg_attr(
    not(all(target_os = "android", feature = "tunnel")),
    expect(dead_code, reason = "only the Android service registration calls it")
)]
pub(crate) fn require_physical_resolver() {
    mint_resolutions().require_physical();
}

async fn system_lookup(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    Ok(tokio::net::lookup_host((host, port)).await?.collect())
}

impl ProtectedTransport {
    /// The production transport, and the only constructor outside the tests:
    /// the engine's process-wide protector on Android (a no-op until the JNI
    /// bridge registers it), a pass-through elsewhere, and the process's
    /// resolutions ([`mint_resolutions`]). Every request that rides it (the
    /// mints, the forum, the incident reports, the list reads of an outage)
    /// resolves its host on the physical network once the service registers
    /// its resolver; a transport built without them would ask the system
    /// resolver, which answers through the tunnel. On the local network such a
    /// request is a DNS query for the API host on the physical network (it says
    /// no more than the QUIC to the relays) and a TCP connection from the
    /// device's address to the API's on 443.
    #[cfg_attr(
        not(any(test, all(target_os = "android", feature = "tunnel"))),
        expect(dead_code, reason = "only the Android build constructs it")
    )]
    pub(crate) fn new() -> Self {
        #[cfg(all(target_os = "android", feature = "tunnel"))]
        let protect: ProtectFn = Arc::new(warrenguard_transport::socket_protect::protect);
        #[cfg(not(all(target_os = "android", feature = "tunnel")))]
        let protect: ProtectFn = Arc::new(|_| true);
        Self::with_parts(protect, mint_resolutions())
    }

    /// The transport of the requests made while no tunnel may carry them:
    /// [`Self::new`], connecting only while `status` (the session status the
    /// engine publishes) says no tunnel carries traffic
    /// ([`crate::list_reads::status_carries_traffic`]), asked just before each
    /// connect, so a read started as a tunnel came up is not sent beside it.
    #[cfg_attr(
        not(any(test, all(target_os = "android", feature = "tunnel"))),
        expect(dead_code, reason = "only the Android build constructs it")
    )]
    pub(crate) fn outside_tunnel(status: &'static crate::status_watch::StatusCell) -> Self {
        Self::new().with_connect_gate(Arc::new(|| {
            !crate::list_reads::status_carries_traffic(status.load())
        }))
    }

    fn with_parts(protect: ProtectFn, resolutions: Arc<ResolveCache>) -> Self {
        let (tls, tls_no_sni) = tls_configs();
        Self {
            tls,
            tls_no_sni,
            protect,
            resolutions,
            may_connect: None,
        }
    }

    /// A transport protecting through `protect`, with resolutions of its own
    /// and no physical resolver: the system resolver answers.
    #[cfg(test)]
    pub(crate) fn with_protect(protect: ProtectFn) -> Self {
        Self::with_parts(protect, Arc::default())
    }

    /// Reuses and keeps host resolutions in `cache`.
    #[cfg(test)]
    pub(crate) fn with_resolve_cache(mut self, cache: Arc<ResolveCache>) -> Self {
        self.resolutions = cache;
        self
    }

    /// Asks `gate` just before each connect, and fails the request unsent
    /// when it refuses.
    pub(crate) fn with_connect_gate(mut self, gate: ConnectGate) -> Self {
        self.may_connect = Some(gate);
        self
    }

    async fn execute_inner(
        &self,
        request: HttpRequest,
    ) -> Result<(HttpResponse, ResponseMeta), TransportError> {
        let url = parse_url(&request.url)
            .ok_or_else(|| TransportError::Io("unsupported request url".to_owned()))?;

        // A resolver failure is connect-class: it is exactly what censorship
        // of the primary host looks like, so it must drive the host fallback.
        let resolved = self
            .resolutions
            .resolve_protected(&url.host, url.port)
            .await;
        let (key, addrs) = resolved.map_err(|_| {
            // The device check reads this line: the API host did not resolve
            // on the physical network.
            log::warn!("protected request: the API host did not resolve on the physical network");
            TransportError::Connect("resolve failed".to_owned())
        })?;

        // The failure kept is the most specific one across the candidate
        // addresses, named by class only (the report probes read it; no
        // address ever rides along).
        let mut stream = None;
        let mut failure = TransportError::Connect("connection failed".to_owned());
        for addr in addrs {
            let attempt =
                match tokio::time::timeout(CONNECT_TIMEOUT, self.connect_protected(addr)).await {
                    Ok(Ok(s)) => {
                        stream = Some(s);
                        break;
                    }
                    Ok(Err(err)) => err,
                    Err(_) => TransportError::Connect("connect timed out".to_owned()),
                };
            failure = more_specific(failure, attempt);
        }
        let gated = matches!(&failure, TransportError::Connect(m) if m == GATE_REFUSED);
        let Some(stream) = stream else {
            // Nothing was dialled when the gate refused: the addresses were
            // not tried.
            if !gated {
                self.resolutions.failed(&key);
            }
            return Err(failure);
        };

        if url.tls {
            let config = if request.use_sni {
                self.tls.clone()
            } else {
                self.tls_no_sni.clone()
            };
            // Verification is against the requested host either way; only the
            // SNI extension on the wire differs (anti-censorship fallback).
            let server_name = rustls::pki_types::ServerName::try_from(url.host.clone())
                .map_err(|_| TransportError::Io("invalid host name".to_owned()))?;
            // A handshake that fails is a request that reached no API: it
            // counts toward dropping the address like a refused connect (a
            // reused address now answered by another service, or a middlebox
            // in front of it).
            let Ok(tls_stream) = TlsConnector::from(config)
                .connect(server_name, stream)
                .await
            else {
                self.resolutions.failed(&key);
                return Err(TransportError::Connect("tls handshake failed".to_owned()));
            };
            self.resolutions.connected(&key);
            h1_roundtrip(tls_stream, &url, request).await
        } else {
            self.resolutions.connected(&key);
            h1_roundtrip(stream, &url, request).await
        }
    }

    /// Binds a socket, protects its fd, then connects: the order the engine's
    /// own tunnel sockets use, and the whole point of this transport.
    async fn connect_protected(
        &self,
        addr: SocketAddr,
    ) -> Result<tokio::net::TcpStream, TransportError> {
        let socket = match addr {
            SocketAddr::V4(_) => TcpSocket::new_v4(),
            SocketAddr::V6(_) => TcpSocket::new_v6(),
        }
        .map_err(|_| TransportError::Io("socket creation failed".to_owned()))?;
        #[cfg(unix)]
        let protected = {
            use std::os::fd::AsRawFd;
            (self.protect)(socket.as_raw_fd())
        };
        #[cfg(not(unix))]
        let protected = true;
        if !protected {
            // Fail closed: an unprotected socket would loop into the TUN (or
            // leak around it); never egress on one.
            return Err(TransportError::Connect("socket protect refused".to_owned()));
        }
        if self.may_connect.as_ref().is_some_and(|gate| !gate()) {
            log::info!("outside request: a tunnel is up, not connecting beside it");
            return Err(TransportError::Connect(GATE_REFUSED.to_owned()));
        }
        socket
            .connect(addr)
            .await
            .map_err(|err| TransportError::Connect(connect_class(&err).to_owned()))
    }
}

/// Of two candidate addresses' failures, the one that says more about the
/// host. A refusal, a TLS failure or a refused protect proves the path was
/// there; a connect timeout, that a route exists; `network unreachable` only
/// that this address family has no route, the usual dual-stack noise when
/// the AAAA record is tried on a v4-only network. Keeping the last failure
/// let that noise overwrite a refusal in the very fact the probes report.
/// A connect the gate refused ranks with them: it says why nothing was sent.
/// Ties keep the earlier one.
fn more_specific(current: TransportError, next: TransportError) -> TransportError {
    fn rank(err: &TransportError) -> u8 {
        match err {
            TransportError::Connect(msg) => match msg.as_str() {
                "connection refused"
                | "tls handshake failed"
                | "socket protect refused"
                | GATE_REFUSED => 0,
                "connect timed out" => 1,
                "network unreachable" => 2,
                _ => 3,
            },
            _ => 3,
        }
    }
    if rank(&next) < rank(&current) {
        next
    } else {
        current
    }
}

/// The class of a failed TCP connect, from the io error kind alone: a fixed
/// phrase per kind, never the address or the OS text.
fn connect_class(err: &std::io::Error) -> &'static str {
    use std::io::ErrorKind;
    match err.kind() {
        ErrorKind::ConnectionRefused => "connection refused",
        ErrorKind::TimedOut => "connect timed out",
        ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => "network unreachable",
        _ => "connection failed",
    }
}

impl HttpTransport for ProtectedTransport {
    async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        self.execute_dated(request)
            .await
            .map(|(response, _)| response)
    }
}

impl ProtectedTransport {
    /// [`HttpTransport::execute`] that also hands back the response's `Date`
    /// header, the trusted clock the forum flows correct a skewed device
    /// against, for the callers that read it outside an SDK client.
    pub(crate) async fn execute_dated(
        &self,
        request: HttpRequest,
    ) -> Result<(HttpResponse, Option<String>), TransportError> {
        self.execute_dated_within(request, TOTAL_TIMEOUT).await
    }

    /// [`Self::execute_dated`] under a caller-chosen total deadline. The
    /// default 15 s is the mint's, sized for a request of a few hundred
    /// bytes; it also covers the body upload, so a report carrying
    /// megabytes of logs on a slow uplink died in it as a generic transport
    /// failure after the data was spent. The report path sizes its own bound
    /// to the body it sends.
    pub(crate) async fn execute_dated_within(
        &self,
        request: HttpRequest,
        total: Duration,
    ) -> Result<(HttpResponse, Option<String>), TransportError> {
        self.execute_within(request, total)
            .await
            .map(|(response, meta)| (response, meta.date))
    }

    /// One ETag conditional GET: `If-None-Match` is sent when a validator is
    /// known, so an unchanged artifact costs one header round trip instead of
    /// a body plus a signature check, and the response's own validator comes
    /// back for the next call. A `304` is a response like any other status.
    pub(crate) async fn execute_conditional(
        &self,
        mut request: HttpRequest,
        etag: Option<&str>,
    ) -> Result<(HttpResponse, Option<String>), TransportError> {
        if let Some(tag) = etag {
            request
                .headers
                .push(("If-None-Match".to_owned(), tag.to_owned()));
        }
        self.execute_within(request, TOTAL_TIMEOUT)
            .await
            .map(|(response, meta)| (response, meta.etag))
    }

    async fn execute_within(
        &self,
        request: HttpRequest,
        total: Duration,
    ) -> Result<(HttpResponse, ResponseMeta), TransportError> {
        tokio::time::timeout(total, self.execute_inner(request))
            .await
            .map_err(|_| TransportError::Io("request timed out".to_owned()))?
    }
}

/// The two response headers the forum flows read: `Date`, the trusted clock a
/// skewed device is corrected against (also carried on the SDK response), and
/// `ETag`, the validator of the next conditional GET, read here where the
/// HTTP/1.1 exchange is visible.
pub(crate) struct ResponseMeta {
    pub(crate) date: Option<String>,
    pub(crate) etag: Option<String>,
}

/// The two TLS configurations (SNI on, SNI off), built once per process.
/// Each one parses the whole webpki root store, and a transport is built per
/// forum request (login preflight, signed POST, report upload, mint tick), so
/// building them per transport spent milliseconds of CPU on every call for a
/// value that never changes.
fn tls_configs() -> (Arc<rustls::ClientConfig>, Arc<rustls::ClientConfig>) {
    static CONFIGS: OnceLock<(Arc<rustls::ClientConfig>, Arc<rustls::ClientConfig>)> =
        OnceLock::new();
    CONFIGS
        .get_or_init(|| (Arc::new(tls_config(true)), Arc::new(tls_config(false))))
        .clone()
}

/// The engine's config for a server Warren runs: the post-quantum hybrid then
/// `X25519`, TLS 1.3, no session resumption, HTTP/1.1.
fn tls_config(sni: bool) -> rustls::ClientConfig {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut config = warrenguard_tls::https_client_config(roots, &[b"http/1.1"])
        .expect("the engine's HTTPS config builds from a fixed provider");
    config.enable_sni = sni;
    config
}

struct ParsedUrl {
    tls: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

/// Minimal `http(s)://host[:port][/path]` splitter; API hosts are always DNS
/// names (never bracketed IPv6 literals), matching the SDK's own fallback
/// host handling.
fn parse_url(url: &str) -> Option<ParsedUrl> {
    let (scheme, rest) = url.split_once("://")?;
    let tls = match scheme {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            (h, p.parse().ok()?)
        }
        _ => (authority, if tls { 443 } else { 80 }),
    };
    Some(ParsedUrl {
        tls,
        host: host.to_owned(),
        port,
        path_and_query: path.to_owned(),
    })
}

fn to_hyper_method(method: Method) -> hyper::Method {
    match method {
        Method::Get => hyper::Method::GET,
        Method::Post => hyper::Method::POST,
        Method::Delete => hyper::Method::DELETE,
        Method::Patch => hyper::Method::PATCH,
    }
}

async fn h1_roundtrip<S>(
    stream: S,
    url: &ParsedUrl,
    request: HttpRequest,
) -> Result<(HttpResponse, ResponseMeta), TransportError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    fn io_err<E>(_: E) -> TransportError {
        TransportError::Io("request failed".to_owned())
    }
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(io_err)?;
    // The connection task owns the socket; it ends when the response (and
    // this one-shot sender) is dropped.
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let default_port = if url.tls { 443 } else { 80 };
    let host_header = if url.port == default_port {
        url.host.clone()
    } else {
        format!("{}:{}", url.host, url.port)
    };
    let mut builder = hyper::Request::builder()
        .method(to_hyper_method(request.method))
        .uri(&url.path_and_query)
        .header(hyper::header::HOST, host_header);
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    let req = builder
        .body(Full::new(Bytes::from(request.body)))
        .map_err(io_err)?;

    let response = sender.send_request(req).await.map_err(io_err)?;
    let status = response.status().as_u16();
    let header = |name: hyper::header::HeaderName| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let meta = ResponseMeta {
        date: header(hyper::header::DATE),
        etag: header(hyper::header::ETAG),
    };
    let body = response
        .into_body()
        .collect()
        .await
        .map_err(io_err)?
        .to_bytes()
        .to_vec();
    // The SDK reads the server's clock off a refusal's `Date` and signs
    // again at it, so the header rides on the response every client sees.
    let response = HttpResponse::new(status, body);
    let response = match &meta.date {
        Some(date) => response.with_date(date.clone()),
        None => response,
    };
    Ok((response, meta))
}

/// Loopback HTTP/1.1 servers for the host tests of this transport and of the
/// report probes: one canned answer per accepted connection.
#[cfg(test)]
pub(crate) mod loopback {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Reads one HTTP/1.1 request (head + content-length body) then answers
    /// with `response`; returns the captured raw request bytes.
    pub(crate) async fn serve_one(listener: TcpListener, response: String) -> Vec<u8> {
        serve_many(listener, response, 1).await
    }

    /// `serve_one` that reads the request, waits `delay`, then answers: a
    /// server slow enough to run a client deadline out.
    pub(crate) async fn serve_one_after(
        listener: TcpListener,
        delay: std::time::Duration,
        response: String,
    ) -> Vec<u8> {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let captured = read_request(&mut stream).await;
        tokio::time::sleep(delay).await;
        stream.write_all(response.as_bytes()).await.expect("write");
        stream.flush().await.expect("flush");
        captured
    }

    /// `serve_one` for `count` successive connections; returns the last
    /// request captured.
    pub(crate) async fn serve_many(
        listener: TcpListener,
        response: String,
        count: usize,
    ) -> Vec<u8> {
        let mut captured = Vec::new();
        for _ in 0..count {
            captured = serve_accepted(&listener, &response).await;
        }
        captured
    }

    async fn serve_accepted(listener: &TcpListener, response: &str) -> Vec<u8> {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let captured = read_request(&mut stream).await;
        stream.write_all(response.as_bytes()).await.expect("write");
        stream.flush().await.expect("flush");
        captured
    }

    /// One HTTP/1.1 request, head plus its content-length body.
    async fn read_request(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
        let mut captured = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).await.expect("read");
            captured.extend_from_slice(&buf[..n]);
            let head_end = captured.windows(4).position(|w| w == b"\r\n\r\n");
            if let Some(end) = head_end {
                let head = String::from_utf8_lossy(&captured[..end]).to_ascii_lowercase();
                let body_len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                if captured.len() >= end + 4 + body_len {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        captured
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    use tokio::net::TcpListener;
    use warren_api::transport::{HttpRequest, HttpTransport, Method, TransportError};

    use super::loopback::serve_one;
    use super::{
        DROP_AFTER_FAILED, GATE_REFUSED, PhysicalResolver, ProtectFn, ProtectedTransport,
        RESOLVED_FOR, ResolveCache, to_hyper_method,
    };

    #[test]
    fn the_tls_configs_are_built_once_per_process() {
        // A transport is built per forum request; each build used to parse
        // the whole root store twice.
        let pass: ProtectFn = Arc::new(|_| true);
        let a = ProtectedTransport::with_protect(pass.clone());
        let b = ProtectedTransport::with_protect(pass);

        assert!(
            Arc::ptr_eq(&a.tls, &b.tls),
            "one SNI root store per process"
        );
        assert!(
            Arc::ptr_eq(&a.tls_no_sni, &b.tls_no_sni),
            "one no-SNI root store per process"
        );
    }

    /// The API and forum hosts accept the post-quantum hybrid: both configs
    /// list it first and `X25519` second, as every engine client does.
    #[test]
    fn both_configs_offer_the_post_quantum_hybrid_then_x25519() {
        use tokio_rustls::rustls;

        let (sni, no_sni) = super::tls_configs();

        for config in [sni, no_sni] {
            let groups: Vec<rustls::NamedGroup> = config
                .crypto_provider()
                .kx_groups
                .iter()
                .map(|g| g.name())
                .collect();
            assert_eq!(
                groups,
                [
                    rustls::NamedGroup::X25519MLKEM768,
                    rustls::NamedGroup::X25519
                ]
            );
        }
    }

    const CANNED_OK: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi";

    fn get(url: String) -> HttpRequest {
        HttpRequest {
            method: Method::Get,
            url,
            headers: Vec::new(),
            body: Vec::new(),
            use_sni: true,
        }
    }

    #[tokio::test]
    async fn a_get_round_trips_and_the_protector_saw_the_socket_fd() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(serve_one(listener, CANNED_OK.to_owned()));

        let protected_fd = Arc::new(AtomicI32::new(-1));
        let seen = protected_fd.clone();
        let protect: ProtectFn = Arc::new(move |fd| {
            seen.store(fd, Ordering::SeqCst);
            true
        });
        let transport = ProtectedTransport::with_protect(protect);
        let response = transport
            .execute(get(format!(
                "http://127.0.0.1:{}/v1/tokens/keys",
                addr.port()
            )))
            .await
            .expect("roundtrip");

        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"hi");
        assert!(
            protected_fd.load(Ordering::SeqCst) >= 0,
            "the protector must have been handed the real socket fd"
        );
        let captured = server.await.expect("server");
        let head = String::from_utf8_lossy(&captured);
        assert!(
            head.starts_with("GET /v1/tokens/keys HTTP/1.1\r\n"),
            "{head}"
        );
    }

    fn loopback_on(port: u16) -> Vec<std::net::SocketAddr> {
        vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))]
    }

    /// Counts the lookups `resolve` makes, each answering `answer`.
    async fn resolve_counted(
        cache: &ResolveCache,
        lookups: &AtomicUsize,
        answer: std::io::Result<Vec<std::net::SocketAddr>>,
    ) -> std::io::Result<Vec<std::net::SocketAddr>> {
        cache
            .resolve(None, "api.example.test", 443, || async {
                lookups.fetch_add(1, Ordering::SeqCst);
                answer
            })
            .await
    }

    /// A mint round makes several requests while the tunnel comes up, and
    /// the system resolver answers through that tunnel: only the first
    /// request of the round, made before, resolves at once.
    #[tokio::test(start_paused = true)]
    async fn a_host_resolved_moments_ago_is_not_resolved_again() {
        let cache = ResolveCache::default();
        let lookups = AtomicUsize::new(0);

        let first = resolve_counted(&cache, &lookups, Ok(loopback_on(1))).await;
        tokio::time::advance(RESOLVED_FOR - std::time::Duration::from_secs(1)).await;
        let again = resolve_counted(&cache, &lookups, Ok(loopback_on(2))).await;

        assert_eq!(lookups.load(Ordering::SeqCst), 1);
        assert_eq!(again.expect("kept"), first.expect("resolved"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_resolution_past_its_lifetime_is_made_again() {
        let cache = ResolveCache::default();
        let lookups = AtomicUsize::new(0);
        let _ = resolve_counted(&cache, &lookups, Ok(loopback_on(1))).await;

        tokio::time::advance(RESOLVED_FOR).await;
        let again = resolve_counted(&cache, &lookups, Ok(loopback_on(2))).await;

        assert_eq!(lookups.load(Ordering::SeqCst), 2);
        assert_eq!(again.expect("resolved"), loopback_on(2));
    }

    #[tokio::test]
    async fn a_failed_lookup_is_not_kept() {
        let cache = ResolveCache::default();
        let lookups = AtomicUsize::new(0);
        let failed = std::io::Error::other("no answer");

        assert!(
            resolve_counted(&cache, &lookups, Err(failed))
                .await
                .is_err()
        );
        let again = resolve_counted(&cache, &lookups, Ok(loopback_on(2))).await;

        assert_eq!(lookups.load(Ordering::SeqCst), 2);
        assert_eq!(again.expect("resolved"), loopback_on(2));
    }

    /// A dead or moved address is not dialled for ever: a few requests in a
    /// row that connect to none of it drop it, and the next one resolves again.
    #[tokio::test]
    async fn a_host_none_of_whose_addresses_connected_is_resolved_again() {
        let cache = ResolveCache::default();
        let lookups = AtomicUsize::new(0);
        let key = (None, "api.example.test".to_owned(), 443);
        let _ = resolve_counted(&cache, &lookups, Ok(loopback_on(1))).await;

        for _ in 1..DROP_AFTER_FAILED {
            cache.failed(&key);
        }
        let _ = resolve_counted(&cache, &lookups, Ok(loopback_on(2))).await;
        assert_eq!(lookups.load(Ordering::SeqCst), 1, "kept below the limit");
        cache.connected(&key);
        for _ in 1..DROP_AFTER_FAILED {
            cache.failed(&key);
        }
        let _ = resolve_counted(&cache, &lookups, Ok(loopback_on(2))).await;
        assert_eq!(
            lookups.load(Ordering::SeqCst),
            1,
            "a connect starts the count again"
        );
        cache.failed(&key);
        let again = resolve_counted(&cache, &lookups, Ok(loopback_on(2))).await;

        assert_eq!(lookups.load(Ordering::SeqCst), 2);
        assert_eq!(again.expect("resolved"), loopback_on(2));
    }

    /// A physical resolver whose network is `network` and which answers
    /// `answer` for any host, counting its lookups and recording what it was
    /// asked.
    fn physical(
        network: Arc<std::sync::atomic::AtomicI64>,
        answer: Arc<parking_lot::Mutex<Vec<std::net::IpAddr>>>,
        asked: Arc<parking_lot::Mutex<Vec<(i64, String)>>>,
    ) -> PhysicalResolver {
        PhysicalResolver {
            network: Arc::new(move || Some(network.load(Ordering::SeqCst))),
            lookup: Arc::new(move |net, host| {
                asked.lock().push((net, host.to_owned()));
                Some(answer.lock().clone())
            }),
        }
    }

    fn loopback_ip() -> Vec<std::net::IpAddr> {
        vec![std::net::IpAddr::from([127, 0, 0, 1])]
    }

    /// While this app's VPN is up the system resolver answers through the
    /// tunnel, where the exit can choose the address. Once the service's
    /// physical resolver is registered, nothing such a lookup kept reaches a
    /// protected socket: the host is resolved again on the physical network.
    #[tokio::test]
    async fn a_resolution_made_through_the_system_resolver_never_reaches_a_protected_socket() {
        let cache = ResolveCache::default();
        let _ = cache
            .resolve(None, "api.example.test", 443, || async {
                Ok(vec![std::net::SocketAddr::from(([10, 66, 0, 99], 443))])
            })
            .await;
        let asked = Arc::new(parking_lot::Mutex::new(Vec::new()));
        cache.set_physical(physical(
            Arc::new(std::sync::atomic::AtomicI64::new(7)),
            Arc::new(parking_lot::Mutex::new(loopback_ip())),
            Arc::clone(&asked),
        ));

        let (key, addrs) = cache
            .resolve_protected("api.example.test", 443)
            .await
            .expect("resolved on the physical network");

        assert_eq!(
            addrs,
            loopback_on(443),
            "never the address the tunnel answered"
        );
        assert_eq!(key.0, Some(7));
        assert_eq!(
            asked.lock().as_slice(),
            &[(7, "api.example.test".to_owned())]
        );
    }

    /// A protected request resolves its host on the physical network and
    /// reaches the address that network answered; another network is asked
    /// again rather than handed the first one's answer.
    #[tokio::test]
    async fn a_protected_request_resolves_on_the_physical_network() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(serve_one(listener, CANNED_OK.to_owned()));
        let network = Arc::new(std::sync::atomic::AtomicI64::new(7));
        let asked = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let cache = Arc::new(ResolveCache::default());
        cache.set_physical(physical(
            Arc::clone(&network),
            Arc::new(parking_lot::Mutex::new(loopback_ip())),
            Arc::clone(&asked),
        ));
        let transport = ProtectedTransport::with_protect(Arc::new(|_| true))
            .with_resolve_cache(Arc::clone(&cache));

        let response = transport
            .execute(get(format!("http://api.example.test:{port}/v2/exits")))
            .await
            .expect("reached through the physical network's answer");

        assert_eq!(response.status, 200);
        server.await.expect("server");
        network.store(8, Ordering::SeqCst);
        let _ = cache.resolve_protected("api.example.test", port).await;
        assert_eq!(
            asked.lock().as_slice(),
            &[
                (7, "api.example.test".to_owned()),
                (8, "api.example.test".to_owned())
            ],
            "one lookup per physical network"
        );
    }

    /// A saved address that stopped answering is dropped after a few failed
    /// requests, and the next request resolves the host on the physical
    /// network again.
    #[tokio::test]
    async fn a_dead_saved_address_is_dropped_and_resolved_again() {
        // A port nothing listens on: bound, then released.
        let dead = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let dead_port = dead.local_addr().expect("addr").port();
        drop(dead);
        let asked = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let cache = Arc::new(ResolveCache::default());
        cache.set_physical(physical(
            Arc::new(std::sync::atomic::AtomicI64::new(7)),
            Arc::new(parking_lot::Mutex::new(loopback_ip())),
            Arc::clone(&asked),
        ));
        let transport = ProtectedTransport::with_protect(Arc::new(|_| true))
            .with_resolve_cache(Arc::clone(&cache));

        for _ in 0..DROP_AFTER_FAILED {
            let failed = transport
                .execute(get(format!("http://api.example.test:{dead_port}/v2/exits")))
                .await;
            assert!(failed.is_err());
        }
        assert_eq!(
            asked.lock().len(),
            1,
            "the saved address is tried, not resolved again"
        );
        let _ = transport
            .execute(get(format!("http://api.example.test:{dead_port}/v2/exits")))
            .await;

        assert_eq!(asked.lock().len(), 2, "dropped after the failed requests");
    }

    /// Every production transport resolves through the process's
    /// resolutions, which carry the service's physical resolver once it is
    /// registered: none can ask the system resolver, which answers through
    /// the tunnel.
    #[test]
    fn every_production_transport_resolves_through_the_process_resolutions() {
        use super::mint_resolutions;
        let shared = mint_resolutions();
        for transport in [
            ProtectedTransport::new(),
            ProtectedTransport::outside_tunnel(&IDLE),
        ] {
            assert!(Arc::ptr_eq(&transport.resolutions, &shared));
        }
    }

    static IDLE: crate::status_watch::StatusCell = crate::status_watch::StatusCell::new(0);

    /// A saved address whose TLS handshake fails (another service answers
    /// there now) is dropped like one that refuses the connect.
    #[tokio::test]
    async fn a_saved_address_whose_handshake_fails_is_dropped_and_resolved_again() {
        // A server that accepts and answers plain text: every handshake fails.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Ok((mut socket, _)) = listener.accept().await {
                let _ = socket.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            }
        });
        let asked = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let cache = Arc::new(ResolveCache::default());
        cache.set_physical(physical(
            Arc::new(std::sync::atomic::AtomicI64::new(7)),
            Arc::new(parking_lot::Mutex::new(loopback_ip())),
            Arc::clone(&asked),
        ));
        let transport = ProtectedTransport::with_protect(Arc::new(|_| true))
            .with_resolve_cache(Arc::clone(&cache));
        let url = format!("https://api.example.test:{port}/v2/exits");

        for _ in 0..DROP_AFTER_FAILED {
            let failed = transport.execute(get(url.clone())).await;
            assert!(
                matches!(&failed, Err(TransportError::Connect(m)) if m == "tls handshake failed"),
                "{failed:?}"
            );
        }
        assert_eq!(asked.lock().len(), 1, "the saved address is tried");
        let _ = transport.execute(get(url)).await;

        assert_eq!(asked.lock().len(), 2, "dropped after the failed handshakes");
    }

    /// The outside transport fails the request before any socket connects
    /// once its gate says a tunnel is up.
    #[tokio::test]
    async fn a_refused_gate_sends_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let accepted = tokio::spawn(async move {
            tokio::time::timeout(std::time::Duration::from_millis(300), listener.accept())
                .await
                .is_ok()
        });
        let transport = ProtectedTransport::with_protect(Arc::new(|_| true))
            .with_connect_gate(Arc::new(|| false));

        let refused = transport
            .execute(get(format!("http://127.0.0.1:{port}/v2/exits")))
            .await;

        assert!(
            matches!(&refused, Err(TransportError::Connect(m)) if m == GATE_REFUSED),
            "{refused:?}"
        );
        assert!(
            !accepted.await.expect("joined"),
            "no connection reached the API"
        );
    }

    /// A read under way when the session comes up: the engine stores
    /// Connected the moment it connects, and the outside client's gate, asked
    /// just before the read's connect, refuses it. While the engine redials,
    /// the same read goes out.
    #[tokio::test]
    async fn a_read_whose_connect_comes_after_the_engine_connected_is_not_sent() {
        use crate::redial::SessionStatus;
        // The production constructor over a status cell of its own, as the
        // outside client's is over the one the engine publishes.
        static STATUS: crate::status_watch::StatusCell =
            crate::status_watch::StatusCell::new(SessionStatus::Reconnecting as i32);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(serve_one(listener, CANNED_OK.to_owned()));
        let transport = ProtectedTransport::outside_tunnel(&STATUS);
        let url = format!("http://127.0.0.1:{port}/v2/exits");

        let redialling = transport.execute(get(url.clone())).await;
        assert_eq!(redialling.expect("sent while redialling").status, 200);
        server.await.expect("server");
        STATUS.store(SessionStatus::Connected as i32);
        let connected = transport.execute(get(url)).await;

        assert!(
            matches!(&connected, Err(TransportError::Connect(m)) if m == GATE_REFUSED),
            "{connected:?}"
        );
    }

    /// Once the service asked for its resolver, an interface of this app
    /// may exist and the system resolver answers through it: a failed
    /// registration leaves every protected lookup failing, never falling back.
    #[tokio::test]
    async fn a_required_physical_resolver_that_is_missing_fails_closed() {
        let cache = ResolveCache::default();
        cache.require_physical();

        let looked_up = cache.resolve_protected("localhost", 443).await;

        assert!(looked_up.is_err(), "{looked_up:?}");
    }

    #[tokio::test]
    async fn priming_resolves_the_host_of_a_url_for_the_requests_that_follow() {
        let cache = ResolveCache::default();

        cache.prime("http://localhost:4443/v1/tokens/keys").await;
        let kept = cache
            .resolve(None, "localhost", 4443, || async {
                panic!("a primed host is not looked up again")
            })
            .await;

        assert!(!kept.expect("primed").is_empty());
    }

    /// The mint's requests read the cache: a host only the cache can name
    /// is reached.
    #[tokio::test]
    async fn a_request_goes_to_the_address_the_cache_holds_for_its_host() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(serve_one(listener, CANNED_OK.to_owned()));
        let cache = Arc::new(ResolveCache::default());
        let _ = cache
            .resolve(None, "api.example.test", port, || async {
                Ok(loopback_on(port))
            })
            .await;
        let transport =
            ProtectedTransport::with_protect(Arc::new(|_| true)).with_resolve_cache(cache);

        let response = transport
            .execute(get(format!(
                "http://api.example.test:{port}/v1/tokens/keys"
            )))
            .await
            .expect("reached through the kept address");

        assert_eq!(response.status, 200);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_refused_protector_fails_closed_before_any_connect() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        tokio::spawn(async move {
            loop {
                let _ = listener.accept().await;
                count.fetch_add(1, Ordering::SeqCst);
            }
        });

        let protect: ProtectFn = Arc::new(|_| false);
        let transport = ProtectedTransport::with_protect(protect);
        let err = transport
            .execute(get(format!("http://127.0.0.1:{}/x", addr.port())))
            .await
            .expect_err("a refused protect must never egress");
        assert!(matches!(err, TransportError::Connect(_)), "got {err:?}");

        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            0,
            "protect runs BEFORE connect: the server must never see a connection"
        );
    }

    #[tokio::test]
    async fn a_post_carries_method_host_headers_and_body() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(serve_one(listener, CANNED_OK.to_owned()));

        let transport = ProtectedTransport::with_protect(Arc::new(|_| true));
        let request = HttpRequest {
            method: Method::Post,
            url: format!("http://127.0.0.1:{}/v1/tokens/issue", addr.port()),
            headers: vec![("x-warren-probe".to_owned(), "1".to_owned())],
            body: b"{\"epochs\":[]}".to_vec(),
            use_sni: true,
        };
        transport.execute(request).await.expect("roundtrip");

        let captured = String::from_utf8_lossy(&server.await.expect("server")).to_string();
        assert!(
            captured.starts_with("POST /v1/tokens/issue HTTP/1.1\r\n"),
            "{captured}"
        );
        let lower = captured.to_ascii_lowercase();
        assert!(
            lower.contains(&format!("host: 127.0.0.1:{}", addr.port())),
            "{captured}"
        );
        assert!(lower.contains("x-warren-probe: 1"), "{captured}");
        assert!(captured.ends_with("{\"epochs\":[]}"), "{captured}");
    }

    #[tokio::test]
    async fn a_conditional_get_sends_the_validator_and_reads_the_new_one_back() {
        // The forum digest is fetched every minute; on a quiet forum the
        // validator turns that into a 304 and a few hundred bytes.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(serve_one(
            listener,
            "HTTP/1.1 200 OK\r\netag: \"v2\"\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi"
                .to_owned(),
        ));

        let transport = ProtectedTransport::with_protect(Arc::new(|_| true));
        let (response, etag) = transport
            .execute_conditional(
                get(format!("http://127.0.0.1:{}/v1/forum/digest", addr.port())),
                Some("\"v1\""),
            )
            .await
            .expect("roundtrip");

        assert_eq!(response.status, 200);
        assert_eq!(etag.as_deref(), Some("\"v2\""));
        let captured = String::from_utf8_lossy(&server.await.expect("server")).to_ascii_lowercase();
        assert!(captured.contains("if-none-match: \"v1\""), "{captured}");
    }

    #[tokio::test]
    async fn a_not_modified_answer_is_a_response_with_no_validator_of_its_own() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(serve_one(
            listener,
            "HTTP/1.1 304 Not Modified\r\nconnection: close\r\n\r\n".to_owned(),
        ));

        let transport = ProtectedTransport::with_protect(Arc::new(|_| true));
        let (response, etag) = transport
            .execute_conditional(get(format!("http://127.0.0.1:{}/x", addr.port())), None)
            .await
            .expect("roundtrip");

        assert_eq!(response.status, 304);
        assert_eq!(etag, None);
        let captured = String::from_utf8_lossy(&server.await.expect("server")).to_ascii_lowercase();
        assert!(!captured.contains("if-none-match"), "{captured}");
    }

    /// The SDK learns the server's clock from a refusal's `Date` and signs
    /// again at it, through the plain [`HttpTransport::execute`] every API
    /// client calls: a transport that kept the header to itself left a
    /// drifted device refused on every signed call (forum topic 219).
    #[tokio::test]
    async fn the_answers_date_reaches_the_sdk_through_the_plain_execute() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(serve_one(
            listener,
            "HTTP/1.1 401 Unauthorized\r\ndate: Tue, 14 Nov 2023 22:13:20 GMT\r\n\
             content-length: 0\r\nconnection: close\r\n\r\n"
                .to_owned(),
        ));

        let transport = ProtectedTransport::with_protect(Arc::new(|_| true));
        let response = transport
            .execute(get(format!(
                "http://127.0.0.1:{}/v1/subscription",
                addr.port()
            )))
            .await
            .expect("a refusal is a response");

        assert_eq!(
            response.date.as_deref(),
            Some("Tue, 14 Nov 2023 22:13:20 GMT")
        );
        server.await.expect("server");
    }

    #[tokio::test]
    async fn a_non_2xx_status_is_a_response_not_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(serve_one(
            listener,
            "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                .to_owned(),
        ));

        let transport = ProtectedTransport::with_protect(Arc::new(|_| true));
        let response = transport
            .execute(get(format!("http://127.0.0.1:{}/x", addr.port())))
            .await
            .expect("a served status is a response, whatever its code");
        assert_eq!(response.status, 503);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn the_caller_deadline_bounds_the_whole_exchange_and_the_default_does_not_apply() {
        // A server that answers 300 ms after reading the request: a 100 ms
        // deadline runs out as "request timed out", a 3 s one gets the answer.
        let delay = std::time::Duration::from_millis(300);
        let transport = ProtectedTransport::with_protect(Arc::new(|_| true));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(super::loopback::serve_one_after(
            listener,
            delay,
            CANNED_OK.to_owned(),
        ));
        let err = transport
            .execute_dated_within(
                get(format!("http://127.0.0.1:{}/v1/forum/report", addr.port())),
                std::time::Duration::from_millis(100),
            )
            .await
            .expect_err("100 ms must run out on a 300 ms server");
        assert!(
            matches!(&err, TransportError::Io(msg) if msg == "request timed out"),
            "got {err:?}"
        );
        server.abort();

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(super::loopback::serve_one_after(
            listener,
            delay,
            CANNED_OK.to_owned(),
        ));
        let (response, _) = transport
            .execute_dated_within(
                get(format!("http://127.0.0.1:{}/v1/forum/report", addr.port())),
                std::time::Duration::from_secs(3),
            )
            .await
            .expect("3 s covers a 300 ms server");
        assert_eq!(response.status, 200);
        server.await.expect("server");
    }

    /// A device rename is the SDK's only `PATCH`; sent as anything else the
    /// registry answers 405 and the rename is lost.
    #[test]
    fn every_sdk_method_keeps_its_http_verb() {
        assert_eq!(to_hyper_method(Method::Get), hyper::Method::GET);
        assert_eq!(to_hyper_method(Method::Post), hyper::Method::POST);
        assert_eq!(to_hyper_method(Method::Delete), hyper::Method::DELETE);
        assert_eq!(to_hyper_method(Method::Patch), hyper::Method::PATCH);
    }

    #[test]
    fn a_refusal_outranks_the_unreachable_noise_of_the_other_address_family() {
        use super::more_specific;
        let connect = |msg: &str| TransportError::Connect(msg.to_owned());
        let phrase = |err: TransportError| match err {
            TransportError::Connect(msg) => msg,
            other => panic!("expected a Connect error, got {other:?}"),
        };
        // A then AAAA on a v4-only network: refused, then unreachable.
        assert_eq!(
            phrase(more_specific(
                connect("connection refused"),
                connect("network unreachable")
            )),
            "connection refused"
        );
        // AAAA first: the later refusal still wins.
        assert_eq!(
            phrase(more_specific(
                connect("network unreachable"),
                connect("connection refused")
            )),
            "connection refused"
        );
        assert_eq!(
            phrase(more_specific(
                connect("connection failed"),
                connect("connect timed out")
            )),
            "connect timed out"
        );
        assert_eq!(
            phrase(more_specific(
                connect("connect timed out"),
                connect("network unreachable")
            )),
            "connect timed out"
        );
        // The initial placeholder never beats a real attempt.
        assert_eq!(
            phrase(more_specific(
                connect("connection failed"),
                connect("network unreachable")
            )),
            "network unreachable"
        );
        // A tie keeps the first.
        assert_eq!(
            phrase(more_specific(
                connect("connection refused"),
                connect("tls handshake failed")
            )),
            "connection refused"
        );
    }

    #[tokio::test]
    async fn a_refused_connection_is_a_connect_error_without_the_address() {
        // Port 1 on loopback refuses immediately; the classification must
        // drive the SDK host fallback, and the message must not leak the
        // address (no-log discipline), mirroring the reqwest transport.
        let transport = ProtectedTransport::with_protect(Arc::new(|_| true));
        let err = transport
            .execute(get("http://127.0.0.1:1/".to_owned()))
            .await
            .expect_err("nothing listens on port 1");
        match err {
            TransportError::Connect(msg) => {
                assert!(!msg.contains("127.0.0.1"), "must not leak the address");
            }
            other => panic!("expected a Connect error, got {other:?}"),
        }
    }
}
