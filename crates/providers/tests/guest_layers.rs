use providers::guest_layers::{GuestLayerFetcher, MAX_BLOB_ATTEMPTS};
use reqwest::Client;
use sha2::{Digest, Sha256};
use shared_errors::{Error, GuestFetchFailure, MicroVmRefusal};
use std::io::Write;
use std::time::Duration;

const TEST_BYTES: &[u8] = b"valid guest layer";
const WRONG_PREFIX: &[u8] = b"wrong";
const TEST_HOST: &str = "127.0.0.1:0";
const SERVER_WAIT: Duration = Duration::from_secs(3);
const SERVER_POLL: Duration = Duration::from_millis(10);

fn serve_blob(
    valid_retry: bool,
) -> (String, std::sync::mpsc::Sender<()>, std::thread::JoinHandle<Vec<Option<String>>>) {
    let listener = std::net::TcpListener::bind(TEST_HOST).expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = listener.local_addr().expect("address");
    let (finished, completion) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut ranges = Vec::new();
        'requests: for attempt in 0..MAX_BLOB_ATTEMPTS {
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        match completion.recv_timeout(SERVER_POLL) {
                            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                break 'requests;
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        }
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            };
            stream.set_nonblocking(false).expect("blocking stream");
            stream.set_read_timeout(Some(SERVER_WAIT)).expect("read timeout");
            let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
            let mut range = None;
            loop {
                let mut line = String::new();
                let count = std::io::BufRead::read_line(&mut reader, &mut line).expect("header");
                assert!(count > 0, "closed request");
                if line == "\r\n" {
                    break;
                }
                if line.to_ascii_lowercase().starts_with("range: ") {
                    range = Some(line["range: ".len()..].trim().to_owned());
                }
            }
            ranges.push(range);
            let (status, body, content_range) = if attempt == 0 {
                let body = &TEST_BYTES[WRONG_PREFIX.len()..];
                let range = format!(
                    "Content-Range: bytes {}-{}/{}\r\n",
                    WRONG_PREFIX.len(),
                    TEST_BYTES.len() - 1,
                    TEST_BYTES.len()
                );
                ("206 Partial Content", body, range)
            } else if valid_retry {
                ("200 OK", TEST_BYTES, String::new())
            } else {
                ("200 OK", b"wrong guest layer".as_slice(), String::new())
            };
            let headers = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{content_range}Connection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(headers.as_bytes()).expect("response headers");
            stream.write_all(body).expect("response body");
        }
        ranges
    });
    (format!("http://{address}/blob"), finished, server)
}

fn serve_single_blob(
    status: &'static str,
    body: &'static [u8],
) -> (String, std::thread::JoinHandle<Option<String>>) {
    let listener = std::net::TcpListener::bind(TEST_HOST).expect("bind");
    let address = listener.local_addr().expect("address");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("request");
        stream.set_read_timeout(Some(SERVER_WAIT)).expect("read timeout");
        let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
        let mut range = None;
        loop {
            let mut line = String::new();
            let count = std::io::BufRead::read_line(&mut reader, &mut line).expect("header");
            assert!(count > 0, "closed request");
            if line == "\r\n" {
                break;
            }
            if line.to_ascii_lowercase().starts_with("range: ") {
                range = Some(line["range: ".len()..].trim().to_owned());
            }
        }
        let headers = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(headers.as_bytes()).expect("response headers");
        stream.write_all(body).expect("response body");
        range
    });
    (format!("http://{address}/blob"), server)
}

