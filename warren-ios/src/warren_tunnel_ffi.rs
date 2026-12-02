//! Warren tunnel FFI for iOS (Quinn-based VPN tunnel via warren-tunnel).
//!
//! The C ABI surface (C-repr structs + extern "C" fn signatures) is
//! defined here unconditionally so that `cbindgen` can generate the
//! `warren_rust_runtime.h` declarations consumed by the Swift side
//! (`ios/WarrenRustRuntime/WarrenQuinnAdapter.swift`).
//!
//! The function **bodies** that actually drive a Quinn tunnel are gated
//! behind the `tunnel` Cargo feature. With the feature OFF the FFI
//! returns null / sentinel error codes. With the feature ON the FFI
//! allocates a [`WarrenTunnelHandleImpl`] holding the Tokio runtime,
//! the [`IosTun`] bridge (cf. `warren-tunnel::IosTun`) and the event
//! callback registration. The Quinn connection itself is wired in
//! the packet-tunnel-provider data plane.
//!
//! The handle lifecycle:
//! - `warren_tunnel_start` boxes the impl, returns the raw pointer.
//! - `warren_tunnel_stop` reconstitutes the box via [`Box::from_raw`],
//!   empties the Swift callbacks and shuts the Tokio runtime down, which
//!   drops every task of the session and the references they hold.
//! - All other entry points cast the raw pointer back to `&mut Impl`
//!   without taking ownership.

#[cfg(all(target_os = "ios", feature = "tunnel"))]
use std::ffi::CStr;
use std::ffi::c_void;
use std::os::raw::{c_char, c_int};

/// Opaque handle representing an active Warren tunnel. Created by
/// [`warren_tunnel_start`] ; destroyed by [`warren_tunnel_stop`].
/// The Swift side treats this as an `OpaquePointer`.
#[repr(C)]
pub struct WarrenTunnelHandle {
    _private: [u8; 0],
}

/// Parameters passed from Swift to start a Warren tunnel. Mirrors the
/// public surface of `warren_tunnel::WarrenTunnelParameters`.
///
/// String fields are null-terminated UTF-8 ; the Swift side allocates
/// and retains them for the duration of the `warren_tunnel_start`
/// call (Rust only borrows during marshalling).
#[repr(C)]
pub struct WarrenTunnelParametersC {
    /// 32-byte Ed25519 public key of the exit relay.
    pub exit_pubkey: [u8; 32],
    /// Null-terminated UTF-8 "IP:port" of the exit relay.
    pub exit_endpoint: *const c_char,
    /// 32-byte wallet seed, as `warren_wallet_seed_from_mnemonic` returns it
    /// (the first 32 bytes of the BIP39 seed). Not an Ed25519 secret: the
    /// tunnel derives the signing key from it with `derive_node_key`, and the
    /// session-token and port-entitlement blinding keys with
    /// `BlindingKey::session` and `BlindingKey::port_entitlement`, as desktop
    /// and Android do.
    pub wallet_signing_seed: [u8; 32],
    /// Optional multi-hop entry relay. Superseded by directory-driven
    /// selection (the entry relay is chosen from `multihop_directory_json`),
    /// so this field is no longer consumed.
    pub multi_hop_relay: *const WarrenRelayConfigC,
    /// Optional DAITA defensive shaping spec. Null when DAITA OFF.
    pub daita_spec: *const WarrenDaitaSpecC,
    /// 1 enables NAT-PMP port forwarding through the tunnel ; 0 disables.
    pub nat_pmp_enabled: u8,
    /// Preferred external (public) port, or 0 to let the exit pick one.
    /// A pin is honour-or-error: the exit refuses rather than silently
    /// granting a different port, so a conflict is visible and the user can
    /// act on it. 0 carries the last granted port over instead, so the public
    /// port follows the client across an exit change.
    pub nat_pmp_external_port: u16,
    /// 1 requests a TCP mapping, 0 a UDP one. The transport scopes the
    /// carried-over port: re-suggesting a UDP-granted port for TCP would
    /// collide with the client's own still-running lease.
    pub nat_pmp_is_tcp: u8,
    /// Requested mapping lifetime in seconds, or 0 for the default hour. The
    /// client renews at half of what the exit actually granted, which may be
    /// less than this.
    pub nat_pmp_lifetime_secs: u32,
    /// Pointer to an array of null-terminated UTF-8 CIDRs to bypass
    /// (see `--bypass-cidr`). Length given by `bypass_cidrs_count`.
    pub bypass_cidrs: *const *const c_char,
    /// Number of entries in `bypass_cidrs`.
    pub bypass_cidrs_count: u32,
    /// Signed multi-hop directory JSON, fetched by Swift over URLSession
    /// from `GET {api}/v2/multihop/directory` (or the frozen `/v1` route on an
    /// older backend). Required: the production fleet
    /// is multi-hop only, so the tunnel always rides the multi-hop wire
    /// protocol, a 2-hop circuit when `multihop_two_hop` is 1, otherwise a
    /// 1-hop circuit collapsed onto one node. The JSON is verified Rust-side
    /// against the baked root pin before use. A null directory is a malformed
    /// config and the tunnel fails to start.
    pub multihop_directory_json: *const c_char,
    /// 1 selects a 2-hop circuit (entry != exit, country diverse); 0 a
    /// 1-hop circuit. Ignored when `multihop_directory_json` is null.
    pub multihop_two_hop: u8,
    /// Optional ISO 3166-1 alpha-2 entry-country hint (null / empty = any).
    pub multihop_entry_country: *const c_char,
    /// Optional ISO 3166-1 alpha-2 exit-country hint (null / empty = any).
    pub multihop_exit_country: *const c_char,
    /// Optional path to the App Group file that persists the multi-hop
    /// directory anti-rollback high-water mark (highest trusted
    /// `generation`). Read before verification to reject a stale directory,
    /// raised after a successful selection. Null disables persistence (the
    /// gate then only protects within a single connect). Ignored when
    /// `multihop_directory_json` is null.
    pub multihop_generation_state_path: *const c_char,
    /// Optional path to the App Group file that persists the exit-pubkey
    /// trust-on-first-use (TOFU) pin table. When non-null, the selected
    /// exit's Ed25519 pubkey is checked against the pin for its `exit_id`
    /// before connecting: a mismatch fails the connection closed and is
    /// surfaced via `warren_tunnel_take_pin_mismatch` for the user to trust
    /// or reject. Null disables pinning.
    pub pin_store_path: *const c_char,
    /// 1 requires the post-quantum seal (the quantum-resistant tunnel
    /// setting): an exit whose signed descriptor offers no ML-KEM key fails
    /// the dial instead of sealing classically. 0 prefers it when offered.
    pub require_post_quantum: u8,
}

/// Multi-hop entry relay configuration.
#[repr(C)]
pub struct WarrenRelayConfigC {
    /// 32-byte Ed25519 public key of the entry relay.
    pub pubkey: [u8; 32],
    /// Null-terminated UTF-8 "IP:port" of the entry relay.
    pub endpoint: *const c_char,
    /// Null-terminated UTF-8 ISO 3166-1 alpha-2 country code.
    pub country_code: *const c_char,
}

/// DAITA defensive shaping spec.
#[repr(C)]
pub struct WarrenDaitaSpecC {
    /// 32-byte Maybenot machine seed.
    pub machine_seed: [u8; 32],
    /// Padding budget in packets/sec.
    pub padding_pps: u32,
}

/// Tunnel state enum surfaced via `warren_tunnel_status`. Variants
/// other than `Disconnected` are constructed by the warren-tunnel
/// dispatcher, which only compiles on the iOS target with the `tunnel`
/// feature, and by the host tests. Off those paths the enum has no
/// constructor, hence the `cfg_attr(expect)` suppression scoped to
/// `not(ios && tunnel || test)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(all(target_os = "ios", feature = "tunnel"), test)),
    expect(
        dead_code,
        reason = "FFI surface ; only constructed on the iOS tunnel path"
    )
)]
pub enum WarrenTunnelStateC {
    Disconnected = 0,
    Connecting = 1,
    Connected = 2,
    Reconnecting = 3,
    Failed = 4,
    /// The exit definitively refused the session on policy grounds: the
    /// client's key is not on its allowlist, or it refused without saying
    /// more. Distinct from `Disconnected`, which is what this used to be
    /// reported as: a refusal ended the session with no reason at all, so the
    /// app could only say "disconnected" while the desktop daemon names the
    /// lapsed subscription and Android offers to renew.
    Unauthorized = 5,
    /// The wallet is banned: learned from the token
    /// issuer's refusal before any dial, or from the exit's CRL rejection.
    /// Terminal like `Unauthorized`, and the event says why and until when.
    Banned = 6,
    /// The account already uses its maximum number of simultaneous devices:
    /// the exit refused every session token of the wallet as held by its
    /// other devices, or refused another wallet-signed session past the cap.
    /// Terminal until one of them disconnects.
    DeviceLimit = 7,
    /// The exit refused every session token without saying why, as an exit
    /// that predates the typed token refusal does for a token another device
    /// holds and for one that does not verify alike. Terminal like
    /// `Unauthorized`: the app reads it as the device limit when it knows the
    /// subscription is active, and as an expiry otherwise.
    TokensRefused = 8,
    /// This device was revoked from another device of the account:
    /// its token and entitlement refreshes stopped and
    /// its device identity is forgotten. Terminal; the app shows its revoked
    /// screen.
    DeviceRevoked = 9,
    /// The tokens-only session found no token the exit admits, for another
    /// reason than every token being in use elsewhere (that one is
    /// `DeviceLimit`): the store is empty for the epoch, or the exit refused
    /// every token. The screens offer the account's devices on it.
    NoSessionToken = 10,
    /// Two different exits refused this device's time on the dated session
    /// setup: the device clock is wrong and a redial meets the same refusal.
    /// Terminal; the app asks for automatic date and time.
    ClockSkew = 11,
    /// The API refused this device as revoked, but the account wallet did not
    /// sign that revocation: the session ended and the identity stays.
    /// Terminal; the app keeps the wallet and says so.
    DeviceRevocationUnconfirmed = 12,
}

/// Tunnel status snapshot.
#[repr(C)]
pub struct WarrenTunnelStatusC {
    pub state: WarrenTunnelStateC,
    pub bytes_in: u64,
    pub bytes_out: u64,
    /// Seconds since the current connection was established. 0 when
    /// `state != Connected`.
    pub connected_duration_seconds: u64,
    /// Cumulative failover count this session.
    pub failover_count: u32,
}

/// Event tag for the variant union below. Variants are constructed by
/// the warren-tunnel dispatcher once the Quinn connection task is
/// wired.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    dead_code,
    reason = "FFI surface ; Failover + NatPmp* variants wired in a follow-up"
)]
#[expect(
    clippy::enum_variant_names,
    reason = "The `Event` prefix is required: C does not scope enum names, so unprefixed variants would collide with WarrenTunnelStateC across the FFI boundary."
)]
pub enum WarrenTunnelEventTagC {
    // Prefix `Event` to disambiguate from `WarrenTunnelStateC`
    // enumerators (C doesn't scope enum names - `Connected` would
    // collide otherwise). Swift bridges via the imported C constants.
    EventConnected = 0,
    EventDisconnected = 1,
    EventReconnecting = 2,
    EventFailover = 3,
    EventNatPmpMapped = 4,
    EventNatPmpRenewed = 5,
    EventNatPmpFailed = 6,
    /// Fired once, on the very first connection attempt of a tunnel
    /// session (before any successful `Connected` event). Subsequent
    /// attempts after a connection drop fire `EventReconnecting`
    /// instead. Swift uses this to distinguish "tunnel starting" from
    /// "tunnel recovering".
    EventConnecting = 7,
    /// Terminal counterpart of `Unauthorized`: fired instead of
    /// `EventDisconnected` when the session ended in a policy refusal.
    EventUnauthorized = 8,
    /// The exit is refusing new allocations for a while. Carries the window
    /// in `data_nat_pmp_retry_after_seconds`, so the screen can say when the
    /// controls come back instead of leaving them inert with no reason.
    EventNatPmpRateLimited = 9,
    /// Terminal counterpart of `Banned`. Carries the auth-failed reason,
    /// opening on its `[BANNED*]` token, in `data_ban_reason`, and the lapse
    /// in `data_ban_lapses_at_unix_secs` (`0` when unknown).
    EventBanned = 10,
    /// The exit refused the mapping as not authorized and the tunnel asks
    /// again on its own after `data_nat_pmp_retry_after_seconds`.
    /// `data_nat_pmp_failure_reason` is `no_entitlement`,
    /// `entitlement_refused` or `clock_skew`, the last with the offset in
    /// `data_nat_pmp_clock_offset_seconds` when the refusal said.
    EventNatPmpRefused = 11,
    /// Terminal counterpart of `DeviceLimit`: fired instead of
    /// `EventDisconnected` when the session ended on the device limit.
    EventDeviceLimit = 12,
    /// Terminal counterpart of `TokensRefused`.
    EventTokensRefused = 13,
    /// Terminal counterpart of `DeviceRevoked`.
    EventDeviceRevoked = 14,
    /// Terminal counterpart of `NoSessionToken`.
    EventNoSessionToken = 15,
    /// Terminal counterpart of `ClockSkew`.
    EventClockSkew = 16,
    /// Terminal counterpart of `DeviceRevocationUnconfirmed`.
    EventDeviceRevocationUnconfirmed = 17,
    /// The signed exit list withdraws every usable exit, in the pinned
    /// location and outside it: the session dials nothing and is selected
    /// again once a list read serves an exit. Not terminal.
    EventEveryExitWithdrawn = 18,
}

/// Tagged-union event payload.
/// The Swift side reads `tag` first then accesses the matching
/// `data_*` field (e.g. `data_failover_country_code` when tag ==
/// `Failover`). cbindgen emits this as a C struct with a discriminator.
#[repr(C)]
pub struct WarrenTunnelEventC {
    pub tag: WarrenTunnelEventTagC,
    /// Failover : null-terminated UTF-8 country code of new exit.
    pub data_failover_country_code: *const c_char,
    /// NatPmp* : forwarded port (external).
    pub data_nat_pmp_external_port: u16,
    /// NatPmpMapped : internal port + lifetime.
    pub data_nat_pmp_internal_port: u16,
    pub data_nat_pmp_lifetime_seconds: u32,
    /// NatPmpFailed : null-terminated UTF-8 reason.
    pub data_nat_pmp_failure_reason: *const c_char,
    /// NatPmpRateLimited : seconds until the exit accepts an allocation
    /// again. NatPmpRefused : seconds until the tunnel asks again. Zero for
    /// every other event.
    pub data_nat_pmp_retry_after_seconds: u32,
    /// Banned : null-terminated UTF-8 auth-failed reason, opening on its
    /// `[BANNED*]` token.
    pub data_ban_reason: *const c_char,
    /// Banned : when the ban lapses, Unix seconds; `0` when unknown.
    pub data_ban_lapses_at_unix_secs: u64,
    /// NatPmpRefused with `clock_skew` : whether the refusal said how far
    /// off the device's clock is. `false` for every other event.
    pub data_nat_pmp_clock_offset_known: bool,
    /// The servers' clock minus the device's, in seconds (positive when the
    /// device is behind), read when `data_nat_pmp_clock_offset_known`.
    pub data_nat_pmp_clock_offset_seconds: i64,
}

/// Event callback signature. Called from a Tokio task on the
/// warren-tunnel runtime ; the Swift side must marshal back to the
/// MainActor if the callback updates UI state.
///
/// `event` pointer is owned by Rust for the duration of the callback
/// only ; Swift must copy any UTF-8 strings before returning.
pub type WarrenTunnelEventCallback =
    unsafe extern "C" fn(event: *const WarrenTunnelEventC, context: *mut c_void);

/// Outbound packet callback signature. Called from a Tokio task that
/// drains [`warrenguard_transport::IosTun`] after each `PacketDevice::send` from
/// the downlink pump. The Swift side bridges to
/// `NEPacketTunnelFlow.writePackets(_:withProtocols:)`.
///
/// `data` + `len` are owned by Rust for the duration of the call ;
/// Swift must copy before returning. `context` is the opaque pointer
/// passed at registration time.
pub type WarrenTunnelOutboundCallback =
    unsafe extern "C" fn(data: *const u8, len: usize, context: *mut c_void);

/// Exit-allocated IPv4 surfaced to Swift after the multi-hop circuit's
/// setup-stream returns an `IpAssign` control message. Swift re-applies
/// `NEPacketTunnelNetworkSettings` with this address so the TUN's source
/// IP matches what the exit expects, otherwise return traffic is dropped
/// (the iOS analog of the daemon's `RealTun::reassign_ipv4`).
///
/// IPv4-only: the iOS multi-hop path keeps native IPv6 blackholed
/// (`wants_ipv6 = false`), so no v6 assignment is requested or surfaced.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarrenTunnelIpAssignC {
    /// Exit-allocated IPv4 address (network byte order, i.e. octets a.b.c.d).
    pub ipv4: [u8; 4],
    /// Subnet prefix length for the allocated address.
    pub prefix_len: u8,
    /// Exit-side gateway IPv4 (the exit TUN host).
    pub gateway_ipv4: [u8; 4],
}

/// Exit-allocated IP callback signature. Called from a Tokio task on the
/// warren-tunnel runtime when the multi-hop circuit reports a fresh
/// `IpAssign`. The Swift side re-applies the tunnel network settings.
///
/// `assign` is owned by Rust for the duration of the call; Swift must
/// copy the fields before returning.
pub type WarrenTunnelIpAssignCallback =
    unsafe extern "C" fn(assign: *const WarrenTunnelIpAssignC, context: *mut c_void);

// ---- Return codes shared by all tunnel FFI fns ----

const RC_OK: c_int = 0;
const RC_INVALID_INPUT: c_int = -1;
/// The body panicked; nothing it would have done can be relied on.
const RC_INTERNAL_ERROR: c_int = -2;
// RC_NOT_CONNECTED is used only on the `tunnel` feature path ; on the
// `not(tunnel)` path it is dead code (the FFI returns the disabled
// sentinel instead). `cfg_attr(...expect(dead_code))` triggers the
// expectation exactly on the path where the lint fires, leaving the
// `tunnel` path free of suppression noise.
#[cfg_attr(
    not(all(target_os = "ios", feature = "tunnel")),
    expect(dead_code, reason = "feature-conditional")
)]
const RC_NOT_CONNECTED: c_int = -3;
// RC_TUNNEL_FEATURE_DISABLED is the mirror of RC_NOT_CONNECTED for the
// `not(tunnel)` path ; on the `tunnel` path it is dead code.
#[cfg_attr(
    all(target_os = "ios", feature = "tunnel"),
    expect(dead_code, reason = "feature-conditional")
)]
const RC_TUNNEL_FEATURE_DISABLED: c_int = -10;

// ---- Path-change fan-in from Swift (migration watchdog) ----

/// Sender half of the route-event channel the migration watchdog consumes.
/// Installed when a tunnel session starts, dropped at teardown.
///
/// Global rather than handle-scoped because the Swift path observer
/// (`PacketTunnelPathObserver`) watches `NWPathMonitor` for the whole
/// extension and holds no tunnel handle; a packet-tunnel extension runs
/// exactly one tunnel at a time, so there is never a second watchdog to
/// disambiguate.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
static PATH_CHANGE_TX: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedSender<()>>> =
    std::sync::Mutex::new(None);

/// Install a fresh path-change channel and hand back the receiver the
/// watchdog consumes. Replaces any previous sender, so a watchdog left over
/// from a torn-down session stops being fed and sees its source close.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
fn install_path_change_channel() -> tokio::sync::mpsc::UnboundedReceiver<()> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    if let Ok(mut slot) = PATH_CHANGE_TX.lock() {
        *slot = Some(tx);
    }
    rx
}

/// Drop the sender so the watchdog's event source reports closed, which is the
/// engine's documented teardown exit for `run_watchdog`.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
fn clear_path_change_channel() {
    if let Ok(mut slot) = PATH_CHANGE_TX.lock() {
        *slot = None;
    }
}

/// Wake the watchdog on a Swift-reported path change. Unbounded and lossless:
/// a handover emits several `NWPathMonitor` updates and the engine coalesces
/// the burst into one verification cycle.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
fn notify_path_change() {
    let Ok(slot) = PATH_CHANGE_TX.lock() else {
        return;
    };
    if let Some(tx) = slot.as_ref() {
        let _ = tx.send(());
    }
}

/// Resolve on the next path change; `false` once the channel closed.
///
/// Cancel-safe, which `MigrationIo::next_route_event` requires: the burst
/// coalescer and the park both drop a pending call and issue a fresh one, and
/// `UnboundedReceiver::recv` is itself cancel-safe, so no event is consumed by
/// a dropped future.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
async fn next_path_change(rx: &mut tokio::sync::mpsc::UnboundedReceiver<()>) -> bool {
    rx.recv().await.is_some()
}

/// One edge of the multi-hop session-watch loop.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
enum WatchTransition {
    /// A session became live. `first` is true only for the very first
    /// connection of this tunnel, so the anti-rollback high-water mark is
    /// raised exactly once.
    Connected { first: bool },
    /// A previously live session dropped; a redial is in flight.
    Reconnecting,
    /// No edge to report (steady state, whether connected or down).
    Idle,
}

/// Pure edge-detector for the session-watch loop, extracted so the event
/// ordering is unit-testable without a live supervisor. A reconnection (drop
/// then re-establish) MUST re-emit `Connected`: gating every `Connected` on
/// `connected_before` leaves the UI stuck at Reconnecting after any handover.
/// What the client does about the verdict a finished session ended on.
///
/// A local mirror rather than the engine's `RejectionReason` directly: that
/// type arrives with the `tunnel` feature, which is off for the host test
/// build, and this decision is worth testing on the host. The conversion below
/// is an exhaustive match, so a new rejection reason in the engine makes this
/// file fail to compile rather than fall into a default.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
#[derive(Clone, Copy)]
enum TerminalVerdict {
    /// The exit said this account may not use it, which on this client means
    /// the subscription has lapsed.
    Unauthorized,
    /// The wallet is banned: learned from an issuer, the standing, or the
    /// exit's CRL rejection.
    Banned,
    /// The account already uses its maximum number of devices.
    DeviceLimit,
    /// Every session token was refused without a reason.
    TokensRefused,
    /// The registry revoked this device.
    DeviceRevoked,
    /// No session token the exit admits, for another reason than the device
    /// limit.
    NoSessionToken,
    /// Two different exits refused this device's time.
    ClockSkew,
    /// The API refused this device as revoked without the wallet's signature.
    DeviceRevocationUnconfirmed,
    /// Everything else: the user disconnected, the tunnel was torn down, or
    /// the refusal was one iOS has nowhere to explain yet.
    Ordinary,
}

