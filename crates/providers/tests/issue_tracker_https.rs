use image::ImageEncoder;
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use providers::contract::auth::ApiToken;
use providers::issue_tracker::{
    ISSUE_PAGE_SIZE, TrackerAssets, TrackerClient, TrackerIssueFetch, TrackerTrustRoots,
    ValidatedTrackerConnection,
};
use providers::youtrack::IssueClient as YoutrackIssueClient;
use serde_json::json;
use shared_errors::Error;
use shared_types::{
    TrackerConnection, TrackerIssueListFailure, TrackerIssueOutcome, TrackerUnavailableReason,
};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

const MAX_RESPONSE_BYTES: usize = 262_144;
const ISSUE_COMMENT_FIELDS: &str = "text,created,author(login,fullName)";
const PAGINATED_COMMENT_COUNT: usize = 43;
const ISSUE_COMMENT_PAGE_SIZE: usize = 42;
const TOKEN: &str = "fixture-youtrack-token-never-live";
const TEST_TIMEOUT: Duration = Duration::from_secs(3);
const RATE_LIMIT_RETRY_SECONDS: u64 = 17;

struct Tls {
    acceptor: Arc<SslAcceptor>,
    untrusted_acceptor: Arc<SslAcceptor>,
    certificate: Vec<u8>,
}

fn tls() -> &'static Tls {
    static TLS: OnceLock<Tls> = OnceLock::new();
    TLS.get_or_init(|| {
        unsafe { std::env::set_var("NO_PROXY", "localhost,127.0.0.1") };
        let (acceptor, certificate_bytes) = certificate();
        let (untrusted_acceptor, _) = certificate();
        Tls { acceptor, untrusted_acceptor, certificate: certificate_bytes }
    })
}

