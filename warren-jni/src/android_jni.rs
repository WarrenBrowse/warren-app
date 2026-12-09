// Warren VPN Android JNI bridge.
//
// Replaces upstream `mullvad-jni`. Drops the `mullvad-daemon` dependency: on
// Android the tunnel lifecycle is owned by Kotlin (`WarrenVpnService` /
// `WarrenQuinnAdapter`), not by a full state-machine running in-process. The
// JNI surface is therefore a thin set of primitives:
//
//   - logging init (`initLogger`)
//   - BIP39 mnemonic generation / import via warren-identity
//   - canonical-request Ed25519 signing for `X-Warren-*` API auth
//   - Quinn tunnel start / stop driven by Kotlin once a TUN fd is granted
//   - relay-selector queries via warren-relay-selector
//   - optional NAT-PMP port-forwarding via warrenguard-natpmp-client
//
// All JNI exports follow the
// `Java_com_warrenbrowse_vpn_jni_WarrenJni_<method>` naming convention
// dictated by the Kotlin `WarrenJni` companion object (`android/lib/...`).
//
// NOTE: wallet primitives (`generateMnemonic`,
// `importMnemonic`, `signRequest`) call into real warren-identity code via
// the pure-rust [`crate::wallet`] module - those work today and are
// covered by host tests. The tunnel lifecycle JNI exports remain stubs.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

// parking_lot::Mutex never poisons on panic, unlike std::sync::Mutex.
// If a JNI thread panics while holding ACTIVE_TUNNEL, subsequent calls can
// still acquire the lock rather than crashing with "ACTIVE_TUNNEL poisoned".
use parking_lot::Mutex;

use jnix::{
    FromJava, JnixEnv,
    jni::{
        JNIEnv,
        objects::{JClass, JObject, JString, JValue},
        sys::{jboolean, jbyteArray, jdouble, jint, jlong, jstring},
    },
};
use tokio::sync::oneshot;
// Every mnemonic that crosses the JNI boundary is wrapped in Zeroizing so its
// heap allocation is wiped on drop, on every path including early returns.
use zeroize::Zeroizing;

// ---------------------------------------------------------------------------
// Error / runtime state
// ---------------------------------------------------------------------------

/// Process-wide tokio runtime, started lazily by `initLogger` and reused
/// across JNI calls so async warren-core APIs can be driven from synchronous
/// JNI entry points.
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// The shared runtime, once `initLogger` created it.
pub(crate) fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    RUNTIME.get()
}

/// Where `initLogger` put the Rust log files, once it ran: the problem
/// report collector reads them from there.
static RUST_LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The Rust log directory, once `initLogger` ran.
pub(crate) fn rust_log_dir() -> Option<PathBuf> {
    RUST_LOG_DIR.get().cloned()
}

/// Active tunnel handle. Populated by `connectTunnel`, cleared by
/// `disconnectTunnel`. Only one tunnel at a time on Android (parity with
/// upstream VpnService model).
static ACTIVE_TUNNEL: Mutex<Option<TunnelHandle>> = Mutex::new(None);

/// The active session status (cf. [`crate::redial::SessionStatus`]) and the
/// generation counter Kotlin waits on. Read by [`getTunnelStatus`] without
/// taking the `ACTIVE_TUNNEL` mutex; every sibling fact Kotlin reads on the
/// same wake (the datapath verdicts, the NAT-PMP mapping, the recovery
/// counter) bumps this cell when it changes, so one `awaitStatusChange` covers
/// them all.
static SESSION_STATUS: crate::status_watch::StatusCell = crate::status_watch::StatusCell::new(0);

/// Count of automatic in-session recoveries since process start, read by
/// Kotlin through `getAutoRecoveryCount` and combined with the Kotlin-side
/// accounting of its own automatic reconnects (blackhole retry loop,
/// handover). Fed by the session supervisor's reconnect observer: one bump per
/// redial that lands, never on the initial connect.
static AUTO_RECOVERY_COUNT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The supervisor's per-redial observer: advances the counter
/// [`Java_..._getAutoRecoveryCount`] publishes and wakes the Kotlin waiter,
/// since a redial that lands has no status edge of its own on this side.
#[cfg(feature = "tunnel")]
pub(crate) fn auto_recovery_observer() -> warrenguard_transport::supervisor::ReconnectObserver {
    std::sync::Arc::new(|| {
        AUTO_RECOVERY_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        SESSION_STATUS.bump();
    })
}

/// Latest datapath verdict of the engine's goodput prober, polled by Kotlin
/// through `getPathHealth`. Encoded as [`PATH_HEALTH_HEALTHY`],
/// [`PATH_HEALTH_DEGRADED_LARGE`] or [`PATH_HEALTH_DEGRADED_BOTH`].
///
/// Without this, a wedged datapath (transport alive, nothing crossing it) is
/// invisible above the FFI: the app kept telling the user "You are protected"
/// on a tunnel that carried nothing.
static PATH_HEALTH: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(PATH_HEALTH_HEALTHY);

/// Paired probes deliver at both size classes.
pub(crate) const PATH_HEALTH_HEALTHY: i32 = 0;
/// Large probes die while small ones survive (last-mile shrink / brownout).
pub(crate) const PATH_HEALTH_DEGRADED_LARGE: i32 = 1;
/// Both probe sizes die while the session stays up: a wedged datapath.
pub(crate) const PATH_HEALTH_DEGRADED_BOTH: i32 = 2;

/// Publish a datapath verdict for Kotlin to poll. Called from
/// [`crate::tunnel`] by the task watching the supervisor's health channel.
#[cfg(feature = "tunnel")]
pub(crate) fn set_path_health(value: i32) {
    PATH_HEALTH.store(value, std::sync::atomic::Ordering::Relaxed);
    SESSION_STATUS.bump();
}

/// Clear the verdict on teardown so a stale degraded value never colours the
/// next session (or a disconnected UI).
pub(crate) fn reset_path_health() {
    PATH_HEALTH.store(PATH_HEALTH_HEALTHY, std::sync::atomic::Ordering::Relaxed);
    SESSION_STATUS.bump();
}

/// Latest "Reduced MTU" verdict of the session sampler, as the `jint` Kotlin
/// reads through `getEffectiveMtu` (see [`crate::path_metrics`]): the usable
/// inner payload once the live path measured below the TUN MTU, `0` while it
/// carries full-size packets. Feeds the connect screen's "Reduced MTU (n)"
/// chip, which on desktop comes from the negotiated endpoint and must not be
/// confused with the user-set MTU.
static EFFECTIVE_MTU: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Publish the sampler's verdict for Kotlin to read; wakes the waiter only
/// when the value moved, since the sampler ticks every few seconds.
#[cfg(feature = "tunnel")]
pub(crate) fn set_effective_mtu(verdict: Option<u16>) {
    let code = crate::path_metrics::effective_mtu_code(verdict);
    if EFFECTIVE_MTU.swap(code, std::sync::atomic::Ordering::Relaxed) != code {
        SESSION_STATUS.bump();
    }
}

/// Clear the verdict on teardown so the next session (or a disconnected UI)
/// never shows the previous path's reduction.
#[cfg(feature = "tunnel")]
pub(crate) fn reset_effective_mtu() {
    set_effective_mtu(None);
}

/// Whether the running session's dial seals post-quantum (X-Wing), read by
/// Kotlin through `isPostQuantumSealed` for the quantum-resistance chip. The
/// session prefers the seal and falls back to X25519 when the exit publishes
/// no signed ML-KEM key, so this is the outcome, not the setting.
static POST_QUANTUM_SEAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Publish the seal the session dials with; wakes the waiter only on a change.
#[cfg(feature = "tunnel")]
pub(crate) fn set_post_quantum_seal(sealed: bool) {
    if POST_QUANTUM_SEAL.swap(sealed, std::sync::atomic::Ordering::Relaxed) != sealed {
        SESSION_STATUS.bump();
    }
}

/// Whether the running session reaches its first hop over the TLS-over-TCP
/// carrier instead of UDP, read by Kotlin through `isOverCarrier` so the
/// connection details name TCP for that hop. Sampled from the live bundle.
static OVER_CARRIER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Publish the session's transport; wakes the waiter only on a change.
#[cfg(feature = "tunnel")]
pub(crate) fn set_over_carrier(over_carrier: bool) {
    if OVER_CARRIER.swap(over_carrier, std::sync::atomic::Ordering::Relaxed) != over_carrier {
        SESSION_STATUS.bump();
    }
}

/// Latest in-tunnel egress verdict: `true` while the exit answers the client
/// and forwards nothing to the internet. Its own cell rather than a second
/// writer on [`PATH_HEALTH`], because the two publishers run on unrelated
/// cadences and either would erase the other's verdict; `getPathHealth`
/// composes them (see [`crate::egress_probe::compose_path_health`]).
static EGRESS_DEAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Publish an egress verdict for Kotlin to poll. Called from the probe task
/// spawned by [`crate::tunnel`].
#[cfg(feature = "tunnel")]
pub(crate) fn set_egress_dead(dead: bool) {
    EGRESS_DEAD.store(dead, std::sync::atomic::Ordering::Relaxed);
    SESSION_STATUS.bump();
}

/// Clear the egress verdict.
///
/// Deliberately NOT reset by the per-session teardown guard that clears
/// [`PATH_HEALTH`]: this verdict ENDS the session it fires on, and a flag
/// cleared by that very teardown would be gone before the Kotlin waiter reads
/// the drop. It survives until a fresh connect attempt re-arms the probe, or
/// the user tears the tunnel down.
pub(crate) fn reset_egress_dead() {
    EGRESS_DEAD.store(false, std::sync::atomic::Ordering::Relaxed);
    SESSION_STATUS.bump();
}

/// Latest NAT-PMP port-forwarding status as a JSON string, read by Kotlin
/// via `getNatPmpStatus()` on every status wake. Empty = idle (no active
/// mapping). The session-side NAT-PMP refresh loop writes transitions here via
/// [`set_natpmp_status`]; teardown clears it via [`reset_natpmp_status`].
/// `parking_lot::Mutex::new` is const, so no lazy init is needed.
static NATPMP_STATUS: Mutex<String> = Mutex::new(String::new());

/// Wake the Kotlin status waiter for a fact that rides the status wake
/// without being the status (the route statuses of "Country per app").
pub(crate) fn bump_status() {
    SESSION_STATUS.bump();
}

/// Store the latest NAT-PMP status JSON. Called from the session refresh
/// loop. `pub(crate)` so [`crate::tunnel`] can reach it.
#[cfg_attr(not(all(target_os = "android", feature = "tunnel")), allow(dead_code))]
pub(crate) fn set_natpmp_status(json: String) {
    *NATPMP_STATUS.lock() = json;
    SESSION_STATUS.bump();
}

/// Reset the NAT-PMP status to idle (empty). Called on teardown.
#[cfg_attr(not(all(target_os = "android", feature = "tunnel")), allow(dead_code))]
pub(crate) fn reset_natpmp_status() {
    NATPMP_STATUS.lock().clear();
    SESSION_STATUS.bump();
}

/// Opaque handle stored while a tunnel is alive. The cancel sender lets
/// `disconnectTunnel` tear down the Quinn task gracefully. With the
/// `tunnel` feature on, we additionally pin the spawned task handle so
/// it stays alive after the JNI entry returns.
struct TunnelHandle {
    _cancel_tx: oneshot::Sender<()>,
    #[cfg(feature = "tunnel")]
    task: tokio::task::JoinHandle<()>,
}

/// The task of the session `disconnectTunnel` last wound down, parked here so
/// `awaitTunnelClosed` can wait for it to actually finish.
///
/// Dropping a `JoinHandle` only DETACHES the task, so the old teardown
/// returned while the session was still winding down. Dialling the next
/// session in that window registers it on the exit while the previous one
/// still holds the sticky inner IP, and the exit's takeover rule then decides
/// which of the two keeps the downlink. The desktop daemon has never had this
/// race: its `DisconnectingState` waits for the tunnel close event before
/// reconnecting.
#[cfg(feature = "tunnel")]
static CLOSING_TASK: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);

// ---------------------------------------------------------------------------
// Logging
// ---------------------------------------------------------------------------

/// Initialise Rust-side logging and the shared tokio runtime.
///
/// Must be called once at process start (typically from
/// `WarrenApplication.onCreate`). Idempotent calls are no-ops.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_initLogger(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    files_directory: JString<'_>,
) {
    let env = JnixEnv::from(env);
    let files_dir = pathbuf_from_java(&env, files_directory.into());

    if RUNTIME.get().is_none() {
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(err) => {
                let _ = env.throw(format!("Failed to create Tokio runtime: {err}"));
                return;
            }
        };
        let _ = RUNTIME.set(rt);
    }

    if let Err(err) = init_log_file(&files_dir) {
        let _ = env.throw(format!("Failed to init log file: {:?}", err.kind()));
        return;
    }

    // The files dir doubles as the home of the persisted v7 token bundle
    // (app-private, allowBackup=false); captured here because no other JNI
    // call carries it.
    #[cfg(feature = "tunnel")]
    crate::token_provider::set_app_files_dir(&files_dir);
    // The device identity lives beside the token rotation (warren-core doc
    // 115), in the same directory.
    #[cfg(feature = "tunnel")]
    crate::devices::install_in(&files_dir);
    // The strike ledger lives beside the token bundle, in the same private,
    // never-backed-up directory.
    #[cfg(feature = "tunnel")]
    crate::standing::init(&files_dir);
    let _ = VERSION_METADATA_FLOOR.set(mullvad_update::version::MetadataVersionFloor::at(
        files_dir.join("version-metadata-floor"),
    ));

    log_panics::init();
    log::info!("Warren JNI logger initialised in {}", files_dir.display());
}

