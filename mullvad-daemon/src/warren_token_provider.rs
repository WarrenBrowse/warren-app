//! Long-lived v7 anonymous-token minting for the app tunnel (Privacy Pass).
//!
//! [`TokenWallet`] holds the [`warren_api::TokenManager`] of the wallet logged
//! in, runs its background refresh from the login or the daemon's start (mint
//! the current epoch + prefetch horizon on a coarse timer, never at each
//! connect, so issuance timing does not mirror session timing; a failed round
//! is retried sooner), and hands the tunnel a [`SessionTokenSource`].
//!
//! The batch is derived from the wallet seed, so every client of the wallet
//! holds the same tokens, and an exit leases each serial to one live session in
//! the whole fleet. A session is therefore handed the whole current-epoch batch
//! and walks it: the engine redials leading with the next token when the exit
//! refuses one. Nothing is consumed, so a reconnect costs no token.
//!
//! Every session of the tunnel (the main one and each route session) opens a
//! provider of its own, which holds the serial it leads with
//! ([`TokenManager::claim`]) until the session's supervisor drops it. Another
//! session of this daemon never leads with a held serial, and a session that
//! redials leads with its own serial again, which the exit renews in place.
//! The hold follows the lead, not the serial the exit finally admitted: the
//! engine does not report which token of a walked stack it was admitted on, so
//! after a refusal the hold sits on the refused serial. That is why a held
//! serial goes to the tail of a stack and never out of it: it may be the very
//! serial the exit admitted this session on, the only one it would renew.
//!
//! v7 is the only admission: [`Wallet::session_tokens`] is set on every assembled
//! [`talpid_warren_tunnel::WarrenTunnelParameters`], and the main session is
//! tokens-only. With no token this epoch (or a logged-out sentinel wallet with
//! no subscription) the main session does not come up and the state machine
//! retries until the refresh brings tokens; a route session is then
//! unavailable too.
//!
//! An issuer that refuses the wallet as banned is reported to the account
//! standing monitor, which blocks the tunnel with the suspension before any
//! exit is dialed.
//!
//! The same manager reads the route admission block of the token directory
//! on each refresh: [`Wallet::route_admission`] hands the
//! tunnel the key its main session anchors with and the exits that admit
//! routes by anchor, as the last directory announced them. The key is used
//! only under the signature of a server key the daemon pins
//! ([`RouteKemTrust`]). The last signed block is kept in the daemon's
//! cache directory, so a tunnel started before this run's first directory
//! read (right after a daemon start) anchors with it rather than not at all.
//! Every refresh round is announced ([`Wallet::credentials`]), so a tunnel that
//! started without the key or without tokens takes them up when they arrive
//! (`talpid_warren_tunnel::app_routes::main_anchor`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, PoisonError};

use talpid_warren_tunnel::app_routes::admission::remember_route_admission;
pub(crate) use talpid_warren_tunnel::app_routes::admission::{
    DirectoryRouteAdmission, REMEMBERED_ROUTE_ADMISSION, RouteKemTrust,
};
pub(crate) use talpid_warren_tunnel::app_routes::tokens::session_source;
use talpid_warren_tunnel::app_routes::tokens::{
    ISSUED_ELSEWHERE_WARNING, IssuedElsewhereNotice, announce_refresh, refresh_announcing_mints,
};
use talpid_warren_tunnel::{
    SessionTokenSource,
    app_routes::{Credentials, RouteAdmissionSource},
};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use warren_api::{BlindingKey, DeviceId, DevicePlatform, TokenManager, WarrenApiClient};
use warren_identity::WarrenIdentity;
use warren_standing::device::{InstallDevice, settle_round, with_install_device};
use warren_standing::refresh::{CurrentWallet, Round, on_current_routes, refresh_forever};
use warren_standing::token_rotation::with_install_rotation;

