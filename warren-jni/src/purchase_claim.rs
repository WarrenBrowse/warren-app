//! The purchase claim `WarrenJni.redeemVoucher` recognizes: the wpid the app
//! opened the checkout with, followed by the pull secret warren-api hands the
//! voucher out against. Host-tested; the redeem that consumes it is
//! Android-gated in `android_jni`.

use zeroize::Zeroizing;

/// A purchase to collect rather than a voucher to redeem.
pub(crate) struct PurchaseClaim {
    pub(crate) wpid: String,
    /// Bearer material for a paid voucher: wiped on drop.
    pub(crate) pull_secret: Zeroizing<String>,
}

/// Detect the claim shape: exactly 96 ASCII hex chars (after trimming), the
/// 32-hex wpid followed by the 64-hex pull secret, lowercased. A voucher (16
/// Crockford-32 characters) can never take that shape, so anything else is a
/// regular voucher secret. Mirrors the desktop daemon's `as_purchase_claim`.
pub(crate) fn parse(input: &str) -> Option<PurchaseClaim> {
    let trimmed = input.trim();
    if trimmed.len() != 96 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let lower = Zeroizing::new(trimmed.to_ascii_lowercase());
    let (wpid, pull_secret) = lower.split_at(32);
    Some(PurchaseClaim {
        wpid: wpid.to_owned(),
        pull_secret: Zeroizing::new(pull_secret.to_owned()),
    })
}

/// What a failed `POST /v1/register` does to a redemption, and to the pulled
/// secret the pull left as the only copy of a paid voucher. Mirrors the
/// desktop daemon's `submit_voucher`: only a verdict on the voucher itself
/// drops the secret.
#[derive(Debug)]
pub(crate) enum RegisterFailure {
    /// A transport failure or a server error: retry, keep the secret.
    Transient,
    /// The wallet is banned: the refusal
    /// consumed nothing, so the secret is kept for after the ban, and a retry
    /// cannot change the answer.
    Banned(warren_standing::Ban),
    /// The voucher is unknown, spent, cancelled or expired: the secret is
    /// worth nothing any more.
    VoucherDead,
    /// Any other refusal: final for this attempt, the secret is kept.
    Refused,
}

pub(crate) fn classify_register_failure(error: &warren_api::ClientError) -> RegisterFailure {
    if let Some(ban) = warren_standing::Ban::from_client_error(error) {
        return RegisterFailure::Banned(ban);
    }
    match error {
        warren_api::ClientError::ServerStatus { status, body } if *status < 500 => {
            // The statuses the server gives a voucher verdict, told apart from
            // a malformed request or a throttle by naming the voucher.
            if matches!(status, 400 | 409 | 410) && body.contains("voucher") {
                RegisterFailure::VoucherDead
            } else {
                RegisterFailure::Refused
            }
        }
        _ => RegisterFailure::Transient,
    }
}

/// Voucher secrets pulled for a purchase and not redeemed yet, keyed by wpid.
/// The server hands a voucher out once, so a caller that lost the answer (a
/// register that failed, Kotlin dying before it sealed the voucher) finds it
/// here again for the life of the process.
/// Each entry keeps the pull secret that collected its voucher: the wpid
/// names the purchase in URLs and proves nothing, so the copy is handed back
/// against the same secret the server asked for. Both are paid bearer
/// secrets, wiped when they leave.
pub(crate) struct PulledVouchers(parking_lot::Mutex<std::collections::BTreeMap<String, Kept>>);

/// The pull secret that collected a voucher, and the voucher.
type Kept = (Zeroizing<String>, Zeroizing<String>);

impl PulledVouchers {
    pub(crate) const fn new() -> Self {
        Self(parking_lot::Mutex::new(std::collections::BTreeMap::new()))
    }

    /// The voucher kept for `claim`, if its pull secret is the one that
    /// collected it.
    pub(crate) fn get(&self, claim: &PurchaseClaim) -> Option<Zeroizing<String>> {
        let kept = self.0.lock();
        let (pull_secret, voucher) = kept.get(&claim.wpid)?;
        same_secret(pull_secret, &claim.pull_secret).then(|| voucher.clone())
    }