fn certificate() -> (Arc<SslAcceptor>, Vec<u8>) {
    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap(),
    )
    .unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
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
    certificate.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap();
    let names = SubjectAlternativeName::new()
        .dns("localhost")
        .build(&certificate.x509v3_context(None, None))
        .unwrap();
    certificate.append_extension(names).unwrap();
    certificate.sign(&key, MessageDigest::sha256()).unwrap();
    let certificate = certificate.build();
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).unwrap();
    acceptor.set_certificate(&certificate).unwrap();
    acceptor.set_private_key(&key).unwrap();
    acceptor.check_private_key().unwrap();
    (Arc::new(acceptor.build()), certificate.to_pem().unwrap())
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
        Self::with_acceptor(replies, tls().acceptor.clone())
    }

    fn untrusted(replies: Vec<Reply>) -> Self {
        Self::with_acceptor(replies, tls().untrusted_acceptor.clone())
    }

    fn with_acceptor(replies: Vec<Reply>, acceptor: Arc<SslAcceptor>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = stop.clone();
        let observed = requests.clone();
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
                if reply.status == 429 {
                    headers.push_str(&format!("Retry-After: {RATE_LIMIT_RETRY_SECONDS}\r\n"));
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
        self.client_for_host("localhost", trusted)
    }

    fn client_for_host(&self, host: &str, trusted: bool) -> TrackerClient {
        self.client_for_host_with_token(host, trusted, TOKEN)
    }

    fn client_for_host_with_token(
        &self,
        host: &str,
        trusted: bool,
        raw_token: &str,
    ) -> TrackerClient {
        let connection = ValidatedTrackerConnection::new(&TrackerConnection {
            connection_id: "test-tracker".into(),
            base_url: format!("https://{host}:{}/youtrack/", self.address.port()),
            label: "Test".into(),
            source: Default::default(),
        })
        .unwrap();
        let token = ApiToken::new(raw_token).unwrap();
        if trusted {
            TrackerClient::with_trust_roots(
                connection,
                token,
                TrackerTrustRoots::from_pem(vec![tls().certificate.clone()]).unwrap(),
            )
            .unwrap()
        } else {
            TrackerClient::new(connection, token).unwrap()
        }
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

#[tokio::test]
async fn project_short_names_are_fetched_in_one_bounded_page() {
    let projects: Vec<_> =
        (0..16).map(|index| json!({ "shortName": format!("A{index}") })).collect();
    let mut projects = projects;
    projects.push(json!({ "shortName": "PROJ" }));
    let server = Server::new(vec![Reply::json(200, json!(projects))]);
    let found = server.client(true).list_project_short_names().await.unwrap().unwrap();
    assert_eq!(found.len(), 17);
    assert!(found.contains("PROJ"));
    let requests = server.captured();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("/youtrack/api/admin/projects?"));
}

fn issue() -> serde_json::Value {
    json!({"idReadable": "PROJ-303", "summary": "Preview", "resolved": null,
        "project": {"shortName": "PROJ", "name": "Project"}, "customFields": []})
}

fn assert_request(request: &str, path: &str, fields: &str) {
    let line = request.lines().next().unwrap();
    let target = line.strip_prefix("GET ").unwrap().strip_suffix(" HTTP/1.1").unwrap();
    let url = reqwest::Url::parse(&format!("https://localhost{target}")).unwrap();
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
async fn issue_preview_fetches_all_paginated_comment_bodies() {
    let rows = (0..PAGINATED_COMMENT_COUNT)
        .map(|index| json!({"text":format!("Reply {index}"),"created":1_800_000_000_000_i64 + index as i64,"author":{"login":"reviewer"}}))
        .collect::<Vec<_>>();
    let mut payload = issue();
    payload["commentsCount"] = json!(PAGINATED_COMMENT_COUNT);
    payload["comments"] = json!([rows[0].clone()]);
    let server = Server::new(vec![
        Reply::json(200, payload),
        Reply::json(200, json!(&rows[..ISSUE_COMMENT_PAGE_SIZE])),
        Reply::json(200, json!(&rows[ISSUE_COMMENT_PAGE_SIZE..])),
    ]);
    let TrackerIssueOutcome::Found { issue } =
        server.client(true).issue_preview("PROJ-303").await.unwrap()
    else {
        panic!("issue detail unavailable");
    };
    let comments = issue.details.as_ref().unwrap().comments.as_ref().unwrap();
    assert_eq!(comments.len(), PAGINATED_COMMENT_COUNT);
    assert_eq!(comments[ISSUE_COMMENT_PAGE_SIZE].body, "Reply 42");
    let requests = server.captured();
    assert_eq!(requests.len(), 3);
    for (index, (skip, top)) in
        [(0, ISSUE_COMMENT_PAGE_SIZE), (ISSUE_COMMENT_PAGE_SIZE, 1)].into_iter().enumerate()
    {
        let line = requests[index + 1].lines().next().unwrap();
        let target = line.strip_prefix("GET ").unwrap().strip_suffix(" HTTP/1.1").unwrap();
        let url = reqwest::Url::parse(&format!("https://localhost{target}")).unwrap();
        assert_eq!(url.path(), "/youtrack/api/issues/PROJ-303/comments");
        let query: Vec<_> = url.query_pairs().collect();
        assert_eq!(query.len(), 3);
        assert!(query.contains(&("fields".into(), ISSUE_COMMENT_FIELDS.into())));
        assert!(query.contains(&("$top".into(), top.to_string().into())));
        assert!(query.contains(&("$skip".into(), skip.to_string().into())));
        assert!(
            requests[index + 1]
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {TOKEN}"))
        );
    }
}

#[tokio::test]
async fn youtrack_issue_preview_rejects_a_different_valid_response_id() {
    let payload = json!({
        "idReadable": "PROJ-238",
        "summary": "Preview",
        "resolved": null,
        "customFields": [
            {"name": "State", "value": {"name": "Open"}},
            {"name": "Priority", "value": {"name": "Major"}}
        ]
    });
    let mut matching = payload.clone();
    matching["idReadable"] = json!("PROJ-239");
    let server = Server::new(vec![Reply::json(200, payload), Reply::json(200, matching)]);
    let certificate = reqwest::Certificate::from_pem(&tls().certificate).unwrap();
    let origin =
        reqwest::Url::parse(&format!("https://localhost:{}/", server.address.port())).unwrap();
    let token = ApiToken::new(TOKEN).unwrap();
    let client = YoutrackIssueClient::with_origin(token, origin, Some(certificate)).unwrap();

    assert!(matches!(client.issue_preview("PROJ-239").await, Err(Error::Validation { .. })));
    let preview = client.issue_preview("PROJ-239").await.unwrap();
    assert_eq!(preview.id, "PROJ-239");
    let requests = server.captured();
    assert_eq!(requests.len(), 2);
    assert_request(
        &requests[0],
        "/api/issues/PROJ-239",
        "idReadable,summary,resolved,customFields(name,value(name,login))",
    );
}

#[tokio::test]
async fn actual_client_rejects_untrusted_localhost_certificate_and_keys_before_network() {
    let server = Server::untrusted(vec![Reply::json(200, issue())]);
    assert!(matches!(
        server.client(false).issue_preview("PROJ-303").await.unwrap(),
        TrackerIssueOutcome::Unavailable { reason: TrackerUnavailableReason::Network, .. }
    ));
    assert!(server.captured().is_empty());
    assert!(matches!(
        server.client_for_host("localhost", true).issue_preview("PROJ-303").await.unwrap(),
        TrackerIssueOutcome::Unavailable { reason: TrackerUnavailableReason::Network, .. }
    ));
    assert!(server.client(true).issue_preview("../secret").await.is_err());
    assert!(server.captured().is_empty());
}

#[tokio::test]
async fn actual_client_rejects_trusted_certificate_with_wrong_hostname() {
    let server = Server::new(vec![Reply::json(200, issue())]);
    assert!(matches!(
        server.client_for_host("127.0.0.1", true).issue_preview("PROJ-303").await.unwrap(),
        TrackerIssueOutcome::Unavailable { reason: TrackerUnavailableReason::Network, .. }
    ));
    assert!(server.captured().is_empty());
}

#[tokio::test]
async fn actual_client_preserves_typed_status_outcomes() {
    let statuses = [401, 403, 404, 429, 500];
    assert_eq!(statuses.len(), 5);
    let server =
        Server::new(statuses.iter().map(|status| Reply::json(*status, json!({}))).collect());
    let client = server.client(true);
    for status in statuses {
        let outcome = client.issue_preview("PROJ-303").await.unwrap();
        match status {
            401 | 403 => assert!(matches!(outcome, TrackerIssueOutcome::SignInRequired { .. })),
            404 => assert!(matches!(outcome, TrackerIssueOutcome::NotFound { .. })),
            429 => assert!(matches!(
                outcome,
                TrackerIssueOutcome::Unavailable {
                    reason: TrackerUnavailableReason::RateLimited {
                        retry_after_seconds: RATE_LIMIT_RETRY_SECONDS,
                    },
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
    for host in ["localhost", "other.test"] {
        let server = Server::new(vec![Reply {
            status: 302,
            body: vec![],
            chunked: false,
            redirect_host: Some(host),
            content_type: None,
        }]);
        assert!(matches!(
            server.client(true).issue_preview("PROJ-303").await.unwrap(),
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
        Reply::json(200, json!({"idReadable": "PROJ-404"})),
    ];
    assert_eq!(replies.len(), 4);
    let server = Server::new(replies);
    let client = server.client(true);
    for _ in 0..4 {
        assert!(matches!(
            client.issue_preview("PROJ-303").await.unwrap(),
            TrackerIssueOutcome::Unavailable {
                reason: TrackerUnavailableReason::InvalidResponse,
                ..
            }
        ));
    }
    assert_eq!(server.captured().len(), 4);
}

#[tokio::test]
async fn assigned_open_list_uses_scoped_query_and_bounded_pagination() {
    let rows: Vec<_> = (0..=ISSUE_PAGE_SIZE)
        .map(|index| {
            let mut row = issue();
            row["idReadable"] = json!(format!("PROJ-{}", index + 1));
            row
        })
        .collect();
    let server = Server::new(vec![Reply::json(200, json!(rows))]);
    let result = server.client(true).assigned_open_issues("PROJ", 20).await.unwrap();
    assert!(
        matches!(result, TrackerIssueFetch::Page { issues, has_more: true } if issues.len() == ISSUE_PAGE_SIZE)
    );
    let requests = server.captured();
    assert_eq!(requests.len(), 1);
    let target = requests[0].lines().next().unwrap().split_whitespace().nth(1).unwrap();
    let url = reqwest::Url::parse(&format!("https://localhost{target}")).unwrap();
    assert_eq!(url.path(), "/youtrack/api/issues");
    let parameters: std::collections::HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(
        parameters.get("query").map(|value| value.as_ref()),
        Some("in: PROJ for: me #Unresolved")
    );
    assert_eq!(parameters.get("$top").map(|value| value.as_ref()), Some("21"));
    assert_eq!(parameters.get("$skip").map(|value| value.as_ref()), Some("20"));
    assert!(parameters.get("fields").is_some_and(|fields| {
        fields.contains("projectCustomField(defaultValues(id))")
            && fields.contains("summary,updated,resolved")
            && fields.contains("value(id,isResolved")
    }));
    assert!(server.client(true).assigned_open_issues("PROJ OR project: OTHER", 0).await.is_err());
    assert!(server.client(true).assigned_open_issues("PROJ", 1).await.is_err());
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
            client.assigned_open_issues("PROJ", 0).await.unwrap(),
            TrackerIssueFetch::Failed(TrackerIssueListFailure::InvalidResponse)
        ));
    }
    assert!(matches!(
        client.assigned_open_issues("PROJ", 0).await.unwrap(),
        TrackerIssueFetch::Failed(TrackerIssueListFailure::PermissionDenied)
    ));
    assert!(matches!(
        client.assigned_open_issues("PROJ", 0).await.unwrap(),
        TrackerIssueFetch::Failed(TrackerIssueListFailure::SignInRequired)
    ));
    assert_eq!(server.captured().len(), 4);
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
    let assets = Arc::new(TrackerAssets::default());
    let client = server.client(true).with_assets(assets.clone()).unwrap();
    let TrackerIssueOutcome::Found { issue } = client.issue_preview("PROJ-303").await.unwrap()
    else {
        panic!("issue missing")
    };
    let id = issue.project.icon.unwrap().asset_id;
    assert_eq!(id.len(), 32);
    let bytes = client.asset("PROJ-303", &id).await.unwrap();
    assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Png);
    assert_eq!(client.asset("PROJ-303", &id).await.unwrap(), bytes);
    let requests = server.captured();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].starts_with("GET /youtrack/avatar.png HTTP/1.1\r\n"));
    assert!(requests[1].to_ascii_lowercase().contains(&format!("authorization: bearer {TOKEN}")));
    assert!(client.asset("PROJ-404", &id).await.is_err());
    assets.invalidate_connection("test-tracker").unwrap();
    assert!(client.asset("PROJ-303", &id).await.is_err());
    assert_eq!(server.captured().len(), 2);
}

#[tokio::test]
async fn asset_urls_allow_only_same_https_origin_and_context() {
    let denied = [
        "http://tracker.test/youtrack/avatar.png",
        "https://other.test/youtrack/avatar.png",
        "/outside/avatar.png",
        "data:image/png;base64,abc",
        "https://user:secret@tracker.test/youtrack/avatar.png",
        "/youtrack-evil/avatar.png",
        "/youtrack/nested/../avatar.png",
        "/youtrack/%2e%2e/youtrack/avatar.png",
        "avatars/%2e%2e/secret.png",
        "avatars/%2e",
        "avatar.png#fragment",
        "avatars/%2fsecret",
        "avatars/%2f",
        "avatars/%5c",
        "avatars/%00",
        "avatars/%7f",
        "avatars/bad%GG.png",
        "avatars/%FF.png",
        "avatar\\other.png",
    ];
    assert_eq!(denied.len(), 19);
    for url in denied {
        let mut metadata = issue();
        metadata["project"]["iconUrl"] = json!(url);
        let server = Server::new(vec![Reply::json(200, metadata)]);
        let TrackerIssueOutcome::Found { issue } =
            server.client(true).issue_preview("PROJ-303").await.unwrap()
        else {
            panic!("issue missing")
        };
        assert!(issue.project.icon.is_none(), "accepted {url}");
        assert_eq!(server.captured().len(), 1);
    }
    let allowed = [
        ("/youtrack", "GET /youtrack HTTP/1.1"),
        ("avatars/me.png?size=small", "GET /youtrack/avatars/me.png?size=small HTTP/1.1"),
        ("avatars/report%20final.png", "GET /youtrack/avatars/report%20final.png HTTP/1.1"),
    ];
    assert_eq!(allowed.len(), 3);
    for (url, request) in allowed {
        let mut metadata = issue();
        metadata["project"]["iconUrl"] = json!(url);
        let server = Server::new(vec![
            Reply::json(200, metadata),
            Reply {
                status: 200,
                body: raster_png(),
                chunked: false,
                redirect_host: None,
                content_type: Some("image/png"),
            },
        ]);
        let client = server.client(true);
        let TrackerIssueOutcome::Found { issue } = client.issue_preview("PROJ-303").await.unwrap()
        else {
            panic!("issue missing")
        };
        client.asset("PROJ-303", &issue.project.icon.unwrap().asset_id).await.unwrap();
        let requests = server.captured();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].starts_with(request));
        assert!(
            requests[1].to_ascii_lowercase().contains(&format!("authorization: bearer {TOKEN}"))
        );
    }
}

#[tokio::test]
async fn raster_normalization_removes_trailing_payload_and_enforces_dimensions_and_format() {
    let mut hostile = raster_png();
    hostile.extend_from_slice(b"<script>unexpected appended payload</script>");
    let oversize_image = image::RgbaImage::from_pixel(513, 1, image::Rgba([12, 34, 56, 255]));
    let mut oversize_png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut oversize_png)
        .write_image(oversize_image.as_raw(), 513, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    let bodies = [
        (hostile, Some("image/png"), true),
        (raster_png(), Some("image/jpeg"), false),
        (b"<svg/>".to_vec(), Some("image/png"), false),
        (oversize_png, Some("image/png"), false),
        (vec![0; 262_145], Some("image/png"), false),
    ];
    assert_eq!(bodies.len(), 5);
    for (body, content_type, valid) in bodies {
        let server = Server::new(vec![
            Reply::json(200, metadata_with_icon()),
            Reply { status: 200, body, chunked: false, redirect_host: None, content_type },
        ]);
        let client = server.client(true);
        let TrackerIssueOutcome::Found { issue } = client.issue_preview("PROJ-303").await.unwrap()
        else {
            panic!("issue missing")
        };
        let result = client.asset("PROJ-303", &issue.project.icon.unwrap().asset_id).await;
        if valid {
            let normalized = result.unwrap();
            assert_eq!(image::guess_format(&normalized).unwrap(), image::ImageFormat::Png);
            assert!(!normalized.windows(8).any(|bytes| bytes == b"<script>"));
        } else {
            assert!(result.is_err());
        }
    }
    let jpeg_image = image::RgbImage::from_pixel(2, 2, image::Rgb([12, 34, 56]));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&jpeg_image).unwrap();
    let server = Server::new(vec![
        Reply::json(200, metadata_with_icon()),
        Reply {
            status: 200,
            body: jpeg,
            chunked: false,
            redirect_host: None,
            content_type: Some("image/jpeg"),
        },
    ]);
    let client = server.client(true);
    let TrackerIssueOutcome::Found { issue } = client.issue_preview("PROJ-303").await.unwrap()
    else {
        panic!("issue missing")
    };
    let normalized = client.asset("PROJ-303", &issue.project.icon.unwrap().asset_id).await.unwrap();
    assert_eq!(image::guess_format(&normalized).unwrap(), image::ImageFormat::Png);
}
