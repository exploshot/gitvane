use super::{
    transport_builder, ApiToken, TrackerClient, TrackerIssueFetch, ValidatedTrackerConnection,
    ISSUE_FIELDS, ISSUE_PAGE_SIZE, MAX_RESPONSE_BYTES,
};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509NameBuilder, X509};
use serde_json::json;
use shared_errors::Error;
use shared_types::{
    TrackerConnection, TrackerIssueListFailure, TrackerIssueOutcome, TrackerUnavailableReason,
};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use std::thread;
use std::time::Duration;

const TOKEN: &str = "fixture-youtrack-token-never-live";
const TEST_TIMEOUT: Duration = Duration::from_secs(3);

struct Tls {
    acceptor: Arc<SslAcceptor>,
    certificate: Vec<u8>,
}
fn tls() -> &'static Tls {
    static TLS: OnceLock<Tls> = OnceLock::new();
    TLS.get_or_init(|| {
        let key = PKey::from_ec_key(
            EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap(),
        )
        .unwrap();
        let mut name = X509NameBuilder::new().unwrap();
        name.append_entry_by_text("CN", "tracker.test").unwrap();
        let name = name.build();
        let mut certificate = X509::builder().unwrap();
        certificate.set_version(2).unwrap();
        certificate
            .set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap())
            .unwrap();
        certificate.set_subject_name(&name).unwrap();
        certificate.set_issuer_name(&name).unwrap();
        certificate.set_pubkey(&key).unwrap();
        certificate.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
        certificate.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
        certificate
            .append_extension(BasicConstraints::new().critical().ca().build().unwrap())
            .unwrap();
        let names = SubjectAlternativeName::new()
            .dns("tracker.test")
            .dns("other.test")
            .build(&certificate.x509v3_context(None, None))
            .unwrap();
        certificate.append_extension(names).unwrap();
        certificate.sign(&key, MessageDigest::sha256()).unwrap();
        let certificate = certificate.build();
        let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).unwrap();
        acceptor.set_certificate(&certificate).unwrap();
        acceptor.set_private_key(&key).unwrap();
        acceptor.check_private_key().unwrap();
        Tls { acceptor: Arc::new(acceptor.build()), certificate: certificate.to_der().unwrap() }
    })
}

struct Reply {
    status: u16,
    body: Vec<u8>,
    chunked: bool,
    redirect_host: Option<&'static str>,
    content_type: Option<&'static str>,
}
impl Reply {
    fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            body: serde_json::to_vec(&body).unwrap(),
            chunked: false,
            redirect_host: None,
            content_type: Some("application/json"),
        }
    }
}

struct Server {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn new(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = stop.clone();
        let observed = requests.clone();
        let acceptor = tls().acceptor.clone();
        let worker = thread::spawn(move || {
            let mut replies = VecDeque::from(replies);
            while !stop_worker.load(Ordering::Acquire) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                };
                stream.set_read_timeout(Some(TEST_TIMEOUT)).unwrap();
                stream.set_write_timeout(Some(TEST_TIMEOUT)).unwrap();
                let mut stream = match acceptor.accept(stream) {
                    Ok(stream) => stream,
                    Err(_) => continue,
                };
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    assert!(request.len() < 16_384);
                    let mut byte = [0_u8];
                    match stream.read_exact(&mut byte) {
                        Ok(()) => request.extend_from_slice(&byte),
                        Err(_) => break,
                    }
                }
                if !request.ends_with(b"\r\n\r\n") {
                    continue;
                }
                observed.lock().unwrap().push(String::from_utf8(request).unwrap());
                let reply = replies.pop_front().unwrap_or_else(|| Reply::json(200, json!({})));
                let mut headers =
                    format!("HTTP/1.1 {} Fixture\r\nConnection: close\r\n", reply.status);
                if let Some(content_type) = reply.content_type {
                    headers.push_str(&format!("Content-Type: {content_type}\r\n"));
                }
                if let Some(host) = reply.redirect_host {
                    headers.push_str(&format!(
                        "Location: https://{host}:{}/stolen\r\n",
                        address.port()
                    ));
                }
                if reply.chunked {
                    headers.push_str("Transfer-Encoding: chunked\r\n\r\n");
                    headers.push_str(&format!("{:x}\r\n", reply.body.len()));
                } else {
                    headers.push_str(&format!("Content-Length: {}\r\n\r\n", reply.body.len()));
                }
                let _client_closed = stream.write_all(headers.as_bytes());
                let _client_closed = stream.write_all(&reply.body);
                if reply.chunked {
                    let _client_closed = stream.write_all(b"\r\n0\r\n\r\n");
                }
            }
        });
        Self { address, requests, stop, worker: Some(worker) }
    }

    fn client(&self, trusted: bool) -> TrackerClient {
        self.client_for_host("tracker.test", trusted)
    }

    fn client_for_host(&self, host: &str, trusted: bool) -> TrackerClient {
        let connection = ValidatedTrackerConnection::new(&TrackerConnection {
            connection_id: "test-tracker".into(),
            base_url: format!("https://{host}:{}/youtrack/", self.address.port()),
            label: "Test".into(),
        })
        .unwrap();
        let mut builder = transport_builder()
            .no_proxy()
            .resolve(host, self.address)
            .resolve("other.test", self.address);
        if trusted {
            builder = builder
                .add_root_certificate(reqwest::Certificate::from_der(&tls().certificate).unwrap());
        }
        TrackerClient::with_transport(
            connection,
            ApiToken::new(TOKEN).unwrap(),
            builder.build().unwrap(),
        )
        .unwrap()
    }
    fn captured(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
    }
}
fn issue() -> serde_json::Value {
    json!({"idReadable": "NGG-303", "summary": "Preview", "resolved": null,
        "project": {"shortName": "NGG", "name": "Project"}, "customFields": []})
}
fn assert_request(request: &str, path: &str, fields: &str) {
    let line = request.lines().next().unwrap();
    let target = line.strip_prefix("GET ").unwrap().strip_suffix(" HTTP/1.1").unwrap();
    let url = reqwest::Url::parse(&format!("https://tracker.test{target}")).unwrap();
    assert_eq!(url.path(), path);
    let pairs: Vec<_> = url.query_pairs().collect();
    assert_eq!(pairs, [("fields".into(), fields.into())]);
    let headers: Vec<_> = request.lines().skip(1).filter_map(|line| line.split_once(':')).collect();
    let auth: Vec<_> =
        headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("authorization")).collect();
    assert_eq!(auth.len(), 1);
    assert_eq!(auth[0].1.trim(), format!("Bearer {TOKEN}"));
}