fn init_log_file(files_dir: &Path) -> std::io::Result<()> {
    // Every Rust record goes to logcat (debug and up, tag `WarrenJni`, the
    // `adb logcat -s WarrenJni:V` view) AND to a rotating file under the app's
    // files dir (info and up), which is what a problem report can carry: a
    // reboot empties logcat, and the failure a user reports usually happened
    // before they thought of reporting it. Idempotent: a second call keeps
    // the first logger (a process has one), so re-triggering `initLogger`
    // after a service restart never panics.
    // A second call (the VPN service after the application, or a process
    // that re-triggers the init) must touch nothing: opening the sink again
    // would rotate the live file out from under the logger already writing it.
    if RUST_LOG_DIR.get().is_some() {
        return Ok(());
    }
    let dir = files_dir.join(crate::rust_log::RUST_LOG_DIR_NAME);
    let sink = crate::rust_log::FileSink::open(&dir)?;
    let logcat = android_logger::AndroidLogger::new(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Debug)
            .with_tag("WarrenJni"),
    );
    let tee = crate::rust_log::Tee { logcat, file: sink };
    if log::set_boxed_logger(Box::new(tee)).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
    let _ = RUST_LOG_DIR.set(dir);
    Ok(())
}

// ---------------------------------------------------------------------------
// BIP39 mnemonic + Ed25519 wallet (warren-identity)
// ---------------------------------------------------------------------------

/// Generate a fresh BIP39 English mnemonic at the engine's new-wallet length.
/// Returns the phrase as a space-separated UTF-8 string. The mnemonic is
/// **never persisted by Rust** -
/// the Kotlin caller is responsible for storing it via Android Keystore /
/// EncryptedSharedPreferences.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_generateMnemonic(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    let phrase = crate::wallet::generate_mnemonic();
    match env.new_string(phrase) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// Import an existing BIP39 mnemonic and return the derived Ed25519 public
/// key (32 bytes). The mnemonic string is **borrowed** for the call only.
/// On parse error, throws a Java exception and returns null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_importMnemonic<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
) -> jbyteArray {
    let env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&env, mnemonic));
    let pubkey = match crate::wallet::pubkey_from_mnemonic(&phrase) {
        Ok(p) => p,
        Err(e) => {
            let _ = env.throw(e.to_string());
            return std::ptr::null_mut();
        }
    };
    new_byte_array_from(&env, &pubkey)
}

/// Convenience wrapper: derive the wallet pubkey and return it as a
/// Warren **SS58 address** (`wb…`, network prefix 13295). This is the
/// canonical string form of the Warren wallet identity - the value the
/// `X-Warren-PubKey` request header carries and the Kotlin wallet
/// repository stores, so the caller can pass the result straight through.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_mnemonicPubkeySs58<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
) -> jstring {
    let env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&env, mnemonic));
    let ss58_str = match crate::wallet::pubkey_ss58_from_mnemonic(&phrase) {
        Ok(s) => s,
        Err(e) => {
            let _ = env.throw(e.to_string());
            return std::ptr::null_mut();
        }
    };
    match env.new_string(ss58_str) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// Whether `word` is a word of any BIP-39 wordlist, as the engine's phrase
/// reader matches it. The import screens call it on each completed word; the
/// word is never logged.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_isPhraseWord<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    word: JString<'local>,
) -> jboolean {
    let env = JnixEnv::from(env);
    let word = Zeroizing::new(String::from_java(&env, word));
    jboolean::from(crate::wallet::is_phrase_word(&word))
}

/// Sign `canonicalMessage` bytes with the Ed25519 signing key derived from
/// `mnemonic`. Returns a 64-byte signature suitable for the
/// `X-Warren-Signature` header (cf. `warren-identity::auth`).
///
/// The mnemonic is passed per-call rather than cached in a static so the
/// secret never lives in Rust memory beyond the signing call.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_signRequest<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    canonical_message: jbyteArray,
) -> jbyteArray {
    let env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&env, mnemonic));
    let msg = match env.convert_byte_array(canonical_message) {
        Ok(v) => v,
        Err(e) => {
            let _ = env.throw(format!("convert_byte_array failed: {e}"));
            return std::ptr::null_mut();
        }
    };
    let sig = match crate::wallet::sign_message(&phrase, &msg) {
        Ok(s) => s,
        Err(e) => {
            let _ = env.throw(e.to_string());
            return std::ptr::null_mut();
        }
    };
    new_byte_array_from(&env, &sig)
}

/// Build the canonical `X-Warren-*` request message from its 5 fields and
/// sign it with the key derived from `mnemonic`. Returns the 64-byte
/// signature.
///
/// This is the recommended entry point for API request authentication:
/// it keeps the canonical byte-format ownership in Rust
/// (`warren_identity::auth::canonical_message`), so a future schema bump
/// only needs a single touch site, not one per client platform.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_signCanonicalRequest<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    method: JString<'local>,
    path: JString<'local>,
    timestamp: jlong,
    nonce_hex: JString<'local>,
    body_hash_hex: JString<'local>,
) -> jbyteArray {
    let env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&env, mnemonic));
    let method = String::from_java(&env, method);
    let path = String::from_java(&env, path);
    let nonce_hex = String::from_java(&env, nonce_hex);
    let body_hash_hex = String::from_java(&env, body_hash_hex);
    if timestamp < 0 {
        let _ = env.throw(format!("timestamp must be >= 0, got {timestamp}"));
        return std::ptr::null_mut();
    }
    let sig = match crate::wallet::sign_canonical_request(
        &phrase,
        &method,
        &path,
        timestamp as u64,
        &nonce_hex,
        &body_hash_hex,
    ) {
        Ok(s) => s,
        Err(e) => {
            let _ = env.throw(e.to_string());
            return std::ptr::null_mut();
        }
    };
    new_byte_array_from(&env, &sig)
}

/// Allocate a Java `byte[]` and copy `bytes` into it. Returns a null pointer
/// (and leaves any pending JVM exception unchanged) on allocation failure.
fn new_byte_array_from(env: &JnixEnv<'_>, bytes: &[u8]) -> jbyteArray {
    let len = bytes.len() as i32;
    let arr = match env.new_byte_array(len) {
        Ok(a) => a,
        Err(_) => return std::ptr::null_mut(),
    };
    // SAFETY: `bytes` are read-only and len matches the allocation. The
    // sign-cast goes through `as i8` to satisfy the `&[i8]` JNI signature
    // without touching the underlying bytes.
    let i8_view: &[i8] =
        unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast::<i8>(), bytes.len()) };
    if env.set_byte_array_region(arr, 0, i8_view).is_err() {
        return std::ptr::null_mut();
    }
    arr
}

// ---------------------------------------------------------------------------
// Tunnel lifecycle (warren-tunnel + warrenguard-multihop)
// ---------------------------------------------------------------------------

/// Start a Warren Quinn tunnel.
///
/// Called by `WarrenQuinnAdapter` once Kotlin has obtained a TUN
/// `ParcelFileDescriptor` from `VpnService.Builder.establish()`. The
/// caller passes:
///   - `tun_fd`: the raw file descriptor (duplicated by Kotlin so we own
///     this lifetime).
///   - `config_json`: serde-encoded `WarrenTunnelConfig` (exit pubkey, exit
///     IP:port, optional multi-hop entry, optional DAITA spec, bypass
///     CIDRs, NAT-PMP enable, wallet pubkey).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_connectTunnel<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    vpn_service: JObject<'local>,
    tun_fd: jint,
    mnemonic: JString<'local>,
    config_json: JString<'local>,
) -> jint {
    // parking_lot::Mutex::lock() returns the guard directly - no poisoning,
    // no Result to unwrap.
    let mut slot = ACTIVE_TUNNEL.lock();
    if slot.is_some() {
        let _ = env.throw("Tunnel already running");
        return -1;
    }

    let jnix_env = JnixEnv::from(env);
    let config_str = String::from_java(&jnix_env, config_json);

    #[cfg(feature = "tunnel")]
    {
        use std::os::fd::{FromRawFd, OwnedFd};

        use crate::redial::SessionStatus;

        if tun_fd < 0 {
            let _ = jnix_env.throw(format!("invalid tun_fd: {tun_fd}"));
            return -1;
        }
        let config = match crate::tunnel::parse_config(&config_str) {
            Ok(c) => c,
            Err(e) => {
                let _ = jnix_env.throw(format!("invalid tunnel config JSON: {e}"));
                return -1;
            }
        };

        let runtime = match RUNTIME.get() {
            Some(rt) => rt,
            None => {
                let _ = jnix_env.throw("initLogger() must be called before connectTunnel()");
                return -1;
            }
        };

        // SAFETY: Kotlin passes a freshly `detachFd()`-ed fd whose ownership
        // is now transferred to us. The fd is closed when AndroidTun drops.
        let owned: OwnedFd = unsafe { OwnedFd::from_raw_fd(tun_fd) };
        // `AndroidTun::from_fd` registers the fd with tokio's reactor through
        // `AsyncFd::new`, which panics ("there is no reactor running, must be
        // called from the context of a Tokio 1.x runtime") unless a runtime is
        // entered on the current thread. The JNI thread is not a runtime
        // worker, so enter the shared RUNTIME for the registration. Do NOT move
        // from_fd back before this guard, it crashes the whole process.
        let tun = {
            let _runtime_guard = runtime.enter();
            match warrenguard_transport::AndroidTun::from_fd(owned) {
                Ok(t) => t,
                Err(e) => {
                    let _ = jnix_env.throw(format!("AndroidTun::from_fd failed: {e}"));
                    return -1;
                }
            }
        };

        // Derive the signing key synchronously at the JNI boundary,
        // before any async task is spawned.  The mnemonic is wrapped in
        // Zeroizing so it is wiped immediately after key derivation - it never
        // enters the async task nor persists for the session lifetime.
        let mnemonic_zeroing = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
        // The seed is zeroized on drop: the session drops it once its token
        // and entitlement mints are built from it.
        let wallet_seed = match warren_identity::seed_from_mnemonic(&mnemonic_zeroing) {
            Ok(seed) => seed,
            Err(e) => {
                let _ = jnix_env.throw(format!("wallet key derive failed: {e}"));
                return -1;
            }
        };
        let session_blinding =
            match crate::wallet::session_blinding_from_mnemonic(&mnemonic_zeroing) {
                Ok(k) => k,
                Err(e) => {
                    let _ = jnix_env.throw(format!("wallet key derive failed: {e}"));
                    return -1;
                }
            };
        let entitlement_blinding =
            match crate::wallet::entitlement_blinding_from_mnemonic(&mnemonic_zeroing) {
                Ok(k) => k,
                Err(e) => {
                    let _ = jnix_env.throw(format!("wallet key derive failed: {e}"));
                    return -1;
                }
            };
        // mnemonic_zeroing is dropped (and zeroized) here.
        drop(mnemonic_zeroing);

        // Register the VpnService socket protector before the session can
        // bind its Quinn socket. Without this the tunnel's own UDP socket is
        // routed into the TUN it creates (a loop) and the handshake never
        // leaves the device. The protector attaches the calling tokio thread
        // to the JVM and invokes `VpnService.protect(int)`.
        match register_socket_protector(&jnix_env, vpn_service) {
            Ok(()) => {}
            Err(e) => {
                let _ = jnix_env.throw(format!("failed to install socket protector: {e}"));
                return -1;
            }
        }

        let (cancel_tx, cancel_rx) = oneshot::channel();
        // Reset status to Connecting before spawning so the Kotlin side reads
        // it deterministically right after this JNI returns.
        SESSION_STATUS.store(SessionStatus::Connecting as i32);

        let task = runtime.spawn(crate::tunnel::run_session(
            tun,
            wallet_seed,
            session_blinding,
            entitlement_blinding,
            config,
            &SESSION_STATUS,
            cancel_rx,
        ));

        *slot = Some(TunnelHandle {
            _cancel_tx: cancel_tx,
            task,
        });
        // The VpnService routes are installed by now: whatever the API pool
        // holds was opened on the physical network and is dead.
        retire_api_transport();
        0
    }
    #[cfg(not(feature = "tunnel"))]
    {
        let _ = (vpn_service, tun_fd, mnemonic, config_str);
        let _ = jnix_env.throw("warren-jni built without the `tunnel` feature");
        -1
    }
}

/// Registers the service's socket protector and physical resolver
/// ([`register_socket_protector`]) with its first interface, before any
/// session: a kill switch up before the first connect (an always-on start)
/// already sends its protected requests (the list reads of an outage, the
/// incident reports) on the physical network, resolved there. Each connect
/// registers them again for the service instance it runs under.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_registerVpnService<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    vpn_service: JObject<'local>,
) {
    #[cfg(feature = "tunnel")]
    {
        // Before the attempt: a registration that fails leaves the protected
        // requests failing closed, never resolving through the system
        // resolver, which answers through this app's interface.
        crate::protected_transport::require_physical_resolver();
        let jnix_env = JnixEnv::from(env);
        if let Err(e) = register_socket_protector(&jnix_env, vpn_service) {
            log::error!("socket protector registration failed: {e}");
        }
    }
    #[cfg(not(feature = "tunnel"))]
    {
        let _ = (env, vpn_service);
    }
}

/// Installs the process-wide [`warrenguard_transport::socket_protect`] protector
/// backed by `VpnService.protect`. The protector captures the JVM handle
/// and a global ref to the service so the tunnel's Quinn socket can be
/// protected from any tokio worker thread: it attaches that thread to the
/// JVM and calls `VpnService.protect(int)` on the fd, returning the
/// boolean result. Re-registered per connect so it tracks the current
/// service instance.
#[cfg(feature = "tunnel")]
fn register_socket_protector(
    env: &JnixEnv<'_>,
    vpn_service: JObject<'_>,
) -> Result<(), jnix::jni::errors::Error> {
    use std::os::fd::RawFd;
    use std::sync::Arc;

    let vm = env.get_java_vm()?;
    let service_ref = env.new_global_ref(vpn_service)?;
    let vm_for_resolver = std::sync::Arc::new(env.get_java_vm()?);
    let service_for_resolver = service_ref.clone();
    let protector: warrenguard_transport::socket_protect::SocketProtector =
        Arc::new(move |fd: RawFd| -> bool {
            let guard = match vm.attach_current_thread() {
                Ok(g) => g,
                Err(e) => {
                    log::error!("socket protect: attach_current_thread failed: {e}");
                    return false;
                }
            };
            match guard.call_method(
                service_ref.as_obj(),
                "protect",
                "(I)Z",
                &[JValue::Int(fd as jint)],
            ) {
                Ok(v) => v.z().unwrap_or(false),
                Err(e) => {
                    log::error!("VpnService.protect call failed: {e}");
                    false
                }
            }
        });
    warrenguard_transport::socket_protect::set_protector(protector);
    register_physical_resolver(&vm_for_resolver, service_for_resolver);
    Ok(())
}

