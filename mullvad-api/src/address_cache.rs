//! This module keeps track of the last known good API IP address and reads and stores it on disk.

use crate::{ApiEndpoint, DnsResolver};
use async_trait::async_trait;
use std::{fmt::Debug, io, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
    sync::Mutex,
};

/// How long the boot path will wait for the system resolver before falling back.
///
/// [`ApiEndpoint::address`] resolves through `ToSocketAddrs`, which is
/// synchronous and carries no deadline of its own. While the kill switch is up
/// it can only time out, so the daemon used to spend the resolver's whole budget
/// (30.006 s, measured on the 2026-08-08 macOS upgrade) blocking the async
/// runtime before it could reset the firewall that was blocking it. What it
/// eventually falls back to is the persisted address, which such a firewall
/// explicitly allows, so waiting longer than this buys nothing.
const RESOLVE_DEADLINE: Duration = Duration::from_secs(2);

/// Runs a blocking `lookup` off the async runtime under `deadline`.
///
/// Generic over the lookup so the deadline is testable without a resolver that
/// hangs on demand: DNS is a system boundary, and this is its seam. `None` means
/// it did not answer in time (or the blocking task died), which the caller
/// treats exactly like an unresolvable name.
async fn bounded_lookup<F>(deadline: Duration, lookup: F) -> Option<SocketAddr>
where
    F: FnOnce() -> Option<SocketAddr> + Send + 'static,
{
    // `spawn_blocking`, not a bare timeout: a timeout wrapped around a
    // synchronous call still holds the runtime thread for the resolver's full
    // budget. The orphaned blocking task finishes on the blocking pool.
    match tokio::time::timeout(deadline, tokio::task::spawn_blocking(lookup)).await {
        Ok(Ok(address)) => address,
        Ok(Err(_)) => None,
        Err(_) => {
            log::warn!(
                "The API hostname did not resolve within {}s; falling back to the \
                 persisted address (expected while the kill switch blocks DNS)",
                deadline.as_secs()
            );
            None
        }
    }
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("Attempt to read without a path specified")]
    NoPath,

    #[error("Failed to open the address cache file")]
    Open(#[source] io::Error),

    #[error("Failed to read the address cache file")]
    Read(#[source] io::Error),

    #[error("Failed to parse the address cache file")]
    Parse,

    #[error("Failed to update the address cache file")]
    Write(#[source] io::Error),
}

/// a backing store for an AddressCache.

#[async_trait]
pub trait AddressCacheBacking: 'static + Sync + Send {
    async fn read(&self) -> Result<Vec<u8>, Error>;
    async fn write(&self, data: &[u8]) -> Result<(), Error>;
}

/// Read budget for the cache file. One `host:port` line, plus room for a
/// trailing newline and an IPv6 form, is well under this.
const MAX_CACHE_BYTES: u64 = 128;

#[derive(Clone, Debug)]
pub struct FileAddressCacheBacking {
    read_path: Option<Arc<Path>>,
    write_path: Option<Arc<Path>>,
}

#[async_trait]
impl AddressCacheBacking for FileAddressCacheBacking {
    async fn read(&self) -> Result<Vec<u8>, Error> {
        let Some(read_path) = self.read_path.as_ref() else {
            return Err(Error::NoPath);
        };
        let file = fs::File::open(read_path).await.map_err(Error::Open)?;
        let mut result = vec![];
        // `read_to_end`, never `read`: `read` fills the buffer it is given, and
        // an empty `Vec` has no room, so it reports 0 bytes and the cache
        // parses an empty string on every start-up. `take` because the content
        // is one `host:port` line: anything longer is not a cache file, and
        // reading it whole would be the file's author choosing our allocation.
        file.take(MAX_CACHE_BYTES)
            .read_to_end(&mut result)
            .await
            .map_err(Error::Read)?;
        Ok(result)
    }

    async fn write(&self, data: &[u8]) -> Result<(), Error> {
        let Some(write_path) = self.write_path.as_ref() else {
            return Err(Error::NoPath);
        };
        let mut file = mullvad_fs::AtomicFile::new(&**write_path)
            .await
            .map_err(Error::Open)?;
        file.write_all(data).await.map_err(Error::Write)?;
        file.finalize().await.map_err(Error::Write)
    }
}

/// A DNS resolver which resolves using `AddressCache`.
#[async_trait]
impl<T: AddressCacheBacking> DnsResolver for AddressCache<T> {
    async fn resolve(&self, host: String) -> Result<Vec<SocketAddr>, io::Error> {
        self.resolve_hostname(&host)
            .await
            .map(|addr| vec![addr])
            .ok_or(io::Error::other("host does not match API host"))
    }
}

#[derive(Clone, Debug)]
pub struct AddressCache<T> {
    hostname: String,
    inner: Arc<Mutex<AddressCacheInner>>,
    backing: Arc<T>,
}

/// Whether an address can actually be dialed, i.e. is neither the
/// "never resolved" sentinel ([`mullvad_api_constants::API_IP_DEFAULT`], the
/// unspecified address) nor portless.
///
/// The single definition of that rule: the address cache refuses to persist an
/// address that fails it, and every consumer (the firewall's allowed endpoint,
/// the daemon's API resolver) asks the same question of what it reads back.
#[must_use]
pub fn is_dialable(address: SocketAddr) -> bool {
    !address.ip().is_unspecified() && address.port() != 0
}

/// Whether an address is worth keeping for a later start: dialable, and not
/// one a local network hands out (private, loopback, link-local, shared CGNAT,
/// multicast, IPv6 unique-local). A captive portal answers every name with an
/// address of that kind; stored, it would be the one address the next start
/// behind the kill switch admits, and that start would reach no API.
#[must_use]
fn worth_storing(address: SocketAddr) -> bool {
    if !is_dialable(address) {
        return false;
    }
    match address.ip() {
        std::net::IpAddr::V4(ip) => {
            let shared_cgnat = ip.octets()[0] == 100 && (ip.octets()[1] & 0xc0) == 64;
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || shared_cgnat)
        }
        std::net::IpAddr::V6(ip) => {
            let unique_local = (ip.segments()[0] & 0xfe00) == 0xfc00;
            let link_local = (ip.segments()[0] & 0xffc0) == 0xfe80;
            !(ip.is_loopback() || ip.is_multicast() || unique_local || link_local)
        }
    }
}

