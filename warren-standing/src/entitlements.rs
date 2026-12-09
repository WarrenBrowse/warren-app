//! Port-forwarding entitlements as every client mints and presents them:
//! the one piece the desktop daemon, the
//! Android tunnel and the iOS tunnel each used to carry a copy of.
//!
//! One [`PortEntitlementManager`] per wallet, process-lived: reused across
//! reconnects so a rule that reconnects presents the entitlement the exit
//! already spent for it, instead of buying a second port. A background task
//! tops the batch up on a coarse timer, so issuance timing mirrors neither the
//! user enabling port forwarding nor the session the entitlement is spent on.
//!
//! The source is keyed by SLOT, not by rule: one entitlement buys one
//! forwarded port, so the caller owns which rule holds which slot
//! ([`RuleSlots`]) and this module only answers "what does slot n present
//! right now". Both legs of a TCP+UDP pair are one port, and the engine asks
//! the source once per refresh cycle for the pair.
//!
//! The batch is derived from the wallet ([`BlindingKey::port_entitlement`]),
//! so a restarted process (a daemon restart, an app update, a reboot) and
//! another device of the wallet are served the batch the account holds
//! instead of `already_issued` for the rest of the 48 h prefetch window. They
//! hold the SAME entitlements, and an exit leases one serial to one port
//! fleet-wide, so a rule whose presented entitlement is refused reports it
//! ([`RuleCredential::on_refused`]) and moves to one no other rule of this
//! process holds. The cap is the batch: five ports per subscriber, shared
//! across its devices.
//!
//! An exhausted batch, an unreachable API and a wallet the issuer refuses all
//! answer `None`. The Map request then goes out without an envelope, and the
//! exit refuses it: the attribution tag inside the envelope is mandatory for a
//! forwarded port. A ban the issuer answers goes to the ban sink.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use warren_api::{
    BlindingKey, ClientError, DeviceId, HttpTransport, PortEntitlementManager, TokenClientError,
    WarrenApiClient,
};

use crate::PortRefusal;
use crate::api_auth::ClosedAccounts;
use crate::device::InstallDevice;

/// Unix-seconds clock seam. The clock is a system boundary: tests drive epochs
/// deterministically, production wires the system clock.
pub type NowFn = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Told of every refresh failure with the wallet it concerns; answers whether
/// it was a ban, which the caller then enforces.
pub type BanSink = Arc<dyn Fn(&[u8; 32], &TokenClientError) -> bool + Send + Sync>;

/// Told once that a device of the install was revoked from another device of
/// the account, with the wallet and the device it
/// concerns; the mint of that device has stopped. The caller acts only when
/// the device is the one the install asks as now
/// ([`InstallDevice::is_current`]): another loop of a device already revoked
/// and forgotten reports it too, possibly after a new login.
pub type RevocationSink = Arc<dyn Fn(&[u8; 32], DeviceId, bool) + Send + Sync>;

/// What one rule presents on a NAT-PMP cycle, or `None` for a bare request.
/// Structurally the engine's `warrenguard_natpmp_client::CredentialProvider`,
/// spelled out here so this crate stays free of the engine.
pub type CredentialSource = Arc<dyn Fn() -> Option<Vec<u8>> + Send + Sync>;

/// A wallet's batch as the rules of one process see it, by slot.
pub trait SlotBatch: Send + Sync {
    /// What slot `slot` presents right now, or `None` for a bare request.
    fn credential(&self, slot: usize) -> Option<Vec<u8>>;
    /// An exit refused `presented`, what `slot` sent: the slot moves to an
    /// entitlement no other slot holds.
    fn refused(&self, slot: usize, presented: &[u8]);
    /// A rule takes `slot`. Answers the claim its release names.
    fn hold(&self, slot: usize) -> u64;
    /// The rule that took `slot` with `claim` is gone: the slot's entitlement
    /// is free for a refused rule to move to. Ignored when another rule took
    /// the slot since, whose entitlement it would take away.
    fn release(&self, slot: usize, claim: u64);
    /// Why the batch has nothing to present, when its last refresh says more
    /// than a missing entitlement: the issuer refused this device's clock.
    fn shortage(&self) -> Option<PortRefusal> {
        None
    }
}