#[tokio::test]
async fn actual_client_sends_bound_bearer_query_and_parses_https_issue() {
    let server = Server::new(vec![Reply::json(200, issue())]);
    assert!(matches!(
        server.client(true).issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Found { .. }
    ));
    let requests = server.captured();
    assert_eq!(requests.len(), 1);
    assert_request(&requests[0], "/youtrack/api/issues/NGG-303", ISSUE_FIELDS);
}

#[tokio::test]
async fn actual_client_requires_tls_trust_and_rejects_keys_before_network() {
    let server = Server::new(vec![Reply::json(200, issue())]);
    assert!(matches!(
        server.client(false).issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Unavailable { reason: TrackerUnavailableReason::Network, .. }
    ));
    assert!(server.captured().is_empty());
    assert!(matches!(
        server.client_for_host("wrong.test", true).issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Unavailable { reason: TrackerUnavailableReason::Network, .. }
    ));
    assert!(matches!(
        server.client(true).issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Found { .. }
    ));
    assert_eq!(server.captured().len(), 1);
    assert!(server.client(true).issue_preview("../secret").await.is_err());
    assert_eq!(server.captured().len(), 1);
}

#[tokio::test]
async fn actual_client_preserves_typed_status_outcomes() {
    let statuses = [401, 403, 404, 429, 500];
    assert_eq!(statuses.len(), 5);
    let server =
        Server::new(statuses.iter().map(|status| Reply::json(*status, json!({}))).collect());
    let client = server.client(true);
    for status in statuses {
        let outcome = client.issue_preview("NGG-303").await.unwrap();
        match status {
            401 | 403 => assert!(matches!(outcome, TrackerIssueOutcome::SignInRequired { .. })),
            404 => assert!(matches!(outcome, TrackerIssueOutcome::NotFound { .. })),
            429 => assert!(matches!(
                outcome,
                TrackerIssueOutcome::Unavailable {
                    reason: TrackerUnavailableReason::RateLimited,
                    ..
                }
            )),
            500 => assert!(matches!(
                outcome,
                TrackerIssueOutcome::Unavailable {
                    reason: TrackerUnavailableReason::ConnectionUnavailable,
                    ..
                }
            )),
            _ => unreachable!(),
        }
    }
    assert_eq!(server.captured().len(), statuses.len());
}

#[tokio::test]
async fn actual_client_never_follows_same_or_other_origin_redirects() {
    for host in ["tracker.test", "other.test"] {
        let server = Server::new(vec![Reply {
            status: 302,
            body: vec![],
            chunked: false,
            redirect_host: Some(host),
            content_type: None,
        }]);
        assert!(matches!(
            server.client(true).issue_preview("NGG-303").await.unwrap(),
            TrackerIssueOutcome::Unavailable {
                reason: TrackerUnavailableReason::ConnectionUnavailable,
                ..
            }
        ));
        let requests = server.captured();
        assert_eq!(requests.len(), 1);
        assert!(!requests[0].contains("/stolen"));
    }
}