#[tokio::test(flavor = "multi_thread")]
async fn resumed_wrong_prefix_retries_once_from_zero() {
    let outcomes = [true, false];
    let mut cases = 0;
    for valid_retry in outcomes {
        let root = tempfile::tempdir().expect("root");
        let digest = format!("{:x}", Sha256::digest(TEST_BYTES));
        let cache = store::guest_layer_cache::GuestLayerCache::new(root.path()).expect("cache");
        let staging = cache.staging(&digest).expect("staging");
        std::fs::write(staging.path().join("layer.part"), WRONG_PREFIX).expect("wrong prefix");
        let (url, finished, server) = serve_blob(valid_retry);
        let fetcher = GuestLayerFetcher::with_client_builder(
            Client::builder().no_proxy().timeout(SERVER_WAIT),
        )
        .expect("client");
        let result = fetcher
            .download_blob(
                &url,
                "test-token",
                &digest,
                TEST_BYTES.len() as u64,
                "layer.squashfs",
                &staging,
            )
            .await;
        drop(finished);
        let ranges = server.join().expect("server");
        assert!(!ranges.is_empty());
        assert_eq!(ranges.len(), MAX_BLOB_ATTEMPTS);
        let expected_range = format!("bytes={}-", WRONG_PREFIX.len());
        assert_eq!(ranges[0].as_deref(), Some(expected_range.as_str()));
        assert_eq!(ranges[1], None);
        assert_eq!(result.is_ok(), valid_retry);
        if valid_retry {
            assert_eq!(
                std::fs::read(staging.path().join("layer.squashfs")).expect("blob"),
                TEST_BYTES
            );
        } else {
            assert!(matches!(
                result,
                Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
            ));
            assert!(!staging.path().join("layer.squashfs").exists());
            assert!(!staging.path().join("layer.part").exists());
        }
        cases += 1;
    }
    assert!(cases > 0);
    assert_eq!(cases, outcomes.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn ignored_or_rejected_range_resets_partial() {
    let outcomes =
        [("200 OK", TEST_BYTES, true), ("416 Range Not Satisfiable", b"".as_slice(), false)];
    let mut cases = 0;
    for (status, body, accepted) in outcomes {
        let root = tempfile::tempdir().expect("root");
        let digest = format!("{:x}", Sha256::digest(TEST_BYTES));
        let cache = store::guest_layer_cache::GuestLayerCache::new(root.path()).expect("cache");
        let staging = cache.staging(&digest).expect("staging");
        std::fs::write(staging.path().join("layer.part"), WRONG_PREFIX).expect("prefix");
        let (url, server) = serve_single_blob(status, body);
        let fetcher =
            GuestLayerFetcher::with_client_builder(Client::builder().no_proxy()).expect("client");
        let result = fetcher
            .download_blob(
                &url,
                "test-token",
                &digest,
                TEST_BYTES.len() as u64,
                "layer.squashfs",
                &staging,
            )
            .await;
        let range = server.join().expect("server");
        assert_eq!(range, Some(format!("bytes={}-", WRONG_PREFIX.len())));
        assert_eq!(result.is_ok(), accepted);
        if accepted {
            assert_eq!(
                std::fs::read(staging.path().join("layer.squashfs")).expect("blob"),
                TEST_BYTES
            );
        } else {
            assert!(matches!(
                result,
                Err(Error::MicroVmRefused {
                    reason: MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::BlobRefused {
                        status: 416
                    }),
                    ..
                })
            ));
            assert!(!staging.path().join("layer.part").exists());
        }
        cases += 1;
    }
    assert!(cases > 0);
    assert_eq!(cases, outcomes.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_blob_redirect_is_refused_before_target_request() {
    let target = std::net::TcpListener::bind(TEST_HOST).expect("target bind");
    target.set_nonblocking(true).expect("target nonblocking");
    let target_address = target.local_addr().expect("target address");
    let source = std::net::TcpListener::bind(TEST_HOST).expect("source bind");
    let source_address = source.local_addr().expect("source address");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = source.accept().expect("source request");
        stream.set_read_timeout(Some(SERVER_WAIT)).expect("read timeout");
        let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
        let mut requests = 0;
        loop {
            let mut line = String::new();
            let count = std::io::BufRead::read_line(&mut reader, &mut line).expect("header");
            assert!(count > 0, "closed request");
            if line == "\r\n" {
                requests += 1;
                break;
            }
        }
        let response = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{target_address}/blob\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).expect("redirect");
        requests
    });
    let root = tempfile::tempdir().expect("root");
    let digest = format!("{:x}", Sha256::digest(TEST_BYTES));
    let cache = store::guest_layer_cache::GuestLayerCache::new(root.path()).expect("cache");
    let staging = cache.staging(&digest).expect("staging");
    let fetcher =
        GuestLayerFetcher::with_client_builder(Client::builder().no_proxy().timeout(SERVER_WAIT))
            .expect("client");
    let result = fetcher
        .download_blob(
            &format!("http://{source_address}/blob"),
            "",
            &digest,
            TEST_BYTES.len() as u64,
            "layer.squashfs",
            &staging,
        )
        .await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::BlobRefused {
                status: 302
            }),
            ..
        })
    ));
    assert_eq!(server.join().expect("source server"), 1);
    assert!(matches!(
        target.accept(),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
}

fn proxy_environment<'a>(
    proxy: &'a str,
    no_proxy: Option<&'a str>,
) -> impl Fn(&str) -> shared_errors::Result<Option<String>> + 'a {
    move |name| {
        Ok(match name {
            "HTTPS_PROXY" => Some(proxy.to_owned()),
            "NO_PROXY" => no_proxy.map(str::to_owned),
            _ => None,
        })
    }
}

