use regex::Regex;
use std::sync::LazyLock;
use talpid_types::tunnel::ErrorStateCause;

/// Used to parse [`talpid_types::tunnel::ErrorStateCause::AuthFailed`], which may be returned
/// in [`talpid_types::tunnel::ErrorStateCause`] when there is a failure to authenticate
/// with a remote server.
#[derive(Debug)]
pub enum AuthFailed {
    InvalidAccount,
    ExpiredAccount,
    TooManyConnections,
    /// Warren: the account was explicitly revoked (banned) by the operator,
    /// carried as the `[BANNED]` token from the exit's CRL rejection. Distinct
    /// from `ExpiredAccount` (renewable) so the app shows a suspension message.
    Banned,
    /// Warren: a ban specifically for port-forwarding abuse (the exit sealed
    /// the port-forwarding reason code), carried as the `[BANNED_PORT_FORWARDING]`
    /// token. Distinct from [`Self::Banned`] only so the app can show a
    /// forwarded-port-specific suspension; both are equally fatal.
    BannedPortForwarding,
    /// Warren: the tokens-only main session found no anonymous session token
    /// the exit admits although the subscription is active, carried as the
    /// `[NO_SESSION_TOKEN]` token. Other devices of the account, or an older
    /// client of it, hold this epoch's tokens, so the app offers the
    /// account's device list.
    NoSessionToken,
    /// Warren: two distinct exits refused this device's time on the dated
    /// session setup, carried as the `[CLOCK_SKEW]` token. One refusal alone
    /// is redialled, so this names the device clock only once a second exit
    /// agrees; the app asks the user to set the date and time to automatic.
    ClockSkew,
    /// Warren: the exit's signed descriptor offers no seal at the
    /// quantum-resistant floor and no other exit can serve (a custom exit is
    /// never replaced), carried as the `[EXIT_BELOW_SEAL_FLOOR]` token. A
    /// redial meets the same refusal, so the app says this exit must be
    /// updated.
    ExitBelowSealFloor,
    /// Warren: the main session has no session token and the API that mints
    /// them stayed unreachable for the whole refusal patience, carried as the
    /// `[API_UNREACHABLE]` token. The host stays blocked; the app says the
    /// API cannot be reached rather than calling the account expired, and a
    /// refresh that brings tokens dials again by itself.
    ApiUnreachable,
    Unknown,
}

impl<'a> From<&'a str> for AuthFailed {
    fn from(reason: &'a str) -> AuthFailed {
        use AuthFailed::*;
        match parse_string(reason) {
            Some("INVALID_ACCOUNT") => InvalidAccount,
            Some("EXPIRED_ACCOUNT") => ExpiredAccount,
            Some("TOO_MANY_CONNECTIONS") => TooManyConnections,
            Some("BANNED") => Banned,
            Some("BANNED_PORT_FORWARDING") => BannedPortForwarding,
            Some("NO_SESSION_TOKEN") => NoSessionToken,
            Some("CLOCK_SKEW") => ClockSkew,
            Some("EXIT_BELOW_SEAL_FLOOR") => ExitBelowSealFloor,
            Some("API_UNREACHABLE") => ApiUnreachable,
            Some(fail_id) => {
                log::warn!(
                    "Received AUTH_FAILED message with unknown failure ID: {}",
                    fail_id
                );
                Unknown
            }
            None => {
                log::warn!("Received invalid AUTH_FAILED message: {}", reason);
                Unknown
            }
        }
    }
}

impl AuthFailed {
    pub fn as_str(&self) -> &'static str {
        use AuthFailed::*;
        match self {
            InvalidAccount => "[INVALID_ACCOUNT]",
            ExpiredAccount => "[EXPIRED_ACCOUNT]",
            TooManyConnections => "[TOO_MANY_CONNECTIONS]",
            Banned => "[BANNED]",
            BannedPortForwarding => "[BANNED_PORT_FORWARDING]",
            NoSessionToken => "[NO_SESSION_TOKEN]",
            ClockSkew => "[CLOCK_SKEW]",
            ExitBelowSealFloor => "[EXIT_BELOW_SEAL_FLOOR]",
            ApiUnreachable => "[API_UNREACHABLE]",
            Unknown => "[Unknown]",
        }
    }
}

#[derive(Debug)]
pub struct UnexpectedErrorStateCause(());

impl TryFrom<&ErrorStateCause> for AuthFailed {
    type Error = UnexpectedErrorStateCause;

    fn try_from(cause: &ErrorStateCause) -> Result<Self, Self::Error> {
        match cause {
            ErrorStateCause::AuthFailed(Some(reason)) => Ok(AuthFailed::from(reason.as_str())),
            ErrorStateCause::AuthFailed(None) => Ok(AuthFailed::Unknown),
            _ => Err(UnexpectedErrorStateCause(())),
        }
    }
}