#[cfg(any(test, feature = "tunnel"))]
impl From<Option<warrenguard_multihop::RejectionReason>> for TerminalVerdict {
    fn from(reason: Option<warrenguard_multihop::RejectionReason>) -> Self {
        use warrenguard_multihop::RejectionReason;
        match reason {
            // The same pair the desktop daemon maps to `[EXPIRED_ACCOUNT]`
            // (`talpid-warren-tunnel`'s `reject_error`).
            Some(RejectionReason::NotAllowlisted | RejectionReason::PolicyRefused) => {
                Self::Unauthorized
            }
            Some(RejectionReason::Banned(_)) => Self::Banned,
            // An exhausted address pool is a refusal too, but an expiry prompt
            // is the wrong thing to say about it, so it stays ordinary until
            // iOS has somewhere to say it.
            // A replayed setup and a clock one exit refused end the attempt
            // only: the next dial sends a fresh, freshly dated setup.
            Some(
                RejectionReason::IpExhausted
                | RejectionReason::SetupReplayed
                | RejectionReason::ClockSkew,
            )
            | None => Self::Ordinary,
            // The account already uses its maximum number of devices, which
            // the expiry prompt would misname. The engine ends a token walk
            // with `DeviceLimit` once every token was refused as in use; a
            // lone `SerialInUse` means the same thing.
            Some(RejectionReason::DeviceLimit | RejectionReason::SerialInUse) => Self::DeviceLimit,
            // No exit said why: the app decides from what it knows of the
            // subscription.
            Some(RejectionReason::TokensRefusedWithoutReason) => Self::TokensRefused,
        }
    }
}

/// The clock refusals of every session this process starts: one exit
/// refusing the time may be that exit's clock, two different exits mean the
/// device's.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
static CLOCK_SKEW_TALLY: std::sync::LazyLock<
    std::sync::Mutex<warrenguard_multihop::ClockSkewTally>,
> = std::sync::LazyLock::new(Default::default);

/// The verdict a session refused with `reason` by `exit` ends on, with the
/// clock rule applied through `tally`: [`TerminalVerdict::ClockSkew`] once a
/// second, different exit refused this device's time, the refusal's own
/// verdict otherwise.
#[cfg(any(test, feature = "tunnel"))]
fn refusal_verdict(
    tally: &mut warrenguard_multihop::ClockSkewTally,
    reason: Option<warrenguard_multihop::RejectionReason>,
    exit: warrenguard_multihop::ExitId,
) -> TerminalVerdict {
    if reason == Some(warrenguard_multihop::RejectionReason::ClockSkew)
        && tally.record(exit).is_fatal()
    {
        return TerminalVerdict::ClockSkew;
    }
    reason.into()
}

/// The verdict of a session the registry ended on a revocation: the revoked
/// view, which leads to forgetting the wallet, only when the account wallet
/// signed the revocation for this device.
#[cfg(any(test, feature = "tunnel"))]
fn revocation_verdict(verified: bool) -> TerminalVerdict {
    if verified {
        TerminalVerdict::DeviceRevoked
    } else {
        TerminalVerdict::DeviceRevocationUnconfirmed
    }
}

/// How long a session whose watch closed waits for the supervisor's own
/// verdict. The supervisor drops that watch as it returns, so its error
/// follows the closure by a scheduling round, never by a dial.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
const SUPERVISOR_VERDICT_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// The verdict the supervisor's own stop calls for, `None` for a stop the
/// exit's refusal (or its absence) already describes. A tokens-only session
/// whose every token the exit said is in use elsewhere is the device limit;
/// one that found no token for any other reason is
/// [`TerminalVerdict::NoSessionToken`].
#[cfg(feature = "tunnel")]
fn supervisor_stop_verdict(
    error: &warrenguard_transport::multihop::MultiHopError,
) -> Option<TerminalVerdict> {
    use warrenguard_transport::multihop::{MultiHopError, NoSessionTokenCause};
    match error {
        MultiHopError::NoSessionToken(NoSessionTokenCause::AllInUse) => {
            Some(TerminalVerdict::DeviceLimit)
        }
        MultiHopError::NoSessionToken(_) => Some(TerminalVerdict::NoSessionToken),
        _ => None,
    }
}

/// The state and event a finished session ends on.
///
/// Held as a pure function next to [`watch_transition`] for the same reason:
/// the decision is unit-testable without a live supervisor. A policy refusal
/// used to end as a plain `Disconnected`, so the app could only report that the
/// tunnel went down, with no reason for it.
fn terminal_for(verdict: TerminalVerdict) -> (WarrenTunnelStateC, WarrenTunnelEventTagC) {
    match verdict {
        TerminalVerdict::Unauthorized => (
            WarrenTunnelStateC::Unauthorized,
            WarrenTunnelEventTagC::EventUnauthorized,
        ),
        TerminalVerdict::Banned => (
            WarrenTunnelStateC::Banned,
            WarrenTunnelEventTagC::EventBanned,
        ),
        TerminalVerdict::DeviceLimit => (
            WarrenTunnelStateC::DeviceLimit,
            WarrenTunnelEventTagC::EventDeviceLimit,
        ),
        TerminalVerdict::TokensRefused => (
            WarrenTunnelStateC::TokensRefused,
            WarrenTunnelEventTagC::EventTokensRefused,
        ),
        TerminalVerdict::DeviceRevoked => (
            WarrenTunnelStateC::DeviceRevoked,
            WarrenTunnelEventTagC::EventDeviceRevoked,
        ),
        TerminalVerdict::NoSessionToken => (
            WarrenTunnelStateC::NoSessionToken,
            WarrenTunnelEventTagC::EventNoSessionToken,
        ),
        TerminalVerdict::ClockSkew => (
            WarrenTunnelStateC::ClockSkew,
            WarrenTunnelEventTagC::EventClockSkew,
        ),
        TerminalVerdict::DeviceRevocationUnconfirmed => (
            WarrenTunnelStateC::DeviceRevocationUnconfirmed,
            WarrenTunnelEventTagC::EventDeviceRevocationUnconfirmed,
        ),
        TerminalVerdict::Ordinary => (
            WarrenTunnelStateC::Disconnected,
            WarrenTunnelEventTagC::EventDisconnected,
        ),
    }
}

fn watch_transition(
    has_session: bool,
    was_connected: bool,
    connected_before: bool,
) -> WatchTransition {
    match (has_session, was_connected) {
        (true, false) => WatchTransition::Connected {
            first: !connected_before,
        },
        (false, true) => WatchTransition::Reconnecting,
        _ => WatchTransition::Idle,
    }
}

/// Whether a watch-loop edge counts toward the auto-recovery counter
/// (`failover_count`). Only a cold redial that lands counts: the very first
/// connect of a handle is a user start (or relay change, which rebuilds the
/// handle), and same-exit manual reconnects ride the make-before-break
/// overlap which produces no watch edge at all. Mirrors the desktop
/// `warren_status::auto_recovery_step` rule: count automation, never user
/// actions.
fn counts_as_auto_recovery(transition: &WatchTransition) -> bool {
    matches!(transition, WatchTransition::Connected { first: false })
}

/// Whether the multi-hop iOS datapath arms the ADR-0006 idle-cover emitter.
///
/// Mirrors the desktop daemon's `idle_cover_effective`: idle cover and DAITA are
/// mutually exclusive covers (DAITA carries its own padding substrate), so cover
/// is armed only when the `WARREN_IDLE_COVER` knob is on AND DAITA is not
/// requested. The iOS multi-hop path never negotiates DAITA, but the coupling
/// stays explicit so a future DAITA-on-multihop change cannot arm both covers at
/// once and double the shaping. The returned bool is the single value that drives
/// BOTH the supervisor dial config (keep-alive PING off) and whether the cover
/// emitter task is spawned; they MUST flip together or a keep-alive-off dial with
/// no emitter would leave only the 25s idle timeout for liveness.
#[must_use]
fn idle_cover_active(idle_cover_knob: bool, daita_requested: bool) -> bool {
    idle_cover_knob && !daita_requested
}

#[cfg(test)]
mod watch_transition_tests {
    use super::{WatchTransition, counts_as_auto_recovery, idle_cover_active, watch_transition};

    #[test]
    fn idle_cover_is_armed_only_when_knob_on_and_daita_off() {
        assert!(
            idle_cover_active(true, false),
            "knob on + DAITA off is the default iOS multi-hop posture: cover armed"
        );
        assert!(
            !idle_cover_active(true, true),
            "DAITA supersedes idle cover: the two covers are mutually exclusive"
        );
        assert!(
            !idle_cover_active(false, false),
            "knob off disables idle cover even without DAITA"
        );
        assert!(!idle_cover_active(false, true));
    }

    #[test]
    fn first_connection_is_flagged_first() {
        assert_eq!(
            watch_transition(true, false, false),
            WatchTransition::Connected { first: true }
        );
    }

    #[test]
    fn reconnection_re_emits_connected_but_not_first() {
        assert_eq!(
            watch_transition(false, true, true),
            WatchTransition::Reconnecting
        );
        assert_eq!(
            watch_transition(true, false, true),
            WatchTransition::Connected { first: false }
        );
    }

    #[test]
    fn steady_states_emit_nothing() {
        assert_eq!(watch_transition(true, true, true), WatchTransition::Idle);
        assert_eq!(watch_transition(false, false, true), WatchTransition::Idle);
    }

    #[test]
    fn only_a_landed_cold_redial_counts_as_auto_recovery() {
        assert!(
            counts_as_auto_recovery(&WatchTransition::Connected { first: false }),
            "a reconnect that lands is an automatic recovery"
        );
        assert!(
            !counts_as_auto_recovery(&WatchTransition::Connected { first: true }),
            "the first connect of a handle is a user start, never a recovery"
        );
        assert!(!counts_as_auto_recovery(&WatchTransition::Reconnecting));
        assert!(!counts_as_auto_recovery(&WatchTransition::Idle));
    }
}

// ---- Handle implementation (feature-gated) ----

#[cfg(all(target_os = "ios", feature = "tunnel"))]
mod handle_impl {
    //! Real handle implementation when the `tunnel` feature is on.
    //!
    //! Owns the Tokio runtime + [`warrenguard_transport::IosTun`] bridge +
    //! callback registration. The Quinn connection task is spawned
    //! lazily in [`WarrenTunnelHandleImpl::run`].

    use super::{
        WarrenTunnelEventCallback, WarrenTunnelIpAssignCallback, WarrenTunnelOutboundCallback,
        WarrenTunnelStateC,
    };
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::runtime::Runtime;
    use warrenguard_transport::IosTun;
    use warrenguard_transport::supervisor::SupervisorHandle;

    /// How long stop waits for the session's blocking work to end.
    const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

    /// Pointer + opaque context pair tracked as a single unit. Both
    /// fields move together so the borrow checker enforces atomic
    /// replace via [`Mutex<Option<CallbackEntry<F>>>`].
    pub struct CallbackEntry<F> {
        pub callback: F,
        pub context: *mut c_void,
    }

    // SAFETY: `F` must itself be `Send`/`Sync` (bounds enforced below).
    // The opaque `context` pointer is provided by the Swift side and
    // is treated as a black-box value: we never deref it from Rust; we
    // only pass it back as-is to the Swift callback. Swift is
    // responsible for the pointer's lifetime and thread-safety. All
    // concrete instantiations of `CallbackEntry` use `extern "C" fn`
    // types, which are inherently `Send + Sync`, so the bounds are
    // trivially satisfied at every call site.
    // The [`Send`]/[`Sync`] markers are required so the entry can live
    // inside a [`Mutex`] shared across Tokio tasks.
    unsafe impl<F: Send> Send for CallbackEntry<F> {}
    // SAFETY: as for `Send` above; shared access only ever copies the
    // pointer out, and every call through it holds the slot's mutex.
    unsafe impl<F: Send + Sync> Sync for CallbackEntry<F> {}

    /// State owned by a single Warren tunnel handle.
    ///
    /// The struct is held behind a [`Box`] ; the raw pointer is what
    /// [`super::warren_tunnel_start`] returns to Swift. All access
    /// (read or write) goes through the safe helpers below.
    pub struct WarrenTunnelHandleImpl {
        /// Spawns onto this session's runtime.
        pub runtime: tokio::runtime::Handle,
        /// The runtime itself. It stays out of reach of the tasks it runs,
        /// which hold the handle: [`Self::shut_down`] takes it and shuts it
        /// down, which drops every task and with them their references to
        /// the handle. Left to the handle's own drop, it would never run,
        /// since those references keep the handle alive.
        owned_runtime: Mutex<Option<Runtime>>,
        /// Swift-side bridge to `NEPacketTunnelFlow`. The downlink
        /// pump (uplink in iOS terminology) calls
        /// `PacketDevice::send` ; the outbound dispatcher task drains
        /// `IosTun::next_outbound` and invokes
        /// [`Self::outbound_callback`].
        pub tun: IosTun,
        /// Registered event callback (connected / disconnected /
        /// failover / NatPmp*). Optional ; cleared by passing `None`
        /// to the setter.
        pub event_callback: Mutex<Option<CallbackEntry<WarrenTunnelEventCallback>>>,
        /// Registered outbound packet callback. Wired by the Swift
        /// side immediately after [`super::warren_tunnel_start`] and
        /// before any inbound packet is injected.
        pub outbound_callback: Mutex<Option<CallbackEntry<WarrenTunnelOutboundCallback>>>,
        /// Registered exit-allocated IP callback. Fired by the multi-hop
        /// reassign task when the circuit reports a fresh `IpAssign`. Optional.
        pub ip_assign_callback: Mutex<Option<CallbackEntry<WarrenTunnelIpAssignCallback>>>,
        /// Atomic counters surfaced through
        /// [`super::warren_tunnel_status`]. Atomics avoid contention
        /// with the pump tasks while keeping the status read O(1).
        pub state: AtomicU8, // stores discriminant of WarrenTunnelStateC
        pub bytes_in: AtomicU64,
        pub bytes_out: AtomicU64,
        pub connected_at_secs: AtomicU64, // 0 until first Connected event
        pub failover_count: AtomicU32,
        /// Set to `true` after the first successful `Connected` event.
        /// Used by the connection task to decide whether to fire
        /// `EventConnecting` (first attempt) or `EventReconnecting`
        /// (subsequent attempts after a drop).
        pub has_connected_once: AtomicBool,
        /// Holds the JSON details of an exit-pubkey TOFU mismatch when the
        /// connect failed closed because the selected exit presented a
        /// pubkey differing from the stored pin. Swift drains it via
        /// `warren_tunnel_take_pin_mismatch` after a failure to decide
        /// whether to show the Trust / Report / Reject alert.
        pub pin_mismatch: Mutex<Option<String>>,
        /// Control handle to the running multi-hop supervisor, installed by
        /// `spawn_multi_hop`. Lets the lifecycle FFI drive a real redial
        /// (`force_reconnect`) and query live session state (`has_session`).
        /// `None` until the multi-hop supervisor is up.
        pub supervisor: Mutex<Option<SupervisorHandle>>,
        /// The migration watchdog task, aborted at teardown so a torn-down
        /// session cannot keep probing. Safe to park here: the task holds only
        /// a `Weak` back-reference, so there is no strong cycle of the kind the
        /// NAT-PMP guard is kept off the struct to avoid.
        pub watchdog: Mutex<Option<tokio::task::JoinHandle<()>>>,
        /// Client entry-RTT store: smoothed RTTs the supervisor measured
        /// toward dialed entries (`on_path_rtt`, fired at session publish,
        /// overlap swap and close), keyed by the entry's Ed25519 pubkey.
        /// Snapshotted by the next circuit selection as the client-measured
        /// half of the shared path-aware pick. Shared (`Arc`) because the
        /// observer closure outlives a single connect; process-lifetime,
        /// no persistence.
        pub entry_rtt: Arc<Mutex<warren_discovery_core::RttCache>>,
        /// The ban this session ends on, set before
        /// the terminal edge so it can say what the suspension is for and
        /// until when.
        pub ban: Mutex<Option<warren_standing::Ban>>,
        /// What the session dials, for judging a newly read exit list
        /// against it. `None` until the first selection.
        pub listed_session: Mutex<Option<crate::warren_multihop_directory::ListedSession>>,
    }

    impl WarrenTunnelHandleImpl {
        /// Allocate a fresh handle backed by a single-threaded Tokio
        /// runtime and an [`IosTun`] bridge.
        ///
        /// Returns an error if Tokio refuses to build the runtime
        /// (file descriptor exhaustion, etc.) ; the caller maps this
        /// to a null pointer back through FFI.
        pub fn new() -> std::io::Result<Self> {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .thread_name("warren-tunnel-ios")
                .build()?;
            Ok(Self {
                runtime: runtime.handle().clone(),
                owned_runtime: Mutex::new(Some(runtime)),
                tun: IosTun::new(),
                event_callback: Mutex::new(None),
                outbound_callback: Mutex::new(None),
                ip_assign_callback: Mutex::new(None),
                state: AtomicU8::new(WarrenTunnelStateC::Disconnected as u8),
                bytes_in: AtomicU64::new(0),
                bytes_out: AtomicU64::new(0),
                connected_at_secs: AtomicU64::new(0),
                failover_count: AtomicU32::new(0),
                has_connected_once: AtomicBool::new(false),
                pin_mismatch: Mutex::new(None),
                supervisor: Mutex::new(None),
                watchdog: Mutex::new(None),
                entry_rtt: Arc::new(Mutex::new(warren_discovery_core::RttCache::new())),
                ban: Mutex::new(None),
                listed_session: Mutex::new(None),
            })
        }

        /// Ends the session: no Swift callback runs once this returns, and
        /// every task of the session is dropped with the runtime.
        ///
        /// The callbacks go first. Each one fires under its slot's lock, so
        /// emptying the slots waits out a callback in flight, and Swift
        /// releases the callback context as soon as stop returns.
        pub fn shut_down(&self) {
            fn clear<T>(slot: &Mutex<Option<T>>) {
                *slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            }
            clear(&self.event_callback);
            clear(&self.outbound_callback);
            clear(&self.ip_assign_callback);
            self.abort_watchdog();
            clear(&self.supervisor);
            let runtime = self
                .owned_runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(runtime) = runtime {
                // Blocking on the shutdown from inside a runtime panics, so a
                // stop reached from a runtime thread lets it finish there.
                if tokio::runtime::Handle::try_current().is_ok() {
                    runtime.shutdown_background();
                } else {
                    runtime.shutdown_timeout(SHUTDOWN_GRACE);
                }
            }
        }

        /// Install the multi-hop supervisor control handle (once, from
        /// `spawn_multi_hop`).
        pub fn set_supervisor(&self, handle: SupervisorHandle) {
            if let Ok(mut slot) = self.supervisor.lock() {
                *slot = Some(handle);
            }
        }

        /// Install the migration watchdog task handle (once, from
        /// `spawn_multi_hop`).
        pub fn set_watchdog(&self, task: tokio::task::JoinHandle<()>) {
            if let Ok(mut slot) = self.watchdog.lock() {
                *slot = Some(task);
            }
        }

        /// Abort the migration watchdog. Called at teardown alongside dropping
        /// the path-change sender: the closed source is the loop's own exit,
        /// the abort also covers a task parked mid-probe.
        pub fn abort_watchdog(&self) {
            if let Ok(mut slot) = self.watchdog.lock()
                && let Some(task) = slot.take()
            {
                task.abort();
            }
        }

        /// Force a fresh-socket redial of the current circuit (TUN, routes and
        /// killswitch untouched). Returns false when there is no supervisor or
        /// no live session to reconnect.
        pub fn force_reconnect(&self) -> bool {
            self.supervisor
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().map(SupervisorHandle::force_reconnect))
                .unwrap_or(false)
        }