async fn download_through_environment(
    proxy: &str,
    no_proxy: Option<&str>,
    target_url: &str,
) -> shared_errors::Result<Vec<u8>> {
    let root = tempfile::tempdir().expect("root");
    let digest = format!("{:x}", Sha256::digest(TEST_BYTES));
    let cache = store::guest_layer_cache::GuestLayerCache::new(root.path()).expect("cache");
    let staging = cache.staging(&digest).expect("staging");
    let fetcher = GuestLayerFetcher::with_proxy_environment(
        Client::builder().timeout(SERVER_WAIT),
        proxy_environment(proxy, no_proxy),
    )
    .expect("client");
    fetcher
        .download_blob(
            target_url,
            "test-token",
            &digest,
            TEST_BYTES.len() as u64,
            "layer.squashfs",
            &staging,
        )
        .await?;
    Ok(std::fs::read(staging.path().join("layer.squashfs")).expect("blob"))
}

#[tokio::test(flavor = "multi_thread")]
async fn no_proxy_bypasses_the_environment_proxy() {
    let (proxy_url, proxy_server) = serve_single_blob("502 Bad Gateway", b"");
    let (target_url, target_server) = serve_single_blob("200 OK", TEST_BYTES);
    let proxy = proxy_url.trim_end_matches("/blob");
    let blob = download_through_environment(proxy, Some("localhost,127.0.0.1"), &target_url).await;
    assert_eq!(blob.expect("direct download"), TEST_BYTES);
    assert_eq!(target_server.join().expect("target server"), None);
    drop(proxy_server);
}