use crate::warren_account_standing::StandingMonitor;
use crate::warren_api_transport::{WarrenApiTransport, route_changes};
use crate::warren_sdk_client::SharedWarrenSeed;
use crate::warren_status::{TokenClockSkew, WarrenStatusCache};
use crate::warren_wallet_activity::WalletActivity;

type Manager = TokenManager<WarrenApiTransport>;

/// Where the refresh loop reports a clock refusal: the daemon's status cache,
/// installed once at startup. A loop that runs before it is installed (tests)
/// reports nowhere.
static CLOCK_STATUS: OnceLock<WarrenStatusCache> = OnceLock::new();

/// Sends every token refresh's clock verdict to `cache`, so the UI can tell
/// the user their device clock keeps the tunnel down.
pub(crate) fn report_clock_skew_to(cache: WarrenStatusCache) {
    let _ = CLOCK_STATUS.set(cache);
}

/// Where the install's token rotation is kept, installed once at startup
/// like [`CLOCK_STATUS`]. A manager built before it is installed (tests)
/// draws its own.
static ROTATION_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Keeps the token rotation in `dir`, so a restarted daemon leads with the
/// serial its predecessor's session was admitted on and the exit hands it
/// back its inner address and forwarded ports.
pub(crate) fn keep_rotation_in(dir: PathBuf) {
    let _ = ROTATION_DIR.set(dir);
}

/// The platform this daemon registers its install as.
#[cfg(target_os = "macos")]
pub(crate) const DESKTOP_PLATFORM: DevicePlatform = DevicePlatform::Macos;
#[cfg(target_os = "windows")]
pub(crate) const DESKTOP_PLATFORM: DevicePlatform = DevicePlatform::Windows;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) const DESKTOP_PLATFORM: DevicePlatform = DevicePlatform::Linux;

/// This install as a device of its account, kept beside the token rotation
/// and installed once at startup like [`ROTATION_DIR`]. A manager built
/// before it is installed (tests) asks as no device.
static DEVICE: OnceLock<InstallDevice> = OnceLock::new();

/// The install's device, its identity kept in `dir`.
pub(crate) fn install_device_in(dir: &Path) -> InstallDevice {
    InstallDevice::new(dir, DESKTOP_PLATFORM, mullvad_version::VERSION)
}

/// Keeps the install's device identity in `dir`, so every start registers as
/// the same device of the account, and the accounts the API answered closed
/// beside it, so a restart still refuses to build a client for them.
pub(crate) fn keep_device_in(dir: &Path) {
    let _ = DEVICE.set(install_device_in(dir));
    warren_standing::api_auth::persist_closed_accounts_in(dir);
}

/// The install's device, once [`keep_device_in`] ran.
pub(crate) fn install_device() -> Option<&'static InstallDevice> {
    DEVICE.get()
}

/// Told when the install's device was revoked from another device of the
/// account, and whether the wallet signed that revocation: the daemon
/// disconnects, and forgets the identity only on a signed one.
type RevocationSink = Box<dyn Fn(bool) + Send + Sync>;

static REVOCATION: OnceLock<RevocationSink> = OnceLock::new();

/// Reports every revocation a token or entitlement refresh learns to `sink`.
pub(crate) fn report_revocation_to(sink: RevocationSink) {
    let _ = REVOCATION.set(sink);
}

/// Reports that the device `id` was revoked, when it is the device this
/// install asks as now. Both the session tokens and the port entitlements
/// learn it, so the receiver takes it once; the loop of an identity already
/// forgotten (it may resume only after a new login) concerns nobody.
pub(crate) fn report_revocation(id: DeviceId, verified: bool) {
    log::info!("Warren: a device of this install was revoked; its credential refresh stops");
    if DEVICE.get().is_some_and(|device| device.is_current(id))
        && let Some(sink) = REVOCATION.get()
    {
        sink(verified);
    }
}