/// A batch that answers from a function and cannot move a slot: fixed
/// answers, as a test stands in for the mint.
impl<F: Fn(usize) -> Option<Vec<u8>> + Send + Sync> SlotBatch for F {
    fn credential(&self, slot: usize) -> Option<Vec<u8>> {
        self(slot)
    }

    fn refused(&self, _slot: usize, _presented: &[u8]) {}

    fn hold(&self, _slot: usize) -> u64 {
        0
    }

    fn release(&self, _slot: usize, _claim: u64) {}
}

/// What each slot of a wallet's batch presents, shared by the rules.
pub type SlotSource = Arc<dyn SlotBatch>;

/// The mint's own batch: one manager per wallet, read at the mint's clock,
/// and which rule last took each slot.
struct MintedSlots<T> {
    manager: Arc<PortEntitlementManager<T>>,
    now: NowFn,
    holders: Mutex<Holders>,
    shortage: Arc<Shortage>,
}

/// What the last refresh that reached the issuer said about the batch being
/// empty, written by the refresh task and read when a bare request is refused.
#[derive(Default)]
struct Shortage(Mutex<Option<PortRefusal>>);

impl Shortage {
    fn get(&self) -> Option<PortRefusal> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records the clock refusal a refresh ended on, and clears it once the
    /// issuer accepts a signature again: a refresh that goes through, or a
    /// ban refusal, which the issuer answers only past the clock check. Any
    /// other failure says nothing about the clock, so the last word on it
    /// stands.
    fn on_refresh(&self, outcome: &Result<(), TokenClientError>) {
        let mut shortage = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match outcome {
            Ok(()) | Err(TokenClientError::Api(ClientError::Banned { .. })) => *shortage = None,
            Err(TokenClientError::Api(ClientError::ClockSkew { offset_secs })) => {
                *shortage = Some(PortRefusal::ClockSkew {
                    offset_secs: *offset_secs,
                });
            }
            Err(_) => (),
        }
    }
}

#[derive(Default)]
struct Holders {
    next: u64,
    by_slot: HashMap<usize, u64>,
}

impl<T: HttpTransport + 'static> SlotBatch for MintedSlots<T> {
    fn credential(&self, slot: usize) -> Option<Vec<u8>> {
        self.manager.credential_for_slot(slot, (self.now)())
    }

    fn refused(&self, slot: usize, presented: &[u8]) {
        self.manager.mark_refused(slot, presented, (self.now)());
    }

    fn hold(&self, slot: usize) -> u64 {
        let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        holders.next = holders.next.wrapping_add(1);
        let claim = holders.next;
        holders.by_slot.insert(slot, claim);
        claim
    }

    fn release(&self, slot: usize, claim: u64) {
        let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        if holders.by_slot.get(&slot) == Some(&claim) {
            holders.by_slot.remove(&slot);
            self.manager.release(slot);
        }
    }

    fn shortage(&self) -> Option<PortRefusal> {
        self.shortage.get()
    }
}

/// How often the batch is topped up, the session-token mint's cadence.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(600);

/// The first wait after a lost round, doubled at each further loss up to
/// [`REFRESH_INTERVAL`]: the session-token mint's schedule. A desktop daemon
/// mints at start, while its kill switch still blocks the API, so its first
/// round is lost by design and must not cost a fresh install ten minutes of
/// refused port forwarding.
pub const FIRST_RETRY: Duration = Duration::from_secs(15);

/// How long a mobile tunnel's first mapping request waits for the mint before
/// going out bare ([`await_first_credential`]). Sized off the observed
/// cold-start cost of the v7 token mint on Android's protected transport
/// (~2.5 s on the emulator), with margin for a slow mobile network.
pub const FIRST_CREDENTIAL_GRACE: Duration = Duration::from_secs(8);

/// How often that wait looks at the slot again.
pub const FIRST_CREDENTIAL_POLL: Duration = Duration::from_millis(250);

/// The slot the refresh log reports the stock of. Probing assigns it its
/// credential right after the refresh, which is idempotent for the epoch: the
/// first rule of every client draws it, so the first request of the next
/// session no longer races the mint.
const PROBE_SLOT: usize = 0;

/// A wallet's public key, and the device its manager registers as.
type MintKey = ([u8; 32], Option<DeviceId>);

