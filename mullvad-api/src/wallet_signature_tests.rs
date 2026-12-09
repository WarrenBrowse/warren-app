//! The daemon's REST requests (the access token, `AccountsProxy`,
//! `DevicesProxy`, the relay list), against an API that refuses the `/v1`
//! wallet signature of a hybrid-only account (401 `update_required`) the way
//! warren-api does once the account registered its key set. The account's
//! `/v2` session belongs to the daemon's SDK client; these Mullvad routes are
//! served without the wallet at all. A request that still carries the wallet
//! signature is refused, so none of them may: the account would lose every
//! one of these calls, and the daemon would raise the blocked-update screen
//! for a build that signs in under `/v2` everywhere else.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use talpid_types::net::wireguard;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::proxy::ApiConnectionMode;
use crate::{AccountsProxy, ApiEndpoint, DevicesProxy, RelayListProxy, Runtime, rest};

const ACCOUNT: &str = "wbAccountOfTheFakeApi";

/// One request as the fake API saw it: `METHOD /path`, and whether it carried
/// the wallet signature.
type Seen = (String, bool);

/// A fake warren-api for a hybrid-only account, serving the routes the
/// daemon's REST path names.
struct FakeApi {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl FakeApi {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let log = Arc::clone(&log);
                tokio::spawn(async move { serve(stream, log).await });
            }
        });
        Self { addr, seen }
    }

    /// The REST handle the daemon builds over this API.
    fn daemon_handle(&self) -> rest::MullvadRestHandle {
        let endpoint = ApiEndpoint {
            host: Some("api.example.test".to_owned()),
            address: Some(self.addr),
            disable_tls: true,
            #[cfg(feature = "api-override")]
            force_direct: true,
        };
        let runtime = Runtime::new(tokio::runtime::Handle::current(), &endpoint);
        daemon_rest_handle(&runtime)
    }

    /// The requests that went out under the wallet signature.
    fn signed(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, wallet_signed)| *wallet_signed)
            .map(|(request, _)| request.clone())
            .collect()
    }
}

/// The handle as `mullvad-daemon/src/startup.rs` builds it.
fn daemon_rest_handle(runtime: &Runtime) -> rest::MullvadRestHandle {
    runtime.mullvad_rest_handle(ApiConnectionMode::Direct.into_provider())
}

async fn serve(mut stream: TcpStream, seen: Arc<Mutex<Vec<Seen>>>) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        let Ok(read) = stream.read(&mut buf).await else {
            return;
        };
        if read == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..read]);
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split(' ');
    let method = request_line.next().unwrap_or_default().to_owned();
    let path = request_line.next().unwrap_or_default().to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    while raw.len() < head_end + length {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(read) => raw.extend_from_slice(&buf[..read]),
        }
    }
    let wallet_signed = headers
        .iter()
        .any(|(k, _)| k == "x-warren-pubkey" || k == "x-warren-sig");
    seen.lock()
        .unwrap()
        .push((format!("{method} {path}"), wallet_signed));
    let (status, body) = if wallet_signed {
        ("401 Unauthorized", r#"{"error":"update_required"}"#)
    } else {
        answer(&method, &path)
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn answer(method: &str, path: &str) -> (&'static str, &'static str) {
    const EXPIRY: &str = r#"{"access_token":"token","expiry":"2099-01-01T00:00:00Z"}"#;
    match (method, path) {
        ("POST", "/auth/v1/token") => ("200 OK", EXPIRY),
        ("GET", "/accounts/v1/accounts/me") => ("200 OK", "{}"),
        ("POST", "/accounts/v1/accounts") => ("201 Created", r#"{"number":"1"}"#),
        ("POST", "/app/v1/submit-voucher") => (
            "200 OK",
            r#"{"time_added":0,"new_expiry":"2099-01-01T00:00:00Z"}"#,
        ),
        ("DELETE", "/accounts/v1/accounts/me") => ("204 No Content", ""),
        ("GET", "/accounts/v1/devices") => ("200 OK", "[]"),
        ("POST", "/accounts/v1/devices") => ("201 Created", "{}"),
        ("GET", "/accounts/v1/devices/one") => ("200 OK", "{}"),
        ("DELETE", "/accounts/v1/devices/one") => ("204 No Content", ""),
        ("PUT", "/accounts/v1/devices/one/pubkey") => ("200 OK", "{}"),
        ("GET", "/app/v1/relays") => ("200 OK", "{}"),
        _ => ("404 Not Found", ""),
    }
}

fn pubkey() -> wireguard::PublicKey {
    wireguard::PrivateKey::new_from_random().public_key()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_access_token_is_asked_without_the_wallet_signature() {
    let api = FakeApi::start().await;
    let accounts = AccountsProxy::new(api.daemon_handle());

    // Any request on behalf of the account asks for its access token first.
    accounts
        .get_data_response(ACCOUNT.to_owned())
        .await
        .expect("served to the hybrid-only account");

    assert_eq!(api.signed().len(), 0, "{:?}", api.signed());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_account_calls_carry_no_wallet_signature() {
    let api = FakeApi::start().await;
    let accounts = AccountsProxy::new(api.daemon_handle());

    accounts
        .get_data_response(ACCOUNT.to_owned())
        .await
        .expect("account data");
    accounts
        .create_account_response()
        .await
        .expect("account creation");
    accounts
        .submit_voucher(ACCOUNT.to_owned(), "voucher".to_owned())
        .await
        .expect("voucher");
    accounts
        .delete_account(ACCOUNT.to_owned())
        .await
        .expect("account deletion");

    assert_eq!(api.signed().len(), 0, "{:?}", api.signed());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_device_calls_carry_no_wallet_signature() {
    let api = FakeApi::start().await;
    let devices = DevicesProxy::new(api.daemon_handle());

    devices
        .list_response(ACCOUNT.to_owned())
        .await
        .expect("device list");
    devices
        .get_response(ACCOUNT.to_owned(), "one".to_owned())
        .await
        .expect("one device");
    devices
        .create_response(ACCOUNT.to_owned(), pubkey())
        .await
        .expect("device creation");
    devices
        .replace_wg_key_response(ACCOUNT.to_owned(), "one".to_owned(), pubkey())
        .await
        .expect("key rotation");
    devices
        .remove(ACCOUNT.to_owned(), "one".to_owned())
        .await
        .expect("device removal");

    assert_eq!(api.signed().len(), 0, "{:?}", api.signed());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_relay_list_is_fetched_without_the_wallet_signature() {
    let api = FakeApi::start().await;
    let relays = RelayListProxy::new(api.daemon_handle());

    relays
        .relay_list_response(None)
        .await
        .expect("relay list");

    assert_eq!(api.signed().len(), 0, "{:?}", api.signed());
}
