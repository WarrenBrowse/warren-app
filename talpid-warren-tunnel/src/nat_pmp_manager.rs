//! Daemon-side lifecycle wrapper around the `warrenguard-natpmp-client`
//! refresh loop.
//!
//! [`NatPmpManager`] owns a [`RefreshLoopHandle`] plus a forwarding
//! task that drains the loop's event channel and invokes a
//! caller-supplied observer for each event. The forwarding indirection
//! lets the daemon (which holds the `WarrenStatusCache`) stay decoupled
//! from the warrenguard-natpmp-client crate: only `talpid-warren-tunnel`
//! depends on it, and the daemon wires a closure that pushes events
//! into the status cache.
//!
//! ## Lifecycle
//!
//! - [`NatPmpManager::start`] spawns the refresh loop + the forwarding
//!   task and returns the manager.
//! - [`NatPmpManager::cancel`] stops the loop, aborts the forwarder and
//!   reports `NatPmpEvent::Cancelled` to the observer itself.
//!   Idempotent.
//! - Dropping the manager calls `cancel` defensively, so a panicking
//!   tunnel teardown cannot leak the spawned tasks.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use warrenguard_natpmp_client::{
    CredentialProvider, GatewayTransport, MappingSpec, RefreshLoopConfig, RefreshLoopHandle,
    spawn_refresh_loop_via, spawn_refresh_loop_with,
};

use crate::NatPmpConfig;

// Re-exported so consumers do not have to depend on
// `warrenguard-natpmp-client` directly. The forwarding observer signature is
// `Fn(NatPmpEvent)`; the daemon wraps a `WarrenStatusCache` and pushes
// each event into the cache for the Electron UI status stream.
pub use warrenguard_natpmp_client::{NatPmpEvent, NatPmpFailureReason};

/// Observer invoked from the forwarding task for every event emitted by
/// the inner refresh loop. The daemon-side wiring sets this to a
/// closure that records the event into the live status cache; tests
/// provide an `Arc<Mutex<Vec<...>>>`-backed collector.
pub type NatPmpEventObserver = Arc<dyn Fn(NatPmpEvent) + Send + Sync>;

/// Owns the spawned tasks driving an active NAT-PMP mapping: the
/// refresh loop itself (from warrenguard-natpmp-client) and a forwarder
/// that drains its event channel and dispatches to the observer.
pub struct NatPmpManager {
    /// `None` once `cancel()` has been called. Wrapping in `Option`
    /// lets us call `RefreshLoopHandle::cancel` (which takes
    /// `&mut self`) from the manager's own `cancel` (which also takes
    /// `&mut self`) without an inner-mutability dance.
    refresh_handle: Option<RefreshLoopHandle>,
    /// Forwarder task. Aborted (not joined) on cancel: the
    /// loop-spawned channel will close on its own once the refresh
    /// handle is cancelled, so the task would exit naturally on the
    /// next `recv`; aborting is just faster cleanup and idempotent.
    forward_handle: Option<JoinHandle<()>>,
    /// Connection parameters retained for `reconfigure` so the
    /// manager can spawn a new refresh loop against the same exit
    /// without the caller having to thread them through again.
    /// Captured once at [`start_from_addr`] time.
    server: SocketAddr,
    bind_addr: Option<IpAddr>,
    runtime: tokio::runtime::Handle,
    /// Cloned and re-used on every reconfigure so the daemon-side
    /// `WarrenStatusCache` keeps receiving events from the new loop
    /// without the caller having to re-wire the observer plumbing.
    observer: NatPmpEventObserver,
    /// The entitlement this rule presents, asked once per refresh cycle so a
    /// credential that rotated at an epoch boundary reaches the next renewal.
    /// Survives `reconfigure`: the rule keeps its slot when its port moves.
    credential: Option<CredentialProvider>,
    /// The consent path's transport while the rule asks for a stable source
    /// port: its requests then leave from its internal port inside the
    /// tunnel. `None` keeps the kernel socket. One loop at a time either
    /// way, so a port never has a kernel loop and a consent loop at once.
    consent: Option<Arc<dyn GatewayTransport>>,
    /// Set from construction until the teardown has been reported, and the
    /// only thing `cancel` may read to decide whether to report it. The two
    /// task handles are not a liveness signal: `reconfigure` takes both to
    /// `None` across the await that releases the old mapping, so a teardown
    /// landing in that window would read an already-cancelled manager and
    /// stay silent, leaving the daemon naming a public port the exit dropped.
    live: bool,
    /// The deletes of a replaced or released loop, still on their way to
    /// the exit.
    releasing: Option<JoinHandle<()>>,
    /// Set by the teardown's [`Self::release`]: a delete being sent again
    /// stops, the teardown keeping a single attempt within its own bound.
    stop_retries: tokio::sync::watch::Sender<bool>,
}

