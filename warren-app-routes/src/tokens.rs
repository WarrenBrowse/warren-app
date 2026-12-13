//! The anonymous session tokens a tunnel's sessions lead with,
//! shared by the desktop daemon and the Android engine.
//!
//! The wallet's batch is blinded from its seed, so every client of the wallet
//! holds the same tokens an epoch, and an exit leases each serial to one live
//! session in the whole fleet. Every session of a tunnel (the main one and
//! each route session) therefore opens a provider of its own
//! ([`session_source`]), which holds the serial it leads with
//! ([`TokenManager::claim`]) until the session's supervisor drops it: another
//! session of the process never leads with a held serial, and a session that
//! redials leads with its own serial again, which the exit renews in place.
//! The hold follows the lead, not the serial the exit finally admitted: the
//! engine does not report which token of a walked stack it was admitted on,
//! so after a refusal the hold sits on the refused serial. That is why a held
//! serial goes to the tail of a stack and never out of it: it may be the very
//! serial the exit admitted this session on, the only one it would renew.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use warren_api::{HttpTransport, SerialLease, TokenClientError, TokenManager};
use warrenguard_transport::supervisor::SessionTokenProvider;
use warrenguard_wire::SESSION_TOKEN_LEN;

/// Opens a token provider for each session of a tunnel: one for the main
/// session and one for each route session it starts, so the sessions of one
/// wallet never lead with the same serial (the exit leases a serial to a
/// single live session in the whole fleet).
pub type SessionTokenSource = Arc<dyn Fn() -> SessionTokenProvider + Send + Sync>;

/// Wraps a source of serialized token bytes (one 354-byte Privacy Pass token
/// each, e.g. `warren_api::TokenManager::session_stack`) into a
/// [`SessionTokenProvider`] the multi-hop supervisor consumes. An empty stack
/// keeps a tokens-only main session from coming up.
///
/// The stack is cut to the first [`warrenguard_wire::MAX_SESSION_TOKENS`]: the
/// default admission sends the whole stack in one setup request, and an exit
/// refuses to decode a setup request that carries more.
#[must_use]
pub fn make_session_token_provider(
    take_stack: Arc<dyn Fn() -> Vec<[u8; SESSION_TOKEN_LEN]> + Send + Sync>,
) -> SessionTokenProvider {
    Arc::new(move || {
        take_stack()
            .into_iter()
            .take(warrenguard_wire::MAX_SESSION_TOKENS)
            .map(warrenguard_wire::SessionToken)
            .collect()
    })
}

/// Opens, for each session, a provider over `manager`'s batch that holds the
/// serial the session leads with.
pub fn session_source<T: HttpTransport + Send + Sync + 'static>(
    manager: Arc<TokenManager<T>>,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
) -> SessionTokenSource {
    Arc::new(move || {
        let session = SessionLead {
            manager: Arc::clone(&manager),
            now: Arc::clone(&now),
            lead: Mutex::new(None),
        };
        make_session_token_provider(Arc::new(move || session.stack()))
    })
}

/// One session's view of its wallet's batch.
struct SessionLead<T> {
    manager: Arc<TokenManager<T>>,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// The token this session led with last, and its hold on the serial.
    lead: Mutex<Option<([u8; SESSION_TOKEN_LEN], SerialLease)>>,
}

impl<T: HttpTransport> SessionLead<T> {
    /// The stack for one establishment of this session: the epoch's whole
    /// batch, led by the token it led with before when no other session holds
    /// it, else by the first one no other session of the process holds, and
    /// ending with the serials other sessions hold.
    fn stack(&self) -> Vec<[u8; SESSION_TOKEN_LEN]> {
        let now = (self.now)();
        let mut lead = self.lead.lock().unwrap_or_else(PoisonError::into_inner);
        // Released first, so the manager hands it back in the stack.
        let previous = lead.take().map(|(token, _released)| token);
        let mut stack = self.manager.session_stack(now);
        if let Some(previous) = previous
            && let Some(at) = stack.iter().position(|token| *token == previous)
        {
            stack[..=at].rotate_right(1);
        }
        let follows_previous = previous.is_some_and(|previous| stack.first() == Some(&previous));
        // Another session may have claimed a token of this stack since the
        // manager built it: the first one still free leads.
        let mut passed_over = None;
        for at in 0..stack.len() {
            if let Some(lease) = self.manager.claim(&stack[at]) {
                passed_over = Some(at);
                *lead = Some((stack[at], lease));
                stack[..=at].rotate_right(1);
                break;
            }
        }
        let held: Vec<_> = epoch_batch(&self.manager, now)
            .into_iter()
            .filter(|token| !stack.contains(token))
            .collect();
        // Tokens live sessions of this process claim: left out of the stack
        // the manager built, or passed over since.
        let claimed = held.len() + passed_over.unwrap_or(0);
        let choice = match passed_over {
            None if claimed == 0 => LeadChoice::NoToken,
            None => LeadChoice::AllClaimed,
            Some(0) if follows_previous => LeadChoice::Previous,
            Some(_) if claimed == 0 => LeadChoice::InstallPlace,
            Some(_) => LeadChoice::SkippedClaimed(claimed),
        };
        log::info!("{}", choice.line());
        stack.extend(held);
        stack
    }
}