/// Process-lived registry of one [`PortEntitlementManager`] per wallet and
/// device: an install logged in again after its revocation registers under a
/// new identity, and the revoked manager answers nothing for good.
pub struct EntitlementMint<T> {
    now: NowFn,
    managers: Mutex<HashMap<MintKey, Arc<MintedSlots<T>>>>,
    ban_sink: Option<BanSink>,
    device: Option<InstallDevice>,
    revocation_sink: Option<RevocationSink>,
    runtime: Option<tokio::runtime::Handle>,
    activity: Option<tokio::sync::watch::Receiver<bool>>,
    online_edge: Option<tokio::sync::watch::Receiver<u64>>,
    closed: &'static ClosedAccounts,
}

impl<T: HttpTransport + 'static> EntitlementMint<T> {
    pub fn new(now: NowFn) -> Self {
        Self {
            now,
            managers: Mutex::new(HashMap::new()),
            ban_sink: None,
            device: None,
            revocation_sink: None,
            runtime: None,
            activity: None,
            online_edge: None,
            closed: crate::api_auth::closed_accounts(),
        }
    }

    /// Reads and keeps the closed accounts in `closed` rather than the
    /// process's record: a wallet recorded there builds no client and sends
    /// nothing, and one the API answers `account_closed` is recorded there.
    #[must_use]
    pub fn with_closed_accounts(mut self, closed: &'static ClosedAccounts) -> Self {
        self.closed = closed;
        self
    }

    /// Runs a lost round again as soon as `edge` moves, the client's
    /// offline-to-online edge, rather than at the end of its retry delay. A
    /// desktop daemon's first round runs before the host has a route, and the
    /// first tunnel's forwarded port is refused until a round goes through.
    /// A round that went through or met a ban still waits its interval.
    #[must_use]
    pub fn with_online_edge(mut self, edge: tokio::sync::watch::Receiver<u64>) -> Self {
        self.online_edge = Some(edge);
        self
    }

    /// Reports every refresh failure to `sink`: the entitlement issuer refuses
    /// a banned wallet the way the token issuer does.
    #[must_use]
    pub fn with_ban_sink(mut self, sink: BanSink) -> Self {
        self.ban_sink = Some(sink);
        self
    }

    /// Registers every wallet's manager as `device`:
    /// each refresh registers it, every issue request names it, and the name
    /// the registry answers is kept for the next start.
    #[must_use]
    pub fn with_device(mut self, device: InstallDevice) -> Self {
        self.device = Some(device);
        self
    }

    /// Tells `sink` once when the device was revoked. The mint of that
    /// device stops asking and its slots present nothing from then on.
    #[must_use]
    pub fn with_revocation_sink(mut self, sink: RevocationSink) -> Self {
        self.revocation_sink = Some(sink);
        self
    }

    /// Refreshes only while `activity` reads `true`, and holds each refresh
    /// back while it reads `false`: a client whose account logged out, with
    /// the wallet still loaded, must not keep asking the issuer for it. A
    /// refresh held back runs as soon as `activity` reads `true` again. With
    /// no `activity`, or once its sender is gone, the refresh always runs.
    #[must_use]
    pub fn with_activity(mut self, activity: tokio::sync::watch::Receiver<bool>) -> Self {
        self.activity = Some(activity);
        self
    }

    /// Runs the background refresh on `runtime` rather than on the caller's.
    /// For a caller whose runtime is shorter-lived than the mint: a refresh
    /// spawned on a tunnel's runtime dies with that tunnel, and the manager,
    /// which outlives it, would never be topped up again.
    #[must_use]
    pub fn with_runtime(mut self, runtime: tokio::runtime::Handle) -> Self {
        self.runtime = Some(runtime);
        self
    }

    /// The slot source of `wallet_pubkey`. First sight of a wallet builds its
    /// manager (via `make_client`, which owns the wallet identity, minting
    /// the batches `blinding` derives) and starts its background refresh;
    /// later calls reuse both, so the factory runs at most once per wallet
    /// and process.
    ///
    /// `blinding` is the wallet's [`BlindingKey::port_entitlement`] key, from
    /// the same seed as the client's identity: the issuer serves an account
    /// only the batch it first signed for it.
    ///
    /// A wallet whose account is recorded closed builds no client and sends
    /// nothing: its source never vends, and every rule's request goes bare.
    pub fn slot_source(
        &self,
        wallet_pubkey: [u8; 32],
        blinding: BlindingKey,
        make_client: impl FnOnce() -> WarrenApiClient<T>,
    ) -> SlotSource {
        if self.closed.is_closed(&wallet_pubkey) {
            log::info!("Warren port entitlements: the account moved to another phrase, none asked");
            return Arc::new(|_slot: usize| None);
        }
        self.slots(wallet_pubkey, blinding, make_client)
    }

    /// The entitlement of rule `slot` of `wallet_pubkey`, per
    /// [`Self::slot_source`].
    pub fn rule_credential(
        &self,
        wallet_pubkey: [u8; 32],
        slot: usize,
        blinding: BlindingKey,
        make_client: impl FnOnce() -> WarrenApiClient<T>,
    ) -> RuleCredential {
        RuleCredential::new(self.slot_source(wallet_pubkey, blinding, make_client), slot)
    }

    fn slots(
        &self,
        wallet_pubkey: [u8; 32],
        blinding: BlindingKey,
        make_client: impl FnOnce() -> WarrenApiClient<T>,
    ) -> Arc<MintedSlots<T>> {
        let registration = self.device.as_ref().map(InstallDevice::registration);
        let device_id = registration.as_ref().map(|r| r.device_id);
        let mut managers = self.managers.lock().unwrap_or_else(PoisonError::into_inner);
        managers
            .entry((wallet_pubkey, device_id))
            .or_insert_with(|| {
                let manager = PortEntitlementManager::new(Arc::new(make_client()), blinding);
                let manager = Arc::new(match registration {
                    Some(registration) => manager.with_device(registration),
                    None => manager,
                });
                let shortage = Arc::new(Shortage::default());
                let refresh = refresh_forever(
                    manager.clone(),
                    self.now.clone(),
                    wallet_pubkey,
                    Sinks {
                        ban: self.ban_sink.clone(),
                        revocation: self.revocation_sink.clone(),
                        device: self.device.clone(),
                        device_id,
                        closed: self.closed,
                    },
                    self.activity.clone(),
                    self.online_edge.clone(),
                    Arc::clone(&shortage),
                );
                match &self.runtime {
                    Some(runtime) => {
                        runtime.spawn(refresh);
                    }
                    None => {
                        tokio::spawn(refresh);
                    }
                }
                Arc::new(MintedSlots {
                    manager,
                    now: self.now.clone(),
                    holders: Mutex::new(Holders::default()),
                    shortage,
                })
            })
            .clone()
    }
}

