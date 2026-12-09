//! Voucher redemption followed by the expiry read-back.
//!
//! Host-compiled so the sequence runs against a mock server in the routine
//! `cargo test` scope; `warren_account_ffi` (iOS only) drives it.

use std::time::Duration;

use warren_api::{ClientError, HttpTransport, PubkeySs58, RegisterAccountRequest, WarrenApiClient};

/// The register request for `voucher`, as the desktop daemon and Android build
/// it: an EMPTY voucher asks the server for its configured auto-voucher (the
/// beta grant, idempotent for a wallet already holding it), which the server
/// reads from the field being absent. Sent as an empty string, it is refused
/// as an unknown voucher.
pub(crate) fn register_request(pubkey_ss58: PubkeySs58, voucher: String) -> RegisterAccountRequest {
    RegisterAccountRequest {
        pubkey_ss58,
        voucher_secret: (!voucher.is_empty()).then_some(voucher),
        referral_code: None,
    }
}

/// What a redemption produced: the subscription's expiry as the signed
/// `GET /v1/subscription` reports it, and the time the voucher itself added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Redeemed {
    pub(crate) expires_at: u64,
    pub(crate) added_secs: u64,
}

/// Redeems `req`, then reads the expiry back from the signed subscription.
/// The register answer's own `expires_at` is not authoritative (the server
/// may answer 0), so it is never shown. The voucher's granted duration does
/// come from the register answer, the only place that knows it.
///
/// # Errors
///
/// The register's [`ClientError`] when it failed, or the subscription read's
/// when it kept failing after the voucher was redeemed. The caller shows an
/// error and the user retries: a wrong date shown as paid time is worse.
pub(crate) async fn register_then_read_expiry<T: HttpTransport>(
    client: &WarrenApiClient<T>,
    req: &RegisterAccountRequest,
    retry_delay: Duration,
) -> Result<Redeemed, ClientError> {
    let added_secs = client.register(req).await?.added_secs;
    let mut attempt = 0u32;
    loop {
        match client.subscription().await {
            Ok(sub) => {
                return Ok(Redeemed {
                    expires_at: sub.expires_at,
                    added_secs,
                });
            }
            Err(e @ ClientError::ServerStatus { status, .. }) if status < 500 => return Err(e),
            Err(e) if attempt >= 2 => return Err(e),
            Err(_) => {
                attempt += 1;
                tokio::time::sleep(retry_delay).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use warren_api::reqwest_transport::ReqwestTransport;
    use warren_api::{ClientError, PubkeySs58, RegisterAccountRequest, WarrenApiClient};
    use warren_identity::WarrenIdentity;

    use super::{Redeemed, register_request, register_then_read_expiry};

    const SEED: [u8; 32] = [76u8; 32];

    fn client(url: String) -> WarrenApiClient<ReqwestTransport> {
        WarrenApiClient::new(
            url,
            WarrenIdentity::from_seed(&SEED),
            ReqwestTransport::new(),
        )
    }

    fn pubkey() -> PubkeySs58 {
        let address = WarrenIdentity::from_seed(&SEED).address();
        PubkeySs58::try_from(address.as_str()).expect("valid address")
    }

    fn request() -> RegisterAccountRequest {
        RegisterAccountRequest {
            pubkey_ss58: pubkey(),
            voucher_secret: Some("AAAA-BBBB-CCCC-DDDD".to_owned()),
            referral_code: None,
        }
    }

    #[tokio::test]
    async fn an_empty_voucher_registers_without_a_voucher_secret_on_the_wire() {
        let mut server = mockito::Server::new_async().await;
        let address = WarrenIdentity::from_seed(&SEED).address();
        let register = server
            .mock("POST", "/v1/register")
            .match_body(mockito::Matcher::Json(
                serde_json::json!({ "pubkey_ss58": address }),
            ))
            .with_status(201)
            .with_body(r#"{"expires_at":0,"added_secs":2592000}"#)
            .create_async()
            .await;
        let _subscription = server
            .mock("GET", "/v1/subscription")
            .with_status(200)
            .with_body(r#"{"expires_at":1900000000}"#)
            .create_async()
            .await;

        let redeemed = register_then_read_expiry(
            &client(server.url()),
            &register_request(pubkey(), String::new()),
            Duration::ZERO,
        )
        .await;

        assert!(redeemed.is_ok(), "got {redeemed:?}");
        register.assert_async().await;
    }

    #[test]
    fn a_voucher_code_is_sent_as_typed() {
        let req = register_request(pubkey(), "AAAA-BBBB-CCCC-DDDD".to_owned());

        assert_eq!(req.voucher_secret.as_deref(), Some("AAAA-BBBB-CCCC-DDDD"));
    }

    #[tokio::test]
    async fn a_register_answering_no_expiry_yields_the_subscriptions_date() {
        let mut server = mockito::Server::new_async().await;
        let _register = server
            .mock("POST", "/v1/register")
            .with_status(201)
            .with_body(r#"{"expires_at":0,"added_secs":2592000}"#)
            .create_async()
            .await;
        let subscription = server
            .mock("GET", "/v1/subscription")
            .with_status(200)
            .with_body(r#"{"expires_at":1900000000}"#)
            .create_async()
            .await;

        let redeemed =
            register_then_read_expiry(&client(server.url()), &request(), Duration::ZERO).await;

        assert_eq!(
            redeemed.expect("redeemed"),
            Redeemed {
                expires_at: 1_900_000_000,
                added_secs: 2_592_000,
            }
        );
        subscription.assert_async().await;
    }

    #[tokio::test]
    async fn a_subscription_that_stays_unreadable_is_an_error_not_a_date() {
        let mut server = mockito::Server::new_async().await;
        let _register = server
            .mock("POST", "/v1/register")
            .with_status(201)
            .with_body(r#"{"expires_at":1900000000,"added_secs":2592000}"#)
            .create_async()
            .await;
        let subscription = server
            .mock("GET", "/v1/subscription")
            .with_status(503)
            .expect(3)
            .create_async()
            .await;

        let redeemed =
            register_then_read_expiry(&client(server.url()), &request(), Duration::ZERO).await;

        assert!(
            matches!(redeemed, Err(ClientError::ServerStatus { status: 503, .. })),
            "got {redeemed:?}"
        );
        subscription.assert_async().await;
    }
}
