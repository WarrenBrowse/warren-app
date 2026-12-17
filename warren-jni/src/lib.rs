// Warren VPN Android JNI bridge - crate root.
//
// The crate is laid out as two modules:
//
//   - [`wallet`] - pure-rust BIP39 + Ed25519 primitives wrapping
//     `warren-identity`. Always compiled, unit-tested on host.
//   - [`android_jni`] (target_os = "android" only) - the actual JNI exports
//     (`Java_com_warrenbrowse_vpn_jni_WarrenJni_*`). Calls into `wallet`
//     for the mnemonic / signing surface; stubs out the tunnel surface
//     until `warren_tunnel::PacketDevice::from_fd` lands.

pub mod wallet;

// Product/deployment constants (per compiled product environment).
// Host-compiled so the drift gate runs in the routine test scope; public
// (not pub(crate)) because the host build has no internal consumer.
pub mod product;

// Community-forum wallet login: the pure request-construction +
// validation + outcome mapping (host-testable); the network POST that consumes
// it is Android-gated in `android_jni`.
pub mod forum;
// Problem-report collection for the in-app bug report (Android arm of the
// shared collector; the metadata/redaction inputs are host-tested).
pub mod report;

// Tunnel session status contract (`redial::SessionStatus`) published to
// Kotlin via `getTunnelStatus`.
pub mod redial;

// Supervised multi-hop session driver (engine supervisor + supervised pumps ->
// the polled `i32`): portable, so the real control loop is host-tested against
// a loopback exit; only the `AndroidTun` it wraps is device-bound.
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod supervised_session;

// Android bindings for the engine's in-tunnel egress liveness probe: an exit
// that answers the client while forwarding nothing to the internet is invisible
// to every other guard. Portable except the datapath probe, so it is host-tested
// against the real engine scheduler.
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod egress_probe;

// Android bindings for the engine's migration watchdog: the QUIC path follows a
// Wi-Fi to cellular handover instead of re-handshaking. Portable except for the
// `VpnService.protect` the rebind policy applies, so the wiring is host-tested.
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod migration;

// Loopback relay+exit speaking the real multi-hop wire, shared by the host
// tests of the two modules above.
#[cfg(test)]
mod loopback_exit;

#[cfg(test)]
mod live_entry_choice;

#[cfg(all(target_os = "android", feature = "tunnel"))]
mod tunnel;

// The IPv4 remap helpers are pure byte manipulation (host-testable); only the
// `PacketDevice` impl inside is Android-gated.
mod remap_tun;

/// Client-side bandwidth ceiling on the tunnel packet device
/// (config `max_rate_bps`). The limiter logic is host-testable; only
/// the wiring into the pump is Android-gated.
mod rate_limited_tun;

// "Port follows the client" suggestion logic (host-testable); the stateful
// wiring that consumes it is Android-gated in `tunnel`.
mod natpmp_follow;

// What the NAT-PMP path does when an exit refuses a Map request as not
// authorized, host-tested; the task that restarts the
// refused loop is Android-gated in `tunnel`.
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod natpmp_refusal;

// Multi-hop circuit selection (single-hop collapse vs distinct-entry two-hop):
// pure index arithmetic, host-tested; the datapath that dials the chosen node
// is Android-gated in `tunnel`.
#[cfg(any(test, target_os = "android"))]
mod circuit_select;

// Country per app (`docs/app-routing.md` sections 2 and 3.5): which app owns a
// flow the TUN carries, and which session each app's country goes through.
// Host-tested; the route sessions and the router are the desktop ones, shared
// through `warren-app-routes`.
#[cfg(all(target_os = "android", feature = "tunnel"))]
mod android_app_routes;
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod app_routes_plan;
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod app_routes_session;
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod flow_owner;

// The purchase claim `redeemVoucher` recognizes (host-tested); the redeem that
// consumes it is Android-gated in `android_jni`.
#[cfg(any(test, target_os = "android"))]
mod purchase_claim;

// What the server's answer to an account deletion means (host-tested); the
// signed call is Android-gated in `android_jni`.
#[cfg(any(test, target_os = "android"))]
mod account_deletion;