/// Where a refresh round's verdicts go besides the batch.
struct Sinks {
    ban: Option<BanSink>,
    revocation: Option<RevocationSink>,
    /// Keeps the name the registry answers.
    device: Option<InstallDevice>,
    /// The device the manager asks as.
    device_id: Option<DeviceId>,
    /// Where an `account_closed` answer records the wallet.
    closed: &'static ClosedAccounts,
}

/// The first round runs immediately (stock as soon as a wallet is seen), then
/// every [`REFRESH_INTERVAL`] after a round that went through or that the
/// issuer answered with a ban, and from [`FIRST_RETRY`] doubling up to the
/// interval after any other failure. The manager only mints epochs it has not
/// attempted yet, so in steady state a round costs one unsigned directory
/// fetch.
async fn refresh_forever<T: HttpTransport + 'static>(
    manager: Arc<PortEntitlementManager<T>>,
    now: NowFn,
    wallet_pubkey: [u8; 32],
    sinks: Sinks,
    mut activity: Option<tokio::sync::watch::Receiver<bool>>,
    mut online_edge: Option<tokio::sync::watch::Receiver<u64>>,
    shortage: Arc<Shortage>,
) {
    let mut retry = FIRST_RETRY;
    // Whether the batch served elsewhere is already reported: the state lasts
    // at least the whole epoch, and a tick every ten minutes must not repeat
    // it. Reported again once it has cleared and comes back.
    let mut reported_elsewhere = false;
    loop {
        if let Some(activity) = activity.as_mut()
            && !*activity.borrow_and_update()
        {
            log::info!("Warren port-entitlement refresh paused: no account is logged in");
            // A sender gone reads as no gate at all, per `with_activity`.
            let _ = activity.wait_for(|active| *active).await;
            log::info!("Warren port-entitlement refresh resumed");
        }
        let n = now();
        let outcome = manager.refresh_auto(n).await;
        if manager.device_revoked() {
            log::info!(
                "Warren port-entitlement refresh stopped: this device was disconnected from \
                 another device of the account"
            );
            if let (Some(sink), Some(id)) = (&sinks.revocation, sinks.device_id) {
                sink(&wallet_pubkey, id, manager.device_revocation_verified());
            }
            return;
        }
        if let (Some(device), Some(name)) = (&sinks.device, manager.device_name()) {
            device.keep_name(&name);
        }
        if let Err(TokenClientError::Api(error @ ClientError::AccountClosed)) = &outcome {
            // Terminal: no call made as this wallet is accepted again, and
            // the record stops every later client of it before it is built.
            sinks.closed.note(&wallet_pubkey, error);
            log::info!(
                "Warren port-entitlement refresh stopped: the account moved to another phrase"
            );
            return;
        }
        shortage.on_refresh(&outcome);
        let lost = match outcome {
            // Presence only, never the credential: a refresh that answered 200
            // and stocked nothing (the issuer already served this account this
            // epoch, or refused it) is otherwise indistinguishable from one
            // that did, and shows up only as a Map request the exit refuses.
            Ok(()) if manager.issued_to_another_batch(n) => {
                if !std::mem::replace(&mut reported_elsewhere, true) {
                    log::warn!(
                        "Warren port-entitlement refresh: the issuer served this epoch's \
                         entitlements to another batch of the wallet (a device of it on an \
                         older release?); every forward is refused until the epoch ends"
                    );
                }
                false
            }
            Ok(()) => {
                reported_elsewhere = false;
                log::info!(
                    "Warren port-entitlement refresh ok (slot stocked={})",
                    manager.credential_for_slot(PROBE_SLOT, n).is_some()
                );
                false
            }
            // A ban refusal goes to the standing, which blocks the tunnel;
            // anything else is transient, the batch keeps vending what it
            // already holds and the round is retried soon. The error chain carries
            // no credential or seed material.
            Err(TokenClientError::Api(ClientError::ClockSkew { offset_secs })) => {
                log::warn!(
                    "Warren port-entitlement refresh refused for this device's clock \
                     (server minus device: {offset_secs:?} s); keeping existing"
                );
                // The next request is stamped from the refusal's clock.
                true
            }
            Err(e) => {
                if sinks
                    .ban
                    .as_ref()
                    .is_some_and(|sink| sink(&wallet_pubkey, &e))
                {
                    log::warn!("Warren port-entitlement refresh refused: the account is banned");
                    false
                } else {
                    log::warn!("Warren port-entitlement refresh failed (keeping existing): {e}");
                    true
                }
            }
        };
        // A ban is an answer, never retried early; any other loss is.
        if lost {
            let wait = retry;
            retry = (retry * 2).min(REFRESH_INTERVAL);
            sleep_or_online(wait, &mut online_edge).await;
        } else {
            retry = FIRST_RETRY;
            tokio::time::sleep(REFRESH_INTERVAL).await;
        }
    }
}