        /// Whether the supervisor currently publishes a live session.
        pub fn has_live_session(&self) -> bool {
            self.supervisor
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().map(SupervisorHandle::has_session))
                .unwrap_or(false)
        }

        /// Record a TOFU pin-mismatch JSON payload (drained by Swift via
        /// `warren_tunnel_take_pin_mismatch`). Lock poisoning is treated as
        /// non-fatal: a failed record only loses the (advisory) UI prompt.
        pub fn set_pin_mismatch(&self, json: String) {
            if let Ok(mut slot) = self.pin_mismatch.lock() {
                *slot = Some(json);
            }
        }

        /// Take (and clear) any recorded pin-mismatch payload.
        pub fn take_pin_mismatch(&self) -> Option<String> {
            self.pin_mismatch
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
        }

        /// Spawn the outbound dispatcher task on the handle's runtime.
        /// Drains [`IosTun::next_outbound`] in a loop and invokes the
        /// registered outbound callback for each packet.
        ///
        /// The task exits cleanly when the [`IosTun`] outbound channel
        /// closes (handle drop) or when no callback has been
        /// registered yet (it'll be re-spawned by the registration
        /// FFI on first set).
        pub fn spawn_outbound_dispatcher(self: &Arc<Self>) {
            let me = Arc::clone(self);
            self.runtime.spawn(async move {
                loop {
                    let Some(packet) = me.tun.next_outbound().await else {
                        break;
                    };
                    me.bytes_out
                        .fetch_add(packet.len() as u64, Ordering::Relaxed);
                    // SAFETY: callback + context come from Swift via
                    // `warren_tunnel_set_outbound_callback`. The
                    // pointer is only dereferenced inside the Swift
                    // implementation. We pass the packet as a borrowed
                    // slice owned by Rust for the duration of the
                    // call ; Swift must copy before returning.
                    let cb_entry = me.outbound_callback.lock().ok();
                    let Some(cb_entry) = cb_entry else { continue };
                    if let Some(entry) = cb_entry.as_ref() {
                        // SAFETY: see the comment above; the slot's lock is
                        // held for the whole call, so stop cannot release the
                        // context under it.
                        unsafe {
                            (entry.callback)(packet.as_ptr(), packet.len(), entry.context);
                        }
                    }
                }
            });
        }

        /// Atomically store a new state discriminant.
        pub fn set_state(&self, state: WarrenTunnelStateC) {
            self.state.store(state as u8, Ordering::Relaxed);
        }

        /// Fire a tagged event on the registered callback (if any).
        /// `tag` is the only field populated for `Connected` /
        /// `Disconnected` / `Reconnecting` ; the data fields are
        /// zero-initialized. Failover + NatPmp* variants pass through
        /// [`fire_event_full`] with explicit data.
        pub fn fire_event(&self, tag: super::WarrenTunnelEventTagC) {
            let event = super::WarrenTunnelEventC {
                tag,
                data_failover_country_code: std::ptr::null(),
                data_nat_pmp_external_port: 0,
                data_nat_pmp_internal_port: 0,
                data_nat_pmp_lifetime_seconds: 0,
                data_nat_pmp_failure_reason: std::ptr::null(),
                data_nat_pmp_retry_after_seconds: 0,
                data_ban_reason: std::ptr::null(),
                data_ban_lapses_at_unix_secs: 0,
                data_nat_pmp_clock_offset_known: false,
                data_nat_pmp_clock_offset_seconds: 0,
            };
            let Ok(cb_entry) = self.event_callback.lock() else {
                return;
            };
            let Some(entry) = cb_entry.as_ref() else {
                return;
            };
            // SAFETY: callback + context come from Swift via
            // `warren_tunnel_set_event_callback`. Swift owns the
            // context pointer lifecycle ; we just pass it back. The
            // event pointer is valid for the duration of the call.
            unsafe {
                (entry.callback)(&raw const event, entry.context);
            }
        }

        /// Fire the exit-allocated IP callback (if registered) so Swift
        /// re-applies the tunnel network settings with the new address.
        pub fn fire_ip_assign(
            &self,
            ipv4: std::net::Ipv4Addr,
            prefix_len: u8,
            gateway: std::net::Ipv4Addr,
        ) {
            let assign = super::WarrenTunnelIpAssignC {
                ipv4: ipv4.octets(),
                prefix_len,
                gateway_ipv4: gateway.octets(),
            };
            let Ok(cb_entry) = self.ip_assign_callback.lock() else {
                return;
            };
            let Some(entry) = cb_entry.as_ref() else {
                return;
            };
            // SAFETY: callback + context come from Swift via
            // `warren_tunnel_set_ip_assign_callback`. Swift owns the
            // context pointer lifecycle; we just pass it back. The
            // `assign` pointer is valid for the duration of the call.
            unsafe {
                (entry.callback)(&raw const assign, entry.context);
            }
        }

        /// Fire a NAT-PMP event (Mapped / Renewed / Failed / RateLimited) on the registered
        /// callback, populating the `data_nat_pmp_*` fields that the generic
        /// [`Self::fire_event`] leaves zeroed. The failure-reason C-string
        /// (Failed only) is kept alive for the whole callback invocation.
        /// No-log: `ffi.reason` is the stable failure category only, produced
        /// by the drain; this method never sees a raw error string or any
        /// identity material.
        pub fn fire_natpmp_event(&self, ffi: &crate::warren_natpmp_ffi::NatPmpFfiEvent) {
            // Keep the reason CString in a local so its buffer outlives the
            // callback call (the pointer below borrows into it).
            let reason_c = ffi
                .reason
                .as_deref()
                .and_then(|r| std::ffi::CString::new(r).ok());
            let reason_ptr = reason_c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            let event = super::WarrenTunnelEventC {
                tag: ffi.tag,
                data_failover_country_code: std::ptr::null(),
                data_nat_pmp_external_port: ffi.external_port,
                // The client never owns a specific local port (it requests
                // internal port 0), so the internal port is always 0.
                data_nat_pmp_internal_port: 0,
                data_nat_pmp_lifetime_seconds: ffi.lifetime_secs,
                data_nat_pmp_failure_reason: reason_ptr,
                data_nat_pmp_retry_after_seconds: ffi.retry_after_secs,
                data_ban_reason: std::ptr::null(),
                data_ban_lapses_at_unix_secs: 0,
                data_nat_pmp_clock_offset_known: ffi.clock_offset_secs.is_some(),
                data_nat_pmp_clock_offset_seconds: ffi.clock_offset_secs.unwrap_or(0),
            };
            let Ok(cb_entry) = self.event_callback.lock() else {
                return;
            };
            let Some(entry) = cb_entry.as_ref() else {
                return;
            };
            // SAFETY: callback + context come from Swift via
            // `warren_tunnel_set_event_callback`. Swift owns the context
            // pointer lifecycle; we just pass it back. The event pointer (and
            // the borrowed reason C-string) are valid for the duration of the
            // call; Swift must copy any strings before returning.
            unsafe {
                (entry.callback)(&raw const event, entry.context);
            }
            // `reason_c` drops here, after the callback has returned.
        }

        /// Record the ban this session ends on. The terminal edge reads it.
        pub fn record_ban(&self, ban: warren_standing::Ban) {
            // Poisoning is recovered from: a ban lost to a panic elsewhere
            // would turn a suspension into a plain disconnect.
            *self
                .ban
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ban);
        }

        /// The ban this session ended on, if any.
        pub fn recorded_ban(&self) -> Option<warren_standing::Ban> {
            *self
                .ban
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        /// Fire `EventBanned` with the recorded ban's reason and lapse. The
        /// reason C-string lives for the whole callback, as in
        /// [`Self::fire_natpmp_event`].
        pub fn fire_ban_event(&self) {
            let Some(ban) = self.recorded_ban() else {
                return;
            };
            let Ok(reason_c) = std::ffi::CString::new(ban.auth_failed_reason()) else {
                return;
            };
            let event = super::WarrenTunnelEventC {
                tag: super::WarrenTunnelEventTagC::EventBanned,
                data_failover_country_code: std::ptr::null(),
                data_nat_pmp_external_port: 0,
                data_nat_pmp_internal_port: 0,
                data_nat_pmp_lifetime_seconds: 0,
                data_nat_pmp_failure_reason: std::ptr::null(),
                data_nat_pmp_retry_after_seconds: 0,
                data_ban_reason: reason_c.as_ptr(),
                data_ban_lapses_at_unix_secs: ban.lapses_at_unix_secs.unwrap_or(0),
                data_nat_pmp_clock_offset_known: false,
                data_nat_pmp_clock_offset_seconds: 0,
            };
            let Ok(cb_entry) = self.event_callback.lock() else {
                return;
            };
            let Some(entry) = cb_entry.as_ref() else {
                return;
            };
            // SAFETY: callback + context come from Swift via
            // `warren_tunnel_set_event_callback`. The event pointer and the
            // borrowed reason C-string are valid for the duration of the call;
            // Swift copies the string before returning.
            unsafe {
                (entry.callback)(&raw const event, entry.context);
            }
        }

        /// Snapshot of the current state discriminant.
        pub fn state_snapshot(&self) -> WarrenTunnelStateC {
            match self.state.load(Ordering::Relaxed) {
                0 => WarrenTunnelStateC::Disconnected,
                1 => WarrenTunnelStateC::Connecting,
                2 => WarrenTunnelStateC::Connected,
                3 => WarrenTunnelStateC::Reconnecting,
                _ => WarrenTunnelStateC::Failed,
            }
        }
    }
}

/// iOS bindings for the engine's migration watchdog
/// (`warrenguard_transport::migration_watchdog`), which owns the decision loop
/// and its fallbacks; this supplies the platform IO.
///
/// The extension's own sockets are excluded from the tunnel it serves by the
/// platform, so the carrier escape a desktop must rebuild around a rebind is a
/// property of the OS here: there is no bypass to nudge and no host route to
/// install, and both methods are satisfied unconditionally. The rest mirrors
/// the desktop bindings: session watch, DAITA probe, supervisor redial, and an
/// escalation that hands the failure to the reconnect path already in place.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
struct IosMigrationIo {
    route_events: tokio::sync::mpsc::UnboundedReceiver<()>,
    client_rx: warrenguard_transport::supervisor::ClientWatch,
    supervisor: warrenguard_transport::supervisor::SupervisorHandle,
    /// Weak so the watchdog task never keeps the handle (and through it the
    /// runtime that owns the task) alive past teardown.
    handle: std::sync::Weak<handle_impl::WarrenTunnelHandleImpl>,
}

#[cfg(all(target_os = "ios", feature = "tunnel"))]
impl IosMigrationIo {
    fn current_client(
        &self,
    ) -> Option<std::sync::Arc<warrenguard_transport::bundle::MultiHopBundle>> {
        self.client_rx.borrow().clone()
    }
}

#[cfg(all(target_os = "ios", feature = "tunnel"))]
impl warrenguard_transport::migration_watchdog::MigrationIo for IosMigrationIo {
    async fn next_route_event(&mut self) -> bool {
        next_path_change(&mut self.route_events).await
    }

    async fn has_v4_default_route(&mut self) -> bool {
        // iOS exposes no queryable routing table: the source address the kernel
        // would pick for a v4 destination is the portable stand-in, and it is
        // exactly what the dial would get.
        warrenguard_transport::network_monitor::preferred_source_ip(
            warrenguard_transport::network_monitor::PROBE_ANCHOR,
        )
        .is_some()
    }

    async fn nudge_bypass(&mut self) {
        // No per-socket bypass on iOS: the packet-tunnel extension's sockets
        // are outside the tunnel by construction.
    }

    fn session_can_migrate(&mut self) -> bool {
        // No published session counts as migratable: the cycle handles the
        // `None` case on every other IO call, and the redial that follows dials
        // a fresh native socket anyway.
        self.current_client()
            .is_none_or(|client| !client.is_over_carrier())
    }

    async fn ensure_route_escape(&mut self) -> bool {
        // Nothing to install: see `nudge_bypass`. The fresh socket of the
        // rebind below is excluded from the tunnel by the same platform rule as
        // the dial socket, so it can never self-nest.
        true
    }

    async fn rebind_endpoint(&mut self) {
        let Some(client) = self.current_client() else {
            return;
        };
        // `Plain`: the escape is the platform's, so the engine builds the fresh
        // wildcard socket with no per-socket policy. Going through
        // `rebind_wildcard` (and thus `Endpoint::rebind`) is what rotates the
        // connection ID, so the two paths are not correlatable by an observer.
        match client.rebind_wildcard(warrenguard_transport::multihop::RebindPolicy::Plain) {
            Ok(()) => {
                tracing::info!("Warren migration watchdog: rebound QUIC endpoint to a fresh socket")
            }
            Err(e) => tracing::debug!(error = %e, "watchdog: endpoint rebind failed"),
        }
    }

    async fn send_probe(&mut self) {
        if let Some(client) = self.current_client()
            && let Err(e) = client.send_daita_padding().await
        {
            tracing::debug!(error = %e, "watchdog: liveness probe send failed");
        }
    }

    fn rx_sample(&mut self) -> Option<warrenguard_transport::migration_watchdog::RxSample> {
        self.current_client().map(|client| {
            // Mix the local port into the identity: the Arc address can be
            // reused by the very next session (ABA), the wildcard bind's
            // ephemeral port cannot within any realistic window.
            // Rotate rather than shift: a shift wide enough to clear a 64-bit
            // pointer's low bits overflows the 32-bit `usize` of Android's
            // ABIs, and `warren-jni` computes this same identity, so the repo
            // carries one shape rather than two.
            let port = client.local_addr().map(|a| a.port()).unwrap_or(0);
            warrenguard_transport::migration_watchdog::RxSample {
                id: (std::sync::Arc::as_ptr(&client) as usize) ^ usize::from(port).rotate_left(17),
                rx_datagrams: client.quinn_stats().udp_rx.datagrams,
            }
        })
    }

    fn force_reconnect(&mut self) -> bool {
        self.supervisor.force_reconnect()
    }

    fn escalate(&mut self, msg: String) {
        tracing::warn!("Warren migration watchdog: escalating to the state machine: {msg}");
        // Hand the failure to the reconnect path the app already runs: the
        // watchdog front-runs it, it does not replace it. The supervisor has
        // been asked to redial by the cycle before this point, so Swift only
        // has to reflect and drive the recovery.
        if let Some(handle) = self.handle.upgrade() {
            handle.fire_event(WarrenTunnelEventTagC::EventReconnecting);
        }
    }
}

/// The engine target for a selected circuit.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn circuit_target(
    circuit: crate::warren_multihop_directory::SelectedCircuit,
) -> warrenguard_transport::supervisor::CircuitTarget {
    let exit_mlkem768_pubkey = circuit.signed_mlkem768_pubkey();
    record_seal(circuit.exit.exit_id, exit_mlkem768_pubkey.as_deref());
    warrenguard_transport::supervisor::CircuitTarget {
        exit_mlkem768_pubkey,
        relay: std::sync::Arc::new(circuit.relay),
        exit_id: circuit.exit.exit_id,
        exit_x25519_multihop_pubkey: circuit.exit.exit_x25519_multihop_pubkey,
    }
}

/// The exit-key TOFU check a connect runs, for a circuit the session would
/// move to: a first sighting is pinned, a known key must match, and a
/// mismatch refuses the move (the connect path raises the alert; a move
/// just stays where it is).
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn pins_admit(
    pin_store_path: Option<&str>,
    candidate: &crate::warren_multihop_directory::SelectedCircuit,
    exit_country: &str,
) -> bool {
    let Some(path) = pin_store_path else {
        return true;
    };
    let path = std::path::Path::new(path);
    let mut table = crate::warren_pin_store::load(path);
    match crate::warren_pin_store::pin_verify(
        &mut table,
        &hex::encode(candidate.exit.exit_id.as_bytes()),
        &hex::encode(candidate.exit.exit_ed25519_pubkey),
        exit_country,
        now_secs(),
    ) {
        crate::warren_pin_store::PinOutcome::Mismatch { .. } => {
            tracing::warn!("Warren exit pubkey TOFU mismatch on a migration candidate; staying");
            false
        }
        _ => {
            crate::warren_pin_store::store(path, &table);
            true
        }
    }
}

/// [`warren_tunnel_offer_exit_list`] and [`warren_tunnel_exit_list_read_failed`]:
/// the session carries on.
#[cfg_attr(
    not(all(target_os = "ios", feature = "tunnel")),
    expect(
        dead_code,
        reason = "returned by the tunnel build only; cbindgen exports it for Swift"
    )
)]
pub const EXIT_LIST_KEEP: c_int = 0;
/// [`warren_tunnel_offer_exit_list`] and [`warren_tunnel_exit_list_read_failed`]:
/// the list withdraws a node of the circuit in use, or the pin a session left
/// has served for its whole hold, or some exit serves a session that had
/// none; Swift restarts the session so it is selected again.
#[cfg_attr(
    not(all(target_os = "ios", feature = "tunnel")),
    expect(
        dead_code,
        reason = "returned by the tunnel build only; cbindgen exports it for Swift"
    )
)]
pub const EXIT_LIST_SELECT_AGAIN: c_int = 1;

/// A list read this recently counts as fresh for the return to a pin at a
/// session start: the read that decided the return precedes the restart it
/// asks for by a tick.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
const FRESH_LIST_SECS: u64 = 30;

/// The schedule of the exit list's reads, where the list is held and when it
/// was read, and the way back to a pin the session left. Process-wide: a
/// restart of the session keeps them, and a read answered while a restart is
/// under way still reaches the App Group.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
struct ExitListReads {
    reads: crate::warren_exit_list::ListReads,
    /// The App Group directory; `None` without an App Group (unit tests).
    dir: Option<std::path::PathBuf>,
    read_at_unix: Option<u64>,
    pin_return: crate::warren_multihop_directory::PinReturnPacing,
    /// When the way back to the pin reads the list next.
    pin_poll: Option<tokio::time::Instant>,
}

#[cfg(all(target_os = "ios", feature = "tunnel"))]
static EXIT_LIST_READS: std::sync::LazyLock<std::sync::Mutex<ExitListReads>> =
    std::sync::LazyLock::new(|| {
        std::sync::Mutex::new(ExitListReads {
            reads: crate::warren_exit_list::ListReads::new(),
            dir: None,
            read_at_unix: None,
            pin_return: crate::warren_multihop_directory::PinReturnPacing::default(),
            pin_poll: None,
        })
    });

/// Never held while another lock is taken: the session's own locks are taken
/// first where both are needed.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn exit_list_reads() -> std::sync::MutexGuard<'static, ExitListReads> {
    EXIT_LIST_READS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the session runs outside the location the user pinned, because
/// the signed list withdraws every usable exit there. Read by Swift's stats
/// tick for the maintenance notice.
static OFF_PIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The list held in the App Group, with its read time recorded for the
/// schedule.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn load_exit_list() -> Option<crate::warren_exit_list::HeldExitList> {
    let dir = exit_list_reads().dir.clone();
    let held = dir.as_deref().and_then(|dir| {
        crate::warren_exit_list::load(dir, crate::warren_product_config::WARREN_SERVER_PUBKEY_HEX)
    });
    exit_list_reads().read_at_unix = held.as_ref().and_then(|held| held.read_at_unix());
    held
}

/// Whether the session must be selected again under the list held now;
/// `fresh` when the list was just read.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn exit_list_verdict(arc: &handle_impl::WarrenTunnelHandleImpl, fresh: bool) -> c_int {
    let held = load_exit_list();
    let now = now_secs();
    let select_again = arc.listed_session.lock().is_ok_and(|session| {
        session.as_ref().is_some_and(|session| {
            let mut reads = exit_list_reads();
            session.select_again(
                held.as_ref(),
                now,
                &mut reads.pin_return,
                fresh,
                tokio::time::Instant::now(),
            )
        })
    });
    if select_again {
        // No-logs: what the list did, never which node.
        tracing::info!("the signed exit list changed what the session may dial; selecting again");
        EXIT_LIST_SELECT_AGAIN
    } else {
        EXIT_LIST_KEEP
    }
}

/// What the tunnel's state means for the schedule of the list's reads.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
fn exit_list_phase(state: u8) -> crate::warren_exit_list::TunnelPhase {
    use crate::warren_exit_list::TunnelPhase;
    match state {
        s if s == WarrenTunnelStateC::Connected as u8 => TunnelPhase::Up,
        s if s == WarrenTunnelStateC::Disconnected as u8
            || s == WarrenTunnelStateC::Connecting as u8
            || s == WarrenTunnelStateC::Reconnecting as u8
            || s == WarrenTunnelStateC::Failed as u8 =>
        {
            TunnelPhase::Down
        }
        // An expiry, a ban, a device limit, a revocation, a clock refused:
        // no list changes those.
        _ => TunnelPhase::Unwanted,
    }
}

/// The supervisor's dial-refusal observer.
///
/// The refusal is charged to the node the connection terminates at,
/// `relay_id`, whatever hop the engine reports, and it only ever moves the
/// session to another entry for the same exit (see `CircuitRetarget`). It
/// runs inline, between two dials: the engine names the circuit current when
/// it reports, so a retarget applied later could be charged to a dial the
/// retarget itself started.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn refusal_hook(
    retarget: std::sync::Arc<std::sync::Mutex<crate::warren_multihop_directory::CircuitRetarget>>,
    migrate: std::sync::Arc<std::sync::OnceLock<warrenguard_transport::supervisor::MigrateHandle>>,
    entry_rtt: std::sync::Arc<std::sync::Mutex<warren_discovery_core::RttCache>>,
    pin_store_path: Option<String>,
    exit_country: String,
) -> warrenguard_transport::supervisor::DialRefusedObserver {
    std::sync::Arc::new(move |_hop, relay_id: [u8; 16], _exit_id| {
        // A refusal is not authenticated and moves no exit by itself; the
        // signed list read it asks for is what says whether the exit was
        // withdrawn.
        exit_list_reads().reads.refused();
        let rtt = entry_rtt
            .lock()
            .map(|cache| cache.clone())
            .unwrap_or_default();
        let moved = retarget.lock().ok().and_then(|mut r| {
            r.on_refusal(&relay_id, &rtt, now_secs(), |c| {
                pins_admit(pin_store_path.as_deref(), c, &exit_country)
            })
        });
        if let (Some(circuit), Some(handle)) = (moved, migrate.get()) {
            // No-logs: the category of the reaction, never the node.
            tracing::info!("multi-hop entry refused the dial; dialing the exit through another");
            handle.migrate_to(circuit_target(circuit));
        }
    })
}

/// The exit to move the session off for a drain `notice` sealed by
/// `sealed_by`, or `None` when there is nothing to do: the notice repeats the
/// one last acted on (the exit re-sends its advisory until the session has
/// left), or it comes from an exit other than `exit_in_use`, one the session
/// already moved off. Two exits announcing the same advisory send two
/// notices, told apart by the exit that sealed each.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
fn exit_to_leave<N: Copy + PartialEq>(
    notice: N,
    sealed_by: [u8; 16],
    acted_on: &mut Option<N>,
    exit_in_use: [u8; 16],
) -> Option<[u8; 16]> {
    if sealed_by != exit_in_use || *acted_on == Some(notice) {
        return None;
    }
    *acted_on = Some(notice);
    Some(sealed_by)
}

/// The key the tunnel signs as: the wallet's node key, derived from the seed
/// Swift passes exactly as the address the app shows and subscribes is
/// (`warren_wallet_derive_pubkey`). Using the seed bytes directly as the
/// Ed25519 secret signs as a different wallet, which holds no subscription.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
fn tunnel_signing_key(wallet_seed: &[u8; 32]) -> ed25519_dalek::SigningKey {
    warren_identity::derive_node_key(wallet_seed)
}