// Moving a session off a node that refuses its dials or announces a drain:
// the pure reaction, host-tested; the supervisor hook and the drain channel
// that feed it are Android-gated in `tunnel`.
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod circuit_retarget;

// The address families the entries a circuit may use publish, read off the
// verified directory so the Kotlin retry loop compares them against the
// families the device's network carries, and the families that network routes.
#[cfg(any(test, target_os = "android"))]
mod entry_families;

#[cfg(any(test, target_os = "android"))]
mod dial_facts;

// v7 anonymous session credentials (Privacy Pass): the per-wallet
// token mint/refresh/stack core is host-tested with a mock transport; the
// provider that feeds the tunnel handshake is Android-gated inside.
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod devices;
// How every client of a wallet authenticates to warren-api (`/v2`).
#[cfg(any(test, target_os = "android"))]
mod api_auth;

#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod token_provider;

// Port-forwarding entitlements: the Android wiring of the
// mint shared with desktop and iOS (`warren_standing::entitlements`, where it
// is host-tested against the engine's real NAT-PMP loop).
#[cfg(all(target_os = "android", feature = "tunnel"))]
mod port_entitlements;

// The process-lived port-forward standing store, whose
// logic and tests live in the shared `warren-standing` crate.
#[cfg(all(target_os = "android", feature = "tunnel"))]
mod standing;

// VpnService-protected HTTP transport for the token mint: host-testable
// (injected protector), wired to `VpnService.protect` on Android.
#[cfg(any(test, all(target_os = "android", feature = "tunnel")))]
mod protected_transport;

/// Live network probes recorded into a problem report (the connect host
/// through the protected and the plain path, the resolver, the API), and the
/// clock offset they measure.
#[cfg(any(test, target_os = "android"))]
mod probes;

// The multi-hop directory, fetched once per hour instead of once per dial
// (the daemon's cadence); host-tested against a counting transport.
#[cfg(any(test, target_os = "android"))]
mod directory_cache;

// The one HTTP stack the unsigned and signed API calls share, retired at
// every TUN transition so no pooled connection outlives the network it was
// opened on; host-tested.
#[cfg(any(test, target_os = "android"))]
mod api_transport;

// The `/v3` documents read on that stack under the server anchor followed
// (`warren_product_env::followed`), the legacy route on a 404 only;
// host-tested through each reader.
#[cfg(any(test, target_os = "android"))]
mod v3_reads;

// Both verdicts of the signed update manifest from one read; the pairing is
// host-tested, the fetch is Android-gated in `android_jni`.
#[cfg(any(test, target_os = "android"))]
mod version_check;

// The status cell Kotlin waits on (`awaitStatusChange`) instead of polling
// four JNI getters four times a second; the wake contract is host-tested.
#[cfg(any(test, target_os = "android"))]
mod status_watch;

// The "Reduced MTU" verdict rule, host-tested; `tunnel` samples and publishes it.
#[cfg(any(test, target_os = "android"))]
mod path_metrics;

// Whether the session seals post-quantum, host-tested; `tunnel` publishes it.
#[cfg(any(test, target_os = "android"))]
mod seal;

// The exit a location pin (or a drop retry) dials, chosen over the verified
// relay list with the shared `warren_discovery_core::pick_exit` rule;
// host-tested on the JSON contract the JNI export carries.
#[cfg(any(test, target_os = "android"))]
mod exit_pin;

// The relay catalogue rows the Kotlin side decodes, host-tested apart from the
// Android-only export that serves them.
#[cfg(any(test, target_os = "android"))]
mod relay_catalog;

// When the list is read again after a refusal and during an outage, the
// desktop schedules in the shapes Kotlin calls, and the refusal count it
// starts them on; host-tested.
#[cfg(any(test, target_os = "android"))]
mod list_reads;

// The way back to a location pin a withdrawal moved the session off, the
// shared `warren-pin-return` rule in the shapes Kotlin calls; host-tested.
#[cfg(any(test, target_os = "android"))]
mod pin_fallback;

#[cfg(target_os = "android")]
mod android_jni;

// The two incident reports (an exit this client gave up on, a pinned exit key
// that changed) and the token bucket that keeps one flapping client from
// drowning the operator feed; host-tested, the JNI exports are in
// `android_jni`.
#[cfg(any(test, target_os = "android"))]
// The verified operator broadcast notices and their anti-rollback and
// freshness rules, host-tested; `android_jni` fetches them on Kotlin's
// cadence.
#[cfg(any(test, target_os = "android"))]
mod notices;