    pub(crate) fn keep(&self, claim: &PurchaseClaim, voucher: &str) {
        self.0.lock().insert(
            claim.wpid.clone(),
            (
                claim.pull_secret.clone(),
                Zeroizing::new(voucher.to_owned()),
            ),
        );
    }

    /// Drops every copy of `voucher` once it is redeemed or dead, whether it
    /// was redeemed through its claim or, sealed by Kotlin, as itself.
    pub(crate) fn forget(&self, voucher: &str) {
        self.0
            .lock()
            .retain(|_, (_, kept)| kept.as_str() != voucher);
    }
}

/// Compares two secrets in time independent of where they first differ.
/// The error a purchase poll answers while its payment has queued no voucher.
pub(crate) const PURCHASE_PENDING: &str = "purchase pending";

/// Why `redeemVoucher` did not credit the wallet.
pub(crate) enum RedeemError {
    /// The wallet is banned: the voucher was not consumed and stays the
    /// user's, and a pulled secret stays cached for after the ban.
    Banned(warren_standing::Ban),
    /// A verdict on the voucher itself: unknown, spent, cancelled or expired.
    VoucherRejected,
    /// The purchase's payment has queued no voucher yet: the poll keeps trying.
    PurchasePending,
    /// The server says the voucher is already redeemed, an earlier attempt of
    /// this process lost its answer, and whether that attempt credited this
    /// wallet could not be read: never told as a rejection, the voucher is
    /// kept and the next attempt reads again.
    OutcomeUnknown,
    /// Any other failure, with a loggable class and no secret in it.
    Failed(String),
}

impl RedeemError {
    /// The envelope Kotlin decodes: the refusal of a ban, or
    /// `{"ok":false,"error":..}` whose `error` names a pending purchase and a
    /// rejected voucher exactly.
    pub(crate) fn envelope(&self) -> serde_json::Value {
        match self {
            RedeemError::Banned(ban) => warren_standing::ban_refusal_envelope(ban),
            RedeemError::VoucherRejected => {
                serde_json::json!({ "ok": false, "error": "voucher rejected" })
            }
            RedeemError::PurchasePending => {
                serde_json::json!({ "ok": false, "error": PURCHASE_PENDING })
            }
            RedeemError::OutcomeUnknown => {
                serde_json::json!({ "ok": false, "error": "redeem outcome unknown" })
            }
            RedeemError::Failed(error) => serde_json::json!({ "ok": false, "error": error }),
        }
    }
}

impl From<String> for RedeemError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// Whether a register refusal says the voucher is already redeemed (409,
/// `voucher already redeemed`), by this wallet or another: the server tells
/// them apart in its own records only, never in the answer.
pub(crate) fn is_already_redeemed(error: &warren_api::ClientError) -> bool {
    matches!(
        error,
        warren_api::ClientError::ServerStatus { status: 409, body } if body.contains("already redeemed")
    )
}

/// Register attempts whose answer this process never got (a transport
/// failure after the request may have left): the voucher, and the wallet's
/// expiry read before the first of them (`None`: it could not be read). A
/// later "already redeemed" for that voucher may be this wallet's own
/// redemption, whose answer was lost.
pub(crate) struct UnansweredRedeems(parking_lot::Mutex<Vec<(Zeroizing<String>, Option<u64>)>>);

impl UnansweredRedeems {
    pub(crate) const fn new() -> Self {
        Self(parking_lot::Mutex::new(Vec::new()))
    }

    /// The expiry recorded before the first unanswered attempt on `voucher`,
    /// `None` when no attempt on it went unanswered.
    pub(crate) fn before(&self, voucher: &str) -> Option<Option<u64>> {
        self.0
            .lock()
            .iter()
            .find(|(kept, _)| same_secret(kept, voucher))
            .map(|(_, before)| *before)
    }

    /// An attempt on `voucher` went unanswered; `before` is kept from the
    /// first one.
    pub(crate) fn record(&self, voucher: &str, before: Option<u64>) {
        let mut kept = self.0.lock();
        if !kept.iter().any(|(held, _)| same_secret(held, voucher)) {
            kept.push((Zeroizing::new(voucher.to_owned()), before));
        }
    }