/// Sleeps `wait`, or less if `edge` moves first. A closed edge, whose sender
/// is gone, only sleeps.
async fn sleep_or_online(wait: Duration, edge: &mut Option<tokio::sync::watch::Receiver<u64>>) {
    let moved = async {
        let moved = match edge.as_mut() {
            Some(rx) => rx.changed().await.is_ok(),
            None => false,
        };
        if !moved {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = tokio::time::sleep(wait) => {}
        () = moved => {}
    }
}

/// Waits for `source` to vend a credential, giving up after `grace`.
///
/// The engine reads the credential once per NAT-PMP cycle, and the first cycle
/// starts milliseconds after the handshake. A mobile tunnel process is often
/// created at connect, so its mint is cold and that first request would go
/// out bare, which the exit refuses. The wait runs off the datapath (the tunnel
/// already carries traffic) and it is bounded: a mint that never lands must
/// delay the mapping, never hang it.
pub async fn await_first_credential(
    source: &CredentialSource,
    grace: Duration,
    poll: Duration,
) -> Option<Vec<u8>> {
    let deadline = tokio::time::Instant::now() + grace;
    loop {
        if let Some(credential) = source() {
            return Some(credential);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(poll).await;
    }
}

/// One live rule's entitlement: what the rule presents on each cycle, whether
/// its last request carried one, and the report of an exit's refusal.
///
/// Dropping it releases the rule's slot in the batch, so a refused rule can
/// move to the entitlement it held, unless another rule took the slot since:
/// the last reference to a rule can go after its successor was built on the
/// same slot (a refresh loop's task is dropped late), and that release would
/// take the successor's entitlement away. Its [`Self::provider`] answers
/// nothing from then on: a refresh loop still winding down must not take the
/// slot back.
pub struct RuleCredential {
    rule: Arc<Rule>,
}

struct Rule {
    source: SlotSource,
    slot: usize,
    /// What the release names, so a rule that took the slot since keeps it.
    claim: u64,
    /// The last credential presented, `None` for a bare request, and whether
    /// the rule is gone. One lock, so a cycle in flight and the release never
    /// interleave.
    state: Mutex<RuleState>,
}

#[derive(Default)]
struct RuleState {
    presented: Option<Vec<u8>>,
    released: bool,
}

impl Rule {
    fn state(&self) -> std::sync::MutexGuard<'_, RuleState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl RuleCredential {
    /// The entitlement a rule holding `slot` presents from `source`.
    #[must_use]
    pub fn new(source: SlotSource, slot: usize) -> Self {
        let claim = source.hold(slot);
        Self {
            rule: Arc::new(Rule {
                source,
                slot,
                claim,
                state: Mutex::new(RuleState::default()),
            }),
        }
    }

    /// What the engine asks once per refresh cycle: the slot's entitlement at
    /// the moment of asking, so an epoch rollover reaches the next renewal.
    #[must_use]
    pub fn provider(&self) -> CredentialSource {
        let rule = Arc::clone(&self.rule);
        Arc::new(move || {
            let mut state = rule.state();
            if state.released {
                return None;
            }
            let credential = rule.source.credential(rule.slot);
            state.presented.clone_from(&credential);
            credential
        })
    }

    /// Whether the last request carried an entitlement, which is what tells
    /// a refused entitlement from a missing one
    /// ([`crate::PortRefusal::of_request`]).
    #[must_use]
    pub fn presented(&self) -> bool {
        self.rule.state().presented.is_some()
    }

    /// The exit refused the rule's last request (NAT-PMP `NotAuthorized`).
    /// When it carried an entitlement, the slot moves to one no other rule
    /// holds, so the next request does not meet the same verdict. Answers
    /// what the refusal means: a refused entitlement, or a missing one, named
    /// after the issuer's clock refusal when that is why the batch is empty.
    pub fn on_refused(&self) -> PortRefusal {
        let presented = self.rule.state().presented.clone();
        match presented {
            Some(credential) => {
                self.rule.source.refused(self.rule.slot, &credential);
                PortRefusal::EntitlementRefused
            }
            None => self
                .rule
                .source
                .shortage()
                .unwrap_or(PortRefusal::NoEntitlement),
        }
    }
}

impl Drop for RuleCredential {
    fn drop(&mut self) {
        let mut state = self.rule.state();
        state.released = true;
        state.presented = None;
        self.rule.source.release(self.rule.slot, self.rule.claim);
    }
}

/// Which slot each live rule holds: the lowest free one, freed with the rule.
///
/// Two live rules never share a slot, or the exit would read them as one
/// port. Reusing a freed slot rather than growing matters because the batch
/// is bounded: slots that only grew would run past it after a few rule
/// changes. A rule rebuilt on the same epoch (a re-bind, a reconnect) gets its
/// old slot back and presents the entitlement of that slot's place, which is
/// the one the exit already spent for it unless the old rule had moved off
/// another device's serial.
#[derive(Clone, Default)]
pub struct RuleSlots {
    taken: Arc<Mutex<BTreeSet<usize>>>,
}

impl RuleSlots {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the lowest free slot, held until the lease drops.
    #[must_use]
    pub fn acquire(&self) -> SlotLease {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = (0..).find(|n| !taken.contains(n)).unwrap_or(usize::MAX);
        taken.insert(slot);
        SlotLease {
            slot,
            taken: Arc::clone(&self.taken),
        }
    }
}

/// A rule's hold on its slot ([`RuleSlots::acquire`]).
#[derive(Debug)]
pub struct SlotLease {
    slot: usize,
    taken: Arc<Mutex<BTreeSet<usize>>>,
}

impl SlotLease {
    #[must_use]
    pub fn slot(&self) -> usize {
        self.slot
    }
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        self.taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.slot);
    }
}

#[cfg(test)]
mod tests;