// The verified launch announcements, their anti-rollback and freshness rules
// and the per-identity campaign-code cache, host-tested; `android_jni` fetches
// them on Kotlin's cadence.
#[cfg(any(test, target_os = "android"))]
mod announcements;

#[cfg(any(test, target_os = "android"))]
mod network_stats;

// The forum flows' JNI exports (login, cancel, report, collection), split
// from the datapath bridge so the forum surface reads as one module.
#[cfg(target_os = "android")]
mod forum_android;

// The Rust log file and the logcat tee behind `initLogger`; the rotation
// and the line format are host-tested.
#[cfg(any(test, target_os = "android"))]
mod rust_log;

// ---------------------------------------------------------------------------
// Security fix tests (host-runnable, no JNI required)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod security_tests {
    /// `parking_lot::Mutex` must remain usable on the calling thread
    /// after another thread panics while holding the lock.
    ///
    /// With `std::sync::Mutex` this test would fail because the panic poisons
    /// the mutex and every subsequent `lock()` returns `Err(PoisonError)`.
    /// `parking_lot::Mutex` does not have the poisoning concept, so the lock
    /// is acquired normally and the value is intact.
    #[test]
    fn parking_lot_mutex_survives_panic_in_other_thread() {
        use std::sync::Arc;

        let mutex: Arc<parking_lot::Mutex<Option<u32>>> = Arc::new(parking_lot::Mutex::new(None));

        // Spawn a thread that acquires the lock then panics while holding it.
        let mutex_clone = Arc::clone(&mutex);
        let handle = std::thread::spawn(move || {
            let _guard = mutex_clone.lock();
            panic!("intentional panic while holding the lock");
        });

        // Let the panic propagate to the spawned thread's join handle.
        let _ = handle.join(); // expected to be Err(…)

        // The main thread must still be able to lock the mutex without any
        // error, poison check, or unwrap.  With std::sync::Mutex this line
        // would need `.unwrap_or_else(|e| e.into_inner())` to recover.
        let mut guard = mutex.lock();
        assert!(guard.is_none(), "value should be unchanged after the panic");

        // Verify that the lock is fully operational after the panic.
        *guard = Some(42);
        drop(guard);
        assert_eq!(*mutex.lock(), Some(42));
    }

    /// The mnemonic string must be zeroized (all bytes set to 0)
    /// immediately after key derivation - it must not survive into the
    /// returned value or any heap allocation the caller still holds.
    ///
    /// We cannot observe the internal zeroization directly, but we can verify
    /// two key properties:
    ///   1. `Zeroizing<String>` calls `zeroize()` on drop, which overwrites
    ///      the heap buffer with zeros.
    ///   2. The derived `SigningKey` is independent of (and outlives) the
    ///      mnemonic container.
    #[test]
    fn mnemonic_is_zeroized_after_key_derivation() {
        use zeroize::{Zeroize, Zeroizing};

        let phrase = crate::wallet::generate_mnemonic();

        // Wrap in Zeroizing to mirror what connectTunnel does.
        let mut zeroizing_phrase = Zeroizing::new(phrase.clone());

        // Derive the key from the wrapped phrase.
        let signing_key = crate::wallet::signing_key_from_mnemonic(&zeroizing_phrase)
            .expect("valid mnemonic must produce a signing key");

        // Explicitly zeroize (drop does it too, but this makes the intent clear
        // and lets us assert the bytes are actually cleared).
        zeroizing_phrase.zeroize();
        assert!(
            zeroizing_phrase.as_bytes().iter().all(|&b| b == 0),
            "mnemonic heap buffer must be all-zero after explicit zeroize()"
        );

        // The derived key must still be usable and must match a fresh
        // derivation from the original phrase.
        let reference_key = crate::wallet::signing_key_from_mnemonic(&phrase)
            .expect("reference derivation must succeed");
        assert_eq!(
            signing_key.verifying_key(),
            reference_key.verifying_key(),
            "key derived before zeroize must equal key derived from original phrase"
        );
    }
}