/// The address this build ships for `host`, when `host` is the build's own
/// API host ([`mullvad_api_constants::API_IP_FALLBACK`]). Any other host (an
/// overridden test server) has none: the bundled address belongs to the
/// build's host.
#[must_use]
pub fn bundled_api_address(host: &str) -> Option<SocketAddr> {
    host.eq_ignore_ascii_case(mullvad_api_constants::API_HOST_DEFAULT)
        .then_some(SocketAddr::new(
            mullvad_api_constants::API_IP_FALLBACK,
            mullvad_api_constants::API_PORT_DEFAULT,
        ))
}

impl AddressCache<FileAddressCacheBacking> {
    /// A cache with no persisted address to read, for the runtimes that have no
    /// cache directory (API override, tests). Changes still go to `write_path`
    /// when one is given.
    pub fn new(
        endpoint: &ApiEndpoint,
        write_path: Option<Box<Path>>,
    ) -> AddressCache<FileAddressCacheBacking> {
        let backing = FileAddressCacheBacking {
            read_path: None,
            write_path: write_path.map(Arc::from),
        };
        AddressCache::new_with_address(endpoint, Arc::new(backing))
    }

    /// The start-up cache, reading from `read_path` and writing changes to
    /// `write_path`. See [`AddressCache::resolved_or_persisted`] for which of
    /// the possible addresses wins.
    pub async fn for_startup(
        read_path: &Path,
        write_path: Option<Box<Path>>,
        endpoint: &ApiEndpoint,
    ) -> AddressCache<FileAddressCacheBacking> {
        let backing = FileAddressCacheBacking {
            read_path: Some(Arc::from(read_path)),
            write_path: write_path.map(Arc::from),
        };
        AddressCache::resolved_or_persisted(
            endpoint.host().to_owned(),
            Arc::new(backing),
            endpoint,
            bundled_api_address(endpoint.host()),
        )
        .await
    }
}