/// Installs the service's resolver for the API host on the physical network
/// (`crate::protected_transport::PhysicalResolver`): every protected socket of
/// the process dials an address that network answered, never one the system
/// resolver answered through this app's VPN. Calls the service's
/// `physicalNetworkHandle()` and `resolveOnPhysicalNetwork(long, String)`
/// from the calling thread, attached to the JVM. No address is logged.
#[cfg(feature = "tunnel")]
fn register_physical_resolver(
    vm: &std::sync::Arc<jnix::jni::JavaVM>,
    service: jnix::jni::objects::GlobalRef,
) {
    use std::sync::Arc;

    let service = Arc::new(service);
    let network_vm = Arc::clone(vm);
    let network_service = Arc::clone(&service);
    let lookup_vm = Arc::clone(vm);
    let lookup_service = service;
    crate::protected_transport::set_physical_resolver(
        crate::protected_transport::PhysicalResolver {
            network: Arc::new(move || {
                let env = network_vm.attach_current_thread().ok()?;
                let handle = env
                    .call_method(
                        network_service.as_obj(),
                        "physicalNetworkHandle",
                        "()J",
                        &[],
                    )
                    .ok()?
                    .j()
                    .ok()?;
                (handle != 0).then_some(handle)
            }),
            lookup: Arc::new(move |network, host| {
                let env = lookup_vm.attach_current_thread().ok()?;
                let host = env.new_string(host).ok()?;
                let answer = env
                    .call_method(
                        lookup_service.as_obj(),
                        "resolveOnPhysicalNetwork",
                        "(JLjava/lang/String;)Ljava/lang/String;",
                        &[JValue::Long(network), JValue::Object(host.into())],
                    )
                    .ok()?
                    .l()
                    .ok()?;
                if answer.is_null() {
                    return None;
                }
                let text: String = env.get_string(answer.into()).ok()?.into();
                Some(
                    text.lines()
                        .filter_map(|line| line.trim().parse::<std::net::IpAddr>().ok())
                        .collect(),
                )
            }),
        },
    );
}

/// Stop the active tunnel. No-op if none is running.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_disconnectTunnel(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    // parking_lot::Mutex::lock() returns the guard directly - no poisoning,
    // no Result to unwrap.
    if let Some(_handle) = ACTIVE_TUNNEL.lock().take() {
        // Park the task so `awaitTunnelClosed` can wait for the wind-down to
        // finish; dropping the handle here would only detach it.
        #[cfg(feature = "tunnel")]
        {
            *CLOSING_TASK.lock() = Some(_handle.task);
        }
        // Dropping `_cancel_tx` notifies the Quinn task to wind down. The
        // task itself flips `SESSION_STATUS` back to Disconnected when its
        // `tokio::select!` falls through; we also do it here for symmetry
        // so the status flip is observable even before the task wakes.
        SESSION_STATUS.store(crate::redial::SessionStatus::Disconnected as i32);
        POST_QUANTUM_SEAL.store(false, std::sync::atomic::Ordering::Relaxed);
        OVER_CARRIER.store(false, std::sync::atomic::Ordering::Relaxed);
        reset_natpmp_status();
        reset_path_health();
        reset_egress_dead();
        // The routes go with the interface: connections pooled through the
        // tunnel are dead the same way the pre-TUN ones were at connect.
        retire_api_transport();
    }
}

/// Closes the app's own API pool, the connections and the requests under way
/// on it, while the session that carries them still runs: the Kotlin adapter
/// calls it before a reconnect or a move stops the session, so their close
/// goes through the tunnel instead of leaving on the physical network once the
/// interface is gone.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_retireApiPool(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    retire_api_transport();
}

/// Report an underlying-network handover (Wi-Fi to cellular and back) to the
/// migration watchdog, which rebinds the live QUIC endpoint and revalidates the
/// path instead of re-handshaking. When the path cannot be recovered the
/// watchdog ends the session, so `getTunnelStatus()` reports `Disconnected` and
/// the Kotlin fail-closed policy runs its own handover fallback: this front-runs
/// that policy, it never replaces it.
///
/// Handle-free on purpose: the Kotlin `NetworkCallback` holds no tunnel handle,
/// and only one tunnel runs at a time. A no-op when no session is running.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_notifyNetworkChanged(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    #[cfg(feature = "tunnel")]
    crate::migration::notify_path_change();
    // The API pool's connections were opened on the network just left.
    retire_api_transport();
}

/// Returns the latest NAT-PMP port-forwarding status as a JSON string.
/// Shape: `{"state":"idle"|"requesting"|"mapped"|"rate_limited"|"failed",
/// "external_port":u16?, "lifetime_secs":u32?, "retry_after_secs":u16?,
/// "reason":"..."?}`. Read by Kotlin alongside `getTunnelStatus()` on every
/// status wake.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_getNatPmpStatus(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    let json = {
        let guard = NATPMP_STATUS.lock();
        if guard.is_empty() {
            "{\"state\":\"idle\"}".to_owned()
        } else {
            guard.clone()
        }
    };
    match env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// The compiled product environment's anchor table
/// (`crate::product::product_anchors_json`), so Kotlin can hold the flavor's
/// `BuildConfig` copies of the scheme, the application id and the hosts to
/// the Rust reference. Pure: needs neither the logger nor the runtime.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_productAnchorsJson(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    match env.new_string(crate::product::product_anchors_json()) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// Returns 0 = disconnected, 1 = connecting, 2 = connected, 3 = reconnecting.
/// Matches the `WarrenTunnelState` Kotlin enum. Reads `SESSION_STATUS`
/// without taking the `ACTIVE_TUNNEL` mutex, so a read on every wake is
/// cheap.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_getTunnelStatus(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jint {
    SESSION_STATUS.load()
}

/// Blocks until the status generation differs from `last_seen` (a status
/// edge, a datapath verdict, a NAT-PMP transition or a landed redial), or
/// `timeout_ms` elapsed, and returns the generation the caller has now seen.
/// A caller that passes back what it received sleeps between changes; one
/// that passes a stale value returns at once, so nothing is ever missed
/// between two reads.
///
/// The wait parks the calling Java thread on the shared runtime, the same
/// way `awaitTunnelClosed` does: call it from a thread that may block, never
/// from the main thread. Without a runtime (no `initLogger` yet) the call
/// sleeps for the timeout so a caller cannot spin.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_awaitStatusChange(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    last_seen: jlong,
    timeout_ms: jint,
) -> jlong {
    let timeout = std::time::Duration::from_millis(timeout_ms.max(0) as u64);
    let last_seen = last_seen.max(0) as u64;
    let Some(runtime) = RUNTIME.get() else {
        std::thread::sleep(timeout);
        return SESSION_STATUS.generation() as jlong;
    };
    runtime.block_on(async {
        tokio::time::timeout(timeout, SESSION_STATUS.changed_since(last_seen))
            .await
            .unwrap_or_else(|_| SESSION_STATUS.generation())
    }) as jlong
}

/// Returns the number of automatic in-session recoveries (redial success
/// after a session loss) since process start. Monotonic; read by Kotlin
/// alongside `getTunnelStatus()` on every status wake to drive the
/// "Reconnections" detail row.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_getAutoRecoveryCount(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jint {
    AUTO_RECOVERY_COUNT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Waits for the session `disconnectTunnel` wound down to actually finish,
/// up to `timeout_ms`. Returns `1` when it is gone (or there was nothing to
/// wait for), `0` on timeout.
///
/// Callers dial the next session only after this returns: registering a new
/// session while the previous one still holds the sticky inner IP is what made
/// an in-place exit switch black-hole, because the exit then has two live
/// claims on one downlink route and its takeover rule picks one.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_awaitTunnelClosed(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    timeout_ms: jint,
) -> jint {
    let Some(task) = CLOSING_TASK.lock().take() else {
        return 1;
    };
    let Some(runtime) = RUNTIME.get() else {
        return 1;
    };
    let timeout = std::time::Duration::from_millis(timeout_ms.max(0) as u64);
    match runtime.block_on(async { tokio::time::timeout(timeout, task).await }) {
        Ok(_) => 1,
        Err(_) => {
            log::warn!("awaitTunnelClosed: previous session still winding down after the timeout");
            0
        }
    }
}

/// Returns the engine's current datapath verdict: `0` healthy, `1` large
/// frames dying (last-mile shrink), `2` both probe sizes dying (a wedged
/// datapath), `3` the exit answers the client but forwards nothing to the
/// internet. Read by Kotlin alongside `getTunnelStatus()` on every status
/// wake so the UI can stop claiming protection on a tunnel that carries
/// nothing.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_getPathHealth(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jint {
    let goodput = PATH_HEALTH.load(std::sync::atomic::Ordering::Relaxed);
    let egress_dead = EGRESS_DEAD.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "tunnel")]
    {
        crate::egress_probe::compose_path_health(goodput, egress_dead)
    }
    #[cfg(not(feature = "tunnel"))]
    {
        let _ = egress_dead;
        goodput
    }
}

/// Returns the "Reduced MTU" verdict: the usable inner payload in bytes once
/// the live path measured below the TUN MTU, `0` while it carries full-size
/// packets. Read by Kotlin alongside `getTunnelStatus()` on every status
/// wake.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_getEffectiveMtu(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jint {
    EFFECTIVE_MTU.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the running session seals post-quantum (see
/// [`POST_QUANTUM_SEAL`]). Read by Kotlin alongside `getTunnelStatus()` on
/// every status wake.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_isPostQuantumSealed(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jboolean {
    jboolean::from(POST_QUANTUM_SEAL.load(std::sync::atomic::Ordering::Relaxed))
}

/// Whether the running session rides the TLS-over-TCP carrier (see
/// [`OVER_CARRIER`]). Read by Kotlin alongside `getTunnelStatus()` on every
/// status wake.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_isOverCarrier(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jboolean {
    jboolean::from(OVER_CARRIER.load(std::sync::atomic::Ordering::Relaxed))
}

/// Returns a JSON-encoded array of [`RelayInfo`] objects describing the
/// available Warren exits. The Kotlin side parses this into a list of
/// `RelayInfo` and feeds the relay selector / location picker UI.
///
/// Fetches `GET /v1/exits` via the SDK's `warren-api` client, verifies
/// the embedded signature against the pinned server pubkey, and
/// projects each `JsonRelay` to the JSON shape Kotlin expects. The
/// fetch runs on the shared Tokio runtime initialised by `initLogger`.
///
/// On any failure (network, signature, server pubkey mismatch) the
/// JNI surface returns a single-entry fallback pointing at the
/// known-good `warren-exit-1` so the user is never left with an
/// empty picker on a flaky network. A `log::warn!` records the
/// failure for the operator.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_listRelays(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    let (_, json) = fetch_relays_or_fallback(unsigned_warren_client());
    match env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// [`Java_com_warrenbrowse_vpn_jni_WarrenJni_listRelays`] over a socket that
/// leaves on the physical network (`VpnService.protect`), for the reads the
/// list takes while no tunnel carries traffic: after a dial refusal and
/// during an outage, when the kill-switch blackhole captures every ordinary
/// socket of this app. Its socket connects only while the engine's published
/// status says no tunnel carries traffic, checked just before the connect: a read whose
/// connect came first finishes beside the tunnel that came up after it, for at
/// most the transport's 15 s. Blocks on the round trip: call it off the main
/// thread. Answers `{"answered":bool,"relays":[...]}`: whether the API
/// answered with a verified list, and the rows served.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_listRelaysOutsideTunnel(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    let (answered, relays) = fetch_relays_or_fallback(outside_tunnel_client());
    let json = crate::relay_catalog::read_envelope(answered, &relays);
    match env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// [`Java_com_warrenbrowse_vpn_jni_WarrenJni_listRelaysOutsideTunnel`] on the
/// app's ordinary socket, which a tunnel that is up carries: the reads taken
/// off a location pin while the session runs elsewhere, so they never go out
/// beside the tunnel. Same answer shape. Blocks on the round trip.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_listRelaysInTunnel(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    let (answered, relays) = fetch_relays_or_fallback(unsigned_warren_client());
    let json = crate::relay_catalog::read_envelope(answered, &relays);
    match env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// The session connected outside the location pin `pin` (Kotlin's encoded
/// `ExitPin`): the way back starts (`crate::pin_fallback::left`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_pinLeft<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    pin: JString<'local>,
) {
    let jnix_env = JnixEnv::from(env);
    crate::pin_fallback::left(&String::from_java(&jnix_env, pin));
}

/// The session is back on its location pin (`crate::pin_fallback::returned`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_pinReturned(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    crate::pin_fallback::returned();
}

/// What the session may do about the pin it left
/// (`crate::pin_fallback::decide`): -1 free, -2 stay, -3 return, or the
/// milliseconds the hold has left.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_pinDecide<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    pin: JString<'local>,
    servable: jboolean,
    fresh: jboolean,
) -> jlong {
    let jnix_env = JnixEnv::from(env);
    crate::pin_fallback::decide(
        &String::from_java(&jnix_env, pin),
        servable != 0,
        fresh != 0,
    )
}

/// Milliseconds to the next read of the list off the pin
/// (`crate::pin_fallback::poll_delay_ms`), -1 on the pin.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_pinPollDelayMillis(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    jitter: jdouble,
) -> jlong {
    crate::pin_fallback::poll_delay_ms(jitter)
}

/// Milliseconds from the start of an outage to the list read numbered `read`
/// (`crate::list_reads::outage_read_due_ms`). Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_outageReadDueMillis(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    read: jint,
    jitter: jdouble,
) -> jlong {
    crate::list_reads::outage_read_due_ms(read, jitter)
}