/// Told after the refresh rounds [`gives_a_parked_tunnel_a_chance`] names,
/// installed once at startup: a tunnel parked for want of a token dials
/// again.
static TOKENS_AT_HAND: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Reports those rounds to `sink`.
pub(crate) fn report_tokens_to(sink: Box<dyn Fn() + Send + Sync>) {
    let _ = TOKENS_AT_HAND.set(sink);
}

/// Whether a round that found `before` tokens of this epoch in stock and left
/// `after` is worth a new dial of a parked tunnel: it went through, or it
/// brought the first tokens. A lost round that brought none leaves the tunnel
/// where the exits refused it, and its new dial would fail, move the routes,
/// and bring the next lost round.
fn gives_a_parked_tunnel_a_chance(went_through: bool, before: usize, after: usize) -> bool {
    after > 0 && (went_through || before == 0)
}

/// Moves when the API may answer again (the host came online, the tunnel's
/// routes moved), installed once it exists. A failed refresh round runs again
/// on it rather than waiting out its retry delay.
static RETRY_EDGE: OnceLock<watch::Receiver<u64>> = OnceLock::new();

/// Wakes a failed token refresh on every bump of `edge`, so a daemon that
/// started before the network gets its tokens as soon as the network is up.
pub(crate) fn retry_on(edge: watch::Receiver<u64>) {
    let _ = RETRY_EDGE.set(edge);
}

/// What a refresh round says about this device's clock: `Some(Some(_))` when
/// the issuer refused it for the clock, `Some(None)` when the issuer accepted
/// it, and `None` when the round failed for another reason, which says
/// nothing about whether the clock was fixed.
fn clock_verdict<T>(
    refreshed: &Result<T, warren_api::TokenClientError>,
) -> Option<Option<TokenClockSkew>> {
    match refreshed {
        Ok(_) => Some(None),
        Err(warren_api::TokenClientError::Api(warren_api::ClientError::ClockSkew {
            offset_secs,
        })) => Some(Some(TokenClockSkew {
            offset_secs: *offset_secs,
        })),
        Err(_) => None,
    }
}

/// The manager of the wallet and device in use, reused across reconnects so
/// its RAM token store, its once-per-epoch issuance bookkeeping and its held
/// serials survive between sessions, with the announcement of each of its
/// refresh rounds. A wallet logged in again after its device was revoked asks
/// as a new device, so it gets a new manager rather than the revoked one.
#[derive(Default)]
pub(crate) struct TokenWallet(CurrentWallet<WalletKey, Wallet>);

/// A wallet's address, and the device its manager asks as.
type WalletKey = (String, Option<DeviceId>);

/// One wallet's session tokens.
#[derive(Clone)]
pub(crate) struct Wallet {
    manager: Arc<Manager>,
    credentials: watch::Sender<Credentials>,
}

impl Wallet {
    /// The v7 token source. The providers it opens never mint.
    pub(crate) fn session_tokens(&self) -> SessionTokenSource {
        session_source(Arc::clone(&self.manager), Arc::new(now_unix_secs))
    }

    /// The announcement of each refresh round.
    pub(crate) fn credentials(&self) -> watch::Receiver<Credentials> {
        self.credentials.subscribe()
    }

    /// Route admission by anchor, as the token directory last fetched
    /// announces it, its key signed by one of `trust`'s pins.
    pub(crate) fn route_admission(&self, trust: &RouteKemTrust) -> Arc<dyn RouteAdmissionSource> {
        Arc::new(DirectoryRouteAdmission::new(
            Arc::clone(&self.manager),
            trust.clone(),
            Arc::new(now_unix_secs),
        ))
    }
}

