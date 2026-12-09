//! Replays the shared golden vector `vectors/forum_login_v3.json` (the
//! warren-vectors submodule): the login to warren-connect under
//! authentication `/v2` and the session headers of the forum requests that
//! follow it. warren-connect replays the same file on the other side of the
//! wire, so a mismatch here is a wire regression, never a reason to touch the
//! vector.
//!
//! In the crate for the reason `forum_login_v2_vector_tests` is: the vector
//! names a synthetic connect host, and the builders that accept it are
//! crate-private.

use warren_api::DeviceId;
use warren_contract::account_keys::{KeyHolder, verify_registration};
use warren_contract::auth_v2::{
    AUDIENCE_API, AuthV2Error, LoginRequest, SessionCredential, SessionGrant, login_message,
};
use warren_contract::ss58::AccountAddress;
use warren_identity::WarrenIdentity;

use super::session::{
    AUDIENCE_FORUM, SESSION_LOGIN_PATH, SessionLogin, build_session_login_request_with,
    session_login_outcome,
};
use super::signed_post_with_nonce;

const VECTOR_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../vectors/forum_login_v3.json"
);

/// The key sets of the account the v3 login signs for, with the public
/// phrase they derive from (`account_keys_v1.json`).
const ACCOUNT_KEYS_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../vectors/account_keys_v1.json"
);

fn read(path: &str) -> serde_json::Value {
    let raw = std::fs::read_to_string(path).unwrap_or_else(|err| {
        panic!("read {path}: {err} (run `git submodule update --init vectors`)")
    });
    serde_json::from_str(&raw).unwrap_or_else(|err| panic!("{path} parses: {err}"))
}

fn load() -> serde_json::Value {
    let vector = read(VECTOR_PATH);
    assert_eq!(
        vector["schema"], "forum_login/v3",
        "this suite replays forum_login v3"
    );
    vector
}