/// Which token a session's establishment leads with, as the line it logs
/// says it: never a serial nor any token material, which would tie the log to
/// the session an exit leased it to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeadChoice {
    /// The token this session led with at its previous establishment.
    Previous,
    /// The first token at the install's place in the batch.
    InstallPlace,
    /// The first token no live session of this process claims, from the
    /// install's place: this many tokens of the batch are claimed and were
    /// skipped wherever they came first.
    SkippedClaimed(usize),
    /// Every token of the batch is claimed by a live session of this process.
    AllClaimed,
    /// The batch is empty: no token of this epoch is at hand at all.
    NoToken,
}

impl LeadChoice {
    fn line(self) -> String {
        match self {
            LeadChoice::Previous => {
                "session token: this establishment leads with the token its previous one led with"
                    .to_owned()
            }
            LeadChoice::InstallPlace => {
                "session token: this establishment leads with the token at the install's place in \
                 the batch"
                    .to_owned()
            }
            LeadChoice::SkippedClaimed(claimed) => format!(
                "session token: this establishment leads with the first free token from the \
                 install's place, skipping the {claimed} token(s) live sessions of this process \
                 still claim"
            ),
            LeadChoice::AllClaimed => {
                "session token: every token of the batch is claimed by a live session of this \
                 process"
                    .to_owned()
            }
            LeadChoice::NoToken => "session token: no token of this epoch is at hand, so this \
                                    establishment has none to lead with"
                .to_owned(),
        }
    }
}

/// Announces a finished refresh round of `manager`'s credentials at `now`,
/// whether the wallet then holds tokens for the epoch, and whether the issuer
/// served that epoch to another batch of the wallet: a tunnel started
/// before either the tokens or the route admission key were at hand takes
/// them up from this instead of waiting for its next reconnect, and the first
/// tunnel of a daemon run waits for the first round to finish
/// ([`crate::main_anchor`]).
pub fn announce_refresh<T: HttpTransport>(
    credentials: &tokio::sync::watch::Sender<crate::Credentials>,
    manager: &TokenManager<T>,
    now: u64,
) {
    let has_tokens = !epoch_batch(manager, now).is_empty();
    let issued_elsewhere = issued_elsewhere(manager, now);
    credentials.send_modify(|announced| {
        announced.rounds = announced.rounds.wrapping_add(1);
        announced.has_tokens = has_tokens;
        announced.issued_elsewhere = issued_elsewhere;
    });
}

/// Announces, while a refresh round is still running, that the epoch of
/// `now` is settled: the wallet holds its tokens, or the issuer served it to
/// another batch of the wallet and none will come. Says whether it is: a
/// round also mints the later epochs of its horizon, one request each, and
/// the first tunnel of a daemon run needs the current epoch only. Rounds are
/// not counted here.
pub fn announce_minted<T: HttpTransport>(
    credentials: &tokio::sync::watch::Sender<crate::Credentials>,
    manager: &TokenManager<T>,
    now: u64,
) -> bool {
    let has_tokens = !epoch_batch(manager, now).is_empty();
    let issued_elsewhere = issued_elsewhere(manager, now);
    if !has_tokens && !issued_elsewhere {
        return false;
    }
    credentials.send_if_modified(|announced| {
        let newly = (has_tokens && !announced.has_tokens)
            || (issued_elsewhere && !announced.issued_elsewhere);
        announced.has_tokens |= has_tokens;
        announced.issued_elsewhere |= issued_elsewhere;
        newly
    });
    true
}

/// Says when to report that the issuer served the current epoch to another
/// batch of the wallet.
/// Once per epoch: refresh rounds run every [`REFRESH_PERIOD`], and the state
/// lasts the whole epoch.
#[derive(Default)]
pub struct IssuedElsewhereNotice {
    /// The epoch last reported, plus one, so zero reads as none yet.
    reported: std::sync::atomic::AtomicU64,
}