/// Milliseconds between the outage read numbered `read` and the one before
/// (`crate::list_reads::outage_read_gap_ms`). Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_outageReadGapMillis(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    read: jint,
) -> jlong {
    crate::list_reads::outage_read_gap_ms(read)
}

/// How long a tunnel must stay up to end an outage
/// (`crate::list_reads::outage_held_up_ms`). Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_outageHeldUpMillis(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jlong {
    crate::list_reads::outage_held_up_ms()
}

/// Whether a dial refusal asks for a list read
/// (`crate::list_reads::refusal_read_due`). Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_refusalReadDue(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    elapsed_ms: jlong,
    answered: jint,
    failures: jint,
    jitter: jdouble,
) -> jboolean {
    jboolean::from(crate::list_reads::refusal_read_due(
        elapsed_ms, answered, failures, jitter,
    ))
}

/// The dial refusals the engine reported in this process
/// (`crate::list_reads::refusals`). Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_dialRefusals(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jlong {
    i64::try_from(crate::list_reads::refusals()).unwrap_or(i64::MAX)
}

/// Whether the exit of `exit_pubkey_hex` may still be dialled over the
/// `listRelays` array Kotlin holds, judged now
/// (`crate::exit_pin::exit_dialable_json`). Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_exitDialable<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    relays_json: JString<'local>,
    exit_pubkey_hex: JString<'local>,
) -> jboolean {
    let jnix_env = JnixEnv::from(env);
    let relays = String::from_java(&jnix_env, relays_json);
    let exit = String::from_java(&jnix_env, exit_pubkey_hex);
    jboolean::from(crate::exit_pin::exit_dialable_json(&relays, &exit))
}

/// The raw signed multi-hop directory (`GET /v2/multihop/directory`, frozen
/// `/v1` on an older backend) as its
/// verbatim JSON, or an empty string when none is available.
///
/// Served from the process cache while the copy is under an hour old and
/// still valid (the daemon's refresh cadence, `crate::directory_cache`), so
/// an exit switch dials without a round trip; fetched otherwise. Called from
/// Kotlin BEFORE the VpnService TUN is established so a fetch egresses the
/// physical network. A fetch issued from inside the tunnel session (after the
/// TUN is up) is captured by the half-open tunnel and blackholed, which is
/// exactly why `run_multi_hop_session` must NOT fetch this itself but receive
/// the blob through the tunnel config. The blob's signature, version and
/// expiry are verified Rust-side in `run_multi_hop_session` on every dial.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_fetchMultihopDirectory(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    let raw = fetch_multihop_directory_raw();
    match env.new_string(raw) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// The address families the entries a circuit to `exit_pubkey_hex` may use
/// publish, as a bitmask (`1` IPv4, `2` IPv6, `0` nothing usable), read off
/// the VERIFIED directory Kotlin already holds: the pinned entry country's
/// nodes (or every node distinct from the exit, or the exit itself on a
/// one-hop circuit), the same candidates the dial chooses among
/// (`crate::entry_families::candidate_families`). The retry loop parks only
/// when the device's network shares no family with this answer, so the
/// precise "no dialable network" cause fires whenever no candidate entry can
/// be dialed, whatever the rest of the fleet publishes.
///
/// `entry_country` and `entry_relay_pubkey_hex` are empty for "none". Pure:
/// no logger, no runtime, no network, and nothing of the directory is
/// logged. An unverifiable blob or an exit it does not list answers `0`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_circuitEntryFamilies<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    directory_raw: JString<'local>,
    exit_pubkey_hex: JString<'local>,
    two_hop: jboolean,
    entry_country: JString<'local>,
    entry_relay_pubkey_hex: JString<'local>,
) -> jint {
    let jnix_env = JnixEnv::from(env);
    let raw = String::from_java(&jnix_env, directory_raw);
    let Ok(exit) =
        warrenguard_wire::WarrenPubkey::from_hex(&String::from_java(&jnix_env, exit_pubkey_hex))
    else {
        return 0;
    };
    let entry_country = String::from_java(&jnix_env, entry_country);
    let want_entry = warrenguard_wire::WarrenPubkey::from_hex(&String::from_java(
        &jnix_env,
        entry_relay_pubkey_hex,
    ))
    .ok();
    match crate::product::verify_multihop_directory(&raw) {
        Ok(directory) => crate::entry_families::candidate_families(
            &directory,
            exit.as_bytes(),
            two_hop != 0,
            want_entry
                .as_ref()
                .map(warrenguard_wire::WarrenPubkey::as_bytes),
            Some(entry_country.as_str()),
        ),
        Err(_) => 0,
    }
}

/// The exit a location pin dials, chosen over the relay list Kotlin hands
/// back in the `listRelays` schema, with the shared
/// `warren_discovery_core::pick_exit` rule (`crate::exit_pin`). Returns
/// `{"index":n}` or `{"index":null}`. Pure: needs neither the logger nor
/// the runtime, and logs no value of either input.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_resolveExitPin<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    pin_json: JString<'local>,
    relays_json: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let pin = String::from_java(&jnix_env, pin_json);
    let relays = String::from_java(&jnix_env, relays_json);
    let json = crate::exit_pin::resolve_exit_pin_json(&pin, &relays, &exits_below_floor());
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// Whether the session's entry sits outside the entry country the user pinned
/// (`crate::pin_fallback::entry_outside_pin`): read with Connected, it names
/// the session as moved off its pin, as the desktop does. Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_entryOutsidePin(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jboolean {
    jboolean::from(crate::pin_fallback::entry_outside_pin())
}

/// Whether the pinned entry `country` has a node a session moved off it may go
/// back to, by the rule the dial takes its entry with: not the exit the return
/// goes to (`exit_pubkey_hex`, empty when the return does not know it), shown
/// by the list Kotlin holds (`relays_json`) as a candidate, and routed by this
/// network, probed as the dial probes
/// (`crate::exit_pin::entry_country_serves_a_return`). With no directory held,
/// nothing is known of the entries: false, so no return fires (and no notice is
/// announced again) on a country nothing says serves.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_entryCountryServable<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    country: JString<'local>,
    exit_pubkey_hex: JString<'local>,
    relays_json: JString<'local>,
) -> jboolean {
    let jnix_env = JnixEnv::from(env);
    let country = String::from_java(&jnix_env, country);
    let exit_hex = String::from_java(&jnix_env, exit_pubkey_hex);
    let relays = String::from_java(&jnix_env, relays_json);
    let Some(directory) = cached_directory() else {
        return jboolean::from(false);
    };
    let nodes: Vec<([u8; 32], String)> = directory
        .nodes
        .iter()
        .map(|node| (node.exit.exit_ed25519_pubkey, node.country.clone()))
        .collect();
    let exit: Option<[u8; 32]> = hex::decode(exit_hex.trim())
        .ok()
        .and_then(|bytes| bytes.try_into().ok());
    let reachable = |candidates: &[usize]| {
        #[cfg(feature = "tunnel")]
        {
            crate::circuit_select::probe_reachable(
                |i| &directory.nodes[i].relay,
                candidates,
                std::net::SocketAddr::from(([0, 0, 0, 0], 0)),
            )
        }
        #[cfg(not(feature = "tunnel"))]
        {
            candidates.to_vec()
        }
    };
    jboolean::from(crate::exit_pin::entry_country_serves_a_return(
        &nodes,
        Some(&relays),
        &country,
        exit.as_ref(),
        reachable,
        now_unix_secs(),
    ))
}

/// [`Java_com_warrenbrowse_vpn_jni_WarrenJni_resolveExitPin`] for the return
/// to a pin a withdrawal moved the session off: only an exit the list shows
/// as a candidate counts (`crate::exit_pin::resolve_exit_pin_for_return_json`).
/// Same shapes. Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_resolveExitPinForReturn<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    pin_json: JString<'local>,
    relays_json: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let pin = String::from_java(&jnix_env, pin_json);
    let relays = String::from_java(&jnix_env, relays_json);
    let json =
        crate::exit_pin::resolve_exit_pin_for_return_json(&pin, &relays, &exits_below_floor());
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// The exit an unpinned dial goes to
/// (`crate::exit_pin::resolve_automatic_exit`): the shared pick among the
/// active rows of `exit_country`, and among every active row when that
/// country has none. An empty `exit_country` means none preferred. Same
/// answer shape as `resolveExitPin`. Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_resolveAutomaticExit<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    exit_country: JString<'local>,
    relays_json: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let exit_country = String::from_java(&jnix_env, exit_country);
    let relays = String::from_java(&jnix_env, relays_json);
    let json =
        crate::exit_pin::resolve_automatic_exit_json(&exit_country, &relays, &exits_below_floor());
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// The exit a drop retry moves to (`crate::exit_pin::resolve_failover_exit`):
/// same JSON shapes and answer as `resolveExitPin`; an empty `exit_country`
/// means none preferred. Pure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_resolveFailoverExit<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    pin_json: JString<'local>,
    exit_country: JString<'local>,
    relays_json: JString<'local>,
    failed_exit_pubkey_hex: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let pin = String::from_java(&jnix_env, pin_json);
    let exit_country = String::from_java(&jnix_env, exit_country);
    let relays = String::from_java(&jnix_env, relays_json);
    let failed = String::from_java(&jnix_env, failed_exit_pubkey_hex);
    let json = crate::exit_pin::resolve_failover_exit_json(
        &pin,
        &exit_country,
        &relays,
        &failed,
        &exits_below_floor(),
    );
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// The one reqwest stack every API call that leaves on an ordinary socket
/// rides (the unsigned client, the signed subscription read, the network
/// descriptor): one connection pool and one root store per process instead
/// of one per call. Retired at every TUN transition and handover
/// ([`retire_api_transport`]) so no pooled connection outlives the network
/// it was opened on; see `crate::api_transport`.
#[cfg(target_os = "android")]
static API_TRANSPORT: crate::api_transport::TransportSlot<
    warren_api::reqwest_transport::ReqwestTransport,
> = crate::api_transport::TransportSlot::new(warren_api::reqwest_transport::ReqwestTransport::new);

#[cfg(target_os = "android")]
type ApiTransport =
    crate::api_transport::SharedTransport<warren_api::reqwest_transport::ReqwestTransport>;

/// A handle on the shared stack; a client built around it keeps working
/// across retirements.
#[cfg(target_os = "android")]
const fn api_transport() -> ApiTransport {
    crate::api_transport::SharedTransport::new(&API_TRANSPORT)
}

/// Drops the pooled API connections. Called on every TUN transition and
/// network handover: a TCP flow opened on the physical network dies silently
/// once the VpnService routes carry it through the exit (the server sees a
/// new source address), and the first request that reused it waited out the
/// whole 15 s transport timeout, twice per exit switch.
#[cfg(target_os = "android")]
fn retire_api_transport() {
    API_TRANSPORT.retire();
}

/// The kept clients of the wallets over the shared API stack.
#[cfg(target_os = "android")]
static API_CLIENTS: crate::api_auth::WalletClients<ApiTransport> =
    crate::api_auth::WalletClients::new();

/// The kept client of the wallet of `mnemonic` over the shared API stack,
/// authenticating under `/v2` ([`crate::api_auth`]).
#[cfg(target_os = "android")]
fn api_client(
    mnemonic: &str,
) -> Result<std::sync::Arc<warren_api::WarrenApiClient<ApiTransport>>, warren_identity::MnemonicError>
{
    crate::api_auth::wallet_client(&API_CLIENTS, PRODUCT_API_URL, mnemonic, api_transport)
}

/// The kept clients of the wallets over the protected transport.
#[cfg(target_os = "android")]
static PROTECTED_CLIENTS: crate::api_auth::WalletClients<IncidentTransport> =
    crate::api_auth::WalletClients::new();

/// The kept client of the wallet of `mnemonic` over the protected transport
/// ([`incident_transport`]), authenticating under `/v2`.
#[cfg(target_os = "android")]
fn protected_client(
    mnemonic: &str,
) -> Result<
    std::sync::Arc<warren_api::WarrenApiClient<IncidentTransport>>,
    warren_identity::MnemonicError,
> {
    crate::api_auth::wallet_client(
        &PROTECTED_CLIENTS,
        PRODUCT_API_URL,
        mnemonic,
        incident_transport,
    )
}

#[cfg(target_os = "android")]
static UNSIGNED_CLIENT: OnceLock<warren_api::WarrenApiClient<ApiTransport>> = OnceLock::new();

/// The shared `WarrenApiClient` for the unsigned, no-mnemonic-available
/// endpoints (`GET /v1/exits`, `GET /v1/multihop/directory`). The identity
/// is only used by SIGNED methods, so a fixed placeholder is harmless here
/// and documents the no-sign contract (mirrors warren-core's
/// `WarrenApiClient::new_unsigned` zero-key sentinel).
#[cfg(target_os = "android")]
fn unsigned_warren_client() -> &'static warren_api::WarrenApiClient<ApiTransport> {
    UNSIGNED_CLIENT.get_or_init(|| {
        warren_api::WarrenApiClient::new(
            PRODUCT_API_URL.to_owned(),
            warren_identity::WarrenIdentity::from_seed(&[0u8; 32]),
            api_transport(),
        )
    })
}

/// The last good directory and when it was fetched; see `crate::directory_cache`.
#[cfg(target_os = "android")]
static DIRECTORY_CACHE: crate::directory_cache::DirectoryCache =
    crate::directory_cache::DirectoryCache::new();