fn str_of<'a>(value: &'a serde_json::Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` is a string in {value}"))
}

fn nonce_of(hex_text: &str) -> [u8; 16] {
    hex::decode(hex_text)
        .expect("hex")
        .try_into()
        .expect("16 bytes")
}

/// The wallet of the vector's account: the public 24-word phrase whose
/// address is the login's subject.
fn wallet() -> WarrenIdentity {
    let keys = read(ACCOUNT_KEYS_PATH);
    WarrenIdentity::from_mnemonic(str_of(&keys["phrases"], "twenty_four_words"))
        .expect("the public phrase")
}

/// The key set the account registered, read back from its registration in
/// `account_keys_v1.json` and checked to be the one the v3 login names.
fn registered_key_set(vector: &serde_json::Value) -> warren_contract::account_keys::KeySet {
    let keys = read(ACCOUNT_KEYS_PATH);
    let registration = keys["registrations"]
        .as_array()
        .expect("registrations")
        .iter()
        .find(|r| r["verdict"] == "valid" && r["kind"] == "account")
        .expect("a valid account registration");
    let subject = str_of(registration, "subject");
    let address = AccountAddress::decode(subject).expect("an address");
    let signed = hex::decode(str_of(registration, "signed_hex")).expect("hex");
    let set = verify_registration(KeyHolder::Account, &address, &signed).expect("a key set");
    let named = &vector["login"]["key_set"];
    assert_eq!(str_of(named, "subject"), subject);
    let named_keys = named["keys"].as_array().expect("keys");
    assert_eq!(set.keys().len(), named_keys.len());
    for (key, named) in set.keys().iter().zip(named_keys) {
        assert_eq!(
            hex::encode(key.key.as_bytes()),
            str_of(named, "public_key_hex")
        );
    }
    set
}

#[test]
fn the_login_to_the_forum_is_rebuilt_field_for_field_and_verifies() {
    let vector = load();
    let login = &vector["login"];
    assert_eq!(str_of(login, "path"), SESSION_LOGIN_PATH);
    let pinned: LoginRequest =
        serde_json::from_str(str_of(login, "request_json")).expect("the pinned login parses");
    let device: DeviceId = pinned.device_id.expect("the vector names a device");
    let identity = wallet();
    assert_eq!(
        identity.address(),
        pinned.subject,
        "the phrase is the subject's"
    );
    let host = str_of(login, "url")
        .strip_prefix("https://")
        .and_then(|rest| rest.strip_suffix(SESSION_LOGIN_PATH))
        .expect("the login url");

    let built = build_session_login_request_with(
        identity.account_keys().expect("a seed identity holds them"),
        &identity.address(),
        Some(&device),
        &pinned.client,
        host,
        pinned.timestamp,
        nonce_of(&pinned.nonce_hex),
        &[0x5a; 32],
    )
    .expect("the vector's login builds");

    assert_eq!(built.url, str_of(login, "url"));
    // Every byte up to the signature set is the vector's: the composite is
    // hedged, so the signatures differ, and both verify below.
    let pinned_json = str_of(login, "request_json");
    let built_json = std::str::from_utf8(&built.body).expect("utf8");
    let cut = |json: &str| json.split(r#","signatures":"#).next().unwrap().to_owned();
    assert_eq!(
        cut(built_json),
        cut(pinned_json),
        "login bytes before the signatures"
    );

    let ours: LoginRequest = serde_json::from_slice(&built.body).expect("ours parses");
    let account = registered_key_set(&vector);
    assert_eq!(ours.verify(AUDIENCE_FORUM, &account), Ok(()));
    assert_eq!(pinned.verify(AUDIENCE_FORUM, &account), Ok(()));
    assert_eq!(
        ours.verify(AUDIENCE_API, &account),
        Err(AuthV2Error::WrongAudience),
        "a forum login is no login to warren-api"
    );
    assert_eq!(
        login_message(
            KeyHolder::Account,
            &ours.subject,
            ours.device_id.as_ref(),
            &ours.audience,
            ours.timestamp,
            &ours.nonce_hex,
            &ours.client,
        )
        .as_deref(),
        Ok(str_of(login, "message_utf8"))
    );
}

#[test]
fn the_granted_session_is_a_forum_session() {
    let vector = load();
    let grant_json = str_of(&vector["session"], "grant_json");

    let SessionLogin::Granted(session) = session_login_outcome(200, grant_json.as_bytes()) else {
        panic!("the vector's grant is a forum session");
    };
    assert_eq!(session.audience(), AUDIENCE_FORUM);
    let grant: SessionGrant = serde_json::from_str(grant_json).expect("parses");
    assert_eq!(session.expires_at_unix_secs(), grant.expires_at_unix_secs);
}

#[test]
fn each_forum_request_carries_the_vector_session_headers_byte_for_byte() {
    let vector = load();
    let grant: SessionGrant =
        serde_json::from_str(str_of(&vector["session"], "grant_json")).expect("parses");
    let session = SessionCredential::from_grant(&grant, AUDIENCE_FORUM).expect("a credential");

    let requests = vector["requests"].as_array().expect("requests");
    assert!(!requests.is_empty());
    for request in requests {
        let name = str_of(request, "name");
        assert!(
            matches!(name, "login_bound" | "notifications"),
            "unknown forum_login_v3 request name {name}: teach this suite to replay it"
        );
        let url = str_of(request, "url");
        let path = str_of(request, "path");
        let host = url
            .strip_prefix("https://")
            .and_then(|rest| rest.strip_suffix(path))
            .expect("the request url");
        let timestamp = request["timestamp"].as_u64().expect("timestamp");
        let body = str_of(request, "body_utf8").as_bytes().to_vec();

        let built = signed_post_with_nonce(
            &session,
            host,
            path,
            body.clone(),
            timestamp,
            nonce_of(str_of(request, "nonce_hex")),
        )
        .expect("builds");

        assert_eq!(built.url, url, "{name}: url");
        assert_eq!(built.body, body, "{name}: body");
        let pinned = request["headers"].as_object().expect("headers");
        for (header, value) in pinned {
            let got = built
                .headers
                .iter()
                .find(|(n, _)| n == header)
                .map(|(_, v)| v.as_str());
            assert_eq!(got, value.as_str(), "{name}: header {header}");
        }
        let extra: Vec<&str> = built
            .headers
            .iter()
            .map(|(n, _)| n.as_str())
            .filter(|n| !pinned.contains_key(*n))
            .collect();
        assert_eq!(
            extra,
            ["Content-Type"],
            "{name}: no wallet signature rides along"
        );
    }
}

#[test]
fn the_login_bound_body_is_the_one_every_platform_signs() {
    let vector = load();
    let login_bound = vector["requests"]
        .as_array()
        .expect("requests")
        .iter()
        .find(|r| r["name"] == "login_bound")
        .expect("the bound login");
    let body: serde_json::Value =
        serde_json::from_str(str_of(login_bound, "body_utf8")).expect("parses");
    let sid = body["sid"].as_str().expect("a sid");
    assert_eq!(
        super::login_body(sid).expect("a valid sid"),
        str_of(login_bound, "body_utf8").as_bytes()
    );
}

#[test]
fn a_session_from_another_audience_is_not_this_one() {
    let vector = load();
    let grant: SessionGrant =
        serde_json::from_str(str_of(&vector["session"], "grant_json")).expect("parses");
    let session = SessionCredential::from_grant(&grant, AUDIENCE_FORUM).expect("a credential");
    let cross = &vector["session_from_another_audience"];
    let of = vector["requests"]
        .as_array()
        .expect("requests")
        .iter()
        .find(|r| r["name"] == cross["of_request"])
        .expect("the request");

    let ours = session.sign_request(
        "POST",
        str_of(of, "path"),
        str_of(of, "body_utf8").as_bytes(),
        of["timestamp"].as_u64().expect("timestamp"),
        nonce_of(str_of(of, "nonce_hex")),
    );

    assert_ne!(ours.tag_hex, str_of(cross, "tag_hex"));
    assert_eq!(ours.tag_hex, str_of(of, "tag_hex"));
}

#[test]
fn the_pinned_refusals_class_as_the_flow_expects() {
    let vector = load();
    let responses = &vector["responses"];
    for name in ["update_required", "session_expired"] {
        let response = &responses[name];
        let status = u16::try_from(response["status"].as_u64().expect("status")).expect("u16");
        let body = str_of(response, "body_utf8");
        assert_eq!(status, 401, "{name}");
        let refusal: warren_contract::dto::AuthRefusal =
            serde_json::from_str(body).expect("a refusal the contract names");
        let expected = if name == "update_required" {
            warren_contract::dto::AuthRefusal::UpdateRequired
        } else {
            warren_contract::dto::AuthRefusal::SessionExpired
        };
        assert_eq!(refusal, expected, "{name}");
        assert!(
            matches!(
                session_login_outcome(status, body.as_bytes()),
                SessionLogin::Refused
            ),
            "{name}: a login answered with it sends nothing else"
        );
    }
}