impl<T: AddressCacheBacking> AddressCache<T> {
    /// Initialise cache using a hardcoded address and a Backing for writing to
    pub fn new_with_address(endpoint: &ApiEndpoint, backing: Arc<T>) -> Self {
        Self::new_inner(endpoint.address(), endpoint.host().to_owned(), backing)
    }

    pub async fn from_backing(hostname: String, backing: Arc<T>) -> Result<Self, Error> {
        let address = read_address_backing(backing.as_ref()).await?;
        Ok(Self::new_inner(address, hostname, backing))
    }

    pub async fn from_backing_or(
        hostname: String,
        backing: Arc<T>,
        endpoint: &ApiEndpoint,
    ) -> Self {
        Self::from_backing(hostname.clone(), Arc::clone(&backing))
            .await
            .unwrap_or(Self::new_inner(endpoint.address(), hostname, backing))
    }

    /// Build the cache a daemon starts from, and persist what it learned.
    ///
    /// The start-up lookup wins whenever it produced something dialable, so a
    /// daemon on a working network behaves exactly as it did before this cache
    /// was ever written. Persisting that answer is what the stored address is
    /// for: the NEXT start-up may happen on a host this daemon's own kill
    /// switch already fenced, where no name resolves, and without a stored
    /// address the API endpoint degrades to the unspecified sentinel, which
    /// permits nothing and leaves every recovery fetch on a resolver the
    /// blocking state drops.
    ///
    /// When neither a lookup nor the file gives an address, `bundled` (the
    /// address the build ships for its own API host) is used, for the machine
    /// whose cache file is gone. It is never persisted: the file holds only
    /// what DNS answered on this machine, so an old build's bundled address
    /// can never outlive a newer one, and the next start whose lookup answers
    /// replaces it. A stored address beats it because it is a DNS answer more
    /// recent than the build. An answer from a local network's range (a
    /// captive portal's) serves this run and is never stored.
    ///
    /// Nothing here can widen what the firewall admits beyond the API: each
    /// candidate is a single `host:port` used exactly where the resolved one
    /// would have been, and an absent, empty or corrupt file with no bundled
    /// address simply leaves the sentinel in place. A write failure is logged
    /// and ignored, never fatal: an unwritable cache dir must not stop the
    /// daemon from starting.
    ///
    /// The stored address is an address, never a name: the host name still
    /// travels on every request, so TLS certificate and hostname verification
    /// are untouched. An attacker able to write the (root-owned) cache file can
    /// therefore point the API connection at a machine of their choosing, but
    /// not authenticate as the API, and root-write on that file already implies
    /// control of the daemon binary itself.
    pub async fn resolved_or_persisted(
        hostname: String,
        backing: Arc<T>,
        endpoint: &ApiEndpoint,
        bundled: Option<SocketAddr>,
    ) -> Self {
        // A missing, empty or corrupt file is simply "no persisted address":
        // it must never fail start-up and never widen anything. A read that
        // fails for another reason (an unreadable cache dir) is worth a line,
        // or an operator has nothing to diagnose it with.
        let persisted = match read_address_backing(backing.as_ref()).await {
            Ok(address) => Some(address),
            Err(Error::NoPath | Error::Parse) => None,
            Err(error) => {
                log::debug!("No persisted API address: {error}");
                None
            }
        };
        // Only the hostname path touches DNS, and that is the one that stalls
        // behind the kill switch; the cheap answers (an explicit override, a
        // pinned IP) return immediately inside the same call.
        let endpoint = endpoint.clone();
        let resolved = bounded_lookup(RESOLVE_DEADLINE, move || Some(endpoint.address()))
            .await
            .unwrap_or_else(|| SocketAddr::new(std::net::Ipv4Addr::UNSPECIFIED.into(), 0));

        if !is_dialable(resolved) {
            return match persisted {
                Some(address) => {
                    log::info!("Using the persisted API address; this host resolves no name");
                    Self::new_inner(address, hostname, backing)
                }
                None => match bundled.filter(|address| is_dialable(*address)) {
                    Some(address) => {
                        log::info!(
                            "Using the API address this build ships; this host resolves no \
                             name and has none stored"
                        );
                        Self::new_inner(address, hostname, backing)
                    }
                    None => Self::new_inner(resolved, hostname, backing),
                },
            };
        }

        let cache = Self::new_inner(resolved, hostname, backing);
        if persisted != Some(resolved)
            && worth_storing(resolved)
            && let Err(error) = cache.save_to_backing(&resolved).await
        {
            log::warn!("Failed to persist the API address: {error}");
        }
        cache
    }