// Expects to take a string like "[INVALID_ACCOUNT] This is not a valid Mullvad account".
// The example input string would be split into:
// * "INVALID_ACCOUNT" - the ID of the failure reason.
// * "This is not a valid Mullvad account" - human-readable message (ignored).
// In the case that the message has preceding whitespace, it will be trimmed.
fn parse_string(reason: &str) -> Option<&str> {
    static REASON_REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[(\w+)\]\s*").unwrap());
    let captures = REASON_REGEX.captures(reason)?;
    captures.get(1).map(|m| m.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parsing() {
        let tests = [
            (
                Some("INVALID_ACCOUNT"),
                "[INVALID_ACCOUNT] This is not a valid Mullvad account",
            ),
            (
                Some("EXPIRED_ACCOUNT"),
                "[EXPIRED_ACCOUNT] This account has no time left",
            ),
            (
                Some("TOO_MANY_CONNECTIONS"),
                "[TOO_MANY_CONNECTIONS] This Mullvad account is already used by the maximum number of simultaneous connections",
            ),
            (
                Some("BANNED"),
                "[BANNED] exit rejected the session (banned); access suspended",
            ),
            (
                Some("BANNED_PORT_FORWARDING"),
                "[BANNED_PORT_FORWARDING] exit rejected the session (banned); access suspended for \
                 port-forwarding abuse",
            ),
            (None, "[Incomplete String"),
            (Some("REASON_REASON"), "[REASON_REASON]"),
            (Some("REASON_REASON"), "[REASON_REASON]A"),
            (None, "incomplete]"),
            (None, ""),
        ];

        for (expected_output, input) in tests.iter() {
            assert_eq!(*expected_output, parse_string(input));
        }
    }

    #[test]
    fn a_session_with_no_token_while_subscribed_reads_as_no_session_token() {
        // The message `talpid-warren-tunnel` carries once an active
        // subscription has waited out a session no token admits.
        let reason = "[NO_SESSION_TOKEN] no anonymous session token the exit admits (no token \
                      available) although the subscription is active";
        assert!(
            matches!(AuthFailed::from(reason), AuthFailed::NoSessionToken),
            "a tokenless session must parse as NoSessionToken"
        );
        assert_eq!(AuthFailed::NoSessionToken.as_str(), "[NO_SESSION_TOKEN]");
    }

    #[test]
    fn two_exits_refusing_the_device_clock_reads_as_clock_skew() {
        // The message `talpid-warren-tunnel`'s `refusal_error` carries once
        // a second exit refused this device's time.
        let reason = "[CLOCK_SKEW] two exits refused this device's time (clock skew); set the \
                      date and time to automatic";
        assert!(
            matches!(AuthFailed::from(reason), AuthFailed::ClockSkew),
            "a refused clock must parse as ClockSkew"
        );
        assert_eq!(AuthFailed::ClockSkew.as_str(), "[CLOCK_SKEW]");
    }

    #[test]
    fn no_token_and_an_api_out_of_reach_reads_as_api_unreachable() {
        // The message `talpid-warren-tunnel`'s `initial_session_closed`
        // carries once the account API stayed silent for the whole patience.
        let reason = "[API_UNREACHABLE] no anonymous session token at hand (no token \
                      available), and the Warren API that mints them cannot be reached";
        assert!(
            matches!(AuthFailed::from(reason), AuthFailed::ApiUnreachable),
            "an unreachable API must not read as an expired account"
        );
        assert_eq!(AuthFailed::ApiUnreachable.as_str(), "[API_UNREACHABLE]");
    }

    #[test]
    fn an_exit_below_the_seal_floor_reads_as_itself() {
        // The message `talpid-warren-tunnel` carries once no other exit can
        // replace an exit below the seal floor.
        let reason = "[EXIT_BELOW_SEAL_FLOOR] the exit offers no post-quantum seal and no other \
                      exit can serve; this exit must be updated";
        assert!(
            matches!(AuthFailed::from(reason), AuthFailed::ExitBelowSealFloor),
            "an exit below the floor must parse as itself"
        );
        assert_eq!(
            AuthFailed::ExitBelowSealFloor.as_str(),
            "[EXIT_BELOW_SEAL_FLOOR]"
        );
    }

    #[test]
    fn an_exit_device_limit_refusal_reads_as_too_many_connections() {
        // The message `talpid-warren-tunnel`'s `reject_error` carries for a
        // sealed device-limit refusal. It must reach the "too many
        // simultaneous connections" copy, never the expired-account one.
        let reason = "[TOO_MANY_CONNECTIONS] exit refused the session (device-limit); the account \
                      already uses its maximum number of simultaneous devices";
        assert!(
            matches!(AuthFailed::from(reason), AuthFailed::TooManyConnections),
            "a device limit must parse as TooManyConnections"
        );
    }
}