/// How many tokens of the current epoch `manager` holds.
fn in_stock(manager: &Manager) -> usize {
    manager
        .epoch_at(now_unix_secs())
        .map_or(0, |epoch| manager.available(epoch))
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn spawn_refresh(
    manager: Arc<Manager>,
    device_id: Option<DeviceId>,
    credentials: watch::Sender<Credentials>,
    wallet: String,
    standing: Option<StandingMonitor>,
    remembered_at: Option<PathBuf>,
    activity: WalletActivity,
) -> AbortHandle {
    // The manager mints only epochs it has not minted yet.
    let notice = Arc::new(IssuedElsewhereNotice::default());
    tokio::spawn(refresh_forever(
        move || {
            let manager = Arc::clone(&manager);
            let notice = Arc::clone(&notice);
            let credentials = credentials.clone();
            let wallet = wallet.clone();
            let standing = standing.clone();
            let remembered_at = remembered_at.clone();
            let activity = activity.clone();
            async move {
                // The round also reads the route admission block, so a logged-out
                // daemon does neither.
                activity
                    .park_while_inactive("Warren v7 token refresh")
                    .await;
                let held_before = in_stock(&manager);
                let refreshed = on_current_routes(Some(route_changes().subscribe()), || {
                    refresh_announcing_mints(&manager, &credentials, &now_unix_secs)
                })
                .await;
                if settle_round(&manager, DEVICE.get()) {
                    announce_refresh(&credentials, &manager, now_unix_secs());
                    if let Some(id) = device_id {
                        report_revocation(id, manager.device_revocation_verified());
                    }
                    return Round::Over;
                }
                if let Some(path) = remembered_at.as_deref()
                    && manager.epoch_at(now_unix_secs()).is_some()
                {
                    remember_route_admission(path, manager.route_admission().as_ref());
                }
                announce_refresh(&credentials, &manager, now_unix_secs());
                if let (Some(verdict), Some(status)) =
                    (clock_verdict(&refreshed), CLOCK_STATUS.get())
                {
                    status.set_token_clock_skew(verdict);
                }
                if notice.due(&manager, now_unix_secs()) {
                    log::warn!("{ISSUED_ELSEWHERE_WARNING}");
                }
                if gives_a_parked_tunnel_a_chance(
                    refreshed.is_ok(),
                    held_before,
                    in_stock(&manager),
                ) && let Some(sink) = TOKENS_AT_HAND.get()
                {
                    sink();
                }
                match refreshed {
                    Ok(_) => {
                        log::debug!("Warren v7 token refresh round succeeded");
                        Round::Answered
                    }
                    Err(e) => {
                        log::warn!("Warren v7 token refresh failed (keeping existing tokens): {e}");
                        if let warren_api::TokenClientError::Api(error) = &e {
                            crate::warren_update_required::note(error);
                            if let Ok(pubkey) = warren_identity::ss58::decode(&wallet) {
                                warren_standing::api_auth::closed_accounts().note(&pubkey, error);
                            }
                            if matches!(error, warren_api::ClientError::AccountClosed) {
                                // Terminal: the daemon logs the wallet out.
                                return Round::Over;
                            }
                        }
                        if crate::warren_account_standing::report_if_banned(
                            standing.as_ref(),
                            &wallet,
                            &e,
                        ) {
                            // The blocked tunnel dials every minute for as
                            // long as the ban lasts: only the period asks
                            // whether it was lifted.
                            Round::Answered
                        } else {
                            Round::lost_to(&e)
                        }
                    }
                }
            }
        },
        RETRY_EDGE.get().cloned(),
    ))
    .abort_handle()
}

impl TokenWallet {
    /// The tokens of `seed`'s wallet against `api_url`: its manager is built,
    /// and refreshed while `activity` lets the wallet's API work run, from
    /// its first use, which ends the refresh of the wallet used before. A ban
    /// the issuer answers goes to `standing`.
    pub(crate) fn of(
        &self,
        api_url: &str,
        seed: &SharedWarrenSeed,
        standing: Option<&StandingMonitor>,
        trust: &RouteKemTrust,
        activity: &WalletActivity,
    ) -> Wallet {
        let seed_bytes = seed.read().unwrap_or_else(PoisonError::into_inner);
        // The address alone, cheap: the full identity derives the account
        // keys, which only a new manager needs.
        let address =
            WarrenIdentity::from_signing_key(warren_identity::derive_node_key(&seed_bytes))
                .address();
        let device = DEVICE.get();
        let device_id = device.map(|device| device.identity().device_id);
        self.0.get_or_start((address.clone(), device_id), || {
            let client = crate::warren_sdk_client::authenticated(WarrenApiClient::new(
                api_url.to_owned(),
                WarrenIdentity::from_seed(&seed_bytes),
                WarrenApiTransport::new(),
            ));
            let manager = Arc::new(
                with_install_device(
                    with_install_rotation(
                        TokenManager::new(Arc::new(client), BlindingKey::session(&seed_bytes)),
                        ROTATION_DIR.get().map(PathBuf::as_path),
                    ),
                    device,
                )
                .with_server_pubkey_pins(trust.server_pins.iter().cloned())
                .with_composite_server(trust.composite_server.clone()),
            );
            let credentials = watch::Sender::new(Credentials::default());
            let refresh = spawn_refresh(
                manager.clone(),
                device_id,
                credentials.clone(),
                address,
                standing.cloned(),
                trust.remembered_at.clone(),
                activity.clone(),
            );
            let wallet = Wallet {
                manager,
                credentials,
            };
            (wallet, refresh)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use warren_api::{ClientError, TokenClientError};

    #[test]
    fn a_refresh_refused_for_the_clock_reports_the_offset() {
        let refused: Result<(), TokenClientError> =
            Err(TokenClientError::Api(ClientError::ClockSkew {
                offset_secs: Some(-420),
            }));
        assert_eq!(
            clock_verdict(&refused),
            Some(Some(TokenClockSkew {
                offset_secs: Some(-420)
            })),
            "a clock refusal must reach the UI with its offset"
        );
    }

    #[test]
    fn a_parked_tunnel_dials_again_on_an_answer_or_on_the_first_tokens() {
        assert!(gives_a_parked_tunnel_a_chance(true, 0, 5));
        assert!(gives_a_parked_tunnel_a_chance(true, 5, 5));
        assert!(
            gives_a_parked_tunnel_a_chance(false, 0, 5),
            "a round cut off after the current epoch still brought its tokens"
        );
    }

    #[test]
    fn a_lost_round_that_brought_nothing_wakes_no_parked_tunnel() {
        assert!(!gives_a_parked_tunnel_a_chance(false, 5, 5));
        assert!(!gives_a_parked_tunnel_a_chance(false, 0, 0));
        assert!(!gives_a_parked_tunnel_a_chance(true, 0, 0));
    }

    #[test]
    fn the_install_registers_as_this_desktop_with_the_product_version() {
        let dir = tempfile::tempdir().expect("a temp dir");

        let registration = install_device_in(dir.path()).registration();

        let expected = if cfg!(target_os = "macos") {
            DevicePlatform::Macos
        } else if cfg!(target_os = "windows") {
            DevicePlatform::Windows
        } else {
            DevicePlatform::Linux
        };
        assert_eq!(registration.platform, expected);
        assert_eq!(
            registration.app_version,
            warren_standing::device::registry_app_version(mullvad_version::VERSION)
        );
        assert_eq!(
            install_device_in(dir.path()).registration().device_id,
            registration.device_id,
            "kept in the cache directory across starts"
        );
    }

    #[test]
    fn a_successful_refresh_clears_the_clock_refusal() {
        assert_eq!(clock_verdict(&Ok(())), Some(None));
    }

    #[test]
    fn another_failure_says_nothing_about_the_clock() {
        // A network failure cannot tell whether the clock was fixed: the
        // previous verdict stands until the issuer answers again.
        let other: Result<(), TokenClientError> = Err(TokenClientError::BadDirectoryPolicy);
        assert_eq!(clock_verdict(&other), None);
    }
}