    /// Resolve the API host again when this cache holds no dialable address,
    /// and keep a public answer, persisted, for this run and the next start.
    ///
    /// For a daemon that started behind its own kill switch with nothing
    /// stored and no bundled address (an overridden API host): it holds the
    /// unspecified sentinel for its whole life otherwise. Call it once a name
    /// can resolve without leaking (the tunnel is up and carries DNS, or the
    /// host is disconnected and unblocked).
    ///
    /// A usable address is never replaced here. A run-time answer comes from
    /// the exit's resolver or the local network's; adopted and stored, it is
    /// the address the next start behind the kill switch dials from the
    /// host's real address, so a hostile exit could plant one it controls and
    /// learn who its tunnel served. Only a start-up lookup, made before the
    /// tunnel exists, replaces an address. Returns whether one was learned.
    pub async fn learn_if_unresolved(&self, endpoint: &ApiEndpoint) -> bool {
        if is_dialable(self.get_address().await) {
            return false;
        }
        let endpoint = endpoint.clone();
        let Some(address) = bounded_lookup(RESOLVE_DEADLINE, move || Some(endpoint.address()))
            .await
            .filter(|address| worth_storing(*address))
        else {
            return false;
        };
        let mut inner = self.inner.lock().await;
        if is_dialable(inner.address) {
            return false;
        }
        inner.address = address;
        // Written under the lock, so memory and the file never disagree.
        // Kept in memory even when the disk refuses it: this run can use it.
        if let Err(error) = self.save_to_backing(&address).await {
            log::warn!("Failed to persist the API address: {error}");
        }
        true
    }

    fn new_inner(address: SocketAddr, hostname: String, backing: Arc<T>) -> Self {
        let cache = AddressCacheInner::from_address(address);
        // no-log: the API server's public address, not the user's
        log::debug!("Using API address: {}", cache.address);

        Self {
            inner: Arc::new(Mutex::new(cache)),
            hostname,
            backing,
        }
    }

    /// Returns the address if the hostname equals `API.host`. Otherwise, returns `None`.
    async fn resolve_hostname(&self, hostname: &str) -> Option<SocketAddr> {
        if hostname.eq_ignore_ascii_case(&self.hostname) {
            Some(self.get_address().await)
        } else {
            None
        }
    }

    /// Returns the currently selected address.
    pub async fn get_address(&self) -> SocketAddr {
        self.inner.lock().await.address
    }

    pub async fn set_address(&self, address: SocketAddr) -> Result<(), Error> {
        let mut inner = self.inner.lock().await;
        if address != inner.address {
            match self.save_to_backing(&address).await {
                Ok(()) | Err(Error::NoPath) => (),
                Err(err) => return Err(err),
            };
            inner.address = address;
        }
        Ok(())
    }