    /// The outcome of `voucher` is known.
    pub(crate) fn forget(&self, voucher: &str) {
        self.0
            .lock()
            .retain(|(held, _)| !same_secret(held, voucher));
    }
}

/// Vouchers the server answered as redeemed whose new expiry could not be read
/// back from the subscription. The register answer's own expiry is not
/// authoritative, so the redemption is only reported once the read succeeds;
/// until then the voucher is kept, and its next attempt reads again rather
/// than redeeming it a second time.
pub(crate) struct RedeemedUnread(parking_lot::Mutex<Vec<Zeroizing<String>>>);

impl RedeemedUnread {
    pub(crate) const fn new() -> Self {
        Self(parking_lot::Mutex::new(Vec::new()))
    }

    /// Whether `voucher` was redeemed and its expiry is still unread.
    pub(crate) fn holds(&self, voucher: &str) -> bool {
        self.0.lock().iter().any(|held| same_secret(held, voucher))
    }

    /// Settles a redemption of `voucher` the server accepted, given the
    /// subscription expiry read after it (`Ok(None)`: no subscription, `Err`:
    /// not read).
    ///
    /// # Errors
    ///
    /// [`RedeemError::OutcomeUnknown`] when the expiry is unread and the
    /// voucher is kept for the next attempt; [`RedeemError::Failed`] for the
    /// auto-voucher (empty), whose retry redeems again.
    pub(crate) fn settle(
        &self,
        voucher: &str,
        after: Result<Option<u64>, ()>,
    ) -> Result<u64, RedeemError> {
        let mut held = self.0.lock();
        if let Ok(Some(expires_at)) = after {
            held.retain(|kept| !same_secret(kept, voucher));
            return Ok(expires_at);
        }
        if voucher.is_empty() {
            return Err(RedeemError::Failed(
                "redeemed, but the subscription could not be read".to_owned(),
            ));
        }
        if !held.iter().any(|kept| same_secret(kept, voucher)) {
            held.push(Zeroizing::new(voucher.to_owned()));
        }
        Err(RedeemError::OutcomeUnknown)
    }
}

/// What an "already redeemed" answer comes to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AlreadyRedeemed {
    /// This wallet's own earlier attempt redeemed it: its time is credited,
    /// until `expires_at`.
    Credited { expires_at: u64 },
    /// Redeemed elsewhere, or by an attempt of this wallet the process saw
    /// answered: the verdict on the voucher.
    Rejected,
    /// This wallet's lost attempt may have redeemed it, and its expiry could
    /// not be read to tell.
    Unknown,
}

/// Judges "already redeemed" for a voucher: `unanswered` is what
/// [`UnansweredRedeems::before`] holds for it, `after` the wallet's expiry
/// read now (`Ok(None)`: no subscription; `Err`: not read), `duration` the
/// voucher's own duration when the client knows it. The time an earlier
/// attempt of this wallet credited shows as an expiry moved by at least that
/// duration since the read before it. A smaller move, or one whose size the
/// client cannot check, may be a renewal or another voucher credited in
/// between: the outcome is then unknown, never claimed as this voucher's.
pub(crate) fn judge_already_redeemed(
    unanswered: Option<Option<u64>>,
    after: Result<Option<u64>, ()>,
    duration: Option<u64>,
) -> AlreadyRedeemed {
    let Some(before) = unanswered else {
        return AlreadyRedeemed::Rejected;
    };
    match (before, after) {
        (_, Err(())) | (None, Ok(Some(_))) => AlreadyRedeemed::Unknown,
        (_, Ok(None)) => AlreadyRedeemed::Rejected,
        (Some(before), Ok(Some(expires_at))) if expires_at <= before => AlreadyRedeemed::Rejected,
        (Some(before), Ok(Some(expires_at))) => match duration {
            Some(duration) if expires_at.saturating_sub(before) >= duration => {
                AlreadyRedeemed::Credited { expires_at }
            }
            _ => AlreadyRedeemed::Unknown,
        },
    }
}

fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

#[cfg(test)]
mod tests {
    use super::{
        AlreadyRedeemed, PulledVouchers, RedeemError, RedeemedUnread, RegisterFailure,
        UnansweredRedeems, classify_register_failure, is_already_redeemed, judge_already_redeemed,
        parse,
    };

    /// A retry after this wallet's own redemption lost its answer meets
    /// "already redeemed": an expiry moved by at least the voucher's duration
    /// is that credit, and the user is told the voucher worked. A smaller move,
    /// or one the client cannot size, may be another credit in between: never
    /// claimed, never told as a rejection either. A voucher no attempt of this
    /// process left unanswered is the server's verdict.
    #[test]
    fn already_redeemed_after_a_lost_answer_is_judged_by_the_wallets_expiry() {
        const MONTH: u64 = 30 * 86_400;
        let before = 1_000;
        assert_eq!(
            judge_already_redeemed(Some(Some(before)), Ok(Some(before + MONTH)), Some(MONTH)),
            AlreadyRedeemed::Credited {
                expires_at: before + MONTH
            }
        );
        assert_eq!(
            judge_already_redeemed(
                Some(Some(before)),
                Ok(Some(before + 7 * 86_400)),
                Some(MONTH)
            ),
            AlreadyRedeemed::Unknown,
            "a smaller credit in between, a renewal or another voucher"
        );
        assert_eq!(
            judge_already_redeemed(Some(Some(before)), Ok(Some(before + MONTH)), None),
            AlreadyRedeemed::Unknown,
            "a move whose size the client cannot check"
        );
        assert_eq!(
            judge_already_redeemed(Some(Some(4_000)), Ok(Some(4_000)), Some(MONTH)),
            AlreadyRedeemed::Rejected,
            "nothing credited: another wallet redeemed it"
        );
        assert_eq!(
            judge_already_redeemed(Some(Some(before)), Ok(None), Some(MONTH)),
            AlreadyRedeemed::Rejected
        );
        assert_eq!(
            judge_already_redeemed(Some(Some(before)), Err(()), Some(MONTH)),
            AlreadyRedeemed::Unknown
        );
        assert_eq!(
            judge_already_redeemed(Some(None), Ok(Some(4_000)), Some(MONTH)),
            AlreadyRedeemed::Unknown,
            "no expiry from before to compare with: never a rejection"
        );
        assert_eq!(
            judge_already_redeemed(None, Ok(Some(4_000)), Some(MONTH)),
            AlreadyRedeemed::Rejected,
            "no attempt of this process went unanswered"
        );
    }

    #[test]
    fn an_unanswered_attempt_keeps_the_expiry_read_before_the_first() {
        let unanswered = UnansweredRedeems::new();
        assert_eq!(unanswered.before("ABCD-EFGH"), None);
        unanswered.record("ABCD-EFGH", Some(10));
        unanswered.record("ABCD-EFGH", Some(99));
        assert_eq!(unanswered.before("ABCD-EFGH"), Some(Some(10)));
        assert_eq!(unanswered.before("WXYZ-0000"), None);
        unanswered.forget("ABCD-EFGH");
        assert_eq!(unanswered.before("ABCD-EFGH"), None);
    }

    /// The register answer's expiry is not authoritative: the date reported
    /// is the one read back from the subscription, whatever the register said.
    #[test]
    fn a_redemption_reports_the_expiry_read_back() {
        let unread = RedeemedUnread::new();

        let settled = unread.settle("ABCD-EFGH", Ok(Some(1_900_000_000)));

        assert!(matches!(settled, Ok(1_900_000_000)));
        assert!(!unread.holds("ABCD-EFGH"));
    }