#[tokio::test]
async fn actual_client_rejects_oversized_and_malformed_http_payloads() {
    let replies = vec![
        Reply {
            status: 200,
            body: vec![b'x'; MAX_RESPONSE_BYTES + 1],
            chunked: false,
            redirect_host: None,
            content_type: Some("application/json"),
        },
        Reply {
            status: 200,
            body: vec![b'x'; MAX_RESPONSE_BYTES + 1],
            chunked: true,
            redirect_host: None,
            content_type: Some("application/json"),
        },
        Reply {
            status: 200,
            body: b"not JSON".to_vec(),
            chunked: false,
            redirect_host: None,
            content_type: Some("application/json"),
        },
        Reply::json(200, json!({"idReadable": "NGG-404"})),
    ];
    assert_eq!(replies.len(), 4);
    let server = Server::new(replies);
    let client = server.client(true);
    for _ in 0..4 {
        assert!(matches!(
            client.issue_preview("NGG-303").await.unwrap(),
            TrackerIssueOutcome::Unavailable {
                reason: TrackerUnavailableReason::InvalidResponse,
                ..
            }
        ));
    }
    assert_eq!(server.captured().len(), 4);
}

#[tokio::test]
async fn account_verification_uses_bound_endpoint_and_refuses_invalid_or_unauthenticated_users() {
    let server = Server::new(vec![
        Reply::json(200, json!({"login": "fixture-user"})),
        Reply::json(401, json!({})),
        Reply::json(200, json!({"login": null})),
    ]);
    let client = server.client(true);
    client.verify_account().await.unwrap();
    assert!(matches!(client.verify_account().await, Err(Error::Authentication { .. })));
    assert!(matches!(client.verify_account().await, Err(Error::Validation { .. })));
    let requests = server.captured();
    assert_eq!(requests.len(), 3);
    for request in requests {
        assert_request(&request, "/youtrack/api/users/me", "login");
    }
}

#[tokio::test]
async fn assigned_open_list_uses_scoped_query_and_bounded_pagination() {
    let rows: Vec<_> = (0..=ISSUE_PAGE_SIZE)
        .map(|index| {
            let mut row = issue();
            row["idReadable"] = json!(format!("NGG-{}", index + 1));
            row
        })
        .collect();
    let server = Server::new(vec![Reply::json(200, json!(rows))]);
    let result = server.client(true).assigned_open_issues("NGG", 20).await.unwrap();
    assert!(
        matches!(result, TrackerIssueFetch::Page { issues, has_more: true } if issues.len() == ISSUE_PAGE_SIZE)
    );
    let requests = server.captured();
    assert_eq!(requests.len(), 1);
    let target = requests[0].lines().next().unwrap().split_whitespace().nth(1).unwrap();
    let url = reqwest::Url::parse(&format!("https://tracker.test{target}")).unwrap();
    assert_eq!(url.path(), "/youtrack/api/issues");
    let parameters: std::collections::HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(
        parameters.get("query").map(|value| value.as_ref()),
        Some("in: NGG for: me #Unresolved")
    );
    assert_eq!(parameters.get("$top").map(|value| value.as_ref()), Some("21"));
    assert_eq!(parameters.get("$skip").map(|value| value.as_ref()), Some("20"));
    assert!(server.client(true).assigned_open_issues("NGG OR project: OTHER", 0).await.is_err());
    assert!(server.client(true).assigned_open_issues("NGG", 1).await.is_err());
    assert_eq!(server.captured().len(), 1);
}

#[tokio::test]
async fn assigned_open_list_rejects_foreign_or_resolved_rows_and_denied_access() {
    let mut foreign = issue();
    foreign["idReadable"] = json!("OTHER-1");
    foreign["project"]["shortName"] = json!("OTHER");
    let mut resolved = issue();
    resolved["resolved"] = json!(1);
    let server = Server::new(vec![
        Reply::json(200, json!([foreign])),
        Reply::json(200, json!([resolved])),
        Reply::json(403, json!({})),
        Reply::json(401, json!({})),
    ]);
    let client = server.client(true);
    for _ in 0..2 {
        assert!(matches!(
            client.assigned_open_issues("NGG", 0).await.unwrap(),
            TrackerIssueFetch::Failed(TrackerIssueListFailure::InvalidResponse)
        ));
    }
    assert!(matches!(
        client.assigned_open_issues("NGG", 0).await.unwrap(),
        TrackerIssueFetch::Failed(TrackerIssueListFailure::PermissionDenied)
    ));
    assert!(matches!(
        client.assigned_open_issues("NGG", 0).await.unwrap(),
        TrackerIssueFetch::Failed(TrackerIssueListFailure::SignInRequired)
    ));
    assert_eq!(server.captured().len(), 4);
}