/// Raw signed multi-hop directory (cached or fetched), or empty string when
/// nothing usable exists.
#[cfg(target_os = "android")]
fn fetch_multihop_directory_raw() -> String {
    let Some(runtime) = RUNTIME.get() else {
        log::warn!("fetchMultihopDirectory called before initLogger; returning empty");
        return String::new();
    };
    let client = unsigned_warren_client();
    // Still before the TUN: the API host is resolved here for the mints the
    // tunnel starts, whose lookups would otherwise wait for the tunnel
    // (`crate::protected_transport::ResolveCache`). Spawned, so a slow
    // resolver never holds the connect.
    let resolutions = crate::protected_transport::mint_resolutions();
    runtime.spawn(async move { resolutions.prime(PRODUCT_API_URL).await });
    // A build whose table holds composite anchors reads `/v3` first; any
    // other keeps the `/v2` route it can verify.
    let now = now_unix_secs();
    let fetch = async {
        if let Some(trust) = crate::product::directory_trust_v3() {
            // The stack signs under its composite server anchor once its
            // `/v3` copy is taken: its route KEM key is then held to the
            // envelope of that anchor (`warren_api::CompositeServer`).
            let learned = move || warren_api::CompositeServer::process().learned(trust.server);
            DIRECTORY_CACHE
                .fetch_or_cached_preferring_v3(client, now, verify_directory, learned)
                .await
        } else {
            DIRECTORY_CACHE
                .fetch_or_cached(client, now, verify_directory)
                .await
        }
    };
    runtime.block_on(fetch).unwrap_or_default()
}

/// The cover domains of the directory this process last fetched, for the
/// problem report's redactor (`crate::report::cover_domains_of`). Empty when
/// no unexpired copy is held.
#[cfg(target_os = "android")]
pub(crate) fn cached_cover_domains() -> Vec<String> {
    let Some(raw) = DIRECTORY_CACHE.unexpired(now_unix_secs()) else {
        return Vec::new();
    };
    crate::product::verify_multihop_directory(&raw)
        .map(|directory| crate::report::cover_domains_of(&directory))
        .unwrap_or_default()
}

/// The verification `tunnel::run_multi_hop_session` runs at dial time, on the
/// same pins, so the cache never remembers a blob the dial would reject.
#[cfg(target_os = "android")]
fn verify_directory(raw: &str) -> bool {
    match crate::product::verify_multihop_directory(raw) {
        Ok(_) => true,
        Err(e) => {
            log::warn!("fetchMultihopDirectory: directory verify failed: {e}");
            false
        }
    }
}

/// Seconds since the Unix epoch, 0 on a clock before it (the cache then
/// reads every copy as stale and refetches, the daemon's rule for a clock
/// it cannot trust).
#[cfg(target_os = "android")]
fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(not(target_os = "android"))]
#[allow(dead_code)]
fn fetch_multihop_directory_raw() -> String {
    String::new()
}

// The API URL + server pubkey live in the host-compiled `crate::product`
// module (per product environment, drift-gated against the contract).
use crate::product::PRODUCT_API_URL;
use crate::purchase_claim::RedeemError;

/// Empty relay catalogue. Returned when no relay list is available (the live
/// fetch failed AND nothing was cached yet). An empty list makes the connect
/// flow fail closed and honestly ("No relay available") instead of handing the
/// tunnel a non-connectable placeholder. Do NOT replace this with a hardcoded
/// relay carrying a fake `exit_pubkey_hex`: a 16-byte operator id is not a
/// 32-byte pubkey, so the tunnel rejects it with "invalid exit pubkey" and the
/// app wedges in a misleading BLOCKED state.
const EMPTY_RELAYS_JSON: &str = "[]";

/// Last successfully fetched + verified relay list, already projected to the
/// Kotlin schema, with its version: only a newer read replaces it
/// (`crate::relay_catalog::admit`). Reused when a later fetch fails (e.g. the
/// kill-switch is blocking the network during a reconnect, so `GET /v1/exits`
/// cannot land): returning the last good list keeps the real 64-hex exit
/// pubkeys instead of falling back to nothing. In-memory only; empty until the
/// first success.
#[cfg(target_os = "android")]
static LAST_GOOD_RELAYS: Mutex<Option<crate::relay_catalog::HeldList>> = Mutex::new(None);

/// The cached relay list if a previous fetch ever succeeded, else an empty
/// catalogue. Never a non-connectable placeholder.
#[cfg(target_os = "android")]
fn cached_relays_or_empty() -> String {
    LAST_GOOD_RELAYS
        .lock()
        .as_ref()
        .map_or_else(|| EMPTY_RELAYS_JSON.to_owned(), |held| held.json.clone())
}

/// The unsigned API client whose socket leaves on the physical network
/// (`VpnService.protect`), for the list reads taken while no tunnel carries
/// traffic: the transport of the incident reports, which fire while the
/// kill-switch blackhole is up too. It connects only while the session status
/// the engine publishes says no tunnel carries traffic
/// (`crate::list_reads::status_carries_traffic`), asked just before each
/// connect, so a read the schedule started as a tunnel came up is not sent
/// beside it.
#[cfg(target_os = "android")]
fn outside_tunnel_client() -> &'static warren_api::WarrenApiClient<IncidentTransport> {
    static OUTSIDE_CLIENT: OnceLock<warren_api::WarrenApiClient<IncidentTransport>> =
        OnceLock::new();
    OUTSIDE_CLIENT.get_or_init(|| {
        #[cfg(feature = "tunnel")]
        let transport = IncidentTransport::outside_tunnel(&SESSION_STATUS);
        #[cfg(not(feature = "tunnel"))]
        let transport = incident_transport();
        warren_api::WarrenApiClient::new(
            PRODUCT_API_URL.to_owned(),
            warren_identity::WarrenIdentity::from_seed(&[0u8; 32]),
            transport,
        )
    })
}

/// The nodes of the verified multihop directory this process holds, by exit
/// key and country, in directory order.
#[cfg(target_os = "android")]
fn cached_directory() -> Option<warren_discovery_core::VerifiedMultiHopDirectory> {
    let raw = DIRECTORY_CACHE.unexpired(now_unix_secs())?;
    crate::product::verify_multihop_directory(&raw).ok()
}

/// The exits of the verified multihop directory this process holds whose
/// signed descriptor offers no seal at the session's floor
/// (`KemSuite::DEFAULT_FLOOR`), by exit id; none while no directory is held.
#[cfg(target_os = "android")]
fn exits_below_floor() -> Vec<[u8; 16]> {
    cached_directory()
        .map(|directory| {
            warren_app_routes::exits_below_floor(
                &directory,
                warrenguard_transport::KemSuite::DEFAULT_FLOOR,
            )
        })
        .unwrap_or_default()
}

/// The exit keys of the verified multihop directory this process holds, if
/// any: the fleet a newly read list is judged over.
#[cfg(target_os = "android")]
fn cached_directory_exit_keys() -> Option<Vec<[u8; 32]>> {
    cached_directory().map(|directory| {
        directory
            .nodes
            .iter()
            .map(|node| node.exit.exit_ed25519_pubkey)
            .collect()
    })
}

/// Fetch + verify the signed relay list with `client`, projecting the result
/// to the Kotlin-side JSON shape, with whether the read replaced the list held
/// (fresh). On any error returns the last good list (if any), else an empty
/// catalogue, not fresh; a read that is not newer than the held list, or that
/// lost most of the fleet at once, leaves the held one serving, not fresh
/// either (`crate::relay_catalog::admit`).
#[cfg(target_os = "android")]
fn fetch_relays_or_fallback<T: warren_api::transport::HttpTransport>(
    client: &warren_api::WarrenApiClient<T>,
) -> (bool, String) {
    let runtime = match RUNTIME.get() {
        Some(rt) => rt,
        None => {
            log::warn!("listRelays called before initLogger; returning cached/empty");
            return (false, cached_relays_or_empty());
        }
    };

    // `/v2/exits` is unsigned (response is server-signed): the caller's
    // client carries a placeholder identity, so the code path never relies
    // on a real mnemonic being available here.
    let raw = match runtime.block_on(client.list_exits()) {
        Ok(s) => s,
        Err(_) => {
            log::warn!("listRelays: GET /v2/exits failed; returning cached/empty");
            return (false, cached_relays_or_empty());
        }
    };

    let signed = match crate::product::verify_relay_list(&raw) {
        Ok(s) => s,
        Err(e) => {
            // reason_code() is a stable secret-free category (Display is a
            // human sentence that can drift across contract versions), so
            // the label is greppable and aggregatable across releases.
            log::warn!(
                "listRelays: exit directory verify failed: reason={}; returning cached/empty",
                e.reason_code()
            );
            return (false, cached_relays_or_empty());
        }
    };

    // Verified before the lock: the held list is judged and replaced under it,
    // so two reads landing together are ordered by version, not by arrival.
    let directory_keys = cached_directory_exit_keys();
    let mut held = LAST_GOOD_RELAYS.lock();
    let reference = crate::relay_catalog::reference_fleet(
        directory_keys,
        held.as_ref().map(|held| held.json.as_str()),
    );
    let served = |held: &Option<crate::relay_catalog::HeldList>| {
        held.as_ref()
            .map_or_else(|| EMPTY_RELAYS_JSON.to_owned(), |held| held.json.clone())
    };
    let verdict = crate::relay_catalog::admit(held.as_ref(), &signed, &reference, now_unix_secs());
    match verdict {
        Ok(next) => {
            // Cache the freshly verified list so a later fetch failure (e.g. a
            // reconnect while the kill-switch blocks the network) can reuse the
            // real exit pubkeys instead of falling back to an empty catalogue.
            let json = next.json.clone();
            *held = Some(next);
            (true, json)
        }
        Err(crate::relay_catalog::Kept::NotNewer) => {
            log::info!("listRelays: the list read is not newer than the one held; keeping it");
            (false, served(&held))
        }
        Err(crate::relay_catalog::Kept::StallShape) => {
            log::warn!(
                "listRelays: the verified list lost most of the fleet at once; keeping the last list"
            );
            (false, served(&held))
        }
    }
}

// ---------------------------------------------------------------------------
// App version check (signed update manifest)
// ---------------------------------------------------------------------------

/// Both verdicts of the signed update manifest from one fetch, as
/// `{"supported":bool,"latest":"x.y.z"}` (`latest` empty when no stable
/// release above the running one exists).
///
/// The Kotlin side feeds `supported` into `VersionInfo.isSupported`, which
/// drives the "unsupported version" banner and the forced-update gate, and
/// `latest` into the sideload-only "update available" notification. The
/// manifest is `android.json` over the Let's-Encrypt-pinned host, verified
/// against the embedded trusted pubkey with the exact desktop verifier
/// (`mullvad-update`), then read by `crate::version_check`.
///
/// Fail-open on support and fail-closed on the prompt: any failure (runtime
/// not ready, unparseable version, network, signature) answers
/// `{"supported":true,"latest":""}`, so a flaky network never locks the user
/// out and never shows an update that may not exist. Blocks on a network
/// fetch, so it must be invoked off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_fetchVersionInfo<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    current_version: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let current = String::from_java(&jnix_env, current_version);
    let verdict = fetch_version_verdict(&current);
    let json = serde_json::json!({
        "supported": verdict.supported,
        "latest": verdict.latest.map(|v| v.to_string()).unwrap_or_default(),
    })
    .to_string();
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// The anti-rollback floor of the version manifest, in the app's private
/// files directory, so a replayed older manifest is refused after a restart
/// as well. Unset before `initLogger`, when the minimum applies.
static VERSION_METADATA_FLOOR: std::sync::OnceLock<mullvad_update::version::MetadataVersionFloor> =
    std::sync::OnceLock::new();

/// One fetch and verification of the manifest, then both verdicts.
fn fetch_version_verdict(current_version: &str) -> crate::version_check::VersionVerdict {
    use crate::version_check::{VersionVerdict, version_verdict};
    use mullvad_update::api::{HttpVersionInfoProvider, MetaRepositoryPlatform};
    use mullvad_update::version::MIN_VERIFY_METADATA_VERSION;

    let runtime = match RUNTIME.get() {
        Some(rt) => rt,
        None => {
            log::warn!("fetchVersionInfo called before initLogger; assuming supported, no update");
            return VersionVerdict::UNKNOWN;
        }
    };
    let current: mullvad_version::Version = match current_version.parse() {
        Ok(version) => version,
        Err(err) => {
            log::warn!("fetchVersionInfo: unparseable version '{current_version}': {err}");
            return VersionVerdict::UNKNOWN;
        }
    };
    let floor = VERSION_METADATA_FLOOR.get();
    let lowest = floor.map_or(MIN_VERIFY_METADATA_VERSION, |floor| floor.load());
    let response = match runtime.block_on(HttpVersionInfoProvider::get_versions_for_platform(
        MetaRepositoryPlatform::Android,
        lowest,
    )) {
        Ok(response) => {
            if let Some(Err(err)) = floor.map(|floor| floor.raise(response.signed.metadata_version))
            {
                log::warn!("fetchVersionInfo: could not persist the metadata floor: {err}");
            }
            response
        }
        Err(_) => {
            log::warn!(
                "fetchVersionInfo: manifest fetch/verify failed; assuming supported, no update"
            );
            return VersionVerdict::UNKNOWN;
        }
    };
    version_verdict(&current, &response.signed)
}

/// Whether warren-api refused this build since the process started because
/// the account now signs in with its post-quantum key set
/// (`401 update_required`, `warren_standing::api_auth`). The app then shows
/// its blocked-update screen with the account wording.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_accountUpdateRequired(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jboolean {
    jboolean::from(warren_standing::api_auth::update_required())
}

/// Fetch the wallet's subscription status (signed `GET /v1/subscription`).
/// Returns a JSON object `{"ok": true, "expires_at": <unix secs>}` on
/// success or `{"ok": false, "error": "..."}` on failure. The mnemonic
/// derives the signing key at the boundary; it is not retained.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_getSubscription<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let json = match get_subscription_inner(&phrase) {
        Ok(expires_at) => serde_json::json!({"ok": true, "expires_at": expires_at}).to_string(),
        Err(e) => {
            // Do not log the error chain: a 4xx body could echo request
            // context. The structured envelope still returns to Kotlin.
            log::warn!("getSubscription failed");
            subscription_error_envelope(&e)
        }
    };
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// A subscription fetch failure, kept structured so the boundary can
/// surface a server `status`. A 404 is not a real error: it means "no
/// subscription bound yet" (a fresh wallet), which Kotlin maps to the Unix
/// epoch the same way iOS / desktop do.
#[cfg(target_os = "android")]
enum SubscriptionFetchError {
    /// Failed before reaching the server (runtime / mnemonic): no status.
    Setup(String),
    /// The signed request reached the server and it answered non-2xx (or a
    /// transport error occurred). `ServerStatus` carries the HTTP status.
    Client(warren_api::ClientError),
}