    /// A voucher the server redeemed whose expiry could not be read is kept,
    /// and its next attempt reads again instead of redeeming it a second time
    /// (which would answer "already redeemed").
    #[test]
    fn a_redeemed_voucher_whose_expiry_is_unread_is_kept_until_it_is_read() {
        let unread = RedeemedUnread::new();

        let unreadable = unread.settle("ABCD-EFGH", Err(()));
        let no_subscription = unread.settle("ABCD-EFGH", Ok(None));

        assert!(matches!(unreadable, Err(RedeemError::OutcomeUnknown)));
        assert!(matches!(no_subscription, Err(RedeemError::OutcomeUnknown)));
        assert!(unread.holds("ABCD-EFGH"));
        assert!(!unread.holds("WXYZ-0000"));
        assert!(matches!(unread.settle("ABCD-EFGH", Ok(Some(5))), Ok(5)));
        assert!(!unread.holds("ABCD-EFGH"));
    }

    /// The auto-voucher redeems idempotently, so an unread expiry after it is
    /// a plain failure whose retry redeems again, and nothing is kept.
    #[test]
    fn an_auto_voucher_whose_expiry_is_unread_is_a_failure() {
        let unread = RedeemedUnread::new();

        let settled = unread.settle("", Err(()));

        assert!(matches!(settled, Err(RedeemError::Failed(_))));
        assert!(!unread.holds(""));
    }

    #[test]
    fn only_a_409_naming_a_redeemed_voucher_is_already_redeemed() {
        let status = |status, body: &str| warren_api::ClientError::ServerStatus {
            status,
            body: body.to_owned(),
        };
        assert!(is_already_redeemed(&status(
            409,
            r#"{"error":"voucher already redeemed"}"#
        )));
        assert!(!is_already_redeemed(&status(
            409,
            r#"{"error":"voucher redemption limit reached"}"#
        )));
        assert!(!is_already_redeemed(&status(
            410,
            r#"{"error":"voucher expired"}"#
        )));
    }

    /// A redemption whose outcome could not be told is not a rejection:
    /// Kotlin keeps the voucher and tries again.
    #[test]
    fn an_unknown_outcome_is_not_the_rejection_kotlin_decodes() {
        assert_eq!(
            RedeemError::OutcomeUnknown.envelope(),
            serde_json::json!({ "ok": false, "error": "redeem outcome unknown" })
        );
    }