impl NatPmpManager {
    /// Spawns the refresh loop + forwarder. The caller passes a tokio
    /// runtime handle to scope the spawn explicitly (matches the
    /// `runtime: tokio::runtime::Handle` pattern used elsewhere in
    /// `talpid-warren-tunnel`; do not call this from outside a tokio
    /// context).
    #[must_use = "the returned manager owns the spawned tasks; drop discards control"]
    pub fn start(
        runtime: &tokio::runtime::Handle,
        server: SocketAddr,
        config: &NatPmpConfig,
        observer: NatPmpEventObserver,
    ) -> Self {
        Self::start_from_addr(runtime, server, config, observer, None)
    }

    /// Variant of [`start`] that forces the local UDP source IP via
    /// `bind_addr`. Required on Android (and any host whose default
    /// route bypasses the tunnel) so the NAT-PMP request egresses
    /// through the tunnel rather than the underlying mobile-data /
    /// Wi-Fi interface - otherwise the exit's NAT-PMP server never
    /// sees the request. Pass the assigned tunnel inner IPv4 (typ.
    /// `10.66.0.x` after the IP allocator's IpAssign frame).
    #[must_use = "the returned manager owns the spawned tasks; drop discards control"]
    pub fn start_from_addr(
        runtime: &tokio::runtime::Handle,
        server: SocketAddr,
        config: &NatPmpConfig,
        observer: NatPmpEventObserver,
        bind_addr: Option<IpAddr>,
    ) -> Self {
        Self::start_with_credential(runtime, server, config, observer, bind_addr, None)
    }

    /// [`start_from_addr`] presenting `credential` with every request, for a
    /// rule that holds a port entitlement.
    #[must_use = "the returned manager owns the spawned tasks; drop discards control"]
    pub fn start_with_credential(
        runtime: &tokio::runtime::Handle,
        server: SocketAddr,
        config: &NatPmpConfig,
        observer: NatPmpEventObserver,
        bind_addr: Option<IpAddr>,
        credential: Option<CredentialProvider>,
    ) -> Self {
        Self::start_with_consent(
            runtime, server, config, observer, bind_addr, credential, None,
        )
    }

    /// [`start_with_credential`] whose loop runs on `consent` when given:
    /// a rule with a stable source port.
    #[must_use = "the returned manager owns the spawned tasks; drop discards control"]
    pub fn start_with_consent(
        runtime: &tokio::runtime::Handle,
        server: SocketAddr,
        config: &NatPmpConfig,
        observer: NatPmpEventObserver,
        bind_addr: Option<IpAddr>,
        credential: Option<CredentialProvider>,
        consent: Option<Arc<dyn GatewayTransport>>,
    ) -> Self {
        let (refresh_handle, forward_handle) = Self::spawn_refresh_pair(
            runtime,
            server,
            config,
            &observer,
            bind_addr,
            credential.clone(),
            consent.clone(),
        );
        Self {
            refresh_handle: Some(refresh_handle),
            forward_handle: Some(forward_handle),
            server,
            bind_addr,
            runtime: runtime.clone(),
            observer,
            credential,
            consent,
            live: true,
            releasing: None,
            stop_retries: tokio::sync::watch::Sender::new(false),
        }
    }

    /// Hands the current loop's release (its `lifetime = 0` deletes) to a
    /// task of its own, after any release still in flight. Whoever drops the
    /// future awaiting it (a teardown preempting a reconfigure) does not
    /// cancel the deletes: [`Self::finish_release`] picks them up again.
    ///
    /// With `confirm` (a release while the tunnel stays up), a delete left
    /// unanswered is sent again until the exit answers, within
    /// [`warrenguard_natpmp_client::RELEASE_RETRY_BUDGET`]: lost, it would
    /// leave the mapping on the exit for the rest of its life.
    fn detach_release(&mut self, confirm: bool) {
        let Some(mut handle) = self.refresh_handle.take() else {
            return;
        };
        let older = self.releasing.take();
        let mut stop_retries = self.stop_retries.subscribe();
        self.releasing = Some(self.runtime.spawn(async move {
            if let Some(older) = older {
                let _ = older.await;
            }
            let answered = handle.release().await;
            if confirm && !answered && !*stop_retries.borrow_and_update() {
                tokio::select! {
                    _ = handle.confirm_release() => {}
                    _ = stop_retries.wait_for(|stop| *stop) => {}
                }
            }
        }));
    }

    /// Waits for the deletes [`Self::detach_release`] started.
    async fn finish_release(&mut self) {
        if let Some(task) = self.releasing.as_mut() {
            let _ = task.await;
            self.releasing = None;
        }
    }