/// Drives a multi-hop circuit on the handle's runtime: verify + select a
/// circuit from the signed directory, bring up a `MultiHopSupervisor`,
/// and pump `IosTun` against the live session. Surfaces Connecting /
/// Connected / Reconnecting / Disconnected on the event callback from the
/// supervisor's session watch. The supervisor owns reconnect; the pumps
/// drop packets while it is mid-reconnect.
///
/// Exit-allocated IP reassign is wired: the supervisor + downlink publish
/// each `IpAssign` onto an `IpAssignChannel`, and a reassign task fires
/// the registered IP callback so Swift re-applies the tunnel network
/// settings with the exit address (the iOS analog of the daemon's
/// `RealTun::reassign_ipv4` loop). IPv4-only, matching `wants_ipv6 =
/// false`.
///
/// DAITA is off on this path by design: the desktop daemon's multi-hop
/// data plane runs the plain `run_uplink`/`run_downlink` pumps too, so iOS
/// is structurally identical (DAITA is negotiated only on the single-hop
/// path on every platform).
///
/// In-session directory refresh is driven from Swift (a 30-min timer that
/// re-fetches, calls `warren_multihop_check_generation`, and reconnects on a
/// generation advance), so this function selects the circuit once per
/// (re)connect and the supervisor reconnects to the stable circuit on drops.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
#[expect(
    clippy::too_many_arguments,
    reason = "the session's start parameters, each consumed once by the task"
)]
fn spawn_multi_hop(
    arc: std::sync::Arc<handle_impl::WarrenTunnelHandleImpl>,
    directory_json: String,
    two_hop: bool,
    entry_country: String,
    exit_country: String,
    generation_state_path: Option<String>,
    pin_store_path: Option<String>,
    nat_pmp: NatPmpConfig,
    signing_key: ed25519_dalek::SigningKey,
    session_blinding: warren_api::BlindingKey,
    entitlement_blinding: warren_api::BlindingKey,
    require_pq: bool,
) {
    use std::sync::atomic::Ordering;

    use warrenguard_transport::supervised_pump::{
        ExitDrainingChannel, IpAssignChannel, run_downlink, run_idle_cover, run_uplink,
    };
    use warrenguard_transport::supervisor::{MultiHopSupervisor, SupervisorConfig};

    let arc_for_task = std::sync::Arc::clone(&arc);
    let wallet_pubkey = signing_key.verifying_key().to_bytes();
    arc.runtime.spawn(async move {
        // A wallet known to be banned is refused before it dials:
        // the token issuer said so, and an exit would only say
        // it again.
        if let Some(ban) =
            crate::warren_standing_ffi::tunnel_store().ban_in_force(&wallet_pubkey, now_secs())
        {
            tracing::warn!("Warren account is banned; not dialing");
            arc_for_task.record_ban(ban);
            arc_for_task.set_state(WarrenTunnelStateC::Banned);
            arc_for_task.fire_ban_event();
            return;
        }
        arc_for_task.set_state(WarrenTunnelStateC::Connecting);
        let first_attempt = !arc_for_task.has_connected_once.load(Ordering::Acquire);
        arc_for_task.fire_event(if first_attempt {
            WarrenTunnelEventTagC::EventConnecting
        } else {
            WarrenTunnelEventTagC::EventReconnecting
        });

        // Anti-rollback: read the persisted high-water generation (if a
        // state path was supplied) so a replayed older-but-signed directory
        // is rejected. `None`/missing file => 0 => gate open (first connect).
        let gen_path = generation_state_path.as_ref().map(std::path::PathBuf::from);
        let min_generation = gen_path
            .as_deref()
            .map(crate::warren_multihop_generation::read_high_water)
            .unwrap_or(0);

        // Snapshot the client entry-RTT store so the selection ranks by the
        // RTTs measured up to this connect; empty (neutral) until a
        // supervisor has fed it.
        let entry_rtt = arc_for_task
            .entry_rtt
            .lock()
            .map(|cache| cache.clone())
            .unwrap_or_default();
        let dir = match crate::warren_multihop_directory::verify_directory(
            &directory_json,
            now_secs(),
            min_generation,
        ) {
            Ok(dir) => dir,
            Err(e) => {
                tracing::error!(error = %e, "Warren multi-hop directory verification failed");
                arc_for_task.set_state(WarrenTunnelStateC::Failed);
                arc_for_task.fire_event(WarrenTunnelEventTagC::EventDisconnected);
                return;
            }
        };
        // The signed exit list held in the App Group says which of the
        // directory's nodes serve: the directory names drained, dead and
        // evicted ones alike. A list older than 30 s is read beside the dial,
        // never before it.
        let list_dir = pin_store_path
            .as_deref()
            .and_then(|path| std::path::Path::new(path).parent())
            .map(std::path::Path::to_path_buf);
        exit_list_reads().dir.clone_from(&list_dir);
        let held_list = load_exit_list();
        let list_age = held_list
            .as_ref()
            .map_or(u64::MAX, |list| list.age_secs(now_secs()));
        exit_list_reads().reads.connect_started(list_age);
        if let Some(list) = held_list.as_ref() {
            // Counts only: a directory and a list that disagree on the exits'
            // keys would otherwise withdraw nothing, with no sign of it.
            let carried = list.carries(dir.nodes.iter().map(|node| node.exit.exit_ed25519_pubkey));
            let named = dir.nodes.len();
            tracing::info!(
                "Warren exit list: carries {carried} of the {named} exits the multihop directory names"
            );
        }
        let withdrawn = crate::warren_multihop_directory::withdrawn_exits(
            &dir,
            held_list.as_ref(),
            now_secs(),
        );
        let pin = crate::warren_multihop_directory::Pin {
            two_hop,
            entry_country: entry_country.clone(),
            exit_country: exit_country.clone(),
        };
        // Off the pin, the session goes back only once the pin has served for
        // the whole hold; a pass under another pin ends the episode.
        let may_return = {
            let mut reads = exit_list_reads();
            if reads.pin_return.is_off_pin() {
                let serves = crate::warren_multihop_directory::pin_serves(
                    &dir,
                    &pin,
                    &crate::warren_multihop_directory::unserved_exits(
                        &dir,
                        held_list.as_ref(),
                        now_secs(),
                    ),
                    crate::warren_multihop_directory::engine_entry_probe,
                );
                !matches!(
                    reads.pin_return.decide(
                        &pin,
                        serves,
                        list_age < FRESH_LIST_SECS,
                        tokio::time::Instant::now()
                    ),
                    warren_pin_return::Pace::Stay | warren_pin_return::Pace::Hold(_)
                )
            } else {
                true
            }
        };
        let (circuit, under, outside_pin) =
            match crate::warren_multihop_directory::select_session_circuit(
                &dir,
                &pin,
                &entry_rtt,
                now_secs(),
                &withdrawn,
                may_return,
                crate::warren_multihop_directory::engine_entry_probe,
            ) {
                crate::warren_multihop_directory::SessionCircuit::WithinPin(circuit) => {
                    let mut reads = exit_list_reads();
                    if reads.pin_return.is_off_pin() {
                        tracing::info!("Warren multi-hop: back in the pinned location");
                        reads.pin_return.returned(tokio::time::Instant::now());
                        reads.pin_poll = None;
                    }
                    OFF_PIN.store(false, Ordering::Relaxed);
                    (circuit, pin.clone(), false)
                }
                crate::warren_multihop_directory::SessionCircuit::OutsidePin {
                    circuit,
                    under,
                } => {
                    // The operator's signed withdrawal of every usable exit of
                    // the pin: the pin yields for as long as it lasts.
                    tracing::warn!(
                        "Warren multi-hop: the signed exit list withdraws every usable exit of \
                         the pinned location; connecting outside it until it serves again"
                    );
                    let mut reads = exit_list_reads();
                    if !reads.pin_return.is_off_pin() {
                        reads.pin_return.left_pin(pin.clone(), tokio::time::Instant::now());
                    }
                    OFF_PIN.store(true, Ordering::Relaxed);
                    (circuit, under, true)
                }
                crate::warren_multihop_directory::SessionCircuit::EveryExitWithdrawn => {
                    tracing::warn!(
                        "Warren multi-hop: the signed exit list withdraws every usable exit; \
                         waiting for a list that serves one"
                    );
                    if let Ok(mut slot) = arc_for_task.listed_session.lock() {
                        *slot = Some(crate::warren_multihop_directory::ListedSession::Parked {
                            dir,
                            pin,
                            reachable: crate::warren_multihop_directory::engine_entry_probe,
                        });
                    }
                    OFF_PIN.store(false, Ordering::Relaxed);
                    arc_for_task.set_state(WarrenTunnelStateC::Failed);
                    arc_for_task.fire_event(WarrenTunnelEventTagC::EventEveryExitWithdrawn);
                    return;
                }
                crate::warren_multihop_directory::SessionCircuit::NoCircuit => {
                    tracing::warn!(
                        "Warren multi-hop: no valid circuit in the directory (none, or none \
                         whose entry this network routes)"
                    );
                    arc_for_task.set_state(WarrenTunnelStateC::Failed);
                    arc_for_task.fire_event(WarrenTunnelEventTagC::EventDisconnected);
                    return;
                }
            };

        // Exit-pubkey TOFU pin check. The exit's `exit_ed25519_pubkey` (its
        // QUIC TLS RPK identity) is NOT covered by the /v1 directory
        // signature, while its `exit_id` (16-byte routing tag) is. So pin the
        // observed RPK against the signed, stable exit_id: a later key swap
        // under the same exit_id (a compromised exit) is detected here and the
        // connection fails closed until the user trusts the new key. Mirrors
        // the desktop daemon's `warren_pin_verify` hook.
        if let Some(path) = pin_store_path.as_deref() {
            let path = std::path::Path::new(path);
            let exit_id_hex = hex::encode(circuit.exit.exit_id.as_bytes());
            let observed_hex = hex::encode(circuit.exit.exit_ed25519_pubkey);
            let mut table = crate::warren_pin_store::load(path);
            match crate::warren_pin_store::pin_verify(
                &mut table,
                &exit_id_hex,
                &observed_hex,
                &exit_country,
                now_secs(),
            ) {
                crate::warren_pin_store::PinOutcome::Mismatch { pinned } => {
                    tracing::error!(
                        exit_id = %exit_id_hex,
                        "Warren exit pubkey TOFU mismatch; failing closed"
                    );
                    let payload = serde_json::json!({
                        "exit_id": exit_id_hex,
                        "observed": observed_hex,
                        "pinned": pinned,
                        "country": exit_country,
                    })
                    .to_string();
                    arc_for_task.set_pin_mismatch(payload);
                    arc_for_task.set_state(WarrenTunnelStateC::Failed);
                    arc_for_task.fire_event(WarrenTunnelEventTagC::EventDisconnected);
                    return;
                }
                // FirstSeen (TOFU insert) or Match (last_seen bumped): persist
                // the updated table and proceed with the connection.
                _ => crate::warren_pin_store::store(path, &table),
            }
        }

        // The accepted generation is persisted as the new high-water mark
        // only AFTER a successful connect (in the state-watch loop below),
        // never here. Raising it on select alone would let a server-key
        // compromise serving a validly-signed directory with an inflated
        // generation (whose nodes never connect) poison the monotonic mark
        // and permanently reject later legitimate directories.
        let accepted_generation = circuit.generation;

        // Refusals and drains (ADR 36): the session moves off a node that
        // refuses its dials or announces a drain, live, onto a circuit the
        // key pins admit. The supervisor's migrate handle exists only once
        // the supervisor does, so the hook reads it from this slot.
        let retarget = std::sync::Arc::new(std::sync::Mutex::new(
            crate::warren_multihop_directory::CircuitRetarget::new(
                dir,
                two_hop,
                &under.entry_country,
                &under.exit_country,
                &circuit,
                warrenguard_transport::drain_policy::DRAINED_EXIT_AVOID_TTL.as_secs(),
                crate::warren_multihop_directory::engine_entry_probe,
            ),
        ));
        if let Ok(mut retarget) = retarget.lock() {
            // Leaves the withdrawn nodes out of every move; the circuit itself
            // was selected without them.
            retarget.adopt_list(held_list.as_ref(), now_secs());
        }
        if let Ok(mut slot) = arc_for_task.listed_session.lock() {
            *slot = Some(crate::warren_multihop_directory::ListedSession::Running {
                retarget: std::sync::Arc::clone(&retarget),
                pin,
                outside_pin,
            });
        }
        let migrate_slot = std::sync::Arc::new(std::sync::OnceLock::new());

        let Ok(bind_addr) = "0.0.0.0:0".parse::<std::net::SocketAddr>() else {
            arc_for_task.set_state(WarrenTunnelStateC::Failed);
            arc_for_task.fire_event(WarrenTunnelEventTagC::EventDisconnected);
            return;
        };
        // The exit allocates a per-wallet sticky IPv4 and announces it via
        // `IpAssign` on this channel (the supervisor's setup-stream reply
        // and the downlink pump both publish). The reassign task below
        // forwards each fresh address to Swift.
        let ip_assign_channel = IpAssignChannel::new();
        // v7 anonymous admission: present Privacy Pass
        // tokens minted for the SAME wallet the handshake signs with, so the
        // exit admits without learning the account pubkey. The main session is
        // tokens-only: with no usable token it does not come up, and the next
        // connect attempt takes the tokens the refresh brings.
        // The pin table lives in the App Group container, which outlives the
        // extension process: the token rotation is kept beside it.
        let rotation_dir = pin_store_path
            .as_deref()
            .and_then(|path| std::path::Path::new(path).parent());
        let session_token_provider = Some(crate::warren_token_provider::provider_for(
            signing_key.clone(),
            session_blinding,
            rotation_dir,
        ));
        // Port entitlements ride the same wallet and the same coarse refresh.
        // Built even when port forwarding is off, so
        // issuance timing never mirrors the moment the user turns it on.
        let port_entitlements = crate::warren_port_entitlements::provider_for(
            signing_key.clone(),
            entitlement_blinding,
        );
        // ADR-0006 idle cover: resolved from the same `WARREN_IDLE_COVER` knob the
        // desktop daemon reads, coupled to DAITA (off on this path) so the two
        // covers never both run. This single bool drives BOTH the dial config
        // (`idle_cover` below, keep-alive PING off) and whether the cover emitter
        // is spawned after the pumps, so they cannot disagree. The Network
        // Extension has no process env, so the knob resolves to its default-ON.
        let idle_cover = idle_cover_active(warrenguard_config::knobs::idle_cover_enabled(), false);
        let rtt_store = std::sync::Arc::clone(&arc_for_task.entry_rtt);
        let dialled_exit = circuit.exit.exit_id;
        let exit_mlkem768_pubkey = circuit.signed_mlkem768_pubkey();
        record_seal(circuit.exit.exit_id, exit_mlkem768_pubkey.as_deref());
        let cfg = SupervisorConfig {
            relay: std::sync::Arc::new(circuit.relay),
            exit_id: circuit.exit.exit_id,
            exit_x25519_multihop_pubkey: circuit.exit.exit_x25519_multihop_pubkey,
            // The PQ X-Wing seal when the operational signature covers the
            // exit's ML-KEM key; `None` keeps the classical seal.
            exit_mlkem768_pubkey,
            operational_pubkey: circuit.operational_pubkey,
            client_signing: signing_key,
            bind_addr,
            // GSO is a no-op on Apple platforms (quinn-udp has no UDP GSO on
            // Darwin, unlike Linux), so this is moot vs the desktop daemon's
            // `enable_gso: true`; `false` states the effective behavior.
            enable_gso: false,
            use_warren_obfuscation: true,
            // No socket bypass on iOS: there is no privileged OS tunnel to escape
            // (the Network Extension's own sockets are excluded from its tunnel by
            // the platform), matching the engine's documented `None` for mobile.
            socket_bypass: None,
            // Feed the client entry-RTT store from the supervisor's
            // lifecycle samples (session publish, overlap swap, close),
            // keyed by the dialed relay's Ed25519 pubkey: the
            // client-measured half of the shared path-aware selection the
            // next connect snapshots. Sync and lock-brief.
            on_path_rtt: Some(std::sync::Arc::new(
                move |relay_pubkey: [u8; 32], rtt_ms: u32| {
                    if let Ok(mut cache) = rtt_store.lock() {
                        cache.record(relay_pubkey, rtt_ms, now_secs());
                    }
                },
            )),
            // DAITA shaping is left off for the iOS multi-hop pumps here
            // (see the plain-pump note below), a deliberate cross-platform
            // decision.
            enable_daita: false,
            // ADR-0006: when armed (see `idle_cover` above), the supervisor dials
            // with the fixed keep-alive PING disabled and the emitter spawned
            // after the pumps refreshes the NAT mapping with jittered dummies
            // instead, removing the 5s beacon.
            idle_cover,
            // 300 ms base / 2 s ceiling, matching the desktop daemon's
            // override (talpid-warren-tunnel::start_multi_hop). The default
            // `Backoff::HANDSHAKE` 15 s ceiling overshoots a network-change
            // recovery: a re-dial parked in a 15 s backoff misses the window
            // when the link returns, stretching a Wi-Fi/cellular handover.
            backoff: warrenguard_backoff::Backoff::CLIENT_REDIAL,
            on_reconnect: None,
            // No pre-swap gate and no swap observer on iOS: the overlap
            // migration is invisible to the UI by design (live -> live, no
            // watch edge), matching the desktop daemon's defaults.
            pre_swap_check: None,
            on_overlap_swapped: None,
            on_dial_refused: Some(refusal_hook(
                std::sync::Arc::clone(&retarget),
                std::sync::Arc::clone(&migrate_slot),
                std::sync::Arc::clone(&arc_for_task.entry_rtt),
                pin_store_path.clone(),
                exit_country.clone(),
            )),
            session_token_provider,
            ip_assign_channel: Some(ip_assign_channel.clone()),
            wants_ipv6: false,
            // Single connection on iOS: the NetworkExtension memory cap
            // (50 MB) leaves no headroom for N bonded Quinn endpoints,
            // and cellular paths rarely benefit from multi-flow bonding.
            n_connections: 1,
            setup_clock: Some(warren_standing::server_clock::setup_clock()),
            require_pq,
        };
        let (supervisor, watch) = MultiHopSupervisor::new(cfg);
        // Tokens only: the wallet-signed v6 request tells the exit which account
        // is connected, so the main session never falls back to it (poka,
        // 2026-10-14; desktop `MAIN_SESSION_ADMISSION`, whose test pins it).
        let supervisor = supervisor.with_session_admission(
            warrenguard_transport::supervisor::SessionAdmission::TokensOnly,
        );
        let _ = migrate_slot.set(supervisor.migrate_handle());
        arc_for_task.set_supervisor(supervisor.handle());
        // Publish what the exit actually GRANTED, not what the client asked
        // for. The chip used to be drawn from the settings flag, which says
        // nothing about the session: an exit that refuses the defense leaves
        // the app claiming a protection that is not running. The spec reaches
        // the caller through the published session, exactly as the desktop
        // daemon reads it.
        install_daita_watch(watch.clone());
        // Likewise the seal: what the session runs, not what the setting asks.
        install_seal_watch(watch.clone());
        // Migration watchdog: a Wi-Fi to cellular handover rebinds the live
        // QUIC endpoint and revalidates the path in about one RTT instead of
        // re-handshaking. Fed by `warren_tunnel_notify_path_change` from the
        // Swift path observer; escalates to the reconnect path below when the
        // path cannot be revalidated.
        {
            let mut io = IosMigrationIo {
                route_events: install_path_change_channel(),
                client_rx: watch.clone(),
                supervisor: supervisor.handle(),
                handle: std::sync::Arc::downgrade(&arc_for_task),
            };
            let watchdog = tokio::spawn(async move {
                warrenguard_transport::migration_watchdog::run_watchdog(&mut io).await;
                tracing::debug!("Warren migration watchdog terminated");
            });
            arc_for_task.set_watchdog(watchdog);
        }
        // ADR 36: the downlink pump publishes a mid-session `ExitDraining`
        // advisory here; the drain reactor below moves the session off the
        // exit before its hard close (mirrors the desktop talpid reactor).
        let exit_draining_channel = ExitDrainingChannel::new();
        let tun = arc_for_task.tun.clone();

        // Plain pumps (no DAITA), structurally identical to the desktop
        // daemon's multi-hop data plane (`talpid-warren-tunnel::
        // start_multi_hop` drives `run_uplink`/`run_downlink`). Keeping
        // DAITA off here is a deliberate cross-platform decision, not a
        // gap. The exit-allocated IP still flows: the
        // supervisor publishes each setup-stream `IpAssign` on
        // `ip_assign_channel` (config above), which the reassign task below
        // forwards to Swift.
        let up_watch = watch.clone();
        let up_tun = tun.clone();
        tokio::spawn(async move {
            if let Err(e) = run_uplink(up_watch, up_tun).await {
                tracing::error!(error = %e, "multi-hop uplink terminated");
            }
        });
        let dn_watch = watch.clone();
        let dn_tun = tun.clone();
        let dn_drain = exit_draining_channel.clone();
        tokio::spawn(async move {
            if let Err(e) = run_downlink(dn_watch, dn_tun, Some(dn_drain)).await {
                tracing::error!(error = %e, "multi-hop downlink terminated");
            }
        });
        // ADR-0006 idle-cover emitter: follows the supervisor's live bundle and
        // replaces the fixed keep-alive PING (disabled on the dial when
        // `idle_cover` is set) with jittered, size-varied dummies. Spawned only
        // when cover is armed; otherwise the dial keeps its PING and this is a
        // no-op. It holds a `ClientWatch` receiver, so it ends when the supervisor
        // drops its sender (session teardown) or the runtime is dropped at stop,
        // the same teardown tie as the uplink/downlink pumps above (the desktop
        // daemon aborts the equivalent handle in its receiver-holder wave).
        if idle_cover {
            let cover_watch = watch.clone();
            tokio::spawn(async move {
                if let Err(e) = run_idle_cover(cover_watch).await {
                    tracing::error!(error = %e, "multi-hop idle cover terminated");
                }
            });
        }
        // ADR 36 drain reactor: on a drain advisory, after the anti-stampede
        // delay that spreads the exit's clients before its deadline, migrate
        // the live session (make-before-break) onto a circuit that leaves the
        // draining exit out. With no such circuit the session stays until the
        // exit's close: a redial to a draining exit is refused. Each notice
        // is charged to the exit that sealed it and acted on once (see
        // `exit_to_leave`). NOT one-shot: the loop keeps listening for a drain
        // on the exit the session lands on next; teardown drops the sender,
        // ending this task.
        {
            let mut drain_sub = exit_draining_channel.subscribe();
            let _ = drain_sub.borrow_and_update();
            let drain_arc = std::sync::Arc::clone(&arc_for_task);
            let drain_retarget = std::sync::Arc::clone(&retarget);
            let drain_migrate = std::sync::Arc::clone(&migrate_slot);
            let drain_pins = pin_store_path.clone();
            let drain_country = exit_country.clone();
            tokio::spawn(async move {
                use warrenguard_transport::drain_policy::{jitter_delay, stampede_fraction};
                let mut acted_on = None;
                loop {
                    if drain_sub.changed().await.is_err() {
                        return;
                    }
                    let Some(notice) = *drain_sub.borrow_and_update() else {
                        continue;
                    };
                    let Some(in_use) = drain_retarget.lock().ok().map(|r| r.exit_id()) else {
                        continue;
                    };
                    let Some(draining) = exit_to_leave(
                        notice,
                        *notice.exit_id.as_bytes(),
                        &mut acted_on,
                        in_use,
                    ) else {
                        continue;
                    };
                    tokio::time::sleep(jitter_delay(
                        notice.advisory.deadline_unix_secs,
                        now_secs(),
                        stampede_fraction(),
                    ))
                    .await;
                    let rtt = drain_arc
                        .entry_rtt
                        .lock()
                        .map(|cache| cache.clone())
                        .unwrap_or_default();
                    let moved = drain_retarget.lock().ok().and_then(|mut r| {
                        r.on_drain(draining, &rtt, now_secs(), |c| {
                            pins_admit(drain_pins.as_deref(), c, &drain_country)
                        })
                    });
                    match (moved, drain_migrate.get()) {
                        (Some(circuit), Some(handle)) => {
                            tracing::info!("multi-hop exit draining; migrating to another exit");
                            // Surface the maintenance migration to Swift so the
                            // UI reflects it. Reuses `EventReconnecting` (no new
                            // C-ABI tag): the app already renders it as a
                            // transient reconnect, which is what a drain
                            // migration is.
                            drain_arc.fire_event(WarrenTunnelEventTagC::EventReconnecting);
                            handle.migrate_to(circuit_target(circuit));
                        }
                        _ => tracing::info!(
                            "multi-hop exit draining and no other exit can serve; staying until its close"
                        ),
                    }
                }
            });
        }
        // Publish the goodput prober's verdict for Swift to read. The
        // supervisor's dead-path watches cannot see the degradation class
        // where the transport stays up while nothing crosses the datapath, so
        // without this the app tells the user "You are protected" on a tunnel
        // that carries nothing. Taken before `run` consumes the supervisor.
        // The task ends on its own when the channel closes at teardown, and
        // the handle's stop path clears the last verdict.
        let mut health_rx = supervisor.path_health_rx();
        tokio::spawn(async move {
            use warrenguard_transport::path_health::PathHealth;
            loop {
                set_path_health(match *health_rx.borrow_and_update() {
                    PathHealth::Healthy => PATH_HEALTH_HEALTHY,
                    PathHealth::DegradedLarge => PATH_HEALTH_DEGRADED_LARGE,
                    PathHealth::DegradedBoth => PATH_HEALTH_DEGRADED_BOTH,
                });
                if health_rx.changed().await.is_err() {
                    break;
                }
            }
        });
        // Subscribed BEFORE the spawn: `run` consumes the supervisor, and the
        // API requires the subscription to be taken while it is still alive.
        // Without it a policy refusal was indistinguishable from an ordinary
        // teardown by the time the watch loop ended.
        let fatal_rx = supervisor.fatal_rx();
        let ban_arc = std::sync::Arc::clone(&arc_for_task);
        // The verdict the supervisor's own stop calls for, sent as it stops:
        // the session watch it held closes with it, so the state loop below
        // reads it with a short wait.
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<Option<TerminalVerdict>>();
        tokio::spawn(async move {
            // A ban or a revocation learned while the session runs ends it, the
            // way the desktop daemon brings its tunnel down: tokens minted
            // before would otherwise keep an admitted session alive for their
            // whole prefetch horizon. Dropping the supervisor closes its
            // session watch, which is what ends the state loop below.
            let stop = tokio::select! {
                end = supervisor.run() => match end {
                    Ok(()) => None,
                    Err(e) => {
                        tracing::error!(error = %e, "multi-hop supervisor terminated");
                        supervisor_stop_verdict(&e)
                    }
                },
                ban = crate::warren_standing_ffi::tunnel_store().ban_arrives(wallet_pubkey, now_secs) => {
                    tracing::warn!("Warren account was banned during the session; ending it");
                    ban_arc.record_ban(ban);
                    None
                }
                () = crate::warren_devices_ffi::registry().revocation_arrives() => {
                    tracing::warn!("this device was revoked during the session; ending it");
                    None
                }
            };
            let _ = stop_tx.send(stop);
        });

        // Reassign task: forward each exit-allocated IPv4 to Swift. Mirrors
        // the daemon's reassign loop (warren_multihop_tun_client.rs) but,
        // instead of mutating a RealTun, fires the IP callback so Swift
        // re-applies the NEPacketTunnelNetworkSettings. Dedups by the last
        // forwarded address so a sticky reconnect to the same IP is a no-op.
        //
        // Subscribe BEFORE the spawn and move only the `Receiver`: a task that
        // owned an `IpAssignChannel` (sender) clone could never see
        // `changed()` error and would run for the whole session. With only the
        // receiver, the task ends when the supervisor drops its sender. Drop
        // the local channel so the supervisor's clone (in `cfg`) is the only
        // remaining sender, making teardown deterministic.
        let mut reassign_rx = ip_assign_channel.subscribe();
        drop(ip_assign_channel);
        let reassign_arc = std::sync::Arc::clone(&arc_for_task);
        let reassign_entitlements = port_entitlements.clone();
        let rule_slots = warren_standing::entitlements::RuleSlots::new();
        tokio::spawn(async move {
            let mut current: Option<std::net::Ipv4Addr> = None;
            // NAT-PMP port forwarding for the multi-hop path. The refresh loop
            // binds to the exit-assigned inner IPv4 (the iOS equivalent of the
            // Android `bind_ipv4`), known only once the first `IpAssign`
            // arrives, and is re-bound if that sticky address ever changes.
            // The guard lives on this task's stack and is dropped (cancel loop
            // + abort drain) when the task ends at teardown (the supervisor
            // drops the IpAssign sender). It is deliberately NOT parked in a
            // TunnelImpl field: the drain task holds an Arc clone of the handle
            // to fire NAT-PMP events, so a field would form a strong reference
            // cycle (field -> drain JoinHandle, drain task -> Arc -> field)
            // that blocks teardown. This stack ownership mirrors how the
            // Android session task holds its `_nat_pmp_guard`.
            let mut nat_pmp_guard: Option<NatPmpGuard> = None;
            loop {
                let cached = *reassign_rx.borrow_and_update();
                if let Some(spec) = cached
                    && current != Some(spec.assigned)
                {
                    reassign_arc.fire_ip_assign(spec.assigned, spec.prefix_len, spec.gateway);
                    current = Some(spec.assigned);
                    // Drop any prior loop before binding the new address so a
                    // re-bind never leaves two refresh loops racing the same
                    // mapping.
                    drop(nat_pmp_guard.take());
                    nat_pmp_guard = maybe_spawn_nat_pmp(
                        &reassign_arc,
                        nat_pmp,
                        spec.assigned,
                        crate::warren_port_entitlements::rule_entitlement(
                            &rule_slots,
                            reassign_entitlements.clone(),
                        ),
                    );
                }
                if reassign_rx.changed().await.is_err() {
                    break;
                }
            }
            // Explicit: the guard drops here when the task ends, tearing down
            // the refresh loop + drain.
            drop(nat_pmp_guard);
        });

        // Surface connection state from the session watch: a `Some` value
        // is a live session (Connected); `None` after a live session is a
        // reconnect in flight (Reconnecting). When the sender drops (the
        // supervisor task exits) the tunnel is down.
        let mut ev = watch;
        let mut was_connected = false;
        loop {
            let has_session = ev.borrow().is_some();
            let transition = watch_transition(
                has_session,
                was_connected,
                arc_for_task.has_connected_once.load(Ordering::Acquire),
            );
            // Auto-recovery counter: surfaces in the app's statistics view
            // (the iOS analog of the desktop reconnect_count row).
            if counts_as_auto_recovery(&transition) {
                arc_for_task.failover_count.fetch_add(1, Ordering::Relaxed);
            }
            match transition {
                WatchTransition::Connected { first } => {
                    was_connected = true;
                    // An exit admitted this setup's time: earlier refusals no
                    // longer say anything about the device clock.
                    CLOCK_SKEW_TALLY
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .admitted();
                    arc_for_task
                        .has_connected_once
                        .store(true, Ordering::Release);
                    arc_for_task.set_state(WarrenTunnelStateC::Connected);
                    arc_for_task
                        .connected_at_secs
                        .store(now_secs(), Ordering::Relaxed);
                    arc_for_task.fire_event(WarrenTunnelEventTagC::EventConnected);
                    // Raise the anti-rollback high-water mark only on the first
                    // connect, so an unusable forged directory never poisons the
                    // persisted mark, and a later reconnect does not re-raise it.
                    if first && let Some(path) = gen_path.as_deref() {
                        crate::warren_multihop_generation::raise_high_water(
                            path,
                            accepted_generation,
                        );
                    }
                }
                WatchTransition::Reconnecting => {
                    was_connected = false;
                    arc_for_task.set_state(WarrenTunnelStateC::Reconnecting);
                    arc_for_task.fire_event(WarrenTunnelEventTagC::EventReconnecting);
                }
                WatchTransition::Idle => {}
            }
            if ev.changed().await.is_err() {
                break;
            }
        }
        let fatal = *fatal_rx.borrow();
        if let Some(warrenguard_multihop::RejectionReason::Banned(code)) = fatal {
            let ban = crate::warren_standing_ffi::tunnel_store().on_exit_ban(
                &wallet_pubkey,
                code,
                now_secs(),
            );
            arc_for_task.record_ban(ban);
        }
        let stopped_for = tokio::time::timeout(SUPERVISOR_VERDICT_WAIT, &mut stop_rx)
            .await
            .ok()
            .and_then(Result::ok)
            .flatten();
        let verdict = if arc_for_task.recorded_ban().is_some() {
            TerminalVerdict::Banned
        } else if crate::warren_devices_ffi::registry().revoked() {
            revocation_verdict(crate::warren_devices_ffi::registry().revocation_verified())
        } else if let Some(stopped_for) = stopped_for {
            stopped_for
        } else {
            refusal_verdict(
                &mut CLOCK_SKEW_TALLY
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                fatal,
                dialled_exit,
            )
        };
        let (terminal_state, terminal_event) = terminal_for(verdict);
        arc_for_task.set_state(terminal_state);
        if terminal_event == WarrenTunnelEventTagC::EventBanned {
            arc_for_task.fire_ban_event();
        } else {
            arc_for_task.fire_event(terminal_event);
        }
    });
}