    async fn save_to_backing(&self, address: &SocketAddr) -> Result<(), Error> {
        let mut contents = address.to_string();
        contents += "\n";
        self.backing.write(contents.as_bytes()).await
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct AddressCacheInner {
    address: SocketAddr,
}

impl AddressCacheInner {
    fn from_address(address: SocketAddr) -> Self {
        Self { address }
    }
}

async fn read_address_backing(backing: &impl AddressCacheBacking) -> Result<SocketAddr, Error> {
    backing
        .read()
        .await
        .and_then(|bytes| String::from_utf8(bytes).map_err(|_| Error::Parse))
        .and_then(|a| a.trim().parse().map_err(|_| Error::Parse))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Mutex as StdMutex;

    const HOST: &str = "api.example.test";

    fn endpoint(address: SocketAddr) -> ApiEndpoint {
        ApiEndpoint::new(HOST.to_owned(), address, false)
    }

    /// The "the lookup resolved nothing" endpoint: `ApiEndpoint::address`
    /// falls back to this exact sentinel when system DNS fails.
    fn unresolved_endpoint() -> ApiEndpoint {
        endpoint(SocketAddr::new(
            mullvad_api_constants::API_IP_DEFAULT,
            mullvad_api_constants::API_PORT_DEFAULT,
        ))
    }

    /// Backing that holds its bytes in memory, so the start-up rule is tested
    /// without a filesystem. `None` models a file that is not there.
    #[derive(Default)]
    struct MemoryBacking {
        content: StdMutex<Option<Vec<u8>>>,
        writes: StdMutex<usize>,
    }

    impl MemoryBacking {
        fn holding(content: &str) -> Self {
            Self {
                content: StdMutex::new(Some(content.as_bytes().to_vec())),
                writes: StdMutex::new(0),
            }
        }

        fn stored(&self) -> Option<String> {
            self.content
                .lock()
                .unwrap()
                .as_ref()
                .map(|bytes| String::from_utf8(bytes.clone()).unwrap())
        }

        fn writes(&self) -> usize {
            *self.writes.lock().unwrap()
        }
    }

    #[async_trait]
    impl AddressCacheBacking for MemoryBacking {
        async fn read(&self) -> Result<Vec<u8>, Error> {
            self.content.lock().unwrap().clone().ok_or(Error::NoPath)
        }

        async fn write(&self, data: &[u8]) -> Result<(), Error> {
            *self.content.lock().unwrap() = Some(data.to_vec());
            *self.writes.lock().unwrap() += 1;
            Ok(())
        }
    }

    /// Backing whose writes always fail, modelling an unwritable cache dir.
    struct UnwritableBacking;

    #[async_trait]
    impl AddressCacheBacking for UnwritableBacking {
        async fn read(&self) -> Result<Vec<u8>, Error> {
            Err(Error::NoPath)
        }

        async fn write(&self, _data: &[u8]) -> Result<(), Error> {
            Err(Error::Write(io::Error::other("read-only cache dir")))
        }
    }

    fn scratch_file(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "mullvad-api-address-cache-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[tokio::test]
    async fn a_written_address_reads_back_from_the_file() {
        // The whole persistence mechanism rests on this round trip: a file
        // that cannot be read back is the same as no file at all.
        let path = scratch_file("roundtrip");
        let backing = FileAddressCacheBacking {
            read_path: Some(Arc::from(path.as_path())),
            write_path: Some(Arc::from(path.as_path())),
        };

        backing.write(b"203.0.113.7:443\n").await.unwrap();

        let address = read_address_backing(&backing).await.unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(address, "203.0.113.7:443".parse::<SocketAddr>().unwrap());
    }

    #[tokio::test]
    async fn an_oversized_cache_file_is_read_no_further_than_its_budget() {
        // The file is root-owned, so this is not an attack path; it is the
        // difference between a bounded read and letting the file decide how
        // much the daemon allocates at start-up.
        let path = scratch_file("oversized");
        let backing = FileAddressCacheBacking {
            read_path: Some(Arc::from(path.as_path())),
            write_path: Some(Arc::from(path.as_path())),
        };
        std::fs::write(&path, vec![b'9'; 1024 * 1024]).unwrap();

        let read = backing.read().await.unwrap();
        let parsed = read_address_backing(&backing).await;
        let _ = std::fs::remove_file(&path);

        assert_eq!(read.len() as u64, MAX_CACHE_BYTES);
        assert!(
            parsed.is_err(),
            "a truncated read must fail to parse, never yield half an address"
        );
    }

    #[tokio::test]
    async fn a_resolved_address_wins_and_is_persisted_for_the_next_start_up() {
        let backing = Arc::new(MemoryBacking::default());
        let resolved: SocketAddr = "203.0.113.7:443".parse().unwrap();

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &endpoint(resolved),
            None,
        )
        .await;

        assert_eq!(cache.get_address().await, resolved);
        assert_eq!(backing.stored().as_deref(), Some("203.0.113.7:443\n"));
    }

    #[tokio::test]
    async fn a_resolved_address_wins_over_a_stale_persisted_one() {
        let backing = Arc::new(MemoryBacking::holding("198.51.100.1:443\n"));
        let resolved: SocketAddr = "203.0.113.7:443".parse().unwrap();

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &endpoint(resolved),
            None,
        )
        .await;

        assert_eq!(cache.get_address().await, resolved);
        assert_eq!(backing.stored().as_deref(), Some("203.0.113.7:443\n"));
    }

    #[tokio::test]
    async fn an_unchanged_address_is_not_rewritten() {
        // The file is written on every start-up otherwise, for nothing.
        let backing = Arc::new(MemoryBacking::holding("203.0.113.7:443\n"));

        let _cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &endpoint("203.0.113.7:443".parse().unwrap()),
            None,
        )
        .await;

        assert_eq!(backing.writes(), 0);
    }