/// Build the `{"ok":false,...}` envelope, surfacing `status` on a server
/// non-2xx so Kotlin can distinguish 404 (no subscription) from a real
/// failure. Mirrors the iOS `err_client_json` (warren-ios account FFI).
#[cfg(target_os = "android")]
fn subscription_error_envelope(err: &SubscriptionFetchError) -> String {
    use warren_api::ClientError;
    match err {
        SubscriptionFetchError::Client(client_err) => {
            let mut obj = serde_json::Map::new();
            obj.insert("ok".to_owned(), serde_json::Value::Bool(false));
            obj.insert(
                "error".to_owned(),
                serde_json::Value::String(format!("get_subscription failed: {client_err}")),
            );
            // Surface the HTTP status on a server non-2xx so Kotlin maps 404
            // (no subscription bound yet) to the epoch, not a hard failure.
            if let ClientError::ServerStatus { status, .. } = client_err {
                obj.insert("status".to_owned(), serde_json::json!(status));
            }
            // The account signs in with its key set and this build is too
            // old for it: the app shows its blocked-update screen.
            if matches!(client_err, ClientError::UpdateRequired) {
                obj.insert("update_required".to_owned(), serde_json::Value::Bool(true));
            }
            serde_json::Value::Object(obj).to_string()
        }
        SubscriptionFetchError::Setup(msg) => {
            serde_json::json!({"ok": false, "error": msg}).to_string()
        }
    }
}

#[cfg(target_os = "android")]
fn get_subscription_inner(mnemonic: &str) -> Result<u64, SubscriptionFetchError> {
    let runtime = RUNTIME.get().ok_or_else(|| {
        SubscriptionFetchError::Setup("initLogger must be called before getSubscription".to_owned())
    })?;
    // The wallet's kept client: its session outlives the call, the mnemonic
    // does not; the HTTP stack under it is the process-wide one.
    let client = api_client(mnemonic)
        .map_err(|e| SubscriptionFetchError::Setup(format!("invalid mnemonic: {e}")))?;
    let resp = runtime
        .block_on(async { warren_standing::api_auth::noted(client.subscription().await) })
        .map_err(SubscriptionFetchError::Client)?;
    Ok(resp.expires_at)
}

#[cfg(not(target_os = "android"))]
#[allow(dead_code)]
fn get_subscription_inner(_mnemonic: &str) -> Result<u64, SubscriptionFetchError> {
    Err(SubscriptionFetchError::Setup(
        "getSubscription is Android-only".to_owned(),
    ))
}

/// Host-build mirror of the Android enum so the `not(target_os = "android")`
/// stub above type-checks. Only the `Setup` arm is constructed off-device.
#[cfg(not(target_os = "android"))]
#[allow(dead_code)]
enum SubscriptionFetchError {
    Setup(String),
}

/// Fetch the public `GET /v1/network` environment descriptor
/// (unauthenticated display data: environment label, degraded flag,
/// default bandwidth cap, payments flag). Returns
/// `{"ok":true,"environment":...,"degraded":...,"default_rate_bps":...,
/// "payments_enabled":...}` or `{"ok":false}` on any failure, including
/// an API that predates the endpoint; Kotlin treats both as "no info".
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_fetchNetworkInfo<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let json = fetch_network_info_json();
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(target_os = "android")]
fn fetch_network_info_json() -> String {
    use warren_api::transport::{HttpRequest, HttpTransport, Method};
    let fail = || serde_json::json!({"ok": false}).to_string();
    let Some(runtime) = RUNTIME.get() else {
        return fail();
    };
    let transport = api_transport();
    let request = HttpRequest {
        method: Method::Get,
        url: format!("{PRODUCT_API_URL}/v1/network"),
        headers: Vec::new(),
        body: Vec::new(),
        use_sni: true,
    };
    match runtime.block_on(transport.execute(request)) {
        Ok(resp) if resp.status == 200 => {
            match serde_json::from_slice::<warren_contract::dto::NetworkInfoResponse>(&resp.body) {
                Ok(info) => serde_json::json!({
                    "ok": true,
                    "environment": info.environment,
                    "degraded": info.degraded,
                    "default_rate_bps": info.default_rate_bps,
                    "payments_enabled": info.payments_enabled,
                })
                .to_string(),
                Err(_) => fail(),
            }
        }
        // 404 = the API predates the endpoint: same "no info" answer as
        // a transport failure, without error noise.
        _ => fail(),
    }
}

/// One fetch of the public network transparency snapshot
/// (`GET /v1/network/stats`), sanity-checked and wrapped
/// by [`crate::network_stats::envelope`]: `{"ok":true,"stats":{..}}` with the
/// document as served, or `{"ok":false,"reason":".."}` where `unavailable`
/// means the API does not serve it (404).
///
/// It rides the shared API transport like every other `/v1` call; the route is
/// public, unauthenticated and byte-identical for every caller, so nothing
/// about the account is sent. Kotlin owns the cadence (once per window, only
/// while a surface showing the figures is on screen). Blocks on a network GET:
/// invoke off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_fetchNetworkStats<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let json = fetch_network_stats_json();
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn fetch_network_stats_json() -> String {
    use crate::network_stats::{Fetched, envelope, stats_url};
    use warren_api::transport::{HttpRequest, HttpTransport, Method};

    let Some(runtime) = RUNTIME.get() else {
        log::warn!("network stats: initLogger must run first");
        return envelope(Fetched::Transport);
    };
    let request = HttpRequest {
        method: Method::Get,
        url: stats_url(PRODUCT_API_URL),
        headers: Vec::new(),
        body: Vec::new(),
        use_sni: true,
    };
    let fetched = match runtime.block_on(api_transport().execute(request)) {
        Ok(response) if response.status == 200 => Fetched::Body(response.body),
        Ok(response) => Fetched::Status(response.status),
        Err(_) => {
            log::debug!("network stats: fetch failed");
            Fetched::Transport
        }
    };
    envelope(fetched)
}

/// The verified operator broadcast notices held for this process, and the
/// generation high-water mark that guards them. In memory only, like the
/// daemon's: a notice is a live statement, never read off a disk cache.
static NOTICES: parking_lot::Mutex<crate::notices::NoticesState> =
    parking_lot::Mutex::new(crate::notices::NoticesState::new());

/// One fetch of the operator broadcast notices (`GET /v1/notices` on the API
/// host), verified against the pinned server key with the anti-rollback and
/// freshness rules of [`crate::notices`]. Returns
/// `{"notices":[{"id":..,"message":..,"level":"info"|"warning"|"error"}],
/// "fetch":"ok"|"rejected"|"transport"}`: the list is what the banner must
/// show right now, already filtered for the envelope expiry, each notice's own
/// TTL and `current_version`, so Kotlin renders it verbatim as plain text.
///
/// It rides the shared API transport, so the request leaves through the tunnel
/// whenever one is up, like every other `/v1` call this app makes; the route
/// is public and unauthenticated, and nothing about the caller is sent.
/// Kotlin owns the cadence (five minutes in the foreground, a fetch on
/// resume). Blocks on a network GET: invoke off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_noticesFetch<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    current_version: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let current = String::from_java(&jnix_env, current_version);
    let json = notices_fetch(&current);
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn notices_fetch(current_version: &str) -> String {
    use crate::notices::{Fetched, Refresh, envelope};
    use warren_api::transport::{HttpRequest, HttpTransport, Method};

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // A version this build cannot state is `None`, which withholds every
    // range-targeted notice: a targeted message shown to an untargeted client
    // is worse than one not shown.
    let client_version = Some(current_version).filter(|v| !v.is_empty());
    let Some(runtime) = RUNTIME.get() else {
        log::warn!("notices: initLogger must run first");
        return envelope(&[], Refresh::Transport);
    };
    let transport = api_transport();
    let request = HttpRequest {
        method: Method::Get,
        url: format!("{}/v1/notices", PRODUCT_API_URL.trim_end_matches('/')),
        headers: Vec::new(),
        body: Vec::new(),
        use_sni: true,
    };
    let fetched = match runtime.block_on(transport.execute(request)) {
        Ok(response) if response.status == 200 => {
            Fetched::Body(String::from_utf8(response.body).unwrap_or_default())
        }
        Ok(response) => Fetched::Status(response.status),
        Err(_) => {
            log::debug!("notices: fetch failed");
            Fetched::Transport
        }
    };
    let mut state = NOTICES.lock();
    let refresh = match crate::product::server_pins() {
        Ok(pins) => state.accept(fetched, pins),
        Err(unprovisioned) => {
            log::error!("notices: refused, {unprovisioned}");
            Refresh::Rejected
        }
    };
    envelope(&state.display(now, client_version), refresh)
}

/// The verified launch announcements held for this process, and the generation
/// high-water mark that guards them. In memory only, like the daemon's: a
/// withdrawn announcement must not come back off a disk cache.
static ANNOUNCEMENTS: parking_lot::Mutex<crate::announcements::AnnouncementsState> =
    parking_lot::Mutex::new(crate::announcements::AnnouncementsState::new());

/// The campaign codes drawn for the wallet this process is running as; see
/// [`crate::announcements::SessionCodes`].
static CAMPAIGN_CODES: parking_lot::Mutex<crate::announcements::SessionCodes> =
    parking_lot::Mutex::new(crate::announcements::SessionCodes::new());

/// One fetch of the launch announcements (`GET /v1/announcements` on the API
/// host), verified against the pinned server key with the anti-rollback and
/// freshness rules of [`crate::announcements`]. Returns
/// `{"announcements":[{"id":..,"headline":..,"body":..,"level":..,"cta":..,
/// "voucher_campaign_id":..}],"fetch":"ok"|"rejected"|"transport"}`: the list
/// is what the card must show right now, already filtered for the envelope
/// expiry, each announcement's own TTL and `current_version`, with an unsafe
/// call to action already withheld, so Kotlin renders it verbatim as plain
/// text.
///
/// The route is public and unauthenticated and the document is byte-identical
/// for every caller, so nothing about the account is sent and no cadence can be
/// tied to one. A per-account code comes from the separate, wallet-signed
/// [`Java_com_warrenbrowse_vpn_jni_WarrenJni_campaignVoucher`]. Kotlin owns the
/// cadence (five minutes in the foreground, a fetch on resume). Blocks on a
/// network GET: invoke off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_announcementsFetch<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    current_version: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let current = String::from_java(&jnix_env, current_version);
    let json = announcements_fetch(&current);
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn announcements_fetch(current_version: &str) -> String {
    use crate::announcements::{Fetched, Refresh, envelope};
    use warren_api::transport::{HttpRequest, HttpTransport, Method};

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // A version this build cannot state is `None`, which withholds every
    // range-targeted announcement: a targeted card shown to an untargeted
    // client is worse than one not shown.
    let client_version = Some(current_version).filter(|v| !v.is_empty());
    let Some(runtime) = RUNTIME.get() else {
        log::warn!("announcements: initLogger must run first");
        return envelope(&[], Refresh::Transport);
    };
    let transport = api_transport();
    let request = HttpRequest {
        method: Method::Get,
        url: format!("{}/v1/announcements", PRODUCT_API_URL.trim_end_matches('/')),
        headers: Vec::new(),
        body: Vec::new(),
        use_sni: true,
    };
    let fetched = match runtime.block_on(transport.execute(request)) {
        Ok(response) if response.status == 200 => {
            Fetched::Body(String::from_utf8(response.body).unwrap_or_default())
        }
        Ok(response) => Fetched::Status(response.status),
        Err(_) => {
            log::debug!("announcements: fetch failed");
            Fetched::Transport
        }
    };
    let mut state = ANNOUNCEMENTS.lock();
    let refresh = match crate::product::server_pins() {
        Ok(pins) => state.accept(fetched, pins),
        Err(unprovisioned) => {
            log::error!("announcements: refused, {unprovisioned}");
            Refresh::Rejected
        }
    };
    envelope(&state.display(now, client_version), refresh)
}

/// This account's code for a campaign an announcement offers
/// (`GET /v1/campaign/{campaign_id}/voucher`), signed with the wallet and sent
/// here like every other signed call. Returns `{"ok":true,"code":"..."}`,
/// `{"ok":true,"code":null}` when the account is outside the cohort (the
/// server's `404`, a normal and quiet outcome), or `{"ok":false,"code":null}`
/// when the lookup failed, which the caller retries rather than reading as
/// "you were never eligible".
///
/// The lookup is a pure server-side read that never mints and never assigns, so
/// repeating it is always safe; the answer is nevertheless held per identity for
/// the life of the process, so a five minute poll does not become a signed
/// request every five minutes. The code is a bearer token worth a month of
/// service: it goes to the account's own screen and nowhere else, never to a
/// log, an error or a problem report. Blocks on a network GET: invoke off the
/// main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_campaignVoucher<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    campaign_id: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let campaign = String::from_java(&jnix_env, campaign_id);
    let json = crate::announcements::voucher_envelope(campaign_voucher(&phrase, &campaign));
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(target_os = "android")]
fn campaign_voucher(mnemonic: &str, campaign_id: &str) -> Result<Option<String>, ()> {
    use crate::announcements::Held;

    if !crate::announcements::campaign_id_is_wire_safe(campaign_id) {
        // The wallet is not even read: no code can come of an id the signed
        // path could not carry, and a card with no code still shows.
        log::debug!("campaignVoucher: the campaign id is not wire-safe, not drawn");
        return Ok(None);
    }
    let Some(runtime) = RUNTIME.get() else {
        log::warn!("campaignVoucher: initLogger must run first");
        return Err(());
    };
    let seed = warren_identity::seed_from_mnemonic(mnemonic).map_err(|_| {
        log::warn!("campaignVoucher: wallet could not be derived");
    })?;
    // The identity is read BEFORE anything else and the whole cache is dropped
    // when it changed: acting under a desynced identity would show one account
    // the offer drawn for another.
    let address =
        warren_identity::WarrenIdentity::from_signing_key(warren_identity::derive_node_key(&seed))
            .address();
    if let Held::Known(code) = CAMPAIGN_CODES.lock().held(&address, campaign_id) {
        return Ok(code);
    }
    let client = crate::api_auth::seed_client(&API_CLIENTS, PRODUCT_API_URL, &seed, api_transport);
    drop(seed);
    let fetched = runtime
        .block_on(async {
            warren_standing::api_auth::noted(client.campaign_voucher(campaign_id).await)
        })
        .map_err(|e| {
            // The error itself is never rendered: a server body may echo
            // identity material, and the code must never reach a log. Nothing
            // is cached either, so the next poll asks again.
            log::debug!(
                "campaignVoucher: lookup failed ({})",
                campaign_failure_class(&e)
            );
        })?;
    CAMPAIGN_CODES
        .lock()
        .record(&address, campaign_id, fetched.clone());
    Ok(fetched)
}

