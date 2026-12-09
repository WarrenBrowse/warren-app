//! TLS for the daemon's HTTPS clients.
//!
//! reqwest's own rustls config keeps session tickets and resumes with them, which lets a server
//! link a client's connections across time and across the addresses it came from (in clear before
//! the tunnel, then through each exit). The engine's clients and the SDK's marked transport
//! already refuse resumption; this config gives the daemon's reqwest clients the same.
//!
//! A preconfigured config replaces every TLS option of the reqwest builder, `tls_sni` included,
//! so SNI is chosen here and nowhere else.

/// Hands `builder` the daemon's TLS config, with or without SNI, and the transport rules every
/// Warren client follows: no redirect, since a signed request replays wherever it is sent until
/// its window closes, and no proxy, since none is ever configured for the daemon and one found
/// in its environment would see every request.
pub(crate) fn configure(builder: reqwest::ClientBuilder, sni: bool) -> reqwest::ClientBuilder {
    builder
        .use_preconfigured_tls(client_config(warren_roots(), sni))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
}

/// The authority every Warren host gets its certificate from (Let's Encrypt), and no other.
///
/// The requests carry the wallet address and some answers are unsigned, so any other public
/// authority, or a certificate obtained from one, must not be able to read or forge them. The
/// legacy API client pins the same authority. Taken by organisation rather than by single
/// root, so the next root of that authority is trusted as soon as the bundle carries it.
fn warren_roots() -> rustls::RootCertStore {
    const ISSUER: &[u8] = b"Internet Security Research Group";
    rustls::RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS
            .iter()
            .filter(|anchor| {
                anchor
                    .subject
                    .as_ref()
                    .windows(ISSUER.len())
                    .any(|window| window == ISSUER)
            })
            .cloned(),
    )
}

/// The engine's config for a server Warren runs: the post-quantum hybrid then `X25519`, TLS
/// 1.3, no resumption, and HTTP/1.1 over ALPN since the daemon's reqwest has no HTTP/2.
fn client_config(roots: rustls::RootCertStore, sni: bool) -> rustls::ClientConfig {
    let mut config = warrenguard_tls::https_client_config(roots, &[b"http/1.1"])
        .expect("the engine's HTTPS config builds from a fixed provider");
    config.enable_sni = sni;
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    use rustls::{HandshakeKind, ServerConfig};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const CA: &[u8] = include_bytes!("testdata/tls-test-ca.cert.pem");
    const CERT: &[u8] = include_bytes!("testdata/tls-localhost.cert.pem");
    const KEY: &[u8] = include_bytes!("testdata/tls-localhost.key.pem");

    /// What the server saw of one TLS handshake.
    #[derive(Debug, PartialEq)]
    struct Seen {
        sni: Option<String>,
        kind: Option<HandshakeKind>,
        kx: Option<rustls::NamedGroup>,
    }

    /// A TLS server that issues session tickets and would resume on them, so a client that
    /// resumes shows up as a resumed handshake. It accepts the post-quantum hybrid and the
    /// classical groups, as the Warren hosts do.
    async fn server() -> (u16, tokio::sync::mpsc::UnboundedReceiver<Seen>) {
        let provider = warrenguard_tls::exit_server_crypto_provider();
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(CERT).unwrap()],
                PrivateKeyDer::from_pem_slice(KEY).unwrap(),
            )
            .unwrap();
        config.ticketer = rustls::crypto::ring::Ticketer::new().unwrap();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    continue;
                };
                let (_, connection) = tls.get_ref();
                let _ = tx.send(Seen {
                    sni: connection.server_name().map(str::to_owned),
                    kind: connection.handshake_kind(),
                    kx: connection.negotiated_key_exchange_group().map(|g| g.name()),
                });
                let mut request = [0u8; 1024];
                let _ = tls.read(&mut request).await;
                let _ = tls
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                let _ = tls.shutdown().await;
            }
        });
        (port, rx)
    }

    async fn two_connections(sni: bool) -> Vec<Seen> {
        let (port, mut seen) = server().await;
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(CA).unwrap())
            .unwrap();
        let client = reqwest::Client::builder()
            .use_preconfigured_tls(client_config(roots, sni))
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();

        let url = format!("https://localhost:{port}/");
        let mut handshakes = Vec::new();
        for _ in 0..2 {
            client.get(&url).send().await.unwrap();
            handshakes.push(seen.recv().await.unwrap());
        }
        handshakes
    }

    fn subjects(roots: &rustls::RootCertStore) -> Vec<String> {
        roots
            .roots
            .iter()
            .map(|anchor| String::from_utf8_lossy(anchor.subject.as_ref()).into_owned())
            .collect()
    }

    #[test]
    fn the_warren_hosts_chain_is_trusted() {
        let subjects = subjects(&warren_roots());

        assert!(subjects.iter().any(|s| s.contains("ISRG Root X1")));
        assert!(subjects.iter().any(|s| s.contains("ISRG Root X2")));
    }

    #[test]
    fn no_other_authority_is_trusted() {
        let subjects = subjects(&warren_roots());

        assert!(
            subjects
                .iter()
                .all(|s| s.contains("Internet Security Research Group")),
            "{subjects:?}"
        );
    }

    /// A plain HTTP server that answers every request with `response` and counts connections.
    async fn plain_server(
        response: String,
    ) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        tokio::spawn(async move {
            loop {
                let (mut tcp, _) = listener.accept().await.unwrap();
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut request = [0u8; 4096];
                let _ = tcp.read(&mut request).await;
                let _ = tcp.write_all(response.as_bytes()).await;
                let _ = tcp.shutdown().await;
            }
        });
        (port, hits)
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let (elsewhere, elsewhere_hits) = plain_server(OK.to_owned()).await;
        let (origin, _) = plain_server(format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:{elsewhere}/\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        ))
        .await;
        let client = configure(reqwest::Client::builder(), true).build().unwrap();

        let response = client
            .get(format!("http://127.0.0.1:{origin}/"))
            .header("X-Warren-PubKey", "signed")
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(elsewhere_hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_proxy_is_never_used() {
        let (proxy, proxy_hits) = plain_server(OK.to_owned()).await;
        let (origin, origin_hits) = plain_server(OK.to_owned()).await;
        let builder = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{proxy}")).unwrap());
        let client = configure(builder, true).build().unwrap();

        client
            .get(format!("http://127.0.0.1:{origin}/"))
            .send()
            .await
            .unwrap();

        assert_eq!(proxy_hits.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(origin_hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_second_connection_does_not_resume_the_first_session() {
        let handshakes = two_connections(true).await;

        assert_eq!(handshakes[1].kind, Some(HandshakeKind::Full));
    }

    #[tokio::test]
    async fn sni_stays_off_when_the_caller_turns_it_off() {
        let handshakes = two_connections(false).await;

        assert!(handshakes.iter().all(|seen| seen.sni.is_none()));
    }

    /// The Warren hosts accept the post-quantum hybrid, and the daemon lists it first, so
    /// every connection settles on it, with SNI and without.
    #[tokio::test]
    async fn every_connection_settles_on_the_post_quantum_hybrid() {
        for sni in [true, false] {
            let handshakes = two_connections(sni).await;

            assert!(
                handshakes
                    .iter()
                    .all(|seen| seen.kx == Some(rustls::NamedGroup::X25519MLKEM768)),
                "sni {sni}: {:?}",
                handshakes.iter().map(|seen| seen.kx).collect::<Vec<_>>()
            );
        }
    }
}