impl IssuedElsewhereNotice {
    /// Whether a refresh round of `manager` at `now` should report it: the
    /// epoch of `now` was served to another batch and was not reported yet.
    pub fn due<T: HttpTransport>(&self, manager: &TokenManager<T>, now: u64) -> bool {
        let Some(epoch) = manager
            .epoch_at(now)
            .filter(|&epoch| manager.issued_to_another_batch(epoch))
        else {
            return false;
        };
        let marker = epoch.wrapping_add(1);
        self.reported
            .swap(marker, std::sync::atomic::Ordering::Relaxed)
            != marker
    }
}

/// What a refresh round logs when [`IssuedElsewhereNotice::due`]: without it
/// the round reads as one that minted nothing yet, while the main session,
/// admitted on tokens only, has nothing to present until the epoch ends.
pub const ISSUED_ELSEWHERE_WARNING: &str = "Warren v7 token refresh: the issuer served this \
    epoch's session tokens to another batch of the wallet (a device of it on an older \
    release?); no tokens-only session can be admitted until the epoch ends";

/// Whether the issuer served the epoch of `now` to another batch of the
/// wallet (`already_issued`).
fn issued_elsewhere<T: HttpTransport>(manager: &TokenManager<T>, now: u64) -> bool {
    manager
        .epoch_at(now)
        .is_some_and(|epoch| manager.issued_to_another_batch(epoch))
}

/// The coarse refresh period of a wallet's credentials, and the first wait
/// after a failed round. A failure doubles the wait, up to the period: the
/// first round runs as the first tunnel connects, and a round lost then left
/// route sessions without a token for the whole period.
pub const REFRESH_PERIOD: Duration = Duration::from_secs(600);
/// See [`REFRESH_PERIOD`].
pub const FIRST_RETRY: Duration = Duration::from_secs(15);
/// How often a running round is looked at for the current epoch's tokens,
/// which a waiting first tunnel can take before the round ends.
pub const MINTED_POLL: Duration = Duration::from_millis(100);

/// How one refresh round of a wallet's credentials ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    /// The round went through: the next one runs a whole period later.
    Refreshed,
    /// The round was lost and runs again soon.
    Lost,
    /// The wallet's manager will never be served again (its device was
    /// revoked from another device of the account): no round runs again.
    Over,
}

/// Runs `refresh` now and after each wait: [`REFRESH_PERIOD`] once a round
/// succeeds, from [`FIRST_RETRY`] doubling up to the period after a failure.
///
/// A failed round also ends its wait when `online` moves, the daemon's
/// offline-to-online edge. A desktop daemon's first round runs before the
/// host has a route, so it always fails, and the network typically comes up
/// seconds later: without the edge, the first tunnel waited out the whole
/// [`FIRST_RETRY`] for its tokens on every start. A round that went through
/// never runs early, so minting keeps its coarse timer.
pub async fn refresh_forever<F, R>(
    mut refresh: F,
    mut online: Option<tokio::sync::watch::Receiver<u64>>,
) where
    F: FnMut() -> R,
    R: std::future::Future<Output = Round>,
{
    let mut retry = FIRST_RETRY;
    loop {
        match refresh().await {
            Round::Refreshed => {
                retry = FIRST_RETRY;
                tokio::time::sleep(REFRESH_PERIOD).await;
            }
            Round::Lost => {
                let wait = retry;
                retry = (retry * 2).min(REFRESH_PERIOD);
                sleep_or_online(wait, &mut online).await;
            }
            Round::Over => return,
        }
    }
}