/// The one word a campaign-lookup failure is logged as. The `ClientError`
/// itself carries a server body, which may echo identity material.
#[cfg(target_os = "android")]
fn campaign_failure_class(error: &warren_api::ClientError) -> &'static str {
    match error {
        warren_api::ClientError::ServerStatus { .. } => "refused by the server",
        _ => "transport failed",
    }
}

// ---------------------------------------------------------------------------
// Incident telemetry (`/v1/incidents/*`)
// ---------------------------------------------------------------------------

/// The transport the two incident reports ride: the VpnService-protected one
/// when the crate carries it, because both fire while the kill-switch
/// blackhole is up (an exit-down report is posted from the retry that follows
/// a drop, a mismatch report from a modal that refused the dial). A plain
/// socket would be captured by that interface and time out; a protected one
/// leaves on the physical network, which is where the desktop daemon's own
/// reports go, its firewall holding the API open while the tunnel is down.
#[cfg(feature = "tunnel")]
type IncidentTransport = crate::protected_transport::ProtectedTransport;
#[cfg(not(feature = "tunnel"))]
type IncidentTransport = warren_api::reqwest_transport::ReqwestTransport;

/// A transport of the requests made while no tunnel may carry them: protected,
/// and resolving the API host on the physical network rather than asking the
/// system resolver, which answers through the blackhole then
/// (`crate::protected_transport::ProtectedTransport::new`).
fn incident_transport() -> IncidentTransport {
    IncidentTransport::new()
}

/// The token bucket over `POST /v1/incidents/exit-down`, one per process like
/// the daemon's one per run. Built on first use because its epoch is an
/// `Instant`, which no `static` can name.
static EXIT_DOWN_BUDGET: Mutex<Option<warren_incidents::ExitDownReportBudget>> = Mutex::new(None);

/// Reports an exit this client gave up on (`POST /v1/incidents/exit-down`),
/// so a client-visible outage reaches `GET /v1/admin/exits/health` instead of
/// dying on the device. Signed by the wallet; the server records no signer,
/// only the exit and the count.
///
/// Best-effort and budgeted: the answer says whether the report left, and the
/// caller acts on nothing. Returns `{"ok":true}` or
/// `{"ok":false,"reason":"budget"|"malformed"|"identity"|"runtime"|"transport"|"rejected"}`.
/// Blocks on a network POST: invoke off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_reportExitDown<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    exit_pubkey_hex: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let exit_pubkey_hex = String::from_java(&jnix_env, exit_pubkey_hex);
    let outcome = report_exit_down(&phrase, &exit_pubkey_hex);
    log::info!("reportExitDown: {}", outcome_class(outcome));
    match jnix_env.new_string(warren_incidents::envelope(outcome)) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn report_exit_down(
    mnemonic: &str,
    exit_pubkey_hex: &str,
) -> Result<(), warren_incidents::NotSent> {
    use warren_incidents::NotSent;

    // Spent before the body is built, the daemon's order: a client whose
    // failover loop keeps producing the same report is throttled whatever the
    // report says.
    let allowed = EXIT_DOWN_BUDGET
        .lock()
        .get_or_insert_with(warren_incidents::ExitDownReportBudget::new)
        .try_acquire(std::time::Instant::now());
    if !allowed {
        return Err(NotSent::Budget);
    }
    let request = warren_incidents::exit_down_request(exit_pubkey_hex, unix_now())?;
    let (runtime, client) = incident_client(mnemonic)?;
    runtime
        .block_on(client.report_exit_down(&request))
        .map_err(client_error_class)
}

/// Reports a pinned exit key that changed (`POST /v1/incidents/pubkey-mismatch`),
/// what the desktop's "Report to Warren" button on the same modal does. Every
/// field is already public through the signed relay list, and the server
/// records no signer, so the report says what changed and not who saw it.
///
/// Returns the same envelope as [`Java_com_warrenbrowse_vpn_jni_WarrenJni_reportExitDown`],
/// minus the `budget` class (one report per user decision, so there is no
/// loop to cap). Blocks on a network POST: invoke off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_reportPubkeyMismatch<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    exit_id_hex: JString<'local>,
    old_pubkey_hex: JString<'local>,
    new_pubkey_hex: JString<'local>,
    country_code: JString<'local>,
    city: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let request = warren_incidents::pubkey_mismatch_request(
        &String::from_java(&jnix_env, exit_id_hex),
        &String::from_java(&jnix_env, old_pubkey_hex),
        &String::from_java(&jnix_env, new_pubkey_hex),
        &String::from_java(&jnix_env, country_code),
        &String::from_java(&jnix_env, city),
        unix_now(),
    );
    let outcome = report_pubkey_mismatch(&phrase, &request);
    log::info!("reportPubkeyMismatch: {}", outcome_class(outcome));
    match jnix_env.new_string(warren_incidents::envelope(outcome)) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn report_pubkey_mismatch(
    mnemonic: &str,
    request: &warren_api::IncidentPubkeyMismatchRequest,
) -> Result<(), warren_incidents::NotSent> {
    let (runtime, client) = incident_client(mnemonic)?;
    runtime
        .block_on(client.report_pubkey_mismatch(request))
        .map_err(client_error_class)
}

/// The runtime and the wallet's kept client for one incident report, over
/// the protected transport, which pools no connection: a report fires at
/// most a handful of times per session, and the network under it has just
/// changed. The mnemonic does not outlive the call.
fn incident_client(
    mnemonic: &str,
) -> Result<
    (
        &'static tokio::runtime::Runtime,
        std::sync::Arc<warren_api::WarrenApiClient<IncidentTransport>>,
    ),
    warren_incidents::NotSent,
> {
    use warren_incidents::NotSent;

    let runtime = runtime().ok_or(NotSent::Runtime)?;
    let client = protected_client(mnemonic).map_err(|_| NotSent::Identity)?;
    Ok((runtime, client))
}

/// A client failure as one of the report classes. The error itself is never
/// rendered: a server body may echo identity material.
fn client_error_class(error: warren_api::ClientError) -> warren_incidents::NotSent {
    warren_standing::api_auth::note(&error);
    match error {
        warren_api::ClientError::ServerStatus { .. } => warren_incidents::NotSent::Rejected,
        _ => warren_incidents::NotSent::Transport,
    }
}

/// The one word an incident log line carries.
fn outcome_class(outcome: Result<(), warren_incidents::NotSent>) -> &'static str {
    match outcome {
        Ok(()) => "sent",
        Err(warren_incidents::NotSent::Budget) => "suppressed by the local budget",
        Err(warren_incidents::NotSent::Malformed) => "malformed",
        Err(warren_incidents::NotSent::Identity) => "no identity",
        Err(warren_incidents::NotSent::Runtime) => "runtime not up",
        Err(warren_incidents::NotSent::Transport) => "transport failed",
        Err(warren_incidents::NotSent::Rejected) => "refused by the server",
    }
}

/// Unix seconds, `0` when the device clock predates the epoch. The server
/// replaces the value with its own clock when it records, so a wrong one is
/// carried for forward compatibility rather than trusted.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// ---------------------------------------------------------------------------
// Port-forward abuse standing
// ---------------------------------------------------------------------------

/// Polls the wallet's standing (signed `GET /v1/account/standing`) and answers
/// the envelope `warren_standing::StandingStore::on_poll` documents: the live
/// strikes with their case references, the ban with its lapse, and the strikes
/// this device has not warned about yet, each exactly once.
///
/// Rides the VpnService-protected transport, like the incident reports: a
/// banned tunnel sits in the kill-switch blackhole, and the poll is what
/// notices the ban being lifted, so it must not be captured by it. The case
/// references and ports go to the account's own screens and nowhere else,
/// never to a log. Blocks on a network GET: invoke off the main thread.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_accountStanding<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let json = account_standing(&phrase);
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(feature = "tunnel")]
fn account_standing(mnemonic: &str) -> String {
    const NOT_POLLED: &str = r#"{"ok":false,"reported":true,"standing":null,"new_strikes":[]}"#;
    let Some(runtime) = runtime() else {
        log::warn!("accountStanding: initLogger must run first");
        return NOT_POLLED.to_owned();
    };
    let Ok(seed) = warren_identity::seed_from_mnemonic(mnemonic) else {
        log::warn!("accountStanding: wallet could not be derived");
        return NOT_POLLED.to_owned();
    };
    let wallet_pubkey = warren_identity::derive_node_key(&seed)
        .verifying_key()
        .to_bytes();
    let client = crate::api_auth::seed_client(
        &PROTECTED_CLIENTS,
        PRODUCT_API_URL,
        &seed,
        incident_transport,
    );
    drop(seed);
    let result = runtime
        .block_on(async { warren_standing::api_auth::noted(client.account_standing().await) });
    if let Err(error) = &result {
        // The class only: the error's body may echo identity material. A 404
        // is an API that does not serve the standing yet, which is quiet.
        match error {
            warren_api::ClientError::ServerStatus { status: 404, .. } => {
                log::debug!("accountStanding: the API does not report the standing yet");
            }
            warren_api::ClientError::ServerStatus { status, .. } => {
                log::warn!("accountStanding: refused by the server ({status})");
            }
            _ => log::warn!("accountStanding: transport failed"),
        }
    }
    crate::standing::store().on_poll(&wallet_pubkey, result, unix_now())
}

/// The wallet left this device (logged out or replaced): forgets its standing,
/// the ban included, and which of its strikes were announced, on disk too.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forgetAccountStanding(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    crate::standing::store().forget();
}

/// The ban the last session ended on with status `Banned` (6):
/// `{"reason":"[BANNED_PORT_FORWARDING] ...","lapses_at_unix_secs":N|null}`,
/// or `{}`. Kotlin keys the suspension message on the `[BANNED*]` token.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_getBanVerdict(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    match env.new_string(crate::tunnel::ban_verdict_json()) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

// ---------------------------------------------------------------------------
// The account's devices
// ---------------------------------------------------------------------------

/// Runs one device registry call of `mnemonic`'s wallet and answers its
/// envelope (`crate::devices`). Rides the VpnService-protected transport like
/// the standing poll: the list is what a blocked device opens to get out of
/// its block. Blocks on a network call: invoke off the main thread.
#[cfg(feature = "tunnel")]
fn device_call<'local, F, Fut>(
    jnix_env: &JnixEnv<'local>,
    mnemonic: JString<'local>,
    call: F,
) -> jstring
where
    F: FnOnce(std::sync::Arc<warren_api::WarrenApiClient<IncidentTransport>>) -> Fut,
    Fut: std::future::Future<Output = String>,
{
    let phrase = Zeroizing::new(String::from_java(jnix_env, mnemonic));
    let json = match (runtime(), protected_client(&phrase)) {
        (Some(runtime), Ok(client)) => runtime.block_on(call(client)),
        _ => warren_standing::device_registry::failure(
            warren_standing::device_registry::Failure::NoWallet,
        ),
    };
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// The account's devices, this one marked:
/// `{"ok":true,"devices":[...],"older_client_seen_on":"YYYY-MM-DD"|null}` or
/// `{"ok":false,"error":"no_wallet|revoked|unavailable|..."}`.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_listDevices<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
) -> jstring {
    device_call(&JnixEnv::from(env), mnemonic, |client| async move {
        crate::devices::registry().list_json(&*client).await
    })
}

/// Renames the account's device `device_id`:
/// `{"ok":true,"this_device":bool}` or `{"ok":false,"error":...}`.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_renameDevice<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    device_id: JString<'local>,
    name: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let device_id = String::from_java(&jnix_env, device_id);
    let name = String::from_java(&jnix_env, name);
    device_call(&jnix_env, mnemonic, |client| async move {
        crate::devices::registry()
            .rename_json(&*client, &device_id, &name)
            .await
    })
}

/// Revokes the account's device `device_id`:
/// `{"ok":true,"this_device":bool}` or `{"ok":false,"error":...}`. Revoking
/// this device is a logout, after which [`Java_com_warrenbrowse_vpn_jni_WarrenJni_deviceRevoked`]
/// reads `true`.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_revokeDevice<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    device_id: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let device_id = String::from_java(&jnix_env, device_id);
    device_call(&jnix_env, mnemonic, |client| async move {
        crate::devices::registry()
            .revoke_json(&*client, &device_id)
            .await
    })
}

/// Whether the registry revoked this device since Kotlin last forgot it: a
/// token or entitlement refresh learned it, or this device revoked itself.
/// The token and entitlement refreshes of the revoked device have stopped.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_deviceRevoked(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jboolean {
    jboolean::from(crate::devices::registry().revoked())
}

/// Whether that revocation was proven: the account wallet signed it for this
/// device, or this device asked for it. Only then is the device identity
/// forgotten, and only then may Kotlin forget the wallet.
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_deviceRevocationVerified(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jboolean {
    jboolean::from(crate::devices::registry().revocation_verified())
}

/// Kotlin took the revocation in (the user left the revoked screen, logged
/// out or in again).
#[cfg(feature = "tunnel")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forgetDeviceRevocation(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    crate::devices::registry().forget_revocation();
}