    /// Internal helper that mirrors the spawn pair used by both
    /// [`start_from_addr`] (initial construction) and [`reconfigure`]
    /// (live-swap). Centralises the channel + observer wiring so the
    /// two call sites stay byte-for-byte equivalent.
    fn spawn_refresh_pair(
        runtime: &tokio::runtime::Handle,
        server: SocketAddr,
        config: &NatPmpConfig,
        observer: &NatPmpEventObserver,
        bind_addr: Option<IpAddr>,
        credential: Option<CredentialProvider>,
        consent: Option<Arc<dyn GatewayTransport>>,
    ) -> (RefreshLoopHandle, JoinHandle<()>) {
        let (tx, mut rx) = mpsc::unbounded_channel::<NatPmpEvent>();
        let suggestion = if config.sticky_suggestion {
            warrenguard_natpmp_client::SuggestionKind::Sticky
        } else {
            warrenguard_natpmp_client::SuggestionKind::Pinned
        };
        let refresh_handle = match consent {
            Some(transport) => {
                let mut spec =
                    MappingSpec::new(config.protocol, config.internal_port, config.lifetime_secs)
                        .with_suggestion(config.suggested_external_port, suggestion);
                if let Some(credential) = credential {
                    spec = spec.with_credential(credential);
                }
                spawn_refresh_loop_via(spec, transport, tx)
            }
            None => spawn_refresh_loop_with(
                RefreshLoopConfig {
                    server,
                    protos: config.protocol,
                    internal_port: config.internal_port,
                    suggested_external_port: config.suggested_external_port,
                    lifetime_secs: config.lifetime_secs,
                    suggestion,
                    bind_addr,
                    credential,
                },
                tx,
            ),
        };
        let observer = observer.clone();
        let forward_handle = runtime.spawn(async move {
            // recv() returns None once the inner refresh loop exits
            // (Cancelled or Failed). The forwarder ends naturally.
            while let Some(event) = rx.recv().await {
                observer(event);
            }
        });
        (refresh_handle, forward_handle)
    }

    /// Atomically swap the mapping over to `new_config` without
    /// requiring the tunnel to reconnect.
    ///
    /// Sequence:
    /// 1. Release the current mapping via
    ///    [`RefreshLoopHandle::release`] (sends a `lifetime = 0` Map
    ///    so the exit's per-client quota slot is freed before the
    ///    new allocation arrives - otherwise the new request hits
    ///    `QuotaExceeded` and fails until the old lease GCs at
    ///    expiry, ~1 h).
    /// 2. Abort the forwarder task. The release step already
    ///    drained the loop's event channel (it emitted `Cancelled`
    ///    after the cancel signal), so the abort is just defensive
    ///    cleanup.
    /// 3. Spawn a fresh refresh loop + forwarder pair against
    ///    `new_config`, re-using the same observer so daemon-side
    ///    plumbing (status cache, IPC stream to the renderer) is
    ///    unaware of the swap.
    ///
    /// The observer will receive a fresh `Mapped` event for the new
    /// allocation, which the UI surfaces as the new public port. No
    /// `Cancelled` is propagated to the observer for the *old* loop -
    /// the daemon's UI state model treats the live-swap as "the
    /// mapping moved to new params" rather than "the mapping
    /// disappeared and reappeared".
    /// The entitlement the next loop presents: the current loop keeps its
    /// own until [`Self::reconfigure`] replaces it.
    pub fn set_credential(&mut self, credential: Option<CredentialProvider>) {
        self.credential = credential;
    }

    pub async fn reconfigure(&mut self, new_config: &NatPmpConfig) {
        let consent = self.consent.clone();
        self.reconfigure_with(new_config, consent).await;
    }

    /// [`reconfigure`], moving the rule onto `consent` (a stable source port)
    /// or back onto the kernel socket. The old loop is released, on the path
    /// it ran on, before the new one starts.
    pub async fn reconfigure_with(
        &mut self,
        new_config: &NatPmpConfig,
        consent: Option<Arc<dyn GatewayTransport>>,
    ) {
        self.consent = consent;
        // Order matters: ABORT the forwarder FIRST so it can't
        // dispatch the soon-to-be-emitted `Cancelled` event from
        // the old loop to the observer. If we released first, the
        // refresh loop would emit `Cancelled` on the event channel,
        // the forwarder would still be alive, and the observer
        // would briefly see `disabled` between reconfigures -
        // visible in the UI as a status flicker (and as a
        // brief 'disabled' write to the daemon-side
        // WarrenStatusCache).
        if let Some(h) = self.forward_handle.take() {
            h.abort();
        }
        // Then release the live mapping cleanly. `release()`
        // calls `cancel()` internally (the loop's Cancelled `send`
        // now fails silently because the forwarder is gone, which
        // is fine) and then sends a `lifetime = 0` Map so the
        // exit's per-client quota slot frees up immediately -
        // without this, the next allocation hits `QuotaExceeded`
        // and is refused until the old lease GCs (~1 h).
        self.detach_release(true);
        self.finish_release().await;
        // Finally spawn the new pair with the same observer. The
        // observer next sees a fresh `Mapped` event with the new
        // params' granted port.
        let (refresh_handle, forward_handle) = Self::spawn_refresh_pair(
            &self.runtime,
            self.server,
            new_config,
            &self.observer,
            self.bind_addr,
            self.credential.clone(),
            self.consent.clone(),
        );
        self.refresh_handle = Some(refresh_handle);
        self.forward_handle = Some(forward_handle);
    }