/// Sleeps `wait`, or less if `online` moves first. A closed edge, whose
/// sender is gone, only sleeps.
async fn sleep_or_online(wait: Duration, online: &mut Option<tokio::sync::watch::Receiver<u64>>) {
    let edge = async {
        let moved = match online.as_mut() {
            Some(rx) => rx.changed().await.is_ok(),
            None => false,
        };
        if !moved {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = tokio::time::sleep(wait) => {}
        () = edge => {}
    }
}

/// Runs one refresh round of `manager` and announces the current epoch's
/// tokens as soon as the round has minted them ([`announce_minted`]), every
/// [`MINTED_POLL`], without waiting for the later epochs of its horizon. The
/// round's end is the caller's to announce ([`announce_refresh`]), once what
/// it keeps of the round (the route admission block, a persisted bundle) is
/// in force.
///
/// # Errors
///
/// The round's own failure, [`TokenManager::refresh`]'s.
pub async fn refresh_announcing_mints<T: HttpTransport>(
    manager: &TokenManager<T>,
    credentials: &tokio::sync::watch::Sender<crate::Credentials>,
    now: &(dyn Fn() -> u64 + Sync),
) -> Result<(), TokenClientError> {
    let refresh = manager.refresh(now());
    tokio::pin!(refresh);
    let mut minted = false;
    loop {
        tokio::select! {
            refreshed = &mut refresh => return refreshed,
            () = tokio::time::sleep(MINTED_POLL), if !minted => {
                minted = announce_minted(credentials, manager, now());
            }
        }
    }
}

/// Every token of the epoch `now` falls in, held or not, read from a copy of
/// the store: nothing is consumed.
fn epoch_batch<T: HttpTransport>(
    manager: &TokenManager<T>,
    now: u64,
) -> Vec<[u8; SESSION_TOKEN_LEN]> {
    let Some(mut copy) = manager.export_persistable() else {
        return Vec::new();
    };
    std::iter::from_fn(|| copy.take_current_stack(now).pop()).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use warren_api::{BlindingKey, PersistedTokens, TokenManager, WarrenApiClient};
    use warren_identity::WarrenIdentity;
    use warrenguard_transport::supervisor::SessionTokenProvider;
    use warrenguard_wire::SESSION_TOKEN_LEN;

    use super::{SessionTokenSource, session_source};

    /// The issuer is never asked: every batch comes from a restored bundle.
    struct NoNetwork;

    impl warren_api::HttpTransport for NoNetwork {
        async fn execute(
            &self,
            _request: warren_api::HttpRequest,
        ) -> Result<warren_api::HttpResponse, warren_api::TransportError> {
            panic!("these tests never reach the issuer")
        }
    }

    const EPOCH_SECS: u64 = 3600;
    const EPOCH: u64 = 100;
    const NOW: u64 = EPOCH * EPOCH_SECS + 5;

    /// A token the store accepts: the Privacy Pass type, then bytes that make
    /// each token's serial its own. Never presented to an exit.
    fn token(fill: u8) -> [u8; SESSION_TOKEN_LEN] {
        let mut bytes = [fill; SESSION_TOKEN_LEN];
        bytes[..2].copy_from_slice(&2u16.to_be_bytes());
        bytes
    }

    /// The wallet's batches, as a restored bundle (nothing reaches the
    /// issuer), behind a clock the test moves.
    fn source_over(epochs: &[(u64, &[u8])]) -> (SessionTokenSource, Arc<AtomicU64>) {
        let manager = restored_manager(epochs);
        let clock = Arc::new(AtomicU64::new(NOW));
        let read = Arc::clone(&clock);
        let source = session_source(
            Arc::new(manager),
            Arc::new(move || read.load(Ordering::SeqCst)),
        );
        (source, clock)
    }

    /// A manager holding the wallet's batches for `epochs`.
    fn restored_manager(epochs: &[(u64, &[u8])]) -> TokenManager<NoNetwork> {
        restored_manager_over(NoNetwork, epochs)
    }

    /// A manager holding the wallet's batches for `epochs`, whose refresh
    /// rounds go to `issuer`.
    fn restored_manager_over<T: warren_api::HttpTransport>(
        issuer: T,
        epochs: &[(u64, &[u8])],
    ) -> TokenManager<T> {
        restore(bare_manager(issuer), epochs)
    }

    /// A manager of the test wallet holding no token yet.
    fn bare_manager<T: warren_api::HttpTransport>(issuer: T) -> TokenManager<T> {
        let seed = [0x42; 32];
        TokenManager::new(
            Arc::new(WarrenApiClient::new(
                "https://api.example.test",
                WarrenIdentity::from_seed(&seed),
                issuer,
            )),
            BlindingKey::session(&seed),
        )
    }

    /// `manager`, holding the wallet's batches for `epochs`.
    fn restore<T: warren_api::HttpTransport>(
        manager: TokenManager<T>,
        epochs: &[(u64, &[u8])],
    ) -> TokenManager<T> {
        let bundle = serde_json::json!({
            "epoch_secs": EPOCH_SECS,
            "epochs": epochs
                .iter()
                .map(|(epoch, fills)| {
                    let tokens: Vec<String> = fills
                        .iter()
                        .map(|&fill| URL_SAFE_NO_PAD.encode(token(fill)))
                        .collect();
                    (epoch.to_string(), serde_json::json!(tokens))
                })
                .collect::<serde_json::Map<_, _>>(),
        });
        let _ = manager
            .restore_persisted(&PersistedTokens::from_json(&bundle.to_string()).expect("a bundle"));
        manager
    }

    #[test]
    fn the_first_tokens_of_a_round_are_announced_before_it_ends() {
        let (credentials, followed) = tokio::sync::watch::channel(crate::Credentials::default());

        assert!(!super::announce_minted(
            &credentials,
            &restored_manager(&[(EPOCH - 1, &[1])]),
            NOW
        ));
        assert_eq!(*followed.borrow(), crate::Credentials::default());

        assert!(super::announce_minted(
            &credentials,
            &restored_manager(&[(EPOCH, &[1])]),
            NOW
        ));
        assert_eq!(
            *followed.borrow(),
            crate::Credentials {
                rounds: 0,
                has_tokens: true,
                issued_elsewhere: false,
            },
            "a round in progress is not counted as finished"
        );
    }

    #[test]
    fn each_refresh_round_is_announced_with_whether_the_wallet_holds_tokens() {
        let (credentials, followed) = tokio::sync::watch::channel(crate::Credentials::default());

        super::announce_refresh(&credentials, &restored_manager(&[(EPOCH - 1, &[1])]), NOW);
        assert_eq!(
            *followed.borrow(),
            crate::Credentials {
                rounds: 1,
                has_tokens: false,
                issued_elsewhere: false,
            },
            "only an earlier epoch's batch"
        );

        super::announce_refresh(&credentials, &restored_manager(&[(EPOCH, &[1, 2])]), NOW);
        assert_eq!(
            *followed.borrow(),
            crate::Credentials {
                rounds: 2,
                has_tokens: true,
                issued_elsewhere: false,
            }
        );
    }

    /// An issuer that never answers, so a round over it keeps running.
    struct Unanswered;

    impl warren_api::HttpTransport for Unanswered {
        async fn execute(
            &self,
            _request: warren_api::HttpRequest,
        ) -> Result<warren_api::HttpResponse, warren_api::TransportError> {
            std::future::pending().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_round_announces_the_current_epochs_tokens_before_it_ends() {
        let (credentials, followed) = tokio::sync::watch::channel(crate::Credentials::default());
        let manager = restored_manager_over(Unanswered, &[(EPOCH, &[1])]);

        let round = super::refresh_announcing_mints(&manager, &credentials, &|| NOW);
        let ended = tokio::time::timeout(std::time::Duration::from_secs(1), round).await;

        assert!(ended.is_err(), "the round is still running");
        assert_eq!(
            *followed.borrow(),
            crate::Credentials {
                rounds: 0,
                has_tokens: true,
                issued_elsewhere: false,
            }
        );
    }

    /// An issuer whose ledger holds another batch of the wallet for the
    /// current epoch, as when a device on a release that blinds otherwise
    /// took it first: that epoch is refused `already_issued`. The later epoch
    /// is refused the same way, or never answered when `later_unanswered`.
    struct IssuedElsewhere {
        keys: std::collections::HashMap<u64, warrenguard_token::IssuerSecretKey>,
        later_unanswered: bool,
    }

    impl IssuedElsewhere {
        fn new(later_unanswered: bool) -> Self {
            use rand010::SeedableRng;
            let mut rng = rand010::rngs::StdRng::seed_from_u64(7);
            Self {
                keys: [EPOCH, EPOCH + 1]
                    .into_iter()
                    .map(|epoch| {
                        let key = warrenguard_token::IssuerSecretKey::generate(&mut rng)
                            .expect("an issuer key");
                        (epoch, key)
                    })
                    .collect(),
                later_unanswered,
            }
        }

        fn directory(&self) -> warren_api::TokenIssuerDirectory {
            let mut keys: Vec<warren_api::TokenIssuerKey> = self
                .keys
                .iter()
                .map(|(&epoch, key)| {
                    let public = key.public_key();
                    warren_api::TokenIssuerKey {
                        epoch,
                        token_key_id: public.key_id().to_hex(),
                        spki_b64: data_encoding::BASE64URL_NOPAD.encode(&public.to_spki()),
                        not_before: epoch * EPOCH_SECS,
                        not_after: (epoch + 1) * EPOCH_SECS,
                        rate_bps: None,
                    }
                })
                .collect();
            keys.sort_by_key(|k| k.epoch);
            warren_api::TokenIssuerDirectory {
                issuer_name: "api.warrenbrowse.com".to_owned(),
                token_type: 2,
                epoch_secs: EPOCH_SECS,
                context_label: "warren/session-token/v1".to_owned(),
                quota_per_epoch: 3,
                prefetch_epochs: 48,
                keys,
                rate_class_keys: Vec::new(),
                attribution_verifying_key_hex: None,
                route_admission: None,
            }
        }
    }

    impl warren_api::HttpTransport for IssuedElsewhere {
        async fn execute(
            &self,
            request: warren_api::HttpRequest,
        ) -> Result<warren_api::HttpResponse, warren_api::TransportError> {
            let ok = |body: Vec<u8>| Ok(warren_api::HttpResponse::new(200, body));
            if request.url.ends_with("/v1/tokens/keys") {
                return ok(serde_json::to_vec(&self.directory()).expect("a directory"));
            }
            let asked: warren_api::TokenIssueRequest =
                serde_json::from_slice(&request.body).expect("an issue request");
            if self.later_unanswered && asked.epochs.iter().any(|e| e.epoch != EPOCH) {
                std::future::pending::<()>().await;
            }
            let epochs = asked
                .epochs
                .iter()
                .map(|e| warren_api::TokenEpochResponse {
                    epoch: e.epoch,
                    issued: false,
                    blind_signatures: Vec::new(),
                    token_key_id: None,
                    reject_reason: Some("already_issued".to_owned()),
                    attribution_tags: Vec::new(),
                    quota: None,
                })
                .collect();
            ok(serde_json::to_vec(&warren_api::TokenIssueResponse { epochs }).expect("a response"))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_round_announces_an_epoch_issued_elsewhere_before_it_ends() {
        let (credentials, followed) = tokio::sync::watch::channel(crate::Credentials::default());
        let manager = restored_manager_over(IssuedElsewhere::new(true), &[]);

        let round = super::refresh_announcing_mints(&manager, &credentials, &|| NOW);
        let ended = tokio::time::timeout(std::time::Duration::from_secs(1), round).await;

        assert!(ended.is_err(), "the round is still running");
        assert_eq!(
            *followed.borrow(),
            crate::Credentials {
                rounds: 0,
                has_tokens: false,
                issued_elsewhere: true,
            }
        );
    }

    #[tokio::test]
    async fn a_finished_round_announces_an_epoch_issued_elsewhere() {
        let (credentials, followed) = tokio::sync::watch::channel(crate::Credentials::default());
        let manager = restored_manager_over(IssuedElsewhere::new(false), &[]);
        manager.refresh(NOW).await.expect("a round");

        super::announce_refresh(&credentials, &manager, NOW);

        assert_eq!(
            *followed.borrow(),
            crate::Credentials {
                rounds: 1,
                has_tokens: false,
                issued_elsewhere: true,
            }
        );
    }

    #[tokio::test]
    async fn an_epoch_issued_elsewhere_is_reported_once_per_epoch() {
        let manager = restored_manager_over(IssuedElsewhere::new(false), &[]);
        manager.refresh(NOW).await.expect("a round");
        let notice = super::IssuedElsewhereNotice::default();

        let first = notice.due(&manager, NOW);
        let again = notice.due(&manager, NOW + 600);

        assert!(first, "the first round that meets it says so");
        assert!(
            !again,
            "a round every ten minutes must not repeat it all epoch"
        );
    }

    #[test]
    fn an_epoch_this_wallet_holds_is_never_reported() {
        let manager = restored_manager(&[(EPOCH, &[1])]);

        assert!(!super::IssuedElsewhereNotice::default().due(&manager, NOW));
    }

    /// When each round of a refresh task runs, in seconds from its start,
    /// given whether each round succeeds.
    async fn refresh_rounds(outcomes: &[bool]) -> Vec<u64> {
        let (mut rounds, task) = rounds_over(outcomes, None);
        let rounds = take_rounds(&mut rounds, 5).await;
        task.abort();
        rounds
    }

    /// Runs `refresh_forever` over `outcomes` (then successes), with
    /// `online` as its online edge, reporting each round's start in seconds.
    fn rounds_over(
        outcomes: &[bool],
        online: Option<tokio::sync::watch::Receiver<u64>>,
    ) -> (
        tokio::sync::mpsc::UnboundedReceiver<u64>,
        tokio::task::JoinHandle<()>,
    ) {
        let rounds: Vec<super::Round> = outcomes
            .iter()
            .map(|&went_through| {
                if went_through {
                    super::Round::Refreshed
                } else {
                    super::Round::Lost
                }
            })
            .collect();
        rounds_ending(&rounds, online)
    }

    /// [`rounds_over`], each round ending as `outcomes` says.
    fn rounds_ending(
        outcomes: &[super::Round],
        online: Option<tokio::sync::watch::Receiver<u64>>,
    ) -> (
        tokio::sync::mpsc::UnboundedReceiver<u64>,
        tokio::task::JoinHandle<()>,
    ) {
        let start = tokio::time::Instant::now();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut outcomes = Vec::from(outcomes).into_iter();
        let task = tokio::spawn(super::refresh_forever(
            move || {
                let _ = tx.send(start.elapsed().as_secs());
                let outcome = outcomes.next().unwrap_or(super::Round::Refreshed);
                async move { outcome }
            },
            online,
        ));
        (rx, task)
    }

    async fn take_rounds(rx: &mut tokio::sync::mpsc::UnboundedReceiver<u64>, n: usize) -> Vec<u64> {
        let mut rounds = Vec::new();
        while rounds.len() < n {
            rounds.push(rx.recv().await.expect("the task runs"));
        }
        rounds
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_round_runs_again_as_soon_as_the_host_comes_back_online() {
        let (online, edge) = tokio::sync::watch::channel(0u64);
        let (mut rx, task) = rounds_over(&[false, true], Some(edge));
        assert_eq!(rx.recv().await, Some(0));

        tokio::time::sleep(Duration::from_secs(4)).await;
        online.send_modify(|n| *n += 1);

        assert_eq!(rx.recv().await, Some(4));
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_that_went_through_waits_its_period_whatever_the_network_does() {
        let (online, edge) = tokio::sync::watch::channel(0u64);
        let (mut rx, task) = rounds_over(&[true, true], Some(edge));
        assert_eq!(rx.recv().await, Some(0));

        tokio::time::sleep(Duration::from_secs(4)).await;
        online.send_modify(|n| *n += 1);

        assert_eq!(rx.recv().await, Some(600));
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_closed_online_edge_leaves_the_retry_schedule_as_it_is() {
        let (online, edge) = tokio::sync::watch::channel(0u64);
        drop(online);
        let (mut rx, task) = rounds_over(&[false, false, true], Some(edge));

        assert_eq!(take_rounds(&mut rx, 3).await, [0, 15, 45]);
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_refresh_is_retried_soon_and_sooner_than_the_period() {
        let rounds = refresh_rounds(&[false, false, true, true, true]).await;

        assert_eq!(rounds, [0, 15, 45, 645, 1245]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_that_ends_the_wallet_runs_no_other() {
        let (mut rx, task) = rounds_ending(&[super::Round::Lost, super::Round::Over], None);

        assert_eq!(take_rounds(&mut rx, 2).await, [0, 15]);
        let later = tokio::time::timeout(super::REFRESH_PERIOD * 3, rx.recv()).await;
        assert_eq!(later, Ok(None), "the loop ended and dropped its refresh");
        task.await.expect("the loop returns");
    }

    #[tokio::test(start_paused = true)]
    async fn retries_back_off_up_to_the_period() {
        let rounds = refresh_rounds(&[false; 5]).await;

        assert_eq!(rounds, [0, 15, 45, 105, 225]);
    }

    fn batch_of_three() -> SessionTokenSource {
        source_over(&[(EPOCH, &[1, 2, 3])]).0
    }

    fn lead(provider: &SessionTokenProvider) -> [u8; SESSION_TOKEN_LEN] {
        provider().first().expect("a token").0
    }

    /// The lines this thread logged under this module.
    mod captured {
        use std::cell::RefCell;

        thread_local! {
            static LINES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        }

        struct Capture;

        impl log::Log for Capture {
            fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
                true
            }

            fn log(&self, record: &log::Record<'_>) {
                if record.target().ends_with("::tokens") {
                    LINES.with(|lines| lines.borrow_mut().push(record.args().to_string()));
                }
            }

            fn flush(&self) {}
        }

        static CAPTURE: Capture = Capture;

        /// Starts capturing this thread's lines, dropping what it held.
        pub(super) fn start() {
            let _ = log::set_logger(&CAPTURE);
            log::set_max_level(log::LevelFilter::Info);
            LINES.with(|lines| lines.borrow_mut().clear());
        }

        pub(super) fn take() -> Vec<String> {
            LINES.with(|lines| std::mem::take(&mut *lines.borrow_mut()))
        }
    }

    /// Each establishment logs which token it leads with: at the install's
    /// place, the one its previous establishment led with, or a later one
    /// past those live sessions claim. The line never carries a serial, nor
    /// any byte of a token.
    #[test]
    fn each_establishment_logs_which_token_it_leads_with_and_no_serial() {
        captured::start();
        let open = batch_of_three();
        let first = open();

        let _ = first();
        let _ = first();
        let second = open();
        let _ = second();

        let lines = captured::take();
        assert_eq!(
            lines,
            [
                "session token: this establishment leads with the token at the install's place \
                 in the batch",
                "session token: this establishment leads with the token its previous one led with",
                "session token: this establishment leads with the first free token from the \
                 install's place, skipping the 1 token(s) live sessions of this process still \
                 claim",
            ]
        );
        for fill in [1u8, 2, 3] {
            let serial_bytes = hex::encode([fill; 8]);
            assert!(
                lines.iter().all(|line| !line.contains(&serial_bytes)),
                "no token material in {lines:?}"
            );
        }
    }

    /// A session with no token at all (the refresh has not reached the
    /// issuer, or the wallet has no subscription) says so. It used to log
    /// that every token was claimed by a live session of this process, which
    /// reads as a leak between sessions and sent an investigation the wrong
    /// way while the daemon could simply not reach the API.
    #[test]
    fn a_session_with_no_token_at_hand_says_so_and_not_that_they_are_claimed() {
        captured::start();
        let open = source_over(&[]).0;
        let session = open();

        assert!(session().is_empty());

        assert_eq!(
            captured::take(),
            [
                "session token: no token of this epoch is at hand, so this establishment has none \
              to lead with"
            ]
        );
    }

    /// The line an empty batch must not be confused with: tokens there are,
    /// and every one is held by another live session of this process.
    #[test]
    fn a_session_whose_every_token_is_claimed_says_so() {
        let open = source_over(&[(EPOCH, &[1])]).0;
        let first = open();
        let _ = first();
        captured::start();
        let second = open();

        assert_eq!(second().len(), 1, "the held serial stays at the tail");

        assert_eq!(
            captured::take(),
            [
                "session token: every token of the batch is claimed by a live session of this \
              process"
            ]
        );
    }

    #[test]
    fn a_session_is_handed_the_whole_batch_and_spends_none_of_it() {
        let open = batch_of_three();
        let session = open();

        assert_eq!(session().len(), 3);
        assert_eq!(session().len(), 3, "a redial is handed the batch again");
    }

    #[test]
    fn no_session_leads_with_the_serial_another_session_holds() {
        let open = batch_of_three();
        let main = open();
        let route = open();

        let main_lead = lead(&main);
        let route_stack = route();

        assert_ne!(route_stack[0].0, main_lead);
        assert_eq!(
            route_stack.last().map(|token| token.0),
            Some(main_lead),
            "a held serial goes last"
        );
    }

    #[test]
    fn a_redial_keeps_the_serial_another_session_holds_in_its_stack() {
        let open = batch_of_three();
        let main = open();
        let _ = main();
        let route = open();
        let route_lead = lead(&route);

        let redial = main();

        assert!(
            redial.iter().any(|token| token.0 == route_lead),
            "the exit may have admitted this session on the serial the other one leads with"
        );
    }

    #[test]
    fn a_redialling_session_leads_with_its_own_serial_again() {
        let open = batch_of_three();
        let first = open();
        let _ = first();
        let session = open();
        let own = lead(&session);
        drop(first);

        assert_eq!(
            lead(&session),
            own,
            "a freed serial ahead of it is not taken"
        );
    }

    #[test]
    fn a_session_that_ends_frees_its_serial() {
        let open = batch_of_three();
        let ended = open();
        let freed = lead(&ended);
        let live = open();
        let _ = live();
        drop(ended);

        let next = open();

        assert_eq!(lead(&next), freed);
    }

    #[test]
    fn a_new_epoch_leads_with_a_token_of_that_epoch() {
        let (open, clock) = source_over(&[(EPOCH, &[1, 2, 3]), (EPOCH + 1, &[4, 5, 6])]);
        let session = open();
        let _ = session();

        clock.store((EPOCH + 1) * EPOCH_SECS + 5, Ordering::SeqCst);
        let next = session();

        let next_epoch = [token(4), token(5), token(6)];
        assert_eq!(next.len(), 3);
        assert!(next.iter().all(|t| next_epoch.contains(&t.0)));
    }

    #[test]
    fn a_wallet_without_a_token_this_epoch_hands_an_empty_stack() {
        let open = source_over(&[]).0;

        assert!(open()().is_empty());
    }
}
