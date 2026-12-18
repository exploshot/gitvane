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