#[tokio::test(flavor = "multi_thread")]
async fn environment_proxy_carries_the_request_without_no_proxy() {
    let (proxy_url, proxy_server) = serve_single_blob("200 OK", TEST_BYTES);
    let (target_url, _target_server) = serve_single_blob("502 Bad Gateway", b"");
    let proxy = proxy_url.trim_end_matches("/blob");
    let blob = download_through_environment(proxy, Some("unrelated.example"), &target_url).await;
    assert_eq!(blob.expect("proxied download"), TEST_BYTES);
    assert_eq!(proxy_server.join().expect("proxy server"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn unsupported_proxy_scheme_is_refused() {
    let refused = GuestLayerFetcher::with_proxy_environment(Client::builder(), |name| {
        Ok((name == "ALL_PROXY").then(|| "ftp://proxy.example".to_owned()))
    });
    assert!(matches!(
        refused,
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::ClientUnavailable),
            ..
        })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn socks_proxy_schemes_are_accepted() {
    for scheme in ["socks5", "socks5h"] {
        let fetcher = GuestLayerFetcher::with_proxy_environment(Client::builder(), |name| {
            Ok((name == "ALL_PROXY").then(|| format!("{scheme}://proxy.example:1080")))
        });
        assert!(fetcher.is_ok(), "{scheme}");
    }
}

struct RegistryCredential;

impl providers::guest_layers::GuestRegistryCredentials for RegistryCredential {
    fn credentials(
        &self,
    ) -> shared_errors::Result<providers::guest_layers::GuestRegistryCredentialStream<'_>> {
        Ok(Box::pin(futures_util::stream::iter([
            providers::contract::auth::ApiToken::new("refused-token")
                .map(|token| ("fixture-user".to_owned(), token)),
            providers::contract::auth::ApiToken::new("fixture-github-token")
                .map(|token| ("fixture-user".to_owned(), token)),
        ])))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn private_registry_fetch_requires_authenticated_github_account() {
    use openssl::asn1::Asn1Time;
    use openssl::bn::BigNum;
    use openssl::ec::{EcGroup, EcKey};
    use openssl::hash::MessageDigest;
    use openssl::nid::Nid;
    use openssl::pkey::PKey;
    use openssl::ssl::{SslAcceptor, SslMethod};
    use openssl::x509::{X509, X509NameBuilder};
    use std::io::Read;
    use std::sync::Arc;

    const PULL_TOKEN: &str = "fixture-pull-token";
    const AUTHORIZATION: &str = "authorization: Basic Zml4dHVyZS11c2VyOmZpeHR1cmUtZ2l0aHViLXRva2Vu";
    const MAX_REQUEST_BYTES: usize = 16 * 1024;
    const REQUEST_COUNT: usize = 7;
    let digest = format!("{:x}", Sha256::digest(TEST_BYTES));
    let files = [
        ("layer.squashfs", "application/vnd.gitvane.agent-guest.layer-squashfs.v1"),
        ("manifest.json", "application/vnd.gitvane.agent-guest.manifest.v1+json"),
        ("size-report.json", "application/vnd.gitvane.agent-guest.size-report.v1+json"),
    ];
    let layers: Vec<_> = files
        .iter()
        .map(|(title, media_type)| {
            serde_json::json!({
                "mediaType": media_type,
                "digest": format!("sha256:{digest}"),
                "size": TEST_BYTES.len(),
                "annotations": {"org.opencontainers.image.title": title},
            })
        })
        .collect();
    let manifest = serde_json::to_vec(&serde_json::json!({
        "artifactType": "application/vnd.gitvane.agent-guest.v2",
        "layers": layers,
    }))
    .expect("manifest");
    let pin = shared_types::guest_artifact::GuestArtifactPin::new(
        &format!("ghcr.io/exploshot/gitvane-agent-guest@sha256:{:x}", Sha256::digest(&manifest)),
        &digest,
        TEST_BYTES.len() as u64,
    )
    .expect("pin");
    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("curve"))
            .expect("key"),
    )
    .expect("private key");
    let mut name = X509NameBuilder::new().expect("name");
    name.append_entry_by_text("CN", "ghcr.io").expect("common name");
    let name = name.build();
    let mut certificate = X509::builder().expect("certificate");
    certificate
        .set_serial_number(&BigNum::from_u32(1).expect("serial").to_asn1_integer().expect("serial"))
        .expect("serial");
    certificate.set_subject_name(&name).expect("subject");
    certificate.set_issuer_name(&name).expect("issuer");
    certificate.set_pubkey(&key).expect("public key");
    certificate.set_not_before(&Asn1Time::days_from_now(0).expect("start")).expect("start");
    certificate.set_not_after(&Asn1Time::days_from_now(1).expect("end")).expect("end");
    certificate.sign(&key, MessageDigest::sha256()).expect("sign");
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).expect("TLS");
    acceptor.set_certificate(&certificate.build()).expect("certificate");
    acceptor.set_private_key(&key).expect("key");
    let acceptor = acceptor.build();
    let listener = std::net::TcpListener::bind(TEST_HOST).expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = listener.local_addr().expect("address");
    let server = std::thread::spawn(move || {
        let mut requests = 0;
        for _ in 0..REQUEST_COUNT {
            let deadline = std::time::Instant::now() + SERVER_WAIT;
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(std::time::Instant::now() < deadline, "request timeout");
                        std::thread::sleep(SERVER_POLL);
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            };
            stream.set_nonblocking(false).expect("blocking stream");
            stream.set_read_timeout(Some(SERVER_WAIT)).expect("timeout");
            let mut stream = acceptor.accept(stream).expect("handshake");
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).expect("request");
                request.extend_from_slice(&byte);
                assert!(request.len() < MAX_REQUEST_BYTES);
            }
            let request = String::from_utf8(request).expect("headers");
            let (status, body) = if request.starts_with("GET /token?") {
                if request.contains(AUTHORIZATION) {
                    ("200 OK", format!(r#"{{"token":"{PULL_TOKEN}"}}"#).into_bytes())
                } else {
                    ("401 Unauthorized", Vec::new())
                }
            } else {
                assert!(request.contains(&format!("authorization: Bearer {PULL_TOKEN}\r\n")));
                let manifest_path = format!(
                    "GET /v2/exploshot/gitvane-agent-guest/manifests/sha256:{:x} ",
                    Sha256::digest(&manifest)
                );
                if request.starts_with(&manifest_path) {
                    ("200 OK", manifest.clone())
                } else {
                    assert!(request.starts_with(&format!(
                        "GET /v2/exploshot/gitvane-agent-guest/blobs/sha256:{:x} ",
                        Sha256::digest(TEST_BYTES)
                    )));
                    ("200 OK", TEST_BYTES.to_vec())
                }
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .expect("headers");
            stream.write_all(&body).expect("body");
            requests += 1;
        }
        requests
    });
    let builder = || {
        Client::builder()
            .no_proxy()
            .resolve("ghcr.io", address)
            .tls_danger_accept_invalid_certs(true)
            .timeout(SERVER_WAIT)
    };
    let anonymous = builder().build().expect("anonymous client")
        .get("https://ghcr.io/token?scope=repository:exploshot/gitvane-agent-guest:pull&service=ghcr.io")
        .send().await.expect("anonymous request");
    assert_eq!(anonymous.status(), reqwest::StatusCode::UNAUTHORIZED);
    let root = tempfile::tempdir().expect("root");
    let cache = store::guest_layer_cache::GuestLayerCache::new(root.path()).expect("cache");
    let staging = cache.staging(&digest).expect("staging");
    let authenticated = GuestLayerFetcher::with_client_builder(builder())
        .expect("client")
        .with_credentials(Arc::new(RegistryCredential));
    assert_eq!(
        authenticated.fetch(&pin, "codex", &staging).await.expect("authenticated fetch"),
        TEST_BYTES.len() as u64
    );
    let mut downloaded = 0;
    for (title, _) in files {
        assert_eq!(std::fs::read(staging.path().join(title)).expect("downloaded blob"), TEST_BYTES);
        downloaded += 1;
    }
    assert!(downloaded > 0);
    assert_eq!(downloaded, 3);
    assert_eq!(server.join().expect("registry"), REQUEST_COUNT);
}

#[tokio::test]
async fn local_guest_layer_source_rejects_missing_mismatched_and_symlinked_blobs() {
    use providers::guest_layers::LocalGuestLayerSource;
    use shared_types::guest_artifact::{GuestArtifactPin, GuestLayerFetch};

    let digest = format!("{:x}", Sha256::digest(TEST_BYTES));
    let layers: Vec<_> = [
        ("layer.squashfs", "application/vnd.gitvane.agent-guest.layer-squashfs.v1"),
        ("manifest.json", "application/vnd.gitvane.agent-guest.manifest.v1+json"),
        ("size-report.json", "application/vnd.gitvane.agent-guest.size-report.v1+json"),
    ]
    .into_iter()
    .map(|(title, media_type)| {
        serde_json::json!({
            "mediaType": media_type,
            "digest": format!("sha256:{digest}"),
            "size": TEST_BYTES.len(),
            "annotations": {"org.opencontainers.image.title": title},
        })
    })
    .collect();
    let manifest = serde_json::to_vec(&serde_json::json!({
        "artifactType": "application/vnd.gitvane.agent-guest.v2",
        "layers": layers,
    }))
    .expect("manifest");
    let manifest_digest = format!("{:x}", Sha256::digest(&manifest));
    let pin = GuestArtifactPin::new(
        &format!("ghcr.io/exploshot/gitvane-agent-guest@sha256:{manifest_digest}"),
        &digest,
        TEST_BYTES.len() as u64,
    )
    .expect("pin");
    let root = tempfile::tempdir().expect("source");
    let blobs = root.path().join("blobs/sha256");
    std::fs::create_dir_all(&blobs).expect("blob directory");
    std::fs::write(blobs.join(&manifest_digest), &manifest).expect("manifest blob");
    let source = LocalGuestLayerSource::new(root.path().to_owned());
    assert_eq!(source.blob_digests(&manifest_digest).expect("digests"), vec![digest.clone(); 3]);
    let blob = blobs.join(&digest);
    let target = root.path().join("outside");
    std::fs::write(&target, TEST_BYTES).expect("symlink target");
    let mut checked = 0;
    for case in ["valid", "missing", "mismatched", "symlinked"] {
        let cache_root = tempfile::tempdir().expect("cache root");
        let cache =
            store::guest_layer_cache::GuestLayerCache::new(cache_root.path()).expect("cache");
        let staging = cache.staging(&digest).expect("staging");
        match case {
            "valid" => std::fs::write(&blob, TEST_BYTES).expect("valid blob"),
            "missing" => std::fs::remove_file(&blob).expect("remove blob"),
            "mismatched" => {
                std::fs::write(&blob, vec![b'x'; TEST_BYTES.len()]).expect("wrong blob")
            }
            "symlinked" => {
                std::fs::remove_file(&blob).expect("remove wrong blob");
                std::os::unix::fs::symlink(&target, &blob).expect("symlink blob");
            }
            _ => unreachable!(),
        }
        let result = source.fetch(&pin, "codex", &staging).await;
        match case {
            "valid" => {
                assert_eq!(result.expect("local fetch"), TEST_BYTES.len() as u64);
                assert_eq!(
                    std::fs::read(staging.path().join("layer.squashfs")).expect("layer"),
                    TEST_BYTES
                );
            }
            "mismatched" => assert!(matches!(
                result,
                Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
            )),
            _ => assert!(matches!(
                result,
                Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerUnavailable, .. })
            )),
        }
        checked += 1;
    }
    assert_eq!(checked, 4);
    assert_eq!(std::fs::read(target).expect("unchanged target"), TEST_BYTES);
}