    /// Stops the refresh loop, aborts the forwarder, and reports the
    /// teardown to the observer. Idempotent: only the call that finds the
    /// manager still live reports.
    ///
    /// The observer is the only path by which the daemon learns a mapping
    /// is gone, and the refresh loop's own `Cancelled` cannot carry it: the
    /// loop emits that event on its own task, after the cancel signal, and
    /// the forwarder that would relay it dies here. Reporting from the loop
    /// alone left the last `Mapped` outliving the tunnel that carried it,
    /// so `port-forward status` kept naming a public port the exit no
    /// longer routed.
    pub fn cancel(&mut self) {
        // Abort the forwarder BEFORE signalling the loop: past `abort()` the
        // forwarder cannot come back from its `recv().await`, so the loop's
        // `Cancelled` can never reach the observer as a second copy.
        if let Some(h) = self.forward_handle.take() {
            h.abort();
        }
        if let Some(mut h) = self.refresh_handle.take() {
            h.cancel();
        }
        // A delete still on its way stops here too: past this point the
        // tunnel it was meant for may be gone, and nothing may leave for an
        // exit after the teardown.
        if let Some(task) = self.releasing.take() {
            task.abort();
        }
        if self.live {
            self.live = false;
            (self.observer)(NatPmpEvent::Cancelled);
        }
    }

    /// Graceful shutdown variant: sends a `lifetime = 0` Map to the
    /// exit so the per-client quota slot frees immediately, then
    /// cancels the refresh loop and aborts the forwarder. Use this
    /// (instead of [`cancel`] or `drop`) when the caller wants the
    /// exit to free the slot before the natural lease expiry -
    /// typically the live-reconfig controller path when the user
    /// disables port forwarding.
    ///
    /// Idempotent: a second call (or a call after `cancel`) is a
    /// no-op-ish - the lifetime=0 Map still fires but the exit
    /// silently ignores requests for unknown mappings, and the first
    /// call clears the live flag so a later cancel reports nothing.
    pub async fn release(&mut self) {
        // A teardown: a delete still being sent again stops, and this one
        // gets a single attempt.
        self.stop_retries.send_replace(true);
        // Order mirrors `reconfigure`: forwarder first so the
        // refresh-loop's `Cancelled` event from `release()` does not
        // propagate to the observer (which would briefly flip the
        // UI to "disabled" - fine here because the next thing the
        // controller does on `Disable` is set the cache to
        // Disabled anyway, but we still keep the order consistent
        // for predictability).
        self.release_with(false).await;
    }

    async fn release_with(&mut self, confirm: bool) {
        if let Some(h) = self.forward_handle.take() {
            h.abort();
        }
        self.detach_release(confirm);
        self.finish_release().await;
        // Cleared only once the release returned: the caller reports this
        // rule's `Cancelled` right after, and a teardown that interrupts the
        // release must still report it from `Drop`.
        self.live = false;
    }

    /// [`Self::release`] for a rule removed while the tunnel stays up: a
    /// delete lost on the way is sent again. [`Self::release`] keeps a single
    /// attempt, for the teardown.
    pub async fn release_confirmed(&mut self) {
        self.release_with(true).await;
    }

    /// True iff the forwarder task has finished (either naturally,
    /// e.g. after the loop emitted `Failed`, or because `cancel` was
    /// called). Useful in tests that need to assert orderly shutdown.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.forward_handle
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for NatPmpManager {
    fn drop(&mut self) {
        // Defensive teardown: ensure the spawned tasks do not outlive
        // the manager even if the owner forgot to call `cancel`.
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;
    use tokio::net::UdpSocket;
    use warrenguard_natpmp_protocol::{MapProto, ResultCode, serialize_response};

    /// Sets up a tiny UDP stub that responds to every datagram with a
    /// Map response carrying the supplied lifetime + external port.
    async fn spawn_stub(lifetime_secs: u32, external_port: u16) -> SocketAddr {
        let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
        let addr = sock.local_addr().expect("addr");
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            loop {
                let (_, peer) = match sock.recv_from(&mut buf).await {
                    Ok(v) => v,
                    Err(_) => return,
                };
                let resp = serialize_response(&warrenguard_natpmp_protocol::Response::Map {
                    proto: MapProto::Udp,
                    result_code: ResultCode::Success,
                    epoch_secs: 0,
                    internal_port: u16::from_be_bytes([buf[4], buf[5]]),
                    external_port,
                    lifetime_secs: if buf[8..12] == [0, 0, 0, 0] {
                        0
                    } else {
                        lifetime_secs
                    },
                    rate_limit: None,
                });
                let _ = sock.send_to(&resp, peer).await;
            }
        });
        addr
    }