    /// Kotlin tells a purchase still being paid, and a voucher the server
    /// refused, from any other failure by these two exact error strings.
    #[test]
    fn each_redeem_failure_answers_the_error_kotlin_decodes() {
        let cases = [
            (RedeemError::PurchasePending, "purchase pending"),
            (RedeemError::VoucherRejected, "voucher rejected"),
            (
                RedeemError::Failed("register failed: timeout".to_owned()),
                "register failed: timeout",
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(
                error.envelope(),
                serde_json::json!({ "ok": false, "error": expected })
            );
        }
    }

    /// A ban answers the standing refusal the app's ban screen reads.
    #[test]
    fn a_ban_answers_the_standing_refusal() {
        let ban = warren_standing::Ban {
            reason: warren_standing::BanReasonCode::Other,
            banned_at_unix_secs: None,
            lapses_at_unix_secs: Some(1_700_000_000),
        };

        assert_eq!(
            RedeemError::Banned(ban).envelope(),
            warren_standing::ban_refusal_envelope(&ban)
        );
    }

    fn claim(wpid_char: char, secret_char: char) -> super::PurchaseClaim {
        parse(&format!(
            "{}{}",
            wpid_char.to_string().repeat(32),
            secret_char.to_string().repeat(64)
        ))
        .expect("96 hex chars are a claim")
    }

    #[test]
    fn a_pulled_voucher_is_found_again_under_its_purchase() {
        let pulled = PulledVouchers::new();

        pulled.keep(&claim('a', '1'), "XXXX-YYYY-ZZZZ-WWWW");

        assert_eq!(
            pulled.get(&claim('a', '1')).as_deref().map(String::as_str),
            Some("XXXX-YYYY-ZZZZ-WWWW")
        );
        assert!(pulled.get(&claim('b', '1')).is_none());
    }

    #[test]
    fn the_kept_copy_answers_only_the_purchase_s_own_pull_secret() {
        // The wpid travels in URLs and proves nothing.
        let pulled = PulledVouchers::new();

        pulled.keep(&claim('a', '1'), "XXXX-YYYY-ZZZZ-WWWW");

        assert!(pulled.get(&claim('a', '2')).is_none());
    }

    #[test]
    fn a_redeemed_or_dead_voucher_leaves_every_purchase_it_was_kept_under() {
        let pulled = PulledVouchers::new();
        pulled.keep(&claim('a', '1'), "XXXX-YYYY-ZZZZ-WWWW");
        pulled.keep(&claim('b', '1'), "QQQQ-RRRR-SSSS-TTTT");

        pulled.forget("XXXX-YYYY-ZZZZ-WWWW");

        assert!(pulled.get(&claim('a', '1')).is_none());
        assert_eq!(
            pulled.get(&claim('b', '1')).as_deref().map(String::as_str),
            Some("QQQQ-RRRR-SSSS-TTTT")
        );
    }
    use warren_api::{BanReasonCode, ClientError};

    fn refused(status: u16, body: &str) -> ClientError {
        ClientError::ServerStatus {
            status,
            body: body.to_owned(),
        }
    }

    #[test]
    fn a_ban_refusal_stops_the_redemption_and_keeps_the_voucher() {
        let failure = classify_register_failure(&ClientError::Banned {
            reason_code: BanReasonCode::PortForwardingAbuse,
            lapses_at_unix_secs: None,
        });

        match failure {
            RegisterFailure::Banned(ban) => {
                assert_eq!(ban.reason, BanReasonCode::PortForwardingAbuse);
                assert_eq!(ban.lapses_at_unix_secs, None);
            }
            other => panic!("expected Banned, got {other:?}"),
        }
    }

    #[test]
    fn only_a_verdict_on_the_voucher_itself_kills_it() {
        for (status, body) in [
            (400, r#"{"error":"voucher unknown or invalid"}"#),
            (409, r#"{"error":"voucher already redeemed"}"#),
            (409, r#"{"error":"voucher redemption limit reached"}"#),
            (410, r#"{"error":"voucher was cancelled by the admin"}"#),
            (410, r#"{"error":"voucher expired"}"#),
        ] {
            assert!(
                matches!(
                    classify_register_failure(&refused(status, body)),
                    RegisterFailure::VoucherDead
                ),
                "{status} {body}"
            );
        }
    }

    #[test]
    fn a_refusal_that_says_nothing_of_the_voucher_keeps_it_without_retrying() {
        for (status, body) in [
            (429, ""),
            (403, r#"{"error":"forbidden"}"#),
            (409, r#"{"error":"pubkey already registered"}"#),
        ] {
            assert!(
                matches!(
                    classify_register_failure(&refused(status, body)),
                    RegisterFailure::Refused
                ),
                "{status} {body}"
            );
        }
    }

    #[test]
    fn a_server_error_or_a_transport_failure_is_retried() {
        assert!(matches!(
            classify_register_failure(&refused(503, "")),
            RegisterFailure::Transient
        ));
        assert!(matches!(
            classify_register_failure(&ClientError::BadClock),
            RegisterFailure::Transient
        ));
    }

    const SECRET: &str = "abababababababababababababababababababababababababababababababab";

    #[test]
    fn a_claim_is_96_hex_chars_in_any_case_and_comes_out_lowercased() {
        let claim = parse(&format!(
            "  0123456789ABCDEF0123456789abcdef{}\n",
            SECRET.to_uppercase()
        ))
        .expect("96 hex chars are a claim");

        assert_eq!(claim.wpid, "0123456789abcdef0123456789abcdef");
        assert_eq!(claim.pull_secret.as_str(), SECRET);
    }

    #[test]
    fn a_bare_wpid_or_a_voucher_is_not_a_claim() {
        // A wpid alone carries no pull secret, so it collects nothing.
        assert!(parse("0123456789abcdef0123456789abcdef").is_none());
        assert!(parse("ABCD-EFGH-JKMN-PQRS").is_none());
        assert!(parse("ABCDEFGHJKMNPQRS").is_none());
        assert!(parse("").is_none());
        assert!(parse(&format!("0123456789abcdef0123456789abcdeg{SECRET}")).is_none());
    }
}