#[tokio::test]
async fn assigned_open_list_reports_network_failure_without_exposing_a_page() {
    let server = Server::new(vec![Reply::json(200, json!([issue()]))]);
    assert!(matches!(
        server.client(false).assigned_open_issues("NGG", 0).await.unwrap(),
        TrackerIssueFetch::Failed(TrackerIssueListFailure::Network)
    ));
    assert!(server.captured().is_empty());
}

fn metadata_with_icon() -> serde_json::Value {
    let mut value = issue();
    value["project"]["iconUrl"] = json!("avatar.png");
    value
}
fn raster_png() -> Vec<u8> {
    use image::ImageEncoder;
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([12, 34, 56, 255]));
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(image.as_raw(), 2, 2, image::ExtendedColorType::Rgba8)
        .unwrap();
    bytes
}

#[tokio::test]
async fn actual_asset_request_returns_only_normalized_png_and_cache_is_fenced_on_disconnect() {
    let server = Server::new(vec![
        Reply::json(200, metadata_with_icon()),
        Reply {
            status: 200,
            body: raster_png(),
            chunked: false,
            redirect_host: None,
            content_type: Some("image/png"),
        },
    ]);
    let assets = Arc::new(super::TrackerAssets::default());
    let client = server.client(true).with_assets(assets.clone()).unwrap();
    let TrackerIssueOutcome::Found { issue } = client.issue_preview("NGG-303").await.unwrap()
    else {
        panic!("issue missing")
    };
    let id = issue.project.icon.unwrap().asset_id;
    assert_eq!(id.len(), 32);
    let bytes = client.asset("NGG-303", &id).await.unwrap();
    assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Png);
    assert_eq!(client.asset("NGG-303", &id).await.unwrap(), bytes);
    let requests = server.captured();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].starts_with("GET /youtrack/avatar.png HTTP/1.1\r\n"));
    assert!(requests[1].to_ascii_lowercase().contains(&format!("authorization: bearer {TOKEN}")));
    assert!(client.asset("NGG-404", &id).await.is_err());
    assets.invalidate_connection("test-tracker").unwrap();
    assert!(client.asset("NGG-303", &id).await.is_err());
    assert_eq!(server.captured().len(), 2);
}

#[tokio::test]
async fn actual_assets_refuse_redirects_svg_and_mislabeled_rasters() {
    let replies = [
        Reply {
            status: 302,
            body: vec![],
            chunked: false,
            redirect_host: Some("other.test"),
            content_type: None,
        },
        Reply {
            status: 200,
            body: b"<svg/>".to_vec(),
            chunked: false,
            redirect_host: None,
            content_type: Some("image/svg+xml"),
        },
        Reply {
            status: 200,
            body: b"<svg/>".to_vec(),
            chunked: false,
            redirect_host: None,
            content_type: Some("image/png"),
        },
        Reply {
            status: 200,
            body: vec![0; 262_145],
            chunked: true,
            redirect_host: None,
            content_type: Some("image/png"),
        },
    ];
    assert_eq!(replies.len(), 4);
    for reply in replies {
        let server = Server::new(vec![Reply::json(200, metadata_with_icon()), reply]);
        let client = server.client(true);
        let TrackerIssueOutcome::Found { issue } = client.issue_preview("NGG-303").await.unwrap()
        else {
            panic!("issue missing")
        };
        assert!(client.asset("NGG-303", &issue.project.icon.unwrap().asset_id).await.is_err());
        assert_eq!(server.captured().len(), 2);
    }
}

#[tokio::test]
async fn malformed_optional_images_preserve_the_actual_issue_preview() {
    let invalid_images = [
        json!(""),
        json!("https://[malformed"),
        json!("avatar.png#fragment"),
        json!("avatar\\other.png"),
        json!("https://outside.example/avatar.png"),
        json!("x".repeat(2049)),
        json!({"unexpected": "object"}),
        json!(false),
    ];
    let replies = invalid_images
        .iter()
        .map(|image| {
            let mut value = issue();
            value["project"]["iconUrl"] = image.clone();
            value["customFields"] = json!([{"name": "Assignee", "value": [
                {"login": "alice", "fullName": "Alice", "avatarUrl": image}
            ]}]);
            Reply::json(200, value)
        })
        .collect();
    let server = Server::new(replies);
    let client = server.client(true);
    for _ in &invalid_images {
        let TrackerIssueOutcome::Found { issue } = client.issue_preview("NGG-303").await.unwrap()
        else {
            panic!("valid issue text was discarded")
        };
        assert_eq!(issue.summary, "Preview");
        assert_eq!(issue.project.name, "Project");
        assert!(issue.project.icon.is_none());
        assert_eq!(issue.assignees.len(), 1);
        assert_eq!(issue.assignees[0].login, "alice");
        assert!(issue.assignees[0].avatar.is_none());
    }
    assert_eq!(server.captured().len(), invalid_images.len());
}