// ---- NAT-PMP port forwarding (feature-gated) ----

/// Last NAT-PMP external port granted by an exit in this process, so an
/// auto-mode forward keeps the same public port when the user changes exit:
/// the next session re-suggests it (the port "follows" the client). Mirrors
/// the Android `warren-jni` sticky statics and the desktop daemon's sticky
/// map. `0` means nothing remembered yet. Updated on every Mapped/Renewed;
/// read when spawning a session.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
static LAST_GRANTED_NATPMP_EXTERNAL_PORT: std::sync::atomic::AtomicU16 =
    std::sync::atomic::AtomicU16::new(0);

/// Transport the [`LAST_GRANTED_NATPMP_EXTERNAL_PORT`] was granted for
/// (`true` = TCP). The follow only re-suggests the remembered port when the
/// new session uses the same transport, so a UDP-to-TCP switch does not
/// collide with the client's own still-leased mapping on that port.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
static LAST_GRANTED_NATPMP_IS_TCP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The goodput prober's last verdict, for Swift to read.
///
/// The supervisor's dead-path watches see QUIC keep-alives, so they cannot
/// see the class where the transport stays up while nothing crosses the
/// datapath. A process-wide cell rather than handle state: it is written from
/// the supervisor's own task and read from the app process's poll, neither of
/// which holds the handle.
static PATH_HEALTH: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(PATH_HEALTH_HEALTHY);

/// Paired probes deliver at both size classes.
pub const PATH_HEALTH_HEALTHY: i32 = 0;
/// Large probes are lost while small ones survive: a size-selective
/// blackhole. Bulk transfers are dead for the user even though the tunnel is
/// up.
pub const PATH_HEALTH_DEGRADED_LARGE: i32 = 1;
/// Both sizes are lost while the session stays up: the exit is not forwarding.
pub const PATH_HEALTH_DEGRADED_BOTH: i32 = 2;

#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn set_path_health(value: i32) {
    PATH_HEALTH.store(value, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn reset_path_health() {
    PATH_HEALTH.store(PATH_HEALTH_HEALTHY, std::sync::atomic::Ordering::Relaxed);
}

/// The goodput prober's verdict for the live session:
/// [`PATH_HEALTH_HEALTHY`], [`PATH_HEALTH_DEGRADED_LARGE`] or
/// [`PATH_HEALTH_DEGRADED_BOTH`].
///
/// Healthy while no session is running, and reset when one ends, so a stale
/// verdict can never describe a tunnel that no longer exists. Cheap enough to
/// poll: one relaxed atomic load, no allocation and no lock.
#[unsafe(no_mangle)]
pub extern "C" fn warren_tunnel_path_health() -> i32 {
    crate::ffi_guard(PATH_HEALTH_HEALTHY, || {
        PATH_HEALTH.load(std::sync::atomic::Ordering::Relaxed)
    })
}

/// Whether the live session carries a granted DAITA machine.
///
/// A process-wide cell rather than handle state: it is written from the
/// session watch and read from the app's chip poll, and neither holds the
/// handle. False while no session is up, so a build with no tunnel can never
/// claim the defense.
static DAITA_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Follows the published session and mirrors its DAITA grant into
/// [`DAITA_ACTIVE`]. Ends when the supervisor drops its sender at teardown,
/// clearing the flag on the way out so the next screen never reads the last
/// session's answer.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn install_daita_watch(mut sessions: warrenguard_transport::supervisor::ClientWatch) {
    tokio::spawn(async move {
        loop {
            let granted = sessions
                .borrow_and_update()
                .as_ref()
                .is_some_and(|bundle| bundle.primary().daita_spec().is_some());
            DAITA_ACTIVE.store(granted, std::sync::atomic::Ordering::Relaxed);
            if sessions.changed().await.is_err() {
                break;
            }
        }
        DAITA_ACTIVE.store(false, std::sync::atomic::Ordering::Relaxed);
    });
}

/// Whether the exit granted a DAITA machine for the live session.
///
/// The one honest source for the feature chip: the setting says what was
/// asked, this says what is running. `false` while no session is up.
#[unsafe(no_mangle)]
pub extern "C" fn warren_tunnel_daita_active() -> bool {
    crate::ffi_guard(false, || {
        DAITA_ACTIVE.load(std::sync::atomic::Ordering::Relaxed)
    })
}

/// The seal each exit a session of this tunnel may dial gets, keyed by exit
/// id: the engine seals with the hybrid post-quantum KEM exactly when the
/// dial target carries a non-empty ML-KEM key, and classically otherwise.
/// Recorded where a target is built, the first circuit and every move, so
/// the session watch can name the seal of whichever exit the live session
/// terminates at.
#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
#[derive(Debug)]
struct SealLedger {
    /// A handful of exits per tunnel at most: the circuit and its moves.
    post_quantum: Vec<[u8; 16]>,
}

#[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
impl SealLedger {
    const fn new() -> Self {
        Self {
            post_quantum: Vec::new(),
        }
    }

    fn record(&mut self, exit: [u8; 16], mlkem768_pubkey: Option<&[u8]>) {
        self.post_quantum.retain(|known| *known != exit);
        if mlkem768_pubkey.is_some_and(|key| !key.is_empty()) {
            self.post_quantum.push(exit);
        }
    }

    fn is_post_quantum(&self, exit: [u8; 16]) -> bool {
        self.post_quantum.contains(&exit)
    }

    fn clear(&mut self) {
        self.post_quantum.clear();
    }
}

#[cfg(all(target_os = "ios", feature = "tunnel"))]
static SEAL_LEDGER: std::sync::Mutex<SealLedger> = std::sync::Mutex::new(SealLedger::new());

/// Notes the seal a dial to `target` gets, before the engine dials it.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn record_seal(exit: warrenguard_wire::ExitId, mlkem768_pubkey: Option<&[u8]>) {
    SEAL_LEDGER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .record(*exit.as_bytes(), mlkem768_pubkey);
}

/// Whether the live session is sealed with the post-quantum KEM. Same cell
/// discipline as [`DAITA_ACTIVE`]: false while no session is up.
static POST_QUANTUM_SEALED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Follows the published session and mirrors the seal of the exit it
/// terminates at into [`POST_QUANTUM_SEALED`], through every overlap move.
/// Clears the flag when the supervisor drops its sender at teardown.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn install_seal_watch(mut sessions: warrenguard_transport::supervisor::ClientWatch) {
    tokio::spawn(async move {
        loop {
            let exit = sessions
                .borrow_and_update()
                .as_ref()
                .map(|bundle| *bundle.exit_id().as_bytes());
            let sealed = exit.is_some_and(|exit| {
                SEAL_LEDGER
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_post_quantum(exit)
            });
            POST_QUANTUM_SEALED.store(sealed, std::sync::atomic::Ordering::Relaxed);
            if sessions.changed().await.is_err() {
                break;
            }
        }
        POST_QUANTUM_SEALED.store(false, std::sync::atomic::Ordering::Relaxed);
    });
}

/// Whether the live session is sealed with the hybrid post-quantum KEM
/// (X-Wing). What the quantum-resistance chip shows: the setting only says
/// whether a classical seal is refused. `false` while no session is up.
#[unsafe(no_mangle)]
pub extern "C" fn warren_tunnel_post_quantum_sealed() -> bool {
    crate::ffi_guard(false, || {
        POST_QUANTUM_SEALED.load(std::sync::atomic::Ordering::Relaxed)
    })
}

/// The mapping a session asks the exit for, read once off the C ABI and
/// carried to the spawn that happens later, when the inner address is known.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
#[derive(Debug, Clone, Copy)]
struct NatPmpConfig {
    enabled: bool,
    /// 0 lets the exit pick, which is also what carries the last granted
    /// port over across an exit change.
    external_port: u16,
    is_tcp: bool,
    /// 0 asks for [`DEFAULT_NATPMP_LIFETIME_SECS`].
    lifetime_secs: u32,
}

/// The lifetime a mapping asks for when the client named none, one hour, the
/// same default the Android config carries.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
const DEFAULT_NATPMP_LIFETIME_SECS: u32 = 3600;

/// Guard returned by [`maybe_spawn_nat_pmp`]. Drops the NAT-PMP refresh loop
/// AND aborts the event-drain task on drop, matching the Android `NatPmpGuard`
/// and the daemon-side `NatPmpManager` pattern. `None` from
/// [`maybe_spawn_nat_pmp`] means NAT-PMP was disabled for this session.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
struct NatPmpGuard {
    /// Where the drain task leaves the handle that cancels the refresh loop,
    /// and where this teardown picks it up; its `Cancelled` state settles the
    /// race between them (see [`warren_standing::NatPmpSlot`]).
    refresh: std::sync::Arc<
        std::sync::Mutex<warren_standing::NatPmpSlot<warrenguard_natpmp_client::RefreshLoopHandle>>,
    >,
    drain: tokio::task::JoinHandle<()>,
    /// The rule's entitlement slot, freed with the rule. Dropped after the
    /// loop is cancelled, so a rule rebuilt next draws the same slot.
    _entitlement_slot: warren_standing::entitlements::SlotLease,
    /// The rule's entitlement, whose last holder releases the slot's envelope
    /// in the batch.
    _entitlement: std::sync::Arc<warren_standing::entitlements::RuleCredential>,
}

#[cfg(all(target_os = "ios", feature = "tunnel"))]
impl Drop for NatPmpGuard {
    fn drop(&mut self) {
        // Cancel the refresh loop (closes its event sender) then abort the
        // drain eagerly so no NAT-PMP task lingers past teardown. There is no
        // separate "cleared" FFI event tag and no NAT-PMP status atomic to
        // reset (the mapping is surfaced purely through events), so the
        // tunnel session teardown is what clears the user-visible state.
        // Poisoning is recovered from: skipping the cancel would leave the
        // loop renewing a mapping for a tunnel that is gone.
        let running = self
            .refresh
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cancel();
        if let Some(mut refresh) = running {
            refresh.cancel();
        }
        self.drain.abort();
    }
}