/// Redeem a subscription voucher (`POST /v1/register`). Binds the wallet
/// pubkey to a new subscription. The request is unsigned (the pubkey is
/// carried in the body), so only the wallet pubkey is derived from the
/// mnemonic; the expiry returned is read back from the signed subscription.
/// Returns `{"ok": true, "expires_at": <unix secs>}` or
/// `{"ok": false, "error": "..."}`. The voucher secret is never logged.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_redeemVoucher<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    voucher: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let voucher_secret = String::from_java(&jnix_env, voucher);
    let json = match redeem_voucher_inner(&phrase, &voucher_secret) {
        Ok(expires_at) => serde_json::json!({"ok": true, "expires_at": expires_at}).to_string(),
        Err(error) => {
            match &error {
                RedeemError::Banned(_) => {
                    log::warn!("redeemVoucher: the account is banned; the voucher is kept");
                }
                RedeemError::VoucherRejected => {
                    log::warn!("redeemVoucher: the voucher is unknown, spent or expired");
                }
                // The expected steady state of a purchase poll (webhook not
                // landed yet), not a failure: at debug, so the 5s poll does not
                // spam warnings for the whole 10-minute window.
                RedeemError::PurchasePending => log::debug!("redeemVoucher: purchase pending"),
                RedeemError::OutcomeUnknown => {
                    log::warn!("redeemVoucher: an earlier attempt may have redeemed it; kept");
                }
                RedeemError::Failed(_) => log::warn!("redeemVoucher failed"),
            }
            error.envelope().to_string()
        }
    };
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// Voucher secrets pulled from `POST /v1/checkout/{wpid}/voucher` whose
/// redemption has not landed yet. The pull consumes the server-side
/// single-use mapping, so this is the copy a repeated pull finds again for
/// the life of the process; the lasting copy is the one Kotlin seals in the
/// Keystore-backed pending voucher store before it asks for a redemption.
#[cfg(target_os = "android")]
static PULLED_UNREGISTERED: crate::purchase_claim::PulledVouchers =
    crate::purchase_claim::PulledVouchers::new();

/// Collect the voucher an app-initiated purchase paid for, WITHOUT redeeming
/// it: `claim` is the purchase's claim code (wpid then pull secret). Returns
/// `{"ok":true,"voucher":"..."}`, `{"ok":false,"error":"purchase pending"}`
/// while the payment has queued nothing, or `{"ok":false,"error":"..."}`.
/// Kotlin seals the voucher before it redeems it; nothing here logs it.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_pullPurchaseVoucher<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    claim: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let claim = Zeroizing::new(String::from_java(&jnix_env, claim));
    let json = match pull_purchase_voucher_inner(&claim) {
        Ok(Some(voucher)) => {
            Zeroizing::new(serde_json::json!({"ok": true, "voucher": voucher.as_str()}).to_string())
        }
        Ok(None) => Zeroizing::new(RedeemError::PurchasePending.envelope().to_string()),
        Err(e) => {
            log::warn!("pullPurchaseVoucher failed");
            Zeroizing::new(serde_json::json!({"ok": false, "error": e}).to_string())
        }
    };
    match jnix_env.new_string(json.as_str()) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(target_os = "android")]
fn pull_purchase_voucher_inner(claim: &str) -> Result<Option<Zeroizing<String>>, String> {
    let runtime = RUNTIME
        .get()
        .ok_or_else(|| "initLogger must be called before pullPurchaseVoucher".to_owned())?;
    let claim = crate::purchase_claim::parse(claim).ok_or_else(|| "not a purchase".to_owned())?;
    let client = payment_client(warren_identity::WarrenIdentity::from_seed(&[0u8; 32]));
    runtime.block_on(collect_pulled(&client, &claim))
}

/// The API client of the two payment requests that change state on the
/// server, the single-use voucher pull and the redemption, and of the expiry
/// reads that tell what a lost redemption did. It rides the VpnService
/// protected transport, as the token mint does, and never the shared pool a
/// tunnel transition retires: a retirement abandons the requests in flight,
/// and an abandoned pull after the server handed the voucher out leaves a
/// paid purchase with no voucher. The API learns nothing new: the mint
/// already reaches it from this address.
#[cfg(target_os = "android")]
fn payment_client(
    identity: warren_identity::WarrenIdentity,
) -> warren_api::WarrenApiClient<IncidentTransport> {
    warren_api::WarrenApiClient::new(
        PRODUCT_API_URL.to_owned(),
        identity,
        IncidentTransport::new(),
    )
}

/// Redemptions this process sent and never heard answered: see
/// [`crate::purchase_claim::UnansweredRedeems`].
#[cfg(target_os = "android")]
static UNANSWERED_REDEEMS: crate::purchase_claim::UnansweredRedeems =
    crate::purchase_claim::UnansweredRedeems::new();

/// Redemptions the server accepted whose new expiry is still unread: see
/// [`crate::purchase_claim::RedeemedUnread`].
#[cfg(target_os = "android")]
static REDEEMED_UNREAD: crate::purchase_claim::RedeemedUnread =
    crate::purchase_claim::RedeemedUnread::new();

/// Settles a redemption the server accepted with the expiry read back from
/// the subscription, retrying a failed read twice: the register answer's own
/// expiry is not authoritative and is never reported.
#[cfg(target_os = "android")]
async fn settle_redeemed(mnemonic: &str, redeemed: &str) -> Result<u64, RedeemError> {
    let mut after = subscription_expiry(mnemonic).await;
    for _ in 0..2 {
        if after.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        after = subscription_expiry(mnemonic).await;
    }
    let settled = REDEEMED_UNREAD.settle(redeemed, after);
    if settled.is_ok() {
        PULLED_UNREGISTERED.forget(redeemed);
    }
    settled
}

/// The wallet's subscription expiry, `Ok(None)` when it has none (404),
/// `Err` when it could not be read.
#[cfg(target_os = "android")]
async fn subscription_expiry(mnemonic: &str) -> Result<Option<u64>, ()> {
    // The wallet's kept client over the payment requests' transport
    // ([`payment_client`]): the read is signed, so it logs in under `/v2`.
    let client = protected_client(mnemonic).map_err(|_| ())?;
    match warren_standing::api_auth::noted(client.subscription().await) {
        Ok(resp) => Ok(Some(resp.expires_at)),
        Err(warren_api::ClientError::ServerStatus { status: 404, .. }) => Ok(None),
        Err(_) => Err(()),
    }
}

#[cfg(not(target_os = "android"))]
#[allow(dead_code)]
fn pull_purchase_voucher_inner(_claim: &str) -> Result<Option<Zeroizing<String>>, String> {
    Err("pullPurchaseVoucher is Android-only".to_owned())
}

/// The voucher `claim` paid for: this process's copy, or a fresh pull, kept
/// until its redemption or a verdict on it. `None` while nothing is queued.
#[cfg(target_os = "android")]
async fn collect_pulled<T: warren_api::transport::HttpTransport>(
    client: &warren_api::WarrenApiClient<T>,
    claim: &crate::purchase_claim::PurchaseClaim,
) -> Result<Option<Zeroizing<String>>, String> {
    if let Some(voucher) = PULLED_UNREGISTERED.get(claim) {
        return Ok(Some(voucher));
    }
    let pulled = client
        .pull_pending_voucher(&claim.wpid, &claim.pull_secret)
        .await
        .map_err(|e| format!("pull pending voucher failed: {e}"))?
        .map(Zeroizing::new);
    if let Some(voucher) = &pulled {
        PULLED_UNREGISTERED.keep(claim, voucher);
    }
    Ok(pulled)
}

/// Redeem a voucher OR claim an app-initiated purchase.
///
/// Mirrors the desktop daemon's `submit_voucher`: a purchase claim (the wpid
/// followed by the app's pull secret) is NOT a voucher, so we first pull the
/// secret the payment webhook queued under the wpid
/// (`POST /v1/checkout/{wpid}/voucher`, presenting the pull secret), then
/// redeem that secret via `POST /v1/register`. A regular voucher (any other
/// shape) is redeemed directly. A purchase whose webhook has not landed yet
/// surfaces `purchase pending` so the Kotlin poll keeps trying within its own
/// deadline.
#[cfg(target_os = "android")]
fn redeem_voucher_inner(mnemonic: &str, voucher_or_claim: &str) -> Result<u64, RedeemError> {
    let runtime = RUNTIME
        .get()
        .ok_or_else(|| "initLogger must be called before redeemVoucher".to_owned())?;
    let pubkey_ss58 = crate::wallet::pubkey_ss58_from_mnemonic(mnemonic)
        .map_err(|e| format!("invalid mnemonic: {e}"))?;
    let pubkey = warren_api::PubkeySs58::try_from(pubkey_ss58.as_str())
        .map_err(|e| format!("invalid pubkey: {e}"))?;
    let client = payment_client(warren_identity::WarrenIdentity::from_seed(&[0u8; 32]));
    let claim = crate::purchase_claim::parse(voucher_or_claim);

    runtime.block_on(async move {
        let voucher_secret = match &claim {
            Some(claim) => match collect_pulled(&client, claim).await? {
                // The request DTO owns a plain String; this copy leaves with it.
                Some(secret) => (*secret).clone(),
                // Webhook not landed yet (or id expired): keep polling.
                None => return Err(RedeemError::PurchasePending),
            },
            None => voucher_or_claim.to_owned(),
        };
        let redeemed = Zeroizing::new(voucher_secret.clone());
        if !redeemed.is_empty() && REDEEMED_UNREAD.holds(&redeemed) {
            return settle_redeemed(mnemonic, &redeemed).await;
        }

        // An EMPTY voucher asks the server to redeem its configured
        // auto-voucher (beta onboarding / refresh access): the field is
        // omitted on the wire and the server answers idempotently for a
        // wallet already holding an active auto-voucher subscription.
        let req = warren_api::RegisterAccountRequest {
            pubkey_ss58: pubkey,
            voucher_secret: if voucher_secret.is_empty() {
                None
            } else {
                Some(voucher_secret)
            },
            referral_code: None,
        };
        // The pull consumed the single-use mapping, so a transient register
        // failure would burn the paid voucher: retry transport errors and
        // server errors a few times (a 4xx is final). On a pulled wpid the
        // cache lets the next poll keep retrying the register even past these
        // attempts, and only a verdict on the voucher itself drops it.
        //
        // A transient failure may come after the server redeemed the voucher,
        // its answer lost: the retry then meets "already redeemed". The
        // wallet's expiry read before the first attempt tells that case from
        // a voucher another wallet redeemed (the answer does not), so the user
        // is told the time was credited, never that the voucher was rejected.
        let mut before: Option<Option<u64>> = None;
        let mut last_err = None;
        for attempt in 0u32..3 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
            if !redeemed.is_empty() && UNANSWERED_REDEEMS.before(&redeemed).is_none() {
                before = Some(match before {
                    Some(read) => read,
                    None => subscription_expiry(mnemonic)
                        .await
                        .ok()
                        .map(|e| e.unwrap_or(0)),
                });
            }
            let e = match client.register(&req).await {
                Ok(_) => {
                    UNANSWERED_REDEEMS.forget(&redeemed);
                    return settle_redeemed(mnemonic, &redeemed).await;
                }
                Err(e) => e,
            };
            if !redeemed.is_empty() && crate::purchase_claim::is_already_redeemed(&e) {
                let after = subscription_expiry(mnemonic).await;
                // The client is not told a voucher's duration (the register
                // answer that carries it is the one lost, and a pull returns
                // the secret alone), so a moved expiry is never claimed as this
                // voucher's credit: the outcome stays unknown, the voucher kept.
                match crate::purchase_claim::judge_already_redeemed(
                    UNANSWERED_REDEEMS.before(&redeemed),
                    after,
                    None,
                ) {
                    crate::purchase_claim::AlreadyRedeemed::Credited { expires_at } => {
                        log::info!(
                            "redeemVoucher: an earlier attempt's lost answer had redeemed it"
                        );
                        PULLED_UNREGISTERED.forget(&redeemed);
                        UNANSWERED_REDEEMS.forget(&redeemed);
                        return Ok(expires_at);
                    }
                    crate::purchase_claim::AlreadyRedeemed::Unknown => {
                        return Err(RedeemError::OutcomeUnknown);
                    }
                    crate::purchase_claim::AlreadyRedeemed::Rejected => {}
                }
            }
            match crate::purchase_claim::classify_register_failure(&e) {
                crate::purchase_claim::RegisterFailure::Transient => {
                    if !redeemed.is_empty() {
                        UNANSWERED_REDEEMS.record(&redeemed, before.flatten());
                    }
                    last_err = Some(e);
                }
                crate::purchase_claim::RegisterFailure::Banned(ban) => {
                    // The standing store keys the wallet by its public key.
                    #[cfg(feature = "tunnel")]
                    let ban = crate::wallet::pubkey_from_mnemonic(mnemonic)
                        .ok()
                        .and_then(|pubkey| {
                            crate::standing::store().on_ban_refusal(&pubkey, &e, unix_now())
                        })
                        .unwrap_or(ban);
                    return Err(RedeemError::Banned(ban));
                }
                crate::purchase_claim::RegisterFailure::VoucherDead => {
                    PULLED_UNREGISTERED.forget(&redeemed);
                    UNANSWERED_REDEEMS.forget(&redeemed);
                    return Err(RedeemError::VoucherRejected);
                }
                crate::purchase_claim::RegisterFailure::Refused => {
                    return Err(format!("register failed: {e}").into());
                }
            }
        }
        // Transport still down: keep the cached secret for the next poll.
        Err(format!(
            "register failed: {}",
            last_err.expect("loop ran at least once")
        )
        .into())
    })
}

#[cfg(not(target_os = "android"))]
#[allow(dead_code)]
fn redeem_voucher_inner(_mnemonic: &str, _voucher_secret: &str) -> Result<u64, RedeemError> {
    Err("redeemVoucher is Android-only".to_owned().into())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn pathbuf_from_java(env: &JnixEnv<'_>, path: JObject<'_>) -> PathBuf {
    PathBuf::from(String::from_java(env, path))
}