    /// Stub that answers exactly one request and then goes silent while
    /// keeping its socket bound. Keeping it bound is load-bearing: dropping
    /// the socket after the answer made the client's release return at once
    /// instead of waiting out its bound, and the window under test never
    /// opened. The `lifetime = 0` release a reconfigure issues therefore
    /// stays unanswered for the client's full per-leg bound (~750 ms), which
    /// is the window a teardown has to land in for this case to exist.
    async fn spawn_stub_answering_once(external_port: u16) -> SocketAddr {
        let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
        let addr = sock.local_addr().expect("addr");
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let mut answered = false;
            loop {
                let Ok((_, peer)) = sock.recv_from(&mut buf).await else {
                    return;
                };
                if answered {
                    continue;
                }
                answered = true;
                let resp = serialize_response(&warrenguard_natpmp_protocol::Response::Map {
                    proto: MapProto::Udp,
                    result_code: ResultCode::Success,
                    epoch_secs: 0,
                    internal_port: u16::from_be_bytes([buf[4], buf[5]]),
                    external_port,
                    lifetime_secs: 60,
                    rate_limit: None,
                });
                let _ = sock.send_to(&resp, peer).await;
            }
        });
        addr
    }

    async fn first_mapped_port(log: &Arc<Mutex<Vec<NatPmpEvent>>>) -> Option<u16> {
        for _ in 0..100 {
            let found = log.lock().expect("log").iter().rev().find_map(|e| match e {
                NatPmpEvent::Mapped { external_port, .. } => Some(*external_port),
                _ => None,
            });
            if found.is_some() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        None
    }

    // The loop renews a consenting mapping at half its short lifetime.
    #[tokio::test(start_paused = true)]
    async fn a_stable_source_rule_renews_at_half_its_short_lifetime() {
        let gateway = ConsentGateway {
            external_port: 55_557,
            ..Default::default()
        };
        let (observer, _log) = collector();
        let consenting = crate::NatPmpRule {
            protocol: crate::NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port: 47_030,
            sticky_suggestion: false,
            stable_source: true,
        };
        let mut config = cfg(47_030);
        config.lifetime_secs = 3600;
        let _manager = NatPmpManager::start_with_consent(
            &tokio::runtime::Handle::current(),
            "127.0.0.1:9".parse().expect("addr"),
            &config.for_rule(&consenting),
            observer,
            None,
            None,
            Some(Arc::new(gateway.clone())),
        );
        let half = u64::from(crate::NatPmpConfig::CONSENTING_LIFETIME_SECS / 2);
        tokio::time::sleep(Duration::from_secs(half - 1)).await;
        assert_eq!(
            *gateway.lifetimes.lock().expect("lifetimes"),
            vec![crate::NatPmpConfig::CONSENTING_LIFETIME_SECS]
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(
            gateway.lifetimes.lock().expect("lifetimes").len(),
            2,
            "renewed at half the lifetime"
        );
    }

    // A teardown past its bound aborts the controller, which drops its
    // managers. A delete still waiting for its answer then stops with the
    // manager rather than outliving the tunnel it was meant for: the task
    // that sent it lets go of the flow at once.
    #[tokio::test]
    async fn dropping_a_manager_stops_the_delete_it_was_sending() {
        let server = spawn_stub(60, 49_152).await;
        let gateway = ConsentGateway {
            external_port: 55_556,
            silent_on_deletes: true,
            ..Default::default()
        };
        let (observer, log) = collector();
        let mut manager = NatPmpManager::start_with_consent(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(47_020),
            observer,
            None,
            None,
            Some(Arc::new(gateway.clone())),
        );
        assert_eq!(first_mapped_port(&log).await, Some(55_556));

        // The release is interrupted while its delete waits for an answer.
        let _ = tokio::time::timeout(Duration::from_millis(50), manager.release()).await;
        assert!(
            gateway.lifetimes.lock().expect("lifetimes").contains(&0),
            "the delete left"
        );
        drop(manager);
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(
            Arc::strong_count(&gateway.suggested),
            1,
            "no flow of the delete is left, well before its 250 ms answer wait ends"
        );
    }

    use crate::test_gateway::ConsentGateway;

    #[tokio::test]
    async fn a_rule_with_a_stable_source_port_maps_through_the_consent_path() {
        let server = spawn_stub(60, 49_152).await;
        let gateway = ConsentGateway {
            external_port: 55_555,
            ..Default::default()
        };
        let (observer, log) = collector();

        let _manager = NatPmpManager::start_with_consent(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(47_001),
            observer,
            None,
            None,
            Some(Arc::new(gateway.clone())),
        );

        assert_eq!(
            first_mapped_port(&log).await,
            Some(55_555),
            "the grant must come from the consent path, never from the kernel socket's gateway"
        );
        assert_eq!(
            gateway.opened.lock().expect("lock").first(),
            Some(&47_001),
            "the request leaves from the rule's own internal port"
        );
    }

    #[tokio::test]
    async fn turning_the_stable_source_port_on_moves_the_rule_onto_the_consent_path() {
        let server = spawn_stub(60, 49_152).await;
        let gateway = ConsentGateway {
            external_port: 55_555,
            ..Default::default()
        };
        let (observer, log) = collector();
        let mut manager = NatPmpManager::start_with_consent(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(47_001),
            observer,
            None,
            None,
            None,
        );
        assert_eq!(
            first_mapped_port(&log).await,
            Some(49_152),
            "kernel socket first"
        );
        assert!(gateway.opened.lock().expect("lock").is_empty());
        log.lock().expect("log").clear();

        manager
            .reconfigure_with(&cfg(47_001), Some(Arc::new(gateway.clone())))
            .await;

        assert_eq!(first_mapped_port(&log).await, Some(55_555));
    }

    fn collector() -> (NatPmpEventObserver, Arc<Mutex<Vec<NatPmpEvent>>>) {
        let log: Arc<Mutex<Vec<NatPmpEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let log_for_obs = log.clone();
        let observer: NatPmpEventObserver = Arc::new(move |evt| {
            log_for_obs
                .lock()
                .expect("test observer lock poisoned")
                .push(evt);
        });
        (observer, log)
    }

    fn cfg(internal_port: u16) -> NatPmpConfig {
        NatPmpConfig {
            enabled: true,
            lifetime_secs: 60,
            rules: Vec::new(),
            protocol: crate::NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port,
            sticky_suggestion: false,
            remap_epoch: 0,
            direct_p2p_apps: Vec::new(),
        }
    }

    #[tokio::test]
    async fn manager_forwards_mapped_event_to_observer() {
        let server = spawn_stub(60, 49152).await;
        let (observer, log) = collector();

        let manager = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(22),
            observer,
        );

        // Wait briefly for the first Mapped to reach the observer.
        for _ in 0..50 {
            if !log.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let snapshot = log.lock().unwrap().clone();
        assert!(
            matches!(
                snapshot.first(),
                Some(NatPmpEvent::Mapped {
                    external_port: 49152,
                    ..
                })
            ),
            "expected first event to be Mapped with port 49152, got: {snapshot:?}"
        );

        drop(manager);
    }

    #[tokio::test]
    async fn manager_cancel_is_idempotent() {
        let server = spawn_stub(60, 50000).await;
        let (observer, log) = collector();

        let mut manager = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(23),
            observer,
        );

        // Multiple cancels must not panic.
        manager.cancel();
        manager.cancel();
        manager.cancel();
        assert!(manager.is_finished() || manager.forward_handle.is_none());
        let cancelled = log
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, NatPmpEvent::Cancelled))
            .count();
        assert_eq!(
            cancelled, 1,
            "repeated cancels must report the teardown exactly once"
        );
    }

    #[tokio::test]
    async fn manager_cancel_reports_cancelled_to_the_observer() {
        // The refresh loop emits `Cancelled` on its own task, and cancel
        // aborts the forwarder that would carry it, so the event was lost.
        // The daemon clears the rule from its status cache on `Cancelled`
        // and on nothing else, so without this the last `Mapped` outlives
        // the tunnel that carried the mapping: `port-forward status` keeps
        // naming a public port the exit no longer routes.
        let server = spawn_stub(60, 49500).await;
        let (observer, log) = collector();

        let mut manager = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(25),
            observer,
        );

        // Observe the live mapping first, so the assertion below proves the
        // teardown replaced a `Mapped` rather than firing on an empty rule.
        for _ in 0..50 {
            if log
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, NatPmpEvent::Mapped { .. }))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            log.lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, NatPmpEvent::Mapped { .. })),
            "no mapping observed before cancel; the stub never answered"
        );

        manager.cancel();

        let events = log.lock().unwrap().clone();
        assert!(
            matches!(events.last(), Some(NatPmpEvent::Cancelled)),
            "cancel must leave `Cancelled` as the observer's last word; events: {events:?}"
        );
    }

    #[tokio::test]
    async fn manager_dropped_mid_reconfigure_still_reports_cancelled() {
        // `reconfigure` empties both task handles before it awaits the release
        // of the old mapping, and that await is bounded by the client's ~750 ms
        // per-leg timeout. A tunnel teardown aborts the controller task without
        // waiting, so it can drop the manager inside that window. Deriving
        // "was live" from the handles then reads an already-cancelled manager
        // and reports nothing, and the daemon clears a rule on `Cancelled` and
        // on nothing else: `port-forward status` keeps naming a public port the
        // exit no longer routes for the whole disconnected period.
        let server = spawn_stub_answering_once(52000).await;
        let (observer, log) = collector();

        let mut manager = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(26),
            observer,
        );

        for _ in 0..50 {
            if log
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, NatPmpEvent::Mapped { .. }))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            log.lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, NatPmpEvent::Mapped { .. })),
            "no mapping observed before the swap; the stub never answered"
        );

        let mut swap = Box::pin(async move {
            manager.reconfigure(&cfg(27)).await;
            manager
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(200), &mut swap)
                .await
                .is_err(),
            "the release answered; the window under test never opened"
        );
        // Dropping the in-flight future is what aborting the controller task
        // does to a reconfigure caught mid-release: the borrow ends and the
        // manager is dropped from inside the window.
        drop(swap);

        let events = log.lock().unwrap().clone();
        assert!(
            matches!(events.last(), Some(NatPmpEvent::Cancelled)),
            "a teardown inside the reconfigure window must still report it; events: {events:?}"
        );
    }

    #[tokio::test]
    async fn manager_drop_cancels_tasks() {
        let server = spawn_stub(60, 51000).await;
        let (observer, _log) = collector();

        let manager = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(24),
            observer,
        );
        // Move into a separate scope so the explicit drop fires and we
        // can verify task cleanup did not panic.
        drop(manager);
        // Yield to give the runtime a moment to process the abort.
        tokio::time::sleep(Duration::from_millis(20)).await;
        // Nothing to assert directly here besides "no panic", but
        // a leaked task would surface as a runtime warning. We pass.
    }

    #[tokio::test]
    async fn manager_observer_receives_failure_when_server_rejects() {
        // Stub that replies once with OutOfResources then ignores
        // subsequent requests. The refresh loop emits Failed and exits;
        // the forwarder drains the Failed event then ends naturally.
        let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
        let addr = sock.local_addr().expect("addr");
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            if let Ok((_, peer)) = sock.recv_from(&mut buf).await {
                let resp = serialize_response(&warrenguard_natpmp_protocol::Response::Map {
                    proto: MapProto::Udp,
                    result_code: ResultCode::OutOfResources,
                    epoch_secs: 0,
                    internal_port: u16::from_be_bytes([buf[4], buf[5]]),
                    external_port: 0,
                    lifetime_secs: 0,
                    rate_limit: None,
                });
                let _ = sock.send_to(&resp, peer).await;
            }
        });

        let (observer, log) = collector();
        let manager =
            NatPmpManager::start(&tokio::runtime::Handle::current(), addr, &cfg(22), observer);

        for _ in 0..100 {
            if log
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, NatPmpEvent::Failed { .. }))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let events = log.lock().unwrap().clone();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, NatPmpEvent::Failed { .. })),
            "expected at least one Failed event, got: {events:?}"
        );

        drop(manager);
    }

    /// Stub that replies with a configurable external port determined
    /// by the request's lifetime - lets the test infer which Map
    /// request the response is for by reading the granted port back.
    /// Used by the reconfigure tests to assert that the new mapping
    /// kicks in (different port emitted by the stub after reconfigure).
    async fn spawn_port_per_lifetime_stub() -> SocketAddr {
        let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
        let addr = sock.local_addr().expect("addr");
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            loop {
                let (n, peer) = match sock.recv_from(&mut buf).await {
                    Ok(v) => v,
                    Err(_) => return,
                };
                let lifetime = match warrenguard_natpmp_protocol::parse_request(&buf[..n]) {
                    Ok(warrenguard_natpmp_protocol::Request::Map { lifetime_secs, .. }) => {
                        lifetime_secs
                    }
                    _ => continue,
                };
                // Encode the requested lifetime into the granted
                // port so the test can correlate request → response
                // without leaking the request struct out of the
                // stub. Lifetime 0 = release => skip the reply
                // (mimics a server that doesn't echo deletes).
                if lifetime == 0 {
                    // Still echo a Success(0) so the client's
                    // release() future completes promptly instead
                    // of timing out.
                    let resp = serialize_response(&warrenguard_natpmp_protocol::Response::Map {
                        proto: MapProto::Udp,
                        result_code: ResultCode::Success,
                        epoch_secs: 0,
                        internal_port: u16::from_be_bytes([buf[4], buf[5]]),
                        external_port: 0,
                        lifetime_secs: 0,
                        rate_limit: None,
                    });
                    let _ = sock.send_to(&resp, peer).await;
                    continue;
                }
                let resp = serialize_response(&warrenguard_natpmp_protocol::Response::Map {
                    proto: MapProto::Udp,
                    result_code: ResultCode::Success,
                    epoch_secs: 0,
                    internal_port: u16::from_be_bytes([buf[4], buf[5]]),
                    // 49000 + lifetime → 49060 for lifetime=60, 49120 for lifetime=120 ...
                    external_port: 49000_u16.saturating_add(lifetime as u16),
                    lifetime_secs: lifetime,
                    rate_limit: None,
                });
                let _ = sock.send_to(&resp, peer).await;
            }
        });
        addr
    }

    #[tokio::test]
    async fn reconfigure_releases_old_and_spawns_new_loop() {
        // Live-reconfig contract: after `reconfigure(new_cfg)` the
        // observer must (1) STOP seeing events from the old loop and
        // (2) start seeing events from the new loop with the new
        // params. The granted external port (encoded as `49000 +
        // lifetime`) is the easiest observable to verify the swap.
        let server = spawn_port_per_lifetime_stub().await;
        let (observer, log) = collector();

        let mut manager = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(22),
            observer,
        );

        // Wait for the initial Mapped with lifetime=60 → port 49060.
        for _ in 0..50 {
            if log.lock().unwrap().iter().any(|e| {
                matches!(
                    e,
                    NatPmpEvent::Mapped {
                        external_port: 49060,
                        ..
                    }
                )
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            log.lock().unwrap().iter().any(|e| matches!(
                e,
                NatPmpEvent::Mapped {
                    external_port: 49060,
                    ..
                }
            )),
            "old mapping not observed before reconfigure"
        );

        // Reconfigure with lifetime=120 → expect a new Mapped with
        // port 49120.
        let new_cfg = NatPmpConfig {
            enabled: true,
            lifetime_secs: 120,
            rules: Vec::new(),
            protocol: crate::NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port: 22,
            sticky_suggestion: false,
            remap_epoch: 0,
            direct_p2p_apps: Vec::new(),
        };
        manager.reconfigure(&new_cfg).await;

        // The new forwarder should emit a Mapped event with the new
        // port within a short window.
        for _ in 0..100 {
            if log.lock().unwrap().iter().any(|e| {
                matches!(
                    e,
                    NatPmpEvent::Mapped {
                        external_port: 49120,
                        ..
                    }
                )
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let snapshot = log.lock().unwrap().clone();
        assert!(
            snapshot.iter().any(|e| matches!(
                e,
                NatPmpEvent::Mapped {
                    external_port: 49120,
                    ..
                }
            )),
            "expected a Mapped event for the new lifetime=120 mapping; events: {snapshot:?}"
        );

        drop(manager);
    }

    #[tokio::test]
    async fn reconfigure_suppresses_old_cancelled_event_in_observer() {
        // UX-critical: the old loop's `Cancelled` event must NOT
        // reach the observer, otherwise the daemon-side status
        // cache briefly flips to 'disabled' between reconfigures,
        // causing the UI to flicker. The forwarder abort in step 2
        // of `reconfigure` drops in-flight events from the old
        // channel before the observer can see them.
        let server = spawn_port_per_lifetime_stub().await;
        let (observer, log) = collector();

        let mut manager = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(22),
            observer,
        );

        // Wait for the initial Mapped.
        for _ in 0..50 {
            if !log.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let new_cfg = NatPmpConfig {
            enabled: true,
            lifetime_secs: 120,
            rules: Vec::new(),
            protocol: crate::NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port: 22,
            sticky_suggestion: false,
            remap_epoch: 0,
            direct_p2p_apps: Vec::new(),
        };
        manager.reconfigure(&new_cfg).await;

        // Give the new loop time to emit the first Mapped.
        tokio::time::sleep(Duration::from_millis(200)).await;

        let events = log.lock().unwrap().clone();
        assert!(
            !events.iter().any(|e| matches!(e, NatPmpEvent::Cancelled)),
            "reconfigure must NOT propagate Cancelled to the observer; events: {events:?}"
        );

        drop(manager);
    }

    #[tokio::test]
    async fn reconfigure_is_callable_multiple_times() {
        // A user that hammers the protocol radio button shouldn't
        // corrupt the manager state. Each reconfigure cleanly
        // releases the previous mapping and spawns a fresh one.
        let server = spawn_port_per_lifetime_stub().await;
        let (observer, log) = collector();

        let mut manager = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server,
            &cfg(22),
            observer,
        );
        tokio::time::sleep(Duration::from_millis(100)).await;

        for lifetime in [120u32, 60, 90] {
            let cfg = NatPmpConfig {
                enabled: true,
                lifetime_secs: lifetime,
                rules: Vec::new(),
                protocol: crate::NatPmpProto::Udp,
                suggested_external_port: 0,
                internal_port: 22,
                sticky_suggestion: false,
                remap_epoch: 0,
                direct_p2p_apps: Vec::new(),
            };
            manager.reconfigure(&cfg).await;
        }

        // Wait for the LAST mapping (lifetime=90 → port 49090) to
        // surface.
        for _ in 0..100 {
            if log.lock().unwrap().iter().any(|e| {
                matches!(
                    e,
                    NatPmpEvent::Mapped {
                        external_port: 49090,
                        ..
                    }
                )
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            log.lock().unwrap().iter().any(|e| matches!(
                e,
                NatPmpEvent::Mapped {
                    external_port: 49090,
                    ..
                }
            )),
            "final reconfigure must land its own Mapped event"
        );

        drop(manager);
    }

    #[tokio::test]
    async fn manager_start_idempotent_across_two_instances() {
        // Spawning two managers against two different stubs must not
        // interfere - the observers receive their own events. The
        // daemon never spawns two managers for the same tunnel, but
        // this guards against a future regression that might leak a
        // manager across a tunnel transition.
        let server_a = spawn_stub(60, 60001).await;
        let server_b = spawn_stub(60, 60002).await;

        let (observer_a, log_a) = collector();
        let (observer_b, log_b) = collector();

        let m_a = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server_a,
            &cfg(22),
            observer_a,
        );
        let m_b = NatPmpManager::start(
            &tokio::runtime::Handle::current(),
            server_b,
            &cfg(23),
            observer_b,
        );

        for _ in 0..50 {
            if !log_a.lock().unwrap().is_empty() && !log_b.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let a = log_a.lock().unwrap().clone();
        let b = log_b.lock().unwrap().clone();
        assert!(
            matches!(
                a.first(),
                Some(NatPmpEvent::Mapped {
                    external_port: 60001,
                    ..
                })
            ),
            "manager A observed wrong port: {a:?}"
        );
        assert!(
            matches!(
                b.first(),
                Some(NatPmpEvent::Mapped {
                    external_port: 60002,
                    ..
                })
            ),
            "manager B observed wrong port: {b:?}"
        );

        drop(m_a);
        drop(m_b);
    }
}