/// Spawn the NAT-PMP refresh loop bound to the tunnel's inner IPv4 when the
/// client opted in, plus a task that drains the event stream onto the FFI
/// event callback. Returns a guard that tears both down on drop; `None` when
/// NAT-PMP is disabled.
///
/// `bind_ipv4` is the exit-assigned inner address (the iOS equivalent of the
/// Android `bind_ipv4`): binding the refresh socket to it routes the request
/// through the tunnel to the exit gateway rather than the underlying
/// cellular/Wi-Fi interface. It is the address the exit announced via
/// `IpAssign` (which Swift also applied to the TUN).
///
/// The protocol, the preferred external port and the lifetime come from the
/// C ABI, the same three knobs the Android JSON config carries. An unset
/// external port still follows the client across exit changes via the
/// process-global statics.
///
/// Every request carries the entitlement envelope of the rule's slot (the
/// exit refuses a Map request without one), read once per refresh cycle, so a
/// mapping that outlives an epoch presents the
/// next batch at its next renewal without the loop restarting.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn maybe_spawn_nat_pmp(
    arc: &std::sync::Arc<handle_impl::WarrenTunnelHandleImpl>,
    config: NatPmpConfig,
    bind_ipv4: std::net::Ipv4Addr,
    entitlement: crate::warren_port_entitlements::RuleEntitlement,
) -> Option<NatPmpGuard> {
    use std::sync::atomic::Ordering;

    if !config.enabled {
        return None;
    }
    let server = warrenguard_natpmp_client::default_server_addr();
    let bind_addr = std::net::IpAddr::V4(bind_ipv4);
    let is_tcp = config.is_tcp;
    let protos = if is_tcp {
        warrenguard_natpmp_client::ForwardProtos::Tcp
    } else {
        warrenguard_natpmp_client::ForwardProtos::Udp
    };
    // The user's pin, or (auto) the last port an exit granted us this process
    // so it follows the client across an exit change, but only when the
    // transport matches.
    let suggested_external_port = crate::warren_natpmp_ffi::effective_natpmp_suggested(
        config.external_port,
        is_tcp,
        LAST_GRANTED_NATPMP_EXTERNAL_PORT.load(Ordering::Relaxed),
        LAST_GRANTED_NATPMP_IS_TCP.load(Ordering::Relaxed),
    );
    // A user-pinned port is honour-or-error, so a conflict is visible and
    // the screen can offer a way out of it; the carried-over follow is
    // best-effort and downgrades to a server pick instead.
    let suggestion = if config.external_port != 0 {
        warrenguard_natpmp_client::SuggestionKind::Pinned
    } else {
        warrenguard_natpmp_client::SuggestionKind::Sticky
    };
    let lifetime_secs = if config.lifetime_secs == 0 {
        DEFAULT_NATPMP_LIFETIME_SECS
    } else {
        config.lifetime_secs
    };
    let credential = entitlement.source.clone();
    let rule = std::sync::Arc::clone(&entitlement.credential);
    let (tx, mut rx) =
        tokio::sync::mpsc::unbounded_channel::<warrenguard_natpmp_client::NatPmpEvent>();
    let spawn_loop = move |tx| {
        warrenguard_natpmp_client::spawn_refresh_loop_with(
            warrenguard_natpmp_client::RefreshLoopConfig {
                server,
                protos,
                internal_port: 0,
                suggested_external_port,
                lifetime_secs,
                suggestion,
                bind_addr: Some(bind_addr),
                credential: Some(credential.clone()),
            },
            tx,
        )
    };
    // The loop is started by the drain task once the mint had its head
    // start, so a teardown during that wait finds nothing to cancel yet and
    // marks the slot `Cancelled` instead.
    let refresh = std::sync::Arc::new(std::sync::Mutex::new(warren_standing::NatPmpSlot::Pending));
    let respawn_slot = std::sync::Arc::clone(&refresh);
    let drain_arc = std::sync::Arc::clone(arc);
    let first_credential = entitlement.source.clone();
    let drain = tokio::spawn(async move {
        // The extension process can start at connect with a cold mint, and
        // the exit refuses a bare request. Off the datapath: the tunnel
        // already carries traffic while this runs.
        let carried = warren_standing::entitlements::await_first_credential(
            &first_credential,
            warren_standing::entitlements::FIRST_CREDENTIAL_GRACE,
            warren_standing::entitlements::FIRST_CREDENTIAL_POLL,
        )
        .await
        .is_some();
        // Presence only: an envelope is bearer material and never reaches a
        // log. `false` means the first request goes out bare and is refused,
        // which nothing else in the log would explain.
        tracing::info!(entitlement = carried, "NAT-PMP refresh loop spawned");
        let first = spawn_loop(tx.clone());
        let orphan = respawn_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .store(first);
        if let Some(mut orphan) = orphan {
            orphan.cancel();
            return;
        }
        let mut refusals = warren_standing::RefusalCount::default();
        while let Some(event) = rx.recv().await {
            match &event {
                warrenguard_natpmp_client::NatPmpEvent::Mapped { .. }
                | warrenguard_natpmp_client::NatPmpEvent::Renewed { .. } => refusals.on_granted(),
                // The engine stops on a refusal, which it takes for permanent.
                // It is not: a missing entitlement comes
                // with the next mint or epoch, and a refused one is usually the
                // serial the previous inner address still holds until the exit
                // reaps it, so the mapping is asked for again on the schedule
                // every client shares.
                warrenguard_natpmp_client::NatPmpEvent::Failed {
                    reason: warrenguard_natpmp_client::NatPmpFailureReason::NotAuthorized,
                    ..
                } => {
                    let refusal = rule.on_refused();
                    let retry_in_secs = refusals.on_refused(refusal);
                    tracing::info!(
                        retry_in_secs,
                        "NAT-PMP request refused as not authorized, asking again"
                    );
                    let kind = crate::warren_natpmp_ffi::NatPmpEventKind::Refused {
                        refusal,
                        retry_in_secs,
                    };
                    if let Some(ffi) = crate::warren_natpmp_ffi::project_natpmp_event(&kind) {
                        drain_arc.fire_natpmp_event(&ffi);
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(u64::from(retry_in_secs)))
                        .await;
                    let fresh = spawn_loop(tx.clone());
                    // Same race as the first spawn: a teardown between the
                    // spawn and the store leaves this task holding the only
                    // handle.
                    let orphan = respawn_slot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .store(fresh);
                    if let Some(mut orphan) = orphan {
                        orphan.cancel();
                        break;
                    }
                    continue;
                }
                _ => {}
            }
            // Remember the granted external port (and its transport) so the
            // next session after an exit change re-suggests it: the public
            // port follows the client. Only a grant carries a port; 0 is
            // never granted.
            if let warrenguard_natpmp_client::NatPmpEvent::Mapped { external_port, .. }
            | warrenguard_natpmp_client::NatPmpEvent::Renewed { external_port, .. } = &event
                && *external_port != 0
            {
                LAST_GRANTED_NATPMP_EXTERNAL_PORT.store(*external_port, Ordering::Relaxed);
                LAST_GRANTED_NATPMP_IS_TCP.store(is_tcp, Ordering::Relaxed);
            }
            let kind = natpmp_event_to_kind(&event);
            if let Some(ffi) = crate::warren_natpmp_ffi::project_natpmp_event(&kind) {
                drain_arc.fire_natpmp_event(&ffi);
            }
        }
    });
    Some(NatPmpGuard {
        refresh,
        drain,
        _entitlement_slot: entitlement.lease,
        _entitlement: entitlement.credential,
    })
}

/// Reduce a `warrenguard_natpmp_client::NatPmpEvent` to the host-available
/// [`crate::warren_natpmp_ffi::NatPmpEventKind`]. No-log: a failure surfaces
/// ONLY the stable category (the Debug name of `NatPmpFailureReason`, e.g.
/// "SuggestedPortInUse"), never the raw `error` diagnostic string or any
/// identity material. `Cancelled` has no FFI tag and maps to `Ignored`:
/// teardown already resets what the screen shows.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn natpmp_event_to_kind(
    event: &warrenguard_natpmp_client::NatPmpEvent,
) -> crate::warren_natpmp_ffi::NatPmpEventKind {
    use crate::warren_natpmp_ffi::NatPmpEventKind;
    use warrenguard_natpmp_client::NatPmpEvent;
    match event {
        NatPmpEvent::Mapped {
            external_port,
            lifetime_secs,
            ..
        } => NatPmpEventKind::Mapped {
            external_port: *external_port,
            lifetime_secs: *lifetime_secs,
        },
        NatPmpEvent::Renewed {
            external_port,
            lifetime_secs,
            ..
        } => NatPmpEventKind::Renewed {
            external_port: *external_port,
            lifetime_secs: *lifetime_secs,
        },
        NatPmpEvent::Failed { reason, .. } => NatPmpEventKind::Failed {
            reason: format!("{reason:?}"),
        },
        NatPmpEvent::RateLimited { retry_after_secs } => NatPmpEventKind::RateLimited {
            retry_after_secs: u32::from(*retry_after_secs),
        },
        NatPmpEvent::Cancelled => NatPmpEventKind::Ignored,
    }
}

// ---- Public FFI entry points ----

/// Starts a Warren tunnel with the given parameters. Returns an opaque
/// handle on success, or null on failure (invalid parameters, tunnel
/// feature disabled at build time, runtime allocation failure).
///
/// `packet_fd` is the iOS `NEPacketTunnelFlow` file descriptor. iOS
/// does *not* expose the TUN fd directly through `NEPacketTunnelFlow` ;
/// pass `-1` and use [`warren_tunnel_inject_inbound_packet`] +
/// [`warren_tunnel_set_outbound_callback`] for the Swift bridge.
///
/// # Safety
/// `parameters` must point to a valid `WarrenTunnelParametersC` (all
/// inner pointers valid for the duration of this call).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_start(
    parameters: *const WarrenTunnelParametersC,
    _packet_fd: i32,
) -> *mut WarrenTunnelHandle {
    crate::ffi_guard(std::ptr::null_mut(), || {
        if parameters.is_null() {
            return std::ptr::null_mut();
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the precondition that `parameters`
            // points to a valid `WarrenTunnelParametersC` for the duration
            // of this call. We re-borrow with the explicit-lifetime &.
            let Some(params) = (unsafe { parameters.as_ref() }) else {
                return std::ptr::null_mut();
            };

            // Wallet signing key, the node key derived from the wallet seed.
            // Zeroize on drop is provided by `ed25519-dalek` via the `zeroize`
            // feature already enabled in `warren-ios/Cargo.toml`.
            let signing_key = tunnel_signing_key(&params.wallet_signing_seed);
            // The session-token batch is blinded from the wallet seed, as every
            // other client of the wallet blinds it, so the issuer serves each of
            // them the same batch.
            let session_blinding = warren_api::BlindingKey::session(&params.wallet_signing_seed);
            // The port-entitlement batch likewise, so a restarted extension is
            // served the entitlements the account holds.
            let entitlement_blinding =
                warren_api::BlindingKey::port_entitlement(&params.wallet_signing_seed);

            // Client opt-in for NAT-PMP port forwarding. The multi-hop reassign
            // task binds the refresh loop to the exit-assigned inner IPv4 once it
            // is known.
            let nat_pmp = NatPmpConfig {
                enabled: params.nat_pmp_enabled != 0,
                external_port: params.nat_pmp_external_port,
                is_tcp: params.nat_pmp_is_tcp != 0,
                lifetime_secs: params.nat_pmp_lifetime_secs,
            };

            // The production fleet is multi-hop only: a supplied verified directory
            // drives a MultiHopClient circuit (2-hop when multihop_two_hop, else a
            // 1-hop circuit collapsed onto one node). A null directory is a
            // malformed config, never a valid request, so fail closed with a null
            // handle.
            // SAFETY: every string field of `params` is null or a valid
            // null-terminated C string for this call (caller precondition), and
            // the same holds for the three reads below.
            let Some(json) = (unsafe { cstr_to_str(params.multihop_directory_json) }) else {
                return std::ptr::null_mut();
            };
            let directory_json = json.to_owned();
            let two_hop = params.multihop_two_hop != 0;
            let require_pq = params.require_post_quantum != 0;
            // SAFETY: as above.
            let entry_country = unsafe { cstr_to_str(params.multihop_entry_country) }
                .unwrap_or("")
                .to_owned();
            // SAFETY: as above.
            let exit_country = unsafe { cstr_to_str(params.multihop_exit_country) }
                .unwrap_or("")
                .to_owned();
            // SAFETY: as above.
            let generation_state_path =
                unsafe { cstr_to_str(params.multihop_generation_state_path) }.map(str::to_owned);
            // SAFETY: `params.pin_store_path` is null or a valid
            // null-terminated C string (caller precondition).
            let pin_store_path = unsafe { cstr_to_str(params.pin_store_path) }.map(str::to_owned);

            let Ok(impl_) = handle_impl::WarrenTunnelHandleImpl::new() else {
                return std::ptr::null_mut();
            };
            let arc = std::sync::Arc::new(impl_);
            arc.spawn_outbound_dispatcher();
            // An extension process can outlive a tunnel. A revocation an earlier
            // tunnel of this process ended on is already the app's to keep (it
            // persists the revoked device state, which refuses a tunnel start
            // until a new login), so it must not end this one at once.
            crate::warren_devices_ffi::registry().forget_revocation();
            // Seals recorded for an earlier tunnel's exits say nothing about
            // the directory this one dials.
            SEAL_LEDGER
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
            spawn_multi_hop(
                std::sync::Arc::clone(&arc),
                directory_json,
                two_hop,
                entry_country,
                exit_country,
                generation_state_path,
                pin_store_path,
                nat_pmp,
                signing_key,
                session_blinding,
                entitlement_blinding,
                require_pq,
            );
            into_ffi_handle(arc)
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = parameters;
            std::ptr::null_mut()
        }
    })
}

/// Stops the tunnel and releases all resources. Idempotent : safe to
/// call on a null handle (no-op).
///
/// # Safety
/// `handle` must have been returned by [`warren_tunnel_start`] and must
/// not have been stopped already.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_stop(handle: *mut WarrenTunnelHandle) {
    crate::ffi_guard((), || {
        if handle.is_null() {
            return;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // Stop feeding the watchdog before anything else: the closed source is
            // how `run_watchdog` exits on its own, and it must not outlive the
            // session it probes.
            clear_path_change_channel();
            // The verdict describes the session that is ending; leaving it set
            // would tell the next screen the new tunnel is already degraded.
            reset_path_health();
            // Likewise the maintenance notice: the next session says again
            // where it runs.
            OFF_PIN.store(false, std::sync::atomic::Ordering::Relaxed);
            // SAFETY: caller upholds the precondition that `handle` came
            // from `warren_tunnel_start` and has not been stopped yet.
            let boxed = unsafe {
                Box::from_raw(handle as *mut std::sync::Arc<handle_impl::WarrenTunnelHandleImpl>)
            };
            // Dropping the box alone would not end the session: the session's
            // tasks hold the handle too. Shutting the runtime down drops them.
            boxed.shut_down();
            drop(boxed);
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = handle;
        }
    })
}

/// Called on iOS `sleep()`. Deliberately does not stop the pump: iOS suspends
/// the whole extension process shortly after `sleep()`, which halts the pump on
/// its own, and while the extension is briefly backgrounded but not yet
/// suspended the pump MUST keep running to hold the connection. So this leaves
/// the live `Connected` state untouched; [`warren_tunnel_resume`] health-checks
/// the session on wake. A userspace pump-pause would only risk stalling a
/// still-running backgrounded tunnel for no benefit.
///
/// Returns `0` on success, `-1` on null handle.
///
/// # Safety
/// `handle` must be a valid pointer from [`warren_tunnel_start`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_pause(handle: *mut WarrenTunnelHandle) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if handle.is_null() {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the handle invariant (non-null, live).
            let Some(arc) = (unsafe { clone_arc_from_raw(handle) }) else {
                return RC_INVALID_INPUT;
            };
            let _ = arc;
            RC_OK
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = handle;
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Resumes after a [`warren_tunnel_pause`]. Health-checked: it never reports
/// Connected without a live session. A short suspension usually leaves the
/// Quinn session intact; a long one (peer idle-timeout) drops it, so resume
/// forces a redial and stays Reconnecting until the supervisor republishes a
/// session. Idempotent.
///
/// Returns `0` on success, `-1` on null handle.
///
/// # Safety
/// `handle` must be a valid pointer from [`warren_tunnel_start`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_resume(handle: *mut WarrenTunnelHandle) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if handle.is_null() {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the handle invariant (non-null, live).
            let Some(arc) = (unsafe { clone_arc_from_raw(handle) }) else {
                return RC_INVALID_INPUT;
            };
            if arc.has_live_session() {
                arc.set_state(WarrenTunnelStateC::Connected);
                arc.fire_event(WarrenTunnelEventTagC::EventConnected);
            } else {
                arc.set_state(WarrenTunnelStateC::Reconnecting);
                arc.fire_event(WarrenTunnelEventTagC::EventReconnecting);
                arc.force_reconnect();
            }
            RC_OK
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = handle;
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Triggers a tunnel reconnect (e.g. on Wi-Fi <-> cellular handover): forces
/// the supervisor to redial its current circuit on a fresh socket, under the
/// supervisor's own configured backoff. TUN, routes and killswitch stay up.
///
/// Returns `0` on success, `-3` if the tunnel is not connected.
///
/// # Safety
/// `handle` must be a valid pointer from [`warren_tunnel_start`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_reconnect(handle: *mut WarrenTunnelHandle) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if handle.is_null() {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the handle invariant (non-null, live).
            let Some(arc) = (unsafe { clone_arc_from_raw(handle) }) else {
                return RC_INVALID_INPUT;
            };
            if arc.state_snapshot() == WarrenTunnelStateC::Disconnected {
                return RC_NOT_CONNECTED;
            }
            arc.fire_event(WarrenTunnelEventTagC::EventReconnecting);
            let _ = arc.force_reconnect();
            RC_OK
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = handle;
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Whether Swift should read the signed exit list (`GET /v2/exits`) now, on
/// the schedule a refusal, a connect, an outage, an aged list or the way back
/// to a pin the session left asks for. Polled on the extension's stats tick;
/// a `true` is answered with [`warren_tunnel_offer_exit_list`] or
/// [`warren_tunnel_exit_list_read_failed`]. `false` without a tunnel, which
/// tells the schedule that no tunnel is wanted.
///
/// # Safety
/// `handle` may be null. When non-null it must be a valid pointer from
/// [`warren_tunnel_start`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_exit_list_read_due(handle: *mut WarrenTunnelHandle) -> bool {
    crate::ffi_guard(false, || {
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the handle invariant (null or live).
            let phase = unsafe { clone_arc_from_raw(handle) }
                .map_or(crate::warren_exit_list::TunnelPhase::Unwanted, |arc| {
                    exit_list_phase(arc.state.load(std::sync::atomic::Ordering::Relaxed))
                });
            let now = std::time::Instant::now();
            let mut state = exit_list_reads();
            let state = &mut *state;
            if handle.is_null() {
                // The user stopped the tunnel: a pin left for maintenance is
                // the pin again at the next connect, with no hold.
                state.pin_return = crate::warren_multihop_directory::PinReturnPacing::default();
                state.pin_poll = None;
            }
            let age = crate::warren_exit_list::list_age_secs(state.read_at_unix, now_secs());
            state.reads.observe(phase, now);
            let tick = tokio::time::Instant::now();
            match state.pin_return.poll_deadline(
                state.pin_poll,
                tick,
                warrenguard_transport::drain_policy::stampede_fraction(),
            ) {
                Some(at) if at <= tick => {
                    state.reads.pin_return_read();
                    state.pin_poll = None;
                }
                deadline => state.pin_poll = deadline,
            }
            state.reads.take_due(
                now,
                age,
                &mut warrenguard_transport::drain_policy::stampede_fraction,
            )
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = handle;
            false
        }
    })
}

/// Hands the tunnel the signed exit list body Swift read for
/// [`warren_tunnel_exit_list_read_due`]. The list is verified against the
/// baked server pin and held in the App Group when newer than the one held,
/// with or without a session. Returns [`EXIT_LIST_SELECT_AGAIN`] when the
/// session must be restarted to be selected again, [`EXIT_LIST_KEEP`]
/// otherwise (a body that does not verify included: it counts as a failed
/// read, and no session keeps), `-1` on invalid input.
///
/// # Safety
/// `handle` may be null. When non-null it must be a valid pointer from
/// [`warren_tunnel_start`]. `body` must be a valid null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_offer_exit_list(
    handle: *mut WarrenTunnelHandle,
    body: *const c_char,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if body.is_null() {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller guarantees a valid null-terminated string.
            let raw = unsafe { std::ffi::CStr::from_ptr(body) }.to_str().ok();
            let dir = exit_list_reads().dir.clone();
            let answered = match (raw, dir.as_deref()) {
                (Some(raw), Some(dir)) => match crate::warren_exit_list::offer(
                    dir,
                    raw,
                    crate::warren_product_config::WARREN_SERVER_PUBKEY_HEX,
                    now_secs(),
                ) {
                    Ok(_) => true,
                    Err(e) => {
                        // Redacted Display: no key material.
                        tracing::warn!(error = %e, "Warren exit list refused; keeping the one held");
                        false
                    }
                },
                _ => false,
            };
            exit_list_reads()
                .reads
                .answered(answered, std::time::Instant::now());
            // SAFETY: caller upholds the handle invariant (null or live).
            match unsafe { clone_arc_from_raw(handle) } {
                Some(arc) => exit_list_verdict(&arc, answered),
                None => {
                    // No session to judge: the list is held for the next one.
                    let _ = load_exit_list();
                    EXIT_LIST_KEEP
                }
            }
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = handle;
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Reports that the read [`warren_tunnel_exit_list_read_due`] asked for
/// failed. The list held is judged again, since its marks age with time.
/// Returns as [`warren_tunnel_offer_exit_list`] does.
///
/// # Safety
/// `handle` may be null. When non-null it must be a valid pointer from
/// [`warren_tunnel_start`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_exit_list_read_failed(
    handle: *mut WarrenTunnelHandle,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            exit_list_reads()
                .reads
                .answered(false, std::time::Instant::now());
            // SAFETY: caller upholds the handle invariant (null or live).
            unsafe { clone_arc_from_raw(handle) }
                .map_or(EXIT_LIST_KEEP, |arc| exit_list_verdict(&arc, false))
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = handle;
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Whether the session runs outside the location the user pinned, because
/// the signed exit list withdraws every usable exit there: the app tells the
/// user the chosen location is under maintenance. One relaxed atomic load.
#[unsafe(no_mangle)]
pub extern "C" fn warren_tunnel_off_pin() -> bool {
    crate::ffi_guard(false, || OFF_PIN.load(std::sync::atomic::Ordering::Relaxed))
}

/// Reports a network path change (Wi-Fi to cellular and back) from the Swift
/// `NWPathMonitor` observer to the migration watchdog, which rebinds the live
/// QUIC endpoint and revalidates the path instead of re-handshaking. Escalates
/// to the existing reconnect path when the path cannot be revalidated, so this
/// never replaces the Swift state machine, it front-runs it.
///
/// Handle-free on purpose: the observer watches the whole extension and has no
/// tunnel handle. A no-op when no tunnel session is running.
#[unsafe(no_mangle)]
pub extern "C" fn warren_tunnel_notify_path_change() {
    crate::ffi_guard((), || {
        #[cfg(any(all(target_os = "ios", feature = "tunnel"), test))]
        notify_path_change();
    })
}

/// Reads the current tunnel status into `out_status`.
///
/// Returns `0` on success, `-1` on invalid input.
///
/// # Safety
/// `handle` may be null (status reports `Disconnected`). When non-null
/// it must be a valid pointer from [`warren_tunnel_start`].
/// `out_status` must point to a writable `WarrenTunnelStatusC`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_status(
    handle: *mut WarrenTunnelHandle,
    out_status: *mut WarrenTunnelStatusC,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if out_status.is_null() {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        let status = if handle.is_null() {
            WarrenTunnelStatusC {
                state: WarrenTunnelStateC::Disconnected,
                bytes_in: 0,
                bytes_out: 0,
                connected_duration_seconds: 0,
                failover_count: 0,
            }
        } else {
            // SAFETY: caller upholds the handle invariant (non-null, live).
            // `clone_arc_from_raw` returns None only on null, which the
            // outer `if handle.is_null()` already excluded, so unwrap is
            // unreachable in practice.
            let arc = unsafe { clone_arc_from_raw(handle) }.unwrap_or_else(|| {
                unreachable!("handle non-null but clone_arc_from_raw returned None")
            });
            let state = arc.state_snapshot();
            let connected_at = arc
                .connected_at_secs
                .load(std::sync::atomic::Ordering::Relaxed);
            let duration = if connected_at == 0 || state != WarrenTunnelStateC::Connected {
                0
            } else {
                now_secs().saturating_sub(connected_at)
            };
            WarrenTunnelStatusC {
                state,
                bytes_in: arc.bytes_in.load(std::sync::atomic::Ordering::Relaxed),
                bytes_out: arc.bytes_out.load(std::sync::atomic::Ordering::Relaxed),
                connected_duration_seconds: duration,
                failover_count: arc
                    .failover_count
                    .load(std::sync::atomic::Ordering::Relaxed),
            }
        };
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        let status = {
            let _ = handle;
            WarrenTunnelStatusC {
                state: WarrenTunnelStateC::Disconnected,
                bytes_in: 0,
                bytes_out: 0,
                connected_duration_seconds: 0,
                failover_count: 0,
            }
        };
        // SAFETY: caller-provided writable buffer (precondition).
        unsafe {
            std::ptr::write(out_status, status);
        }
        RC_OK
    })
}