    #[tokio::test]
    async fn a_start_up_that_resolves_nothing_falls_back_to_the_persisted_address() {
        // The point of persisting: this is a daemon restarted onto a host its
        // own kill switch already fenced.
        let backing = Arc::new(MemoryBacking::holding("203.0.113.7:443\n"));

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            None,
        )
        .await;

        assert_eq!(
            cache.get_address().await,
            "203.0.113.7:443".parse::<SocketAddr>().unwrap()
        );
    }

    #[tokio::test]
    async fn a_corrupt_persisted_address_leaves_the_sentinel_rather_than_widening_anything() {
        let backing = Arc::new(MemoryBacking::holding("not an address at all"));

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            None,
        )
        .await;

        assert!(
            !is_dialable(cache.get_address().await),
            "a corrupt cache must degrade to the unspecified sentinel, never to \
             an address nothing verified"
        );
    }

    #[tokio::test]
    async fn the_unresolved_sentinel_is_never_persisted() {
        // Storing it would make the next start-up read back an address that
        // permits nothing, and mask a lookup that could have succeeded.
        let backing = Arc::new(MemoryBacking::default());

        let _cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            None,
        )
        .await;

        assert_eq!(backing.stored(), None);
    }

    #[tokio::test]
    async fn an_unwritable_cache_never_fails_start_up() {
        let resolved: SocketAddr = "203.0.113.7:443".parse().unwrap();

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::new(UnwritableBacking),
            &endpoint(resolved),
            None,
        )
        .await;

        assert_eq!(cache.get_address().await, resolved);
    }

    #[tokio::test]
    async fn a_daemon_started_without_an_address_learns_and_persists_one_later() {
        // A daemon that started behind its own kill switch with no stored
        // address holds the sentinel for its whole life unless something asks
        // again once a name resolves (connected through the tunnel, or
        // disconnected). Without that, its NEXT fenced start has nothing to
        // read either, and the host is walled again.
        let backing = Arc::new(MemoryBacking::default());
        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            None,
        )
        .await;
        let resolved: SocketAddr = "203.0.113.7:443".parse().unwrap();

        assert!(cache.learn_if_unresolved(&endpoint(resolved)).await);

        assert_eq!(cache.get_address().await, resolved);
        assert_eq!(backing.stored().as_deref(), Some("203.0.113.7:443\n"));
    }

    #[tokio::test]
    async fn a_held_address_is_never_replaced_at_run_time() {
        // A run-time answer may come from the exit's resolver: stored, it is
        // what the next fenced start dials from the host's real address.
        let backing = Arc::new(MemoryBacking::holding("198.51.100.1:443\n"));
        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            None,
        )
        .await;

        let learned = cache
            .learn_if_unresolved(&endpoint("203.0.113.7:443".parse().unwrap()))
            .await;

        assert!(!learned);
        assert_eq!(
            cache.get_address().await,
            "198.51.100.1:443".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(backing.writes(), 0);
    }

    #[tokio::test]
    async fn a_lookup_that_still_resolves_nothing_stores_nothing() {
        let backing = Arc::new(MemoryBacking::default());
        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            None,
        )
        .await;

        assert!(!cache.learn_if_unresolved(&unresolved_endpoint()).await);
        assert_eq!(backing.writes(), 0);
    }

    #[tokio::test]
    async fn a_local_network_answer_is_never_learned() {
        // What a captive portal answers for every name.
        let backing = Arc::new(MemoryBacking::default());
        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            None,
        )
        .await;

        let learned = cache
            .learn_if_unresolved(&endpoint("10.1.0.1:443".parse().unwrap()))
            .await;

        assert!(!learned);
        assert!(!is_dialable(cache.get_address().await));
        assert_eq!(backing.writes(), 0);
    }

    #[tokio::test]
    async fn a_local_network_answer_at_start_up_serves_the_run_but_is_never_stored() {
        let backing = Arc::new(MemoryBacking::holding("198.51.100.1:443\n"));
        let portal: SocketAddr = "192.168.1.1:443".parse().unwrap();

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &endpoint(portal),
            None,
        )
        .await;

        assert_eq!(cache.get_address().await, portal);
        assert_eq!(
            backing.stored().as_deref(),
            Some("198.51.100.1:443\n"),
            "the next fenced start must still find the API's address"
        );
    }

    #[tokio::test]
    async fn a_fenced_first_start_of_the_compiled_host_dials_the_bundled_address() {
        // The wiring of `for_startup`: the compiled API host, nothing resolved
        // (an explicit unspecified address stands for the blocked lookup) and
        // no cache file.
        let file = scratch_file("bundled-first-start");
        let unresolved = ApiEndpoint::new(
            mullvad_api_constants::API_HOST_DEFAULT.to_owned(),
            SocketAddr::new(
                mullvad_api_constants::API_IP_DEFAULT,
                mullvad_api_constants::API_PORT_DEFAULT,
            ),
            false,
        );

        let cache =
            AddressCache::for_startup(&file, Some(file.clone().into_boxed_path()), &unresolved)
                .await;

        assert_eq!(
            cache.get_address().await,
            SocketAddr::new(
                mullvad_api_constants::API_IP_FALLBACK,
                mullvad_api_constants::API_PORT_DEFAULT
            )
        );
        assert!(!file.exists(), "the bundled address is never stored");
    }

    #[tokio::test]
    async fn a_start_with_nothing_resolved_and_nothing_stored_uses_the_bundled_address() {
        // The fenced start of a machine whose cache file is gone: without the
        // bundled address it reaches no API and walls the host.
        let backing = Arc::new(MemoryBacking::default());
        let bundled: SocketAddr = "192.0.2.10:443".parse().unwrap();

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            Some(bundled),
        )
        .await;

        assert_eq!(cache.get_address().await, bundled);
        assert_eq!(
            backing.stored(),
            None,
            "the file keeps only what DNS answered, so a later build's bundled \
             address is never masked by an older one"
        );
    }

    #[tokio::test]
    async fn a_stored_address_wins_over_the_bundled_one() {
        // The stored address came from DNS on this machine, after the build.
        let backing = Arc::new(MemoryBacking::holding("198.51.100.1:443\n"));

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &unresolved_endpoint(),
            Some("192.0.2.10:443".parse().unwrap()),
        )
        .await;

        assert_eq!(
            cache.get_address().await,
            "198.51.100.1:443".parse::<SocketAddr>().unwrap()
        );
    }

    #[tokio::test]
    async fn a_resolved_address_wins_over_the_bundled_one() {
        let backing = Arc::new(MemoryBacking::default());
        let resolved: SocketAddr = "203.0.113.7:443".parse().unwrap();

        let cache = AddressCache::resolved_or_persisted(
            HOST.to_owned(),
            Arc::clone(&backing),
            &endpoint(resolved),
            Some("192.0.2.10:443".parse().unwrap()),
        )
        .await;

        assert_eq!(cache.get_address().await, resolved);
    }

    #[test]
    fn only_the_compiled_api_host_gets_the_bundled_address() {
        // An overridden API host (a test server) has no bundled address: the
        // build's address belongs to the build's host.
        let bundled = bundled_api_address(mullvad_api_constants::API_HOST_DEFAULT)
            .expect("the compiled API host has a bundled address");
        assert!(is_dialable(bundled));
        assert_eq!(bundled.ip(), mullvad_api_constants::API_IP_FALLBACK);
        assert_eq!(bundled.port(), mullvad_api_constants::API_PORT_DEFAULT);
        assert_eq!(
            bundled_api_address(&mullvad_api_constants::API_HOST_DEFAULT.to_uppercase()),
            Some(bundled)
        );
        assert_eq!(bundled_api_address(HOST), None);
    }

    #[test]
    fn only_a_dialable_address_is_worth_persisting() {
        assert!(is_dialable("203.0.113.7:443".parse().unwrap()));
        assert!(!is_dialable("0.0.0.0:443".parse().unwrap()));
        assert!(!is_dialable("203.0.113.7:0".parse().unwrap()));
        assert!(!is_dialable("[::]:443".parse().unwrap()));
    }

    #[test]
    fn only_a_public_address_is_worth_storing() {
        assert!(worth_storing("203.0.113.7:443".parse().unwrap()));
        assert!(worth_storing("[2001:db8::7]:443".parse().unwrap()));
        for local in [
            "0.0.0.0:443",
            "10.1.0.1:443",
            "172.16.0.1:443",
            "192.168.1.1:443",
            "127.0.0.1:443",
            "169.254.1.1:443",
            "100.64.0.1:443",
            "100.127.255.254:443",
            "224.0.0.1:443",
            "255.255.255.255:443",
            "[::1]:443",
            "[fd00::1]:443",
            "[fe80::1]:443",
            "[ff02::1]:443",
        ] {
            assert!(!worth_storing(local.parse().unwrap()), "{local}");
        }
        assert!(worth_storing("100.128.0.1:443".parse().unwrap()));
    }

    /// The boot path resolves the API hostname through the system resolver,
    /// which is synchronous. While the kill switch is up that lookup can only
    /// time out, and the daemon spends the resolver's own budget ON the async
    /// runtime before it can reset the very firewall blocking it: 30.006 s
    /// measured on a macOS upgrade (2026-08-08), during which the machine has
    /// no internet and the GUI has no state to show.
    ///
    /// The lookup must therefore cost the deadline, not the resolver's budget,
    /// and it must not hold the runtime while it waits.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hanging_dns_lookup_costs_the_deadline_and_not_the_runtime() {
        // Real time on purpose: the blocking pool does not observe tokio's
        // paused clock, so a simulated one would just wait out the real sleep
        // and prove nothing. Scaled down from the shipped seconds.
        let deadline = Duration::from_millis(200);
        let hang = Duration::from_millis(1500);
        let started = std::time::Instant::now();
        let out = bounded_lookup(deadline, move || {
            std::thread::sleep(hang);
            Some("203.0.113.7:443".parse().unwrap())
        })
        .await;
        let waited = started.elapsed();
        assert_eq!(out, None, "a lookup past the deadline yields no address");
        assert!(
            waited < hang / 2,
            "the wait must be the deadline, not the resolver's budget: waited {waited:?}"
        );
    }

    /// The deadline must not become a second failure mode: a resolver that
    /// answers keeps answering, and its address is returned unchanged.
    #[tokio::test]
    async fn a_working_lookup_is_returned_unchanged() {
        let want: SocketAddr = "203.0.113.7:443".parse().unwrap();
        let out = bounded_lookup(Duration::from_secs(2), move || Some(want)).await;
        assert_eq!(out, Some(want));
    }
}
