//! Deleting the wallet's account from the server (signed `DELETE /v1/account`):
//! what its answer means for the app. Shared by both mobile FFIs, which make
//! the signed call and then log the device out only once this says the
//! account is gone, so a refused deletion leaves the wallet in place.

use warren_api::ClientError;

/// Whether the server's answer leaves the account deleted. A 404 counts: the
/// server held no subscription for this key but purged every other record tied
/// to it before answering.
#[must_use]
pub fn deleted(answer: &Result<(), ClientError>) -> bool {
    matches!(
        answer,
        Ok(()) | Err(ClientError::ServerStatus { status: 404, .. })
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(status: u16) -> Result<(), ClientError> {
        Err(ClientError::ServerStatus {
            status,
            body: String::new(),
        })
    }

    #[test]
    fn an_account_the_server_deleted_is_deleted() {
        assert!(deleted(&Ok(())));
    }

    #[test]
    fn an_account_the_server_held_no_subscription_for_is_deleted_all_the_same() {
        assert!(deleted(&status(404)));
    }

    #[test]
    fn an_account_the_server_did_not_delete_stays() {
        for answer in [status(503), status(401), Err(ClientError::AllHostsBlocked)] {
            assert!(!deleted(&answer), "{answer:?}");
        }
    }
}