/// Registers a callback invoked on tunnel events (connected,
/// disconnected, reconnecting, failover, NAT-PMP events).
///
/// Replaces any previously registered callback. Passing a null
/// callback clears the registration.
///
/// Returns `0` on success.
///
/// # Safety
/// `handle` must be a valid pointer from [`warren_tunnel_start`].
/// `callback` (if non-null) must outlive the call to
/// [`warren_tunnel_stop`]. `context` is passed back unchanged ; lifetime
/// is the caller's responsibility.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_set_event_callback(
    handle: *mut WarrenTunnelHandle,
    callback: WarrenTunnelEventCallback,
    context: *mut c_void,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if handle.is_null() {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the handle invariant (non-null, live).
            let Some(arc) = (unsafe { clone_arc_from_raw(handle) }) else {
                return RC_INVALID_INPUT;
            };
            {
                let Ok(mut slot) = arc.event_callback.lock() else {
                    return RC_INVALID_INPUT;
                };
                *slot = Some(handle_impl::CallbackEntry { callback, context });
            }
            // A wallet known to be banned is refused before the session task's
            // first await, which can run before Swift registers this callback:
            // the ban event would then reach nobody, and Swift would show the
            // state with neither the reason nor the lapse. Replayed here; a second
            // copy of the same event is harmless.
            if arc.state.load(std::sync::atomic::Ordering::Relaxed)
                == WarrenTunnelStateC::Banned as u8
            {
                arc.fire_ban_event();
            }
            RC_OK
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = (handle, callback, context);
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Registers a callback that ships outbound IP packets to Swift for
/// `NEPacketTunnelFlow.writePackets`. Replaces any previously
/// registered callback.
///
/// Returns `0` on success, `-1` on null handle.
///
/// # Safety
/// Same invariants as [`warren_tunnel_set_event_callback`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_set_outbound_callback(
    handle: *mut WarrenTunnelHandle,
    callback: WarrenTunnelOutboundCallback,
    context: *mut c_void,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if handle.is_null() {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the handle invariant (non-null, live).
            let Some(arc) = (unsafe { clone_arc_from_raw(handle) }) else {
                return RC_INVALID_INPUT;
            };
            let Ok(mut slot) = arc.outbound_callback.lock() else {
                return RC_INVALID_INPUT;
            };
            *slot = Some(handle_impl::CallbackEntry { callback, context });
            RC_OK
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = (handle, callback, context);
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Registers a callback invoked when the multi-hop circuit reports a
/// fresh exit-allocated IPv4 (`IpAssign`). The Swift side re-applies the
/// `NEPacketTunnelNetworkSettings` with the new address. Replaces any
/// previously registered callback. Passing a null callback is rejected
/// (use a no-op from Swift to clear).
///
/// Returns `0` on success, `-1` on null handle.
///
/// # Safety
/// Same invariants as [`warren_tunnel_set_event_callback`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_set_ip_assign_callback(
    handle: *mut WarrenTunnelHandle,
    callback: WarrenTunnelIpAssignCallback,
    context: *mut c_void,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if handle.is_null() {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the handle invariant (non-null, live).
            let Some(arc) = (unsafe { clone_arc_from_raw(handle) }) else {
                return RC_INVALID_INPUT;
            };
            let Ok(mut slot) = arc.ip_assign_callback.lock() else {
                return RC_INVALID_INPUT;
            };
            *slot = Some(handle_impl::CallbackEntry { callback, context });
            RC_OK
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = (handle, callback, context);
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Pushes an inbound IP packet onto the tunnel uplink queue. Called
/// by Swift after each `NEPacketTunnelFlow.readPackets` completion.
///
/// `data` is borrowed for the duration of this call ; Rust copies the
/// bytes before returning.
///
/// Returns `0` on success, `-1` on null handle / null data / zero
/// length.
///
/// # Safety
/// `handle` must be a valid pointer from [`warren_tunnel_start`].
/// `data` must point to at least `len` bytes of readable memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_inject_inbound_packet(
    handle: *mut WarrenTunnelHandle,
    data: *const u8,
    len: usize,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        if handle.is_null() || data.is_null() || len == 0 {
            return RC_INVALID_INPUT;
        }
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the handle invariant (non-null, live)
            // and the data buffer invariant (non-null, `len` bytes readable).
            let Some(arc) = (unsafe { clone_arc_from_raw(handle) }) else {
                return RC_INVALID_INPUT;
            };
            // SAFETY: `data` is non-null and points to `len` readable bytes for
            // this call (caller precondition); the bytes are copied at once.
            let packet = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
            arc.bytes_in
                .fetch_add(len as u64, std::sync::atomic::Ordering::Relaxed);
            arc.tun.inject_inbound(packet);
            RC_OK
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = (handle, data, len);
            RC_TUNNEL_FEATURE_DISABLED
        }
    })
}

/// Verifies a freshly fetched multi-hop directory and returns its trusted
/// `generation`, or `-1` on any verification / expiry / rollback failure.
/// Handle-free: used by the Swift periodic-refresh loop to decide whether
/// the fleet changed (a higher generation than the running session's) and a
/// re-selection is warranted, without disturbing the live tunnel.
///
/// Does NOT raise the persisted anti-rollback high-water mark (it only reads
/// it for the rollback gate); the mark is raised only on a successful
/// connect, so a periodic check of an inflated-generation forgery cannot
/// poison it. `generation_state_path` may be null (gate then reads as 0).
///
/// # Safety
/// `directory_json` must be a valid null-terminated UTF-8 C string.
/// `generation_state_path`, when non-null, must be a valid null-terminated
/// UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_multihop_check_generation(
    directory_json: *const c_char,
    generation_state_path: *const c_char,
) -> i64 {
    crate::ffi_guard(-1, || {
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the null-termination + UTF-8 invariant.
            let Some(json) = (unsafe { cstr_to_str(directory_json) }) else {
                return -1;
            };
            // SAFETY: `generation_state_path` is null or a valid null-terminated
            // C string for this call (caller precondition).
            let min_generation = unsafe { cstr_to_str(generation_state_path) }
                .map(std::path::PathBuf::from)
                .as_deref()
                .map(crate::warren_multihop_generation::read_high_water)
                .unwrap_or(0);
            match crate::warren_multihop_directory::verify_generation(
                json,
                now_secs(),
                min_generation,
            ) {
                Ok(generation) => i64::try_from(generation).unwrap_or(i64::MAX),
                Err(_) => -1,
            }
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = (directory_json, generation_state_path);
            -1
        }
    })
}

/// Take (and clear) the JSON details of the last exit-pubkey TOFU mismatch
/// recorded on `handle`, if any. Returns a heap C string
/// `{"exit_id","observed","pinned","country"}` the caller MUST free via
/// `warren_wallet_free_mnemonic`, or null when there is no pending mismatch.
/// Swift calls this after a connection failure to decide whether to present
/// the Trust / Report / Reject alert.
///
/// # Safety
/// `handle` must be null or a live pointer returned by
/// [`warren_tunnel_start`] and not yet stopped.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_tunnel_take_pin_mismatch(
    handle: *mut WarrenTunnelHandle,
) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            if handle.is_null() {
                return std::ptr::null_mut();
            }
            // SAFETY: caller upholds the handle invariant (non-null, live).
            let Some(arc) = (unsafe { clone_arc_from_raw(handle) }) else {
                return std::ptr::null_mut();
            };
            match arc.take_pin_mismatch() {
                Some(json) => match std::ffi::CString::new(json) {
                    Ok(c) => c.into_raw(),
                    Err(_) => std::ptr::null_mut(),
                },
                None => std::ptr::null_mut(),
            }
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = handle;
            std::ptr::null_mut()
        }
    })
}

/// Trust a (possibly new) exit pubkey for `exit_id`, overwriting any
/// existing pin in the App Group store at `pin_store_path`. Called when the
/// user accepts a mismatch ("Trust new key") or to pre-seed a pin. All
/// string args are null-terminated hex / UTF-8. Returns 0 on success,
/// -1 on invalid input.
///
/// # Safety
/// Each non-null pointer must be a valid null-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_pin_trust(
    pin_store_path: *const c_char,
    exit_id_hex: *const c_char,
    pubkey_hex: *const c_char,
    country_code: *const c_char,
) -> c_int {
    crate::ffi_guard(RC_INTERNAL_ERROR, || {
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: each pointer is null or a valid null-terminated C string
            // (caller precondition); `cstr_to_str` returns None on null.
            let (path, exit_id, pubkey, country) = unsafe {
                (
                    cstr_to_str(pin_store_path),
                    cstr_to_str(exit_id_hex),
                    cstr_to_str(pubkey_hex),
                    cstr_to_str(country_code),
                )
            };
            let (Some(path), Some(exit_id), Some(pubkey)) = (path, exit_id, pubkey) else {
                return RC_INVALID_INPUT;
            };
            let country = country.unwrap_or("");
            crate::warren_pin_store::trust(
                std::path::Path::new(path),
                exit_id,
                pubkey,
                country,
                now_secs(),
            );
            RC_OK
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = (pin_store_path, exit_id_hex, pubkey_hex, country_code);
            RC_INVALID_INPUT
        }
    })
}

/// Clear all exit-pubkey pins in the App Group store at `pin_store_path`.
/// Backs the Settings "Reset pinned exit keys" action. Returns the number
/// of pins dropped (>= 0), or -1 on invalid input.
///
/// # Safety
/// `pin_store_path` must be a valid null-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_pin_reset(pin_store_path: *const c_char) -> i64 {
    crate::ffi_guard(-1, || {
        #[cfg(all(target_os = "ios", feature = "tunnel"))]
        {
            // SAFETY: caller upholds the null-termination + UTF-8 invariant.
            let Some(path) = (unsafe { cstr_to_str(pin_store_path) }) else {
                return -1;
            };
            i64::try_from(crate::warren_pin_store::reset(std::path::Path::new(path)))
                .unwrap_or(i64::MAX)
        }
        #[cfg(not(all(target_os = "ios", feature = "tunnel")))]
        {
            let _ = pin_store_path;
            -1
        }
    })
}

// ---- Internal helpers (private) ----

/// Decodes a null-terminated C string to a Rust `&str` for marshalling.
/// Returns `None` on null pointer or invalid UTF-8.
///
/// # Safety
/// `ptr` must be null or point to a valid null-terminated C string for
/// the duration of the returned reference's lifetime.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller upholds the lifetime + null-termination invariant.
    unsafe { CStr::from_ptr(ptr) }.to_str().ok()
}

/// Clones the `Arc` from an opaque FFI handle pointer without transferring
/// ownership or producing a `&'static` reference.
///
/// The three-step pattern (`from_raw` → `clone` → `into_raw`) is the
/// canonical safe way to borrow an `Arc` through a raw pointer:
/// 1. `Arc::from_raw` reinterprets the pointer as a live `Arc` - this does
///    NOT decrement the ref-count on its own.
/// 2. `Arc::clone` bumps the ref-count, producing an independent owned copy.
/// 3. `Arc::into_raw` converts the original back to a raw pointer, keeping the
///    ref-count balanced.
///
/// The returned `Arc` holds a ref-count increment that is released when it
/// drops at the end of the FFI call. If `warren_tunnel_stop` runs concurrently
/// and drops the `Box<Arc<…>>`, the ref-count reaches zero only after the
/// cloned `Arc` also drops, so the underlying `WarrenTunnelHandleImpl` is
/// never freed while we are using it.
///
/// Returns `None` on null input.
///
/// # Safety
/// `handle` must be null or point to a `Box<Arc<WarrenTunnelHandleImpl>>` that
/// was produced by [`warren_tunnel_start`].  The pointer itself must be valid
/// for a non-atomic read at the time of this call (i.e. the `Box` has not yet
/// been freed - `warren_tunnel_stop` has not been called).
#[cfg(all(target_os = "ios", feature = "tunnel"))]
unsafe fn clone_arc_from_raw(
    handle: *mut WarrenTunnelHandle,
) -> Option<std::sync::Arc<handle_impl::WarrenTunnelHandleImpl>> {
    if handle.is_null() {
        return None;
    }
    // SAFETY: caller guarantees `handle` came from `warren_tunnel_start` and
    // is still live. The handle is a `Box<Arc<T>>` raw pointer, so we read
    // through it to reach the inner Arc and clone it (atomic ref-count bump).
    // The Box allocation itself is untouched - only `warren_tunnel_stop`
    // reconstitutes it via `Box::from_raw`.
    let box_ptr = handle as *const std::sync::Arc<handle_impl::WarrenTunnelHandleImpl>;
    // SAFETY: see above; the box is live, so reading the `Arc` it holds is
    // sound, and cloning it only bumps the atomic count.
    let cloned = unsafe { (*box_ptr).clone() };
    Some(cloned)
}

/// The opaque handle Swift holds for a started session.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn into_ffi_handle(
    arc: std::sync::Arc<handle_impl::WarrenTunnelHandleImpl>,
) -> *mut WarrenTunnelHandle {
    Box::into_raw(Box::new(arc)) as *mut WarrenTunnelHandle
}

