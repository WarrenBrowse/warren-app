//! The request side of the `/v3` reads Rust makes on its own on iOS (the
//! announcements, the forum digest): one unsigned GET on the API host of the
//! compiled environment. The read rule, the anchor follower and the store of
//! the anchor reached are `warren_product_env::followed`'s, shared with the
//! desktop daemon and Android. The exit list rides the REST stack Swift
//! configured instead (`api_client::api`).

use std::time::Duration;

use warren_contract::envelope::MAX_ENVELOPE_LEN;
use warren_product_env::followed::Answer;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(15);

/// A client for those reads, `None` when one cannot be built. HTTPS only, a
/// redirect included, as App Transport Security held the URLSession fetch it
/// replaces.
pub(crate) fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .https_only(true)
        .build()
        .ok()
}

/// One unsigned `GET` of `path` on the API host. A body past the largest
/// signed document the contract parses is not read to its end, and reads as
/// an empty one, which no verifier accepts.
pub(crate) async fn get(client: &reqwest::Client, path: String) -> Answer {
    let url = format!(
        "{}{path}",
        warren_product_env::API_URL.trim_end_matches('/')
    );
    let Ok(mut response) = client.get(&url).timeout(READ_TIMEOUT).send().await else {
        return Answer::Unanswered;
    };
    let status = response.status().as_u16();
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len() + chunk.len() <= MAX_ENVELOPE_LEN => {
                body.extend_from_slice(&chunk);
            }
            Ok(Some(_)) => {
                return Answer::Http {
                    status,
                    body: String::new(),
                };
            }
            Ok(None) => break,
            Err(_) => return Answer::Unanswered,
        }
    }
    Answer::Http {
        status,
        body: String::from_utf8(body).unwrap_or_default(),
    }
}