/// Seconds since Unix epoch, monotonic-ish.
#[cfg(all(target_os = "ios", feature = "tunnel"))]
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    // ---- The exit list's reads follow what the tunnel is doing ----

    /// A session down for any reason a list can change reads the list on
    /// the outage schedule; one that ended on a verdict no list changes
    /// reads nothing.
    #[test]
    fn only_a_session_ended_on_a_verdict_no_list_changes_stops_the_list_reads() {
        use super::WarrenTunnelStateC as S;
        use crate::warren_exit_list::TunnelPhase;

        assert_eq!(super::exit_list_phase(S::Connected as u8), TunnelPhase::Up);
        for down in [S::Disconnected, S::Connecting, S::Reconnecting, S::Failed] {
            assert_eq!(
                super::exit_list_phase(down as u8),
                TunnelPhase::Down,
                "{down:?}"
            );
        }
        for ended in [
            S::Unauthorized,
            S::Banned,
            S::DeviceLimit,
            S::TokensRefused,
            S::DeviceRevoked,
            S::NoSessionToken,
            S::ClockSkew,
            S::DeviceRevocationUnconfirmed,
        ] {
            assert_eq!(
                super::exit_list_phase(ended as u8),
                TunnelPhase::Unwanted,
                "{ended:?}"
            );
        }
    }

    // ---- Panics: an entry point answers one with its failure value ----

    unsafe extern "C" fn ignore_event(
        _: *const super::WarrenTunnelEventC,
        _: *mut std::ffi::c_void,
    ) {
    }
    unsafe extern "C" fn ignore_packet(_: *const u8, _: usize, _: *mut std::ffi::c_void) {}
    unsafe extern "C" fn ignore_assign(
        _: *const super::WarrenTunnelIpAssignC,
        _: *mut std::ffi::c_void,
    ) {
    }

    /// A panic in a body called by the packet tunnel extension used to abort
    /// the extension, and the tunnel with it.
    #[test]
    fn every_tunnel_entry_point_returns_its_failure_value_when_its_body_panics() {
        use crate::panic_probe::panicking;
        use std::ptr::{null, null_mut};

        let handle = null_mut();
        // SAFETY: under the probe each body panics before reading a pointer.
        unsafe {
            assert_eq!(
                panicking(|| super::warren_tunnel_path_health()),
                (super::PATH_HEALTH_HEALTHY, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_daita_active()),
                (false, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_post_quantum_sealed()),
                (false, true)
            );
            let (started, caught) = panicking(|| super::warren_tunnel_start(null(), -1));
            assert!(started.is_null() && caught);
            assert_eq!(panicking(|| super::warren_tunnel_stop(handle)), ((), true));
            assert_eq!(
                panicking(|| super::warren_tunnel_pause(handle)),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_resume(handle)),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_reconnect(handle)),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_notify_path_change()),
                ((), true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_status(handle, null_mut())),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_set_event_callback(
                    handle,
                    ignore_event,
                    null_mut()
                )),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_set_outbound_callback(
                    handle,
                    ignore_packet,
                    null_mut()
                )),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_set_ip_assign_callback(
                    handle,
                    ignore_assign,
                    null_mut()
                )),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| super::warren_tunnel_inject_inbound_packet(handle, null(), 0)),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(
                panicking(|| super::warren_multihop_check_generation(null(), null())),
                (-1, true)
            );
            let (mismatch, caught) = panicking(|| super::warren_tunnel_take_pin_mismatch(handle));
            assert!(mismatch.is_null() && caught);
            assert_eq!(
                panicking(|| super::warren_pin_trust(null(), null(), null(), null())),
                (super::RC_INTERNAL_ERROR, true)
            );
            assert_eq!(panicking(|| super::warren_pin_reset(null())), (-1, true));
        }
    }

    // ---- Seal: which exits a session reaches under the post-quantum KEM ----

    const PQ_EXIT: [u8; 16] = [1; 16];
    const CLASSICAL_EXIT: [u8; 16] = [2; 16];

    #[test]
    fn an_exit_dialled_with_an_ml_kem_key_is_sealed_post_quantum() {
        let mut ledger = super::SealLedger::new();
        ledger.record(PQ_EXIT, Some(&[7; 1184]));
        ledger.record(CLASSICAL_EXIT, None);

        assert!(ledger.is_post_quantum(PQ_EXIT));
        assert!(!ledger.is_post_quantum(CLASSICAL_EXIT));
        assert!(!ledger.is_post_quantum([3; 16]), "an exit never dialled");
    }

    /// The engine treats empty key material as no key and seals classically.
    #[test]
    fn an_empty_ml_kem_key_is_the_classical_seal() {
        let mut ledger = super::SealLedger::new();
        ledger.record(PQ_EXIT, Some(&[]));

        assert!(!ledger.is_post_quantum(PQ_EXIT));
    }

    /// A directory that stops covering an exit's ML-KEM key moves its next
    /// dial back to the classical seal.
    #[test]
    fn the_latest_target_for_an_exit_decides_its_seal() {
        let mut ledger = super::SealLedger::new();
        ledger.record(PQ_EXIT, Some(&[7; 1184]));
        ledger.record(PQ_EXIT, None);

        assert!(!ledger.is_post_quantum(PQ_EXIT));
    }

    #[test]
    fn a_new_tunnel_forgets_the_seals_of_the_last_one() {
        let mut ledger = super::SealLedger::new();
        ledger.record(PQ_EXIT, Some(&[7; 1184]));
        ledger.clear();

        assert!(!ledger.is_post_quantum(PQ_EXIT));
    }

    #[test]
    fn no_session_is_reported_sealed_post_quantum_before_one_is_up() {
        assert!(!super::warren_tunnel_post_quantum_sealed());
    }

    // ---- Wallet identity: the tunnel signs as the address the app shows ----

    #[test]
    fn the_tunnel_signs_as_the_wallet_address_the_app_shows() {
        let mnemonic = std::ffi::CString::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap();
        let mut seed = [0u8; 32];
        // SAFETY: a valid C string and a 32-byte output buffer.
        let rc = unsafe {
            crate::warren_wallet_ffi::warren_wallet_seed_from_mnemonic(
                mnemonic.as_ptr(),
                seed.as_mut_ptr(),
            )
        };
        assert_eq!(rc, 0);
        let mut shown = [0u8; 32];
        // SAFETY: two 32-byte buffers.
        let rc = unsafe {
            crate::warren_wallet_ffi::warren_wallet_derive_pubkey(seed.as_ptr(), shown.as_mut_ptr())
        };
        assert_eq!(rc, 0);

        let signing = super::tunnel_signing_key(&seed);

        assert_eq!(
            signing.verifying_key().to_bytes(),
            shown,
            "the tunnel must sign, mint and poll standing as the subscribed wallet"
        );
    }

    // ---- Drain notices: which exit a drain moves the session off ----

    /// A notice as the engine publishes it: the exit that sealed it and the
    /// advisory's deadline.
    type Notice = ([u8; 16], u64);

    const FIRST_EXIT: [u8; 16] = [1; 16];
    const SECOND_EXIT: [u8; 16] = [2; 16];

    fn leave(notice: Notice, acted_on: &mut Option<Notice>, in_use: [u8; 16]) -> Option<[u8; 16]> {
        super::exit_to_leave(notice, notice.0, acted_on, in_use)
    }

    #[test]
    fn a_drain_moves_the_session_off_the_exit_that_sealed_it_once() {
        let mut acted_on = None;
        let drain = (FIRST_EXIT, 1_000);

        assert_eq!(leave(drain, &mut acted_on, FIRST_EXIT), Some(FIRST_EXIT));
        assert_eq!(
            leave(drain, &mut acted_on, FIRST_EXIT),
            None,
            "the exit re-sends its advisory until the session has left"
        );
    }

    #[test]
    fn the_exit_moved_to_announcing_the_same_drain_is_left_too() {
        // A soft drain has no deadline of its own, so two exits drained that
        // way announce identical advisories.
        let mut acted_on = None;
        assert_eq!(
            leave((FIRST_EXIT, u64::MAX), &mut acted_on, FIRST_EXIT),
            Some(FIRST_EXIT)
        );

        assert_eq!(
            leave((SECOND_EXIT, u64::MAX), &mut acted_on, SECOND_EXIT),
            Some(SECOND_EXIT)
        );
    }

    #[test]
    fn a_drain_from_an_exit_the_session_already_left_changes_nothing() {
        let mut acted_on = None;

        assert_eq!(leave((FIRST_EXIT, 1_000), &mut acted_on, SECOND_EXIT), None);
        assert_eq!(acted_on, None, "nothing was acted on");
    }

    // ---- Path health: what the goodput prober's verdict crosses as ----

    /// Swift decodes the verdict by raw value, so these three numbers are the
    /// contract. A renumbering would silently turn one degradation into
    /// another, or a real one into "healthy", which is the state the whole
    /// banner exists to contradict.
    #[test]
    fn the_path_health_codes_are_the_ones_swift_decodes() {
        assert_eq!(super::PATH_HEALTH_HEALTHY, 0);
        assert_eq!(super::PATH_HEALTH_DEGRADED_LARGE, 1);
        assert_eq!(super::PATH_HEALTH_DEGRADED_BOTH, 2);
    }

    /// Healthy while nothing has measured anything, so a build with no
    /// session can never report a tunnel as degraded.
    #[test]
    fn nothing_is_reported_as_degraded_before_a_session_has_measured() {
        assert_eq!(
            super::warren_tunnel_path_health(),
            super::PATH_HEALTH_HEALTHY
        );
    }

    // ---- Terminal verdict: what the app is told a finished session ended as ----

    /// A policy refusal used to end the session as a plain `Disconnected`, so
    /// the app could only say the tunnel went down. The desktop daemon names
    /// the lapsed subscription for exactly these two reasons
    /// (`reject_error`'s `[EXPIRED_ACCOUNT]` arm) and so must iOS.
    #[test]
    fn a_refused_session_ends_unauthorized_rather_than_merely_disconnected() {
        let (state, event) = super::terminal_for(super::TerminalVerdict::Unauthorized);
        assert_eq!(state, super::WarrenTunnelStateC::Unauthorized);
        assert_eq!(event, super::WarrenTunnelEventTagC::EventUnauthorized);
    }

    /// A ban is a suspension, which neither the expiry prompt nor a plain
    /// disconnect describes: it ends on a state and an event of its own.
    #[test]
    fn a_banned_session_ends_banned() {
        let (state, event) = super::terminal_for(super::TerminalVerdict::Banned);
        assert_eq!(state, super::WarrenTunnelStateC::Banned);
        assert_eq!(event, super::WarrenTunnelEventTagC::EventBanned);
    }

    /// The exit's CRL rejection is the ban verdict, whatever reason code it
    /// sealed: the code only picks the message.
    #[cfg(feature = "tunnel")]
    #[test]
    fn an_exit_ban_rejection_is_the_ban_verdict() {
        use warrenguard_multihop::RejectionReason;

        for code in [0, 1, 200] {
            assert_eq!(
                super::TerminalVerdict::from(Some(RejectionReason::Banned(code))),
                super::TerminalVerdict::Banned
            );
        }
    }

    /// A device limit is not an expiry: the expiry prompt would send a paying
    /// user to renew for nothing, so it ends on the device limit verdict.
    #[cfg(feature = "tunnel")]
    #[test]
    fn a_device_limit_is_not_called_an_expiry() {
        use warrenguard_multihop::RejectionReason;

        for reason in [RejectionReason::DeviceLimit, RejectionReason::SerialInUse] {
            assert_eq!(
                super::TerminalVerdict::from(Some(reason)),
                super::TerminalVerdict::DeviceLimit,
                "{reason:?}"
            );
        }
    }

    /// A walk no refusal of which said why ends on a state of its own, so the
    /// app can read it against the subscription it knows.
    #[cfg(feature = "tunnel")]
    #[test]
    fn a_token_walk_no_refusal_explained_ends_on_its_own_verdict() {
        use warrenguard_multihop::RejectionReason;

        assert_eq!(
            super::TerminalVerdict::from(Some(RejectionReason::TokensRefusedWithoutReason)),
            super::TerminalVerdict::TokensRefused
        );
    }

    /// The unexplained token walk ends on a state and an event of its own, which
    /// the app reads against the subscription it knows.
    #[test]
    fn a_session_whose_tokens_were_refused_without_reason_ends_on_its_own_state() {
        let (state, event) = super::terminal_for(super::TerminalVerdict::TokensRefused);
        assert_eq!(state, super::WarrenTunnelStateC::TokensRefused);
        assert_eq!(event, super::WarrenTunnelEventTagC::EventTokensRefused);
        assert_eq!(
            (state as i32, event as i32),
            (8, 13),
            "WarrenQuinnAdapter reads these values from the generated header"
        );
    }

    /// The device limit ends on a state and an event of its own, which the app
    /// shows as too many devices rather than a plain disconnect.
    #[test]
    fn a_session_at_the_device_limit_ends_on_the_device_limit() {
        let (state, event) = super::terminal_for(super::TerminalVerdict::DeviceLimit);
        assert_eq!(state, super::WarrenTunnelStateC::DeviceLimit);
        assert_eq!(event, super::WarrenTunnelEventTagC::EventDeviceLimit);
        assert_eq!(
            (state as i32, event as i32),
            (7, 12),
            "WarrenQuinnAdapter reads these values from the generated header"
        );
    }

    /// A device revoked from another device of the account ends on a state
    /// and an event of its own, which the app shows with its revoked screen.
    #[test]
    fn a_session_of_a_revoked_device_ends_revoked() {
        let (state, event) = super::terminal_for(super::TerminalVerdict::DeviceRevoked);
        assert_eq!(state, super::WarrenTunnelStateC::DeviceRevoked);
        assert_eq!(event, super::WarrenTunnelEventTagC::EventDeviceRevoked);
        assert_eq!(
            (state as i32, event as i32),
            (9, 14),
            "WarrenQuinnAdapter reads these values from the generated header"
        );
    }

    /// A device clock two exits refused ends on a state and an event of its
    /// own, on which the app asks for automatic date and time.
    #[test]
    fn a_refused_device_clock_ends_on_its_own_state() {
        let (state, event) = super::terminal_for(super::TerminalVerdict::ClockSkew);
        assert_eq!(state, super::WarrenTunnelStateC::ClockSkew);
        assert_eq!(event, super::WarrenTunnelEventTagC::EventClockSkew);
        assert_eq!(
            (state as i32, event as i32),
            (11, 16),
            "WarrenQuinnAdapter reads these values from the generated header"
        );
    }

    /// A revocation the account wallet did not sign ends on a state and an
    /// event of its own, on which the app keeps the wallet; only a signed one
    /// reaches the revoked view.
    #[test]
    fn only_a_signed_revocation_ends_on_the_revoked_state() {
        assert_eq!(
            super::revocation_verdict(true),
            super::TerminalVerdict::DeviceRevoked
        );
        assert_eq!(
            super::revocation_verdict(false),
            super::TerminalVerdict::DeviceRevocationUnconfirmed
        );
        let (state, event) =
            super::terminal_for(super::TerminalVerdict::DeviceRevocationUnconfirmed);
        assert_eq!(
            state,
            super::WarrenTunnelStateC::DeviceRevocationUnconfirmed
        );
        assert_eq!(
            event,
            super::WarrenTunnelEventTagC::EventDeviceRevocationUnconfirmed
        );
        assert_eq!(
            (state as i32, event as i32),
            (12, 17),
            "WarrenQuinnAdapter reads these values from the generated header"
        );
    }

    /// One exit refusing this device's time may be that exit's clock, so the
    /// session ends as an ordinary one and the app redials; a second,
    /// different exit names the device clock, until a setup is admitted.
    #[test]
    fn the_device_clock_is_blamed_only_once_two_exits_refused_it() {
        use warrenguard_multihop::{ClockSkewTally, ExitId, RejectionReason};

        let mut tally = ClockSkewTally::default();
        let first = ExitId::from_bytes([1; 16]);
        let second = ExitId::from_bytes([2; 16]);
        let clock = Some(RejectionReason::ClockSkew);

        assert_eq!(
            super::refusal_verdict(&mut tally, clock, first),
            super::TerminalVerdict::Ordinary
        );
        assert_eq!(
            super::refusal_verdict(&mut tally, Some(RejectionReason::SetupReplayed), second),
            super::TerminalVerdict::Ordinary,
            "only a clock refusal counts"
        );
        assert_eq!(
            super::refusal_verdict(&mut tally, clock, second),
            super::TerminalVerdict::ClockSkew
        );
        tally.admitted();
        assert_eq!(
            super::refusal_verdict(&mut tally, clock, first),
            super::TerminalVerdict::Ordinary,
            "an admitted setup clears the earlier refusals"
        );
        assert_eq!(
            super::refusal_verdict(&mut tally, Some(RejectionReason::DeviceLimit), first),
            super::TerminalVerdict::DeviceLimit,
            "every other refusal keeps its own verdict"
        );
    }

    /// A session no token admitted ends on a state and an event of its own,
    /// on which the screens offer the account's devices.
    #[test]
    fn a_session_no_token_admitted_ends_on_its_own_state() {
        let (state, event) = super::terminal_for(super::TerminalVerdict::NoSessionToken);
        assert_eq!(state, super::WarrenTunnelStateC::NoSessionToken);
        assert_eq!(event, super::WarrenTunnelEventTagC::EventNoSessionToken);
        assert_eq!(
            (state as i32, event as i32),
            (10, 15),
            "WarrenQuinnAdapter reads these values from the generated header"
        );
    }

    /// The supervisor's own stop for want of a token: every token held
    /// elsewhere is the device limit, any other cause is no session token,
    /// and any other stop says nothing the refusal does not.
    #[cfg(feature = "tunnel")]
    #[test]
    fn a_supervisor_stopped_for_want_of_a_token_names_why() {
        use warrenguard_transport::multihop::{MultiHopError, NoSessionTokenCause};

        assert_eq!(
            super::supervisor_stop_verdict(&MultiHopError::NoSessionToken(
                NoSessionTokenCause::AllInUse
            )),
            Some(super::TerminalVerdict::DeviceLimit)
        );
        for cause in [NoSessionTokenCause::Empty, NoSessionTokenCause::AllRefused] {
            assert_eq!(
                super::supervisor_stop_verdict(&MultiHopError::NoSessionToken(cause)),
                Some(super::TerminalVerdict::NoSessionToken),
                "{cause:?}"
            );
        }
        assert_eq!(
            super::supervisor_stop_verdict(&MultiHopError::NoSession),
            None
        );
    }

    /// Everything that is not a refusal of this account: the user
    /// disconnected, the tunnel was torn down, or the refusal was an exhausted
    /// address pool, which an expiry prompt would misdescribe.
    #[test]
    fn anything_else_ends_plainly_disconnected() {
        let (state, event) = super::terminal_for(super::TerminalVerdict::Ordinary);
        assert_eq!(state, super::WarrenTunnelStateC::Disconnected);
        assert_eq!(event, super::WarrenTunnelEventTagC::EventDisconnected);
    }

    // ---- Migration watchdog: the Swift path-change fan-in ----

    /// The exported notify function is the only thing that turns an iOS path
    /// change into a QUIC migration, so it must wake the very channel
    /// `MigrationIo::next_route_event` consumes. Exercises the production
    /// install / notify / await / clear path, no tunnel involved.
    #[tokio::test]
    async fn path_change_notification_feeds_the_watchdog() {
        let mut route_events = super::install_path_change_channel();

        super::warren_tunnel_notify_path_change();

        let woke = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::next_path_change(&mut route_events),
        )
        .await
        .expect("the exported notify must wake the watchdog's event source");
        assert!(woke, "a path change is a wake, never a source close");

        // Teardown: with the sender dropped the source reports closed, which is
        // how `run_watchdog` stops instead of probing a dead tunnel forever.
        super::clear_path_change_channel();
        let alive = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::next_path_change(&mut route_events),
        )
        .await
        .expect("a closed source must resolve at once, not hang the watchdog");
        assert!(
            !alive,
            "clearing the channel must report the source closed so the loop exits"
        );
    }

    // ---- Borrowing the handle from its raw pointer ----

    /// `clone_arc_from_raw` hands out a counted reference to the live handle
    /// without taking the one the box owns, and refuses a null pointer.
    #[cfg(all(target_os = "ios", feature = "tunnel"))]
    #[test]
    fn clone_arc_from_raw_borrows_the_live_handle_and_refuses_null() {
        let arc = std::sync::Arc::new(
            super::handle_impl::WarrenTunnelHandleImpl::new().expect("runtime"),
        );
        let original = std::sync::Arc::as_ptr(&arc);
        let handle = super::into_ffi_handle(arc);

        // SAFETY: `handle` is live until the stop below.
        let borrowed = unsafe { super::clone_arc_from_raw(handle) }.expect("live handle");
        assert_eq!(std::sync::Arc::as_ptr(&borrowed), original);
        assert_eq!(std::sync::Arc::strong_count(&borrowed), 2);
        drop(borrowed);

        // SAFETY: a null pointer is the documented refusal case.
        assert!(unsafe { super::clone_arc_from_raw(std::ptr::null_mut()) }.is_none());

        // SAFETY: `handle` comes from `into_ffi_handle` and is stopped once.
        unsafe { super::warren_tunnel_stop(handle) };
    }

    // ---- CallbackEntry Send/Sync bounds ----

    /// Compile-time proof that `CallbackEntry<extern "C" fn(...)>` is
    /// `Send + Sync`.  `extern "C" fn` types are inherently `Send + Sync`,
    /// so this bound is trivially satisfied.  If someone removes the `F: Send`
    /// / `F: Send + Sync` bounds, calling `assert_send_sync::<CallbackEntry<…>>()`
    /// would fail to compile, surfacing the regression immediately.
    ///
    /// Gated on `feature = "tunnel"` because `CallbackEntry` lives in
    /// `handle_impl` which is feature-conditional.
    #[cfg(all(target_os = "ios", feature = "tunnel"))]
    #[test]
    fn callback_entry_extern_fn_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        // `extern "C" fn(*const super::WarrenTunnelEventC, *mut std::ffi::c_void)`
        // is the concrete type used for `event_callback` entries.
        type EventCb =
            unsafe extern "C" fn(*const super::WarrenTunnelEventC, *mut std::ffi::c_void);
        assert_send_sync::<super::handle_impl::CallbackEntry<EventCb>>();

        // Outbound callback type.
        type OutboundCb = unsafe extern "C" fn(*const u8, usize, *mut std::ffi::c_void);
        assert_send_sync::<super::handle_impl::CallbackEntry<OutboundCb>>();
    }

    // ---- EventConnecting vs EventReconnecting distinction ----

    /// The `EventConnecting` variant must have a distinct discriminant from all
    /// other event tags, and must not alias `EventReconnecting`. This guards
    /// against accidental renumbering that would silently mis-route Swift event
    /// handlers.
    #[test]
    fn event_connecting_has_distinct_discriminant_from_reconnecting() {
        use super::WarrenTunnelEventTagC;
        assert_ne!(
            WarrenTunnelEventTagC::EventConnecting as u32,
            WarrenTunnelEventTagC::EventReconnecting as u32,
            "EventConnecting and EventReconnecting must have different discriminants"
        );
        assert_eq!(
            WarrenTunnelEventTagC::EventConnecting as u32,
            7,
            "EventConnecting discriminant must be 7 (C ABI stability)"
        );
        assert_eq!(
            WarrenTunnelEventTagC::EventReconnecting as u32,
            2,
            "EventReconnecting discriminant must remain 2 (C ABI stability)"
        );
    }

    /// The `has_connected_once` flag controls which connecting event is emitted.
    /// Before any successful connection the flag is `false` → `EventConnecting`
    /// should be selected. After a successful connection the flag is `true` →
    /// `EventReconnecting` should be selected.
    ///
    /// This test mirrors the exact branching logic used in the spawned task
    /// inside `warren_tunnel_start` without requiring an actual Quinn runtime.
    #[test]
    fn connecting_event_selection_matches_has_connected_once_flag() {
        use super::WarrenTunnelEventTagC;
        use std::sync::atomic::{AtomicBool, Ordering};

        let has_connected_once = AtomicBool::new(false);

        // Simulate first connection attempt (flag not yet set).
        let first_event = if has_connected_once.load(Ordering::Acquire) {
            WarrenTunnelEventTagC::EventReconnecting
        } else {
            WarrenTunnelEventTagC::EventConnecting
        };
        assert_eq!(
            first_event,
            WarrenTunnelEventTagC::EventConnecting,
            "first attempt must fire EventConnecting, not EventReconnecting"
        );

        // Simulate the successful-connect store that the task performs.
        has_connected_once.store(true, Ordering::Release);

        // Simulate a second connection attempt (after a connection drop).
        let second_event = if has_connected_once.load(Ordering::Acquire) {
            WarrenTunnelEventTagC::EventReconnecting
        } else {
            WarrenTunnelEventTagC::EventConnecting
        };
        assert_eq!(
            second_event,
            WarrenTunnelEventTagC::EventReconnecting,
            "subsequent attempt must fire EventReconnecting, not EventConnecting"
        );
    }

    /// Compile-time guard: `has_connected_once` field exists on
    /// `WarrenTunnelHandleImpl` and is of the expected `AtomicBool` type.
    /// If the field is renamed or type-changed the compile error surfaces
    /// immediately rather than silently regressing the runtime behaviour.
    ///
    /// Gated on `feature = "tunnel"` because the struct is feature-conditional.
    #[cfg(all(target_os = "ios", feature = "tunnel"))]
    #[test]
    fn handle_impl_has_connected_once_is_atomic_bool() {
        use std::sync::atomic::{AtomicBool, Ordering};
        // `WarrenTunnelHandleImpl::new()` allocates a Tokio runtime, which we
        // cannot do cheaply inside a unit test. Instead we verify the field
        // type via a function that accepts `&AtomicBool`. If the field type
        // changes the trait resolution fails at compile time.
        fn accepts_atomic_bool(_: &AtomicBool) {}

        let impl_ = super::handle_impl::WarrenTunnelHandleImpl::new()
            .expect("runtime allocation must succeed in test environment");
        accepts_atomic_bool(&impl_.has_connected_once);

        // Also verify the initial value: must be `false` so first attempt fires
        // `EventConnecting`.
        assert!(
            !impl_.has_connected_once.load(Ordering::Acquire),
            "has_connected_once must be false immediately after construction"
        );
    }

    // ---- Session teardown ----

    /// A task the session spawned holds the handle, as the outbound
    /// dispatcher does for as long as the session lives. Stop must still end
    /// the session: before, the handle outlived it with its runtime, its QUIC
    /// connection and the Swift callbacks.
    #[cfg(all(target_os = "ios", feature = "tunnel"))]
    #[test]
    fn stop_ends_the_session_while_its_tasks_still_hold_it() {
        let arc = std::sync::Arc::new(
            super::handle_impl::WarrenTunnelHandleImpl::new().expect("runtime"),
        );
        arc.spawn_outbound_dispatcher();
        let weak = std::sync::Arc::downgrade(&arc);
        let handle = super::into_ffi_handle(arc);

        // SAFETY: `handle` comes from `into_ffi_handle` and is stopped once.
        unsafe { super::warren_tunnel_stop(handle) };

        assert!(
            weak.upgrade().is_none(),
            "the session must be gone once stop returns"
        );
    }

    /// Swift releases the callback context as soon as stop returns, so no
    /// callback may run after that, even from a reference to the session an
    /// FFI call still holds.
    #[cfg(all(target_os = "ios", feature = "tunnel"))]
    #[test]
    fn no_callback_reaches_swift_after_stop() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn count(_: *const super::WarrenTunnelEventC, _: *mut std::ffi::c_void) {
            CALLS.fetch_add(1, Ordering::SeqCst);
        }

        let arc = std::sync::Arc::new(
            super::handle_impl::WarrenTunnelHandleImpl::new().expect("runtime"),
        );
        let in_flight = std::sync::Arc::clone(&arc);
        let handle = super::into_ffi_handle(arc);
        // SAFETY: `handle` is live; the callback ignores its context.
        let rc =
            unsafe { super::warren_tunnel_set_event_callback(handle, count, std::ptr::null_mut()) };
        assert_eq!(rc, super::RC_OK);

        // SAFETY: `handle` comes from `into_ffi_handle` and is stopped once.
        unsafe { super::warren_tunnel_stop(handle) };
        in_flight.fire_event(super::WarrenTunnelEventTagC::EventDisconnected);

        assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    }
}
