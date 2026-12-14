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
    ISSUE_PAGE_SIZE, MAX_COMMENT_BYTES, PreviewCache, PreviewFetcher, TrackerAssets, TrackerClient,
    TrackerIssueFetch, TrackerTrustRoots, ValidatedTrackerConnection,
};
use providers::youtrack::IssueClient as YoutrackIssueClient;
use serde_json::json;
use shared_errors::Error;
use shared_types::TrackerLinkType;
use shared_types::{
    TrackerColor, TrackerConnection, TrackerIssueListFailure, TrackerIssueOutcome,
    TrackerUnavailableReason,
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
const ISSUE_PREVIEW_FIELDS: &str = "idReadable,summary,description,created,updated,resolved,reporter(login,fullName),project(shortName,name,iconUrl),tags(name),customFields(name,projectCustomField(defaultValues(id)),value(id,isResolved,name,login,fullName,avatarUrl,color(background),minutes)),links(direction,linkType(sourceToTarget,targetToSource,directed),issues(idReadable,summary,resolved,customFields(name,value(name,color(background))))),subtasks(issues(idReadable,resolved)),commentsCount,comments(text,created,author(login,fullName))";
const ISSUE_COMMENT_FIELDS: &str = "text,created,author(login,fullName)";
const PAGINATED_COMMENT_COUNT: usize = 43;
const ISSUE_COMMENT_PAGE_SIZE: usize = 42;
const WARM_DETAIL_REQUEST_COUNT: usize = 4;

const TOKEN: &str = "fixture-youtrack-token-never-live";
const TEST_TIMEOUT: Duration = Duration::from_secs(3);
const RATE_LIMIT_RETRY_SECONDS: u64 = 17;
const PROJECT_TEST_PAGE_SIZE: usize = 1_000;
const PROJECT_TEST_TOTAL_CAP: usize = 10_000;
const EXPECTED_COLOR_ACCEPT_CASES: usize = 5;
const EXPECTED_COLOR_REJECT_CASES: usize = 5;
const COLOR_FIELD_PATH: &str = "customFields[0].value.color.background";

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
    projects.push(json!({ "shortName": "NGG" }));
    let server = Server::new(vec![Reply::json(200, json!(projects))]);
    let found = server.client(true).list_project_short_names().await.unwrap().unwrap();
    assert_eq!(found.len(), 17);
    assert!(found.contains("NGG"));
    let requests = server.captured();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("/youtrack/api/admin/projects?"));
}

#[tokio::test]
async fn exactly_one_thousand_projects_are_valid_with_an_empty_followup_page() {
    let projects: Vec<_> = (0..PROJECT_TEST_PAGE_SIZE)
        .map(|index| json!({ "shortName": format!("A{index}") }))
        .collect();
    let server = Server::new(vec![Reply::json(200, json!(projects)), Reply::json(200, json!([]))]);
    let found = server.client(true).list_project_short_names().await.unwrap().unwrap();
    assert_eq!(found.len(), PROJECT_TEST_PAGE_SIZE);
    assert!(found.contains("A999"));
    let requests = server.captured();
    assert_eq!(requests.len(), 2);
    assert_project_request(&requests[0], 0, PROJECT_TEST_PAGE_SIZE);
    assert_project_request(&requests[1], PROJECT_TEST_PAGE_SIZE, PROJECT_TEST_PAGE_SIZE);
}

#[tokio::test]
async fn one_thousand_and_one_projects_include_the_second_page() {
    let projects: Vec<_> = (0..PROJECT_TEST_PAGE_SIZE)
        .map(|index| json!({ "shortName": format!("A{index}") }))
        .collect();
    let server = Server::new(vec![
        Reply::json(200, json!(projects)),
        Reply::json(200, json!([{ "shortName": "NGG" }])),
    ]);
    let found = server.client(true).list_project_short_names().await.unwrap().unwrap();
    assert_eq!(found.len(), PROJECT_TEST_PAGE_SIZE + 1);
    assert!(found.contains("NGG"));
    let requests = server.captured();
    assert_eq!(requests.len(), 2);
    assert_project_request(&requests[0], 0, PROJECT_TEST_PAGE_SIZE);
    assert_project_request(&requests[1], PROJECT_TEST_PAGE_SIZE, PROJECT_TEST_PAGE_SIZE);
}

#[tokio::test]
async fn project_listing_rejects_the_first_project_past_the_total_cap() {
    let replies = (0..PROJECT_TEST_TOTAL_CAP / PROJECT_TEST_PAGE_SIZE)
        .map(|page| {
            let rows: Vec<_> = (0..PROJECT_TEST_PAGE_SIZE).map(|index| {
                json!({ "shortName": format!("A{}", page * PROJECT_TEST_PAGE_SIZE + index) })
            }).collect();
            Reply::json(200, json!(rows))
        })
        .chain(std::iter::once(Reply::json(200, json!([{ "shortName": "NGG" }]))))
        .collect();
    let server = Server::new(replies);
    let result = server.client(true).list_project_short_names().await.unwrap();
    assert!(matches!(result, Err(TrackerIssueListFailure::InvalidResponse)));
    let requests = server.captured();
    assert_eq!(requests.len(), PROJECT_TEST_TOTAL_CAP / PROJECT_TEST_PAGE_SIZE + 1);
    assert_project_request(
        &requests[PROJECT_TEST_TOTAL_CAP / PROJECT_TEST_PAGE_SIZE],
        PROJECT_TEST_TOTAL_CAP,
        1,
    );
}

fn assert_project_request(request: &str, skip: usize, top: usize) {
    let line = request.lines().next().unwrap();
    let target = line.strip_prefix("GET ").unwrap().strip_suffix(" HTTP/1.1").unwrap();
    let url = reqwest::Url::parse(&format!("https://localhost{target}")).unwrap();
    assert_eq!(url.path(), "/youtrack/api/admin/projects");
    let pairs: Vec<_> = url.query_pairs().collect();
    let skip = skip.to_string();
    let top = top.to_string();
    assert!(pairs.iter().any(|(key, value)| key == "$skip" && value.as_ref() == skip.as_str()));
    assert!(pairs.iter().any(|(key, value)| key == "$top" && value.as_ref() == top.as_str()));
}

fn issue() -> serde_json::Value {
    json!({"idReadable": "NGG-303", "summary": "Preview", "resolved": null,
        "project": {"shortName": "NGG", "name": "Project"}, "customFields": []})
}

fn issue_with_state_color(background: &str) -> serde_json::Value {
    let mut issue = issue();
    issue["customFields"] = json!([{
        "name": "State",
        "value": {"name": "Open", "color": {"background": background}}
    }]);
    issue
}

#[tokio::test]
async fn issue_preview_accepts_short_and_long_hex_colors() {
    let accept_cases = [
        ("#fff", TrackerColor { red: 255, green: 255, blue: 255 }),
        ("#FFF", TrackerColor { red: 255, green: 255, blue: 255 }),
        ("#ffffff", TrackerColor { red: 255, green: 255, blue: 255 }),
        ("#a1b2c3", TrackerColor { red: 161, green: 178, blue: 195 }),
        ("#A1B2C3", TrackerColor { red: 161, green: 178, blue: 195 }),
    ];
    assert_eq!(accept_cases.len(), EXPECTED_COLOR_ACCEPT_CASES);
    let replies = accept_cases
        .iter()
        .map(|(background, _)| Reply::json(200, issue_with_state_color(background)))
        .collect();
    let server = Server::new(replies);
    let client = server.client(true);
    for (_, expected) in accept_cases {
        let result = client.issue_preview("NGG-303").await.unwrap();
        assert!(matches!(result, TrackerIssueOutcome::Found { issue }
            if issue.state.as_ref().and_then(|state| state.color) == Some(expected)));
    }
}

#[tokio::test]
async fn issue_preview_rejects_malformed_hex_colors_with_field_path() {
    let reject_cases = ["fff", "#ffff", "#ggg", "#12345", "#"];
    assert_eq!(reject_cases.len(), EXPECTED_COLOR_REJECT_CASES);
    let replies = reject_cases
        .iter()
        .map(|background| Reply::json(200, issue_with_state_color(background)))
        .collect();
    let server = Server::new(replies);
    let client = server.client(true);
    for _ in reject_cases {
        assert!(matches!(
            client.issue_preview("NGG-303").await.unwrap(),
            TrackerIssueOutcome::Unavailable {
                reason: TrackerUnavailableReason::InvalidResponseField { field_path }, ..
            } if field_path == COLOR_FIELD_PATH
        ));
    }
}

#[tokio::test]
async fn issue_list_page_parses_short_hex_state_color() {
    let server = Server::new(vec![Reply::json(200, json!([issue_with_state_color("#fff")]))]);
    assert!(matches!(
        server.client(true).open_issues("NGG", 0).await.unwrap(),
        TrackerIssueFetch::Page { issues, has_more: false }
            if issues.len() == 1
                && issues[0].state.as_ref().and_then(|state| state.color)
                    == Some(TrackerColor { red: 255, green: 255, blue: 255 })
    ));
}

#[tokio::test]
async fn single_issue_preview_parses_short_hex_state_color() {
    let server = Server::new(vec![Reply::json(200, issue_with_state_color("#fff"))]);
    assert!(matches!(
        server.client(true).issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Found { issue }
            if issue.state.as_ref().and_then(|state| state.color)
                == Some(TrackerColor { red: 255, green: 255, blue: 255 })
    ));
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
async fn actual_client_sends_bound_bearer_query_and_parses_https_issue() {
    let server = Server::new(vec![Reply::json(200, issue())]);
    assert!(matches!(
        server.client(true).issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Found { .. }
    ));
    let requests = server.captured();
    assert_eq!(requests.len(), 1);
    assert_request(&requests[0], "/youtrack/api/issues/NGG-303", ISSUE_PREVIEW_FIELDS);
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
        server.client(true).issue_preview("NGG-303").await.unwrap()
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
        assert_eq!(url.path(), "/youtrack/api/issues/NGG-303/comments");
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
async fn warm_then_select_paginates_youtrack_comments_and_reuses_full_detail()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let rows = (0..PAGINATED_COMMENT_COUNT)
        .map(|index| json!({"text":format!("Reply {index}"),"created":1_800_000_000_000_i64 + index as i64,"author":{"login":"reviewer"}}))
        .collect::<Vec<_>>();
    let mut payload = issue();
    payload["commentsCount"] = json!(PAGINATED_COMMENT_COUNT);
    payload["comments"] = json!([rows[0].clone()]);
    let server = Server::new(vec![
        Reply::json(200, json!([payload.clone()])),
        Reply::json(200, payload),
        Reply::json(200, json!(&rows[..ISSUE_COMMENT_PAGE_SIZE])),
        Reply::json(200, json!(&rows[ISSUE_COMMENT_PAGE_SIZE..])),
    ]);
    let cache = PreviewCache::default();
    let client = Arc::new(server.client(true));
    let generation = cache.snapshot("test-tracker")?;
    let warmed =
        cache.warm_outcomes(client.clone(), &["NGG-303".into()], generation.clone()).await?;
    assert!(!warmed.is_empty());
    assert_eq!(warmed.len(), 1);
    let TrackerIssueOutcome::Found { issue } = &warmed[0] else {
        return Err("bulk preview missing".into());
    };
    assert!(issue.details.as_ref().ok_or("bulk details missing")?.partial);
    assert_eq!(cache.lookup(client.clone(), "NGG-303", generation.clone()).await?, warmed[0]);
    assert_eq!(cache.lookup_detail_fresh(client.connection(), "NGG-303", &generation)?, None);
    let warmed_requests = server.captured();
    assert!(!warmed_requests.is_empty());
    assert_eq!(warmed_requests.len(), 1);
    let detail = cache.lookup_detail(client.clone(), "NGG-303", generation.clone()).await?;
    let TrackerIssueOutcome::Found { issue } = &detail else {
        return Err("selected issue missing".into());
    };
    let details = issue.details.as_ref().ok_or("details missing")?;
    let comments = details.comments.as_ref().ok_or("complete comments missing")?;
    assert!(comments.len() > ISSUE_COMMENT_PAGE_SIZE);
    assert_eq!(comments.len(), PAGINATED_COMMENT_COUNT);
    for (index, comment) in comments.iter().enumerate() {
        assert_eq!(comment.body, format!("Reply {index}"));
    }
    assert!(!details.partial);
    assert_eq!(
        cache.lookup_detail_fresh(client.connection(), "NGG-303", &generation)?,
        Some(detail.clone())
    );
    assert_eq!(cache.lookup_detail(client.clone(), "NGG-303", generation.clone()).await?, detail);
    assert_eq!(cache.lookup(client, "NGG-303", generation).await?, detail);
    let requests = server.captured();
    assert!(requests.len() >= WARM_DETAIL_REQUEST_COUNT);
    assert_eq!(requests.len(), WARM_DETAIL_REQUEST_COUNT);
    assert!(requests[0].starts_with("GET /youtrack/api/issues?"));
    assert!(requests[1].starts_with("GET /youtrack/api/issues/NGG-303?"));
    for (page, request) in requests[2..].iter().enumerate() {
        let line = request.lines().next().ok_or("request line missing")?;
        let target = line
            .strip_prefix("GET ")
            .ok_or("method missing")?
            .strip_suffix(" HTTP/1.1")
            .ok_or("version missing")?;
        let url = reqwest::Url::parse(&format!("https://localhost{target}"))?;
        assert_eq!(url.path(), "/youtrack/api/issues/NGG-303/comments");
        let offset = page * ISSUE_COMMENT_PAGE_SIZE;
        let size = (PAGINATED_COMMENT_COUNT - offset).min(ISSUE_COMMENT_PAGE_SIZE);
        let query: Vec<_> = url.query_pairs().collect();
        assert!(query.len() >= 3);
        assert_eq!(query.len(), 3);
        assert!(query.contains(&("fields".into(), ISSUE_COMMENT_FIELDS.into())));
        assert!(query.contains(&("$top".into(), size.to_string().into())));
        assert!(query.contains(&("$skip".into(), offset.to_string().into())));
    }
    Ok(())
}

#[tokio::test]
async fn youtrack_issue_preview_rejects_a_different_valid_response_id() {
    let payload = json!({
        "idReadable": "NGG-238",
        "summary": "Preview",
        "resolved": null,
        "customFields": [
            {"name": "State", "value": {"name": "Open"}},
            {"name": "Priority", "value": {"name": "Major"}}
        ]
    });
    let mut matching = payload.clone();
    matching["idReadable"] = json!("NGG-239");
    let server = Server::new(vec![Reply::json(200, payload), Reply::json(200, matching)]);
    let certificate = reqwest::Certificate::from_pem(&tls().certificate).unwrap();
    let origin =
        reqwest::Url::parse(&format!("https://localhost:{}/", server.address.port())).unwrap();
    let token = ApiToken::new(TOKEN).unwrap();
    let client = YoutrackIssueClient::with_origin(token, origin, Some(certificate)).unwrap();

    assert!(matches!(client.issue_preview("NGG-239").await, Err(Error::Validation { .. })));
    let preview = client.issue_preview("NGG-239").await.unwrap();
    assert_eq!(preview.id, "NGG-239");
    let requests = server.captured();
    assert_eq!(requests.len(), 2);
    assert_request(
        &requests[0],
        "/api/issues/NGG-239",
        "idReadable,summary,resolved,customFields(name,value(name,login))",
    );
}

#[tokio::test]
async fn actual_client_rejects_untrusted_localhost_certificate_and_keys_before_network() {
    let server = Server::untrusted(vec![Reply::json(200, issue())]);
    assert!(matches!(
        server.client(false).issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Unavailable { reason: TrackerUnavailableReason::Network, .. }
    ));
    assert!(server.captured().is_empty());
    assert!(matches!(
        server.client_for_host("localhost", true).issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Unavailable { reason: TrackerUnavailableReason::Network, .. }
    ));
    assert!(server.client(true).issue_preview("../secret").await.is_err());
    assert!(server.captured().is_empty());
}

#[tokio::test]
async fn actual_client_rejects_trusted_certificate_with_wrong_hostname() {
    let server = Server::new(vec![Reply::json(200, issue())]);
    assert!(matches!(
        server.client_for_host("127.0.0.1", true).issue_preview("NGG-303").await.unwrap(),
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
        let outcome = client.issue_preview("NGG-303").await.unwrap();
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
    let url = reqwest::Url::parse(&format!("https://localhost{target}")).unwrap();
    assert_eq!(url.path(), "/youtrack/api/issues");
    let parameters: std::collections::HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(
        parameters.get("query").map(|value| value.as_ref()),
        Some("in: NGG for: me #Unresolved")
    );
    assert_eq!(parameters.get("$top").map(|value| value.as_ref()), Some("21"));
    assert_eq!(parameters.get("$skip").map(|value| value.as_ref()), Some("20"));
    assert!(parameters.get("fields").is_some_and(|fields| {
        fields.contains("projectCustomField(defaultValues(id))")
            && fields.contains("summary,updated,resolved")
            && fields.contains("value(id,isResolved")
    }));
    assert!(server.client(true).assigned_open_issues("NGG OR project: OTHER", 0).await.is_err());
    assert!(server.client(true).assigned_open_issues("NGG", 1).await.is_err());
    assert_eq!(server.captured().len(), 1);
}

#[tokio::test]
async fn open_issue_list_accepts_optional_fields_and_all_fixture_value_shapes() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/youtrack/issue-list-shapes.json")).unwrap();
    let shapes = ["singleEnum", "user", "state", "period", "multiValue", "null"];
    assert_eq!(fixture.as_object().unwrap().len(), shapes.len());
    let rows: Vec<_> = shapes
        .iter()
        .enumerate()
        .map(|(index, shape)| {
            let mut row = issue();
            row["idReadable"] = json!(format!("NGG-{}", index + 1));
            row.as_object_mut().unwrap().remove("resolved");
            row["tags"] = serde_json::Value::Null;
            row["customFields"] = json!([fixture.get(*shape).unwrap()]);
            row
        })
        .collect();
    assert!(!rows.is_empty());
    let server = Server::new(vec![Reply::json(200, json!(rows))]);
    let result = server.client(true).open_issues("NGG", 0).await.unwrap();
    assert!(matches!(
        result,
        TrackerIssueFetch::Page { issues, has_more: false } if issues.len() == shapes.len()
    ));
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

#[tokio::test]
async fn assigned_open_list_retains_rate_limit_cooldown() {
    let server = Server::new(vec![Reply::json(429, json!({}))]);
    let result = server.client(true).assigned_open_issues("NGG", 0).await.unwrap();
    assert!(matches!(
        result,
        TrackerIssueFetch::Failed(TrackerIssueListFailure::RateLimited {
            retry_after_seconds: RATE_LIMIT_RETRY_SECONDS
        })
    ));
    assert_eq!(server.captured().len(), 1);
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
async fn asset_identity_survives_a_new_registry_preview() {
    let server = Server::new(vec![
        Reply::json(200, metadata_with_icon()),
        Reply::json(200, metadata_with_icon()),
        Reply {
            status: 200,
            body: raster_png(),
            chunked: false,
            redirect_host: None,
            content_type: Some("image/png"),
        },
    ]);
    let first = server.client(true).with_assets(Arc::new(TrackerAssets::default())).unwrap();
    let second = server.client(true).with_assets(Arc::new(TrackerAssets::default())).unwrap();
    let TrackerIssueOutcome::Found { issue: first_issue } =
        first.issue_preview("NGG-303").await.unwrap()
    else {
        panic!("first issue missing")
    };
    let TrackerIssueOutcome::Found { issue: second_issue } =
        second.issue_preview("NGG-303").await.unwrap()
    else {
        panic!("second issue missing")
    };
    let id = first_issue.project.icon.unwrap().asset_id;
    assert_eq!(id, second_issue.project.icon.unwrap().asset_id);
    assert_eq!(
        image::guess_format(&second.asset("NGG-303", &id).await.unwrap()).unwrap(),
        image::ImageFormat::Png
    );
    assert_eq!(server.captured().len(), 3);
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
async fn asset_cache_is_invalidated_when_the_connection_token_changes() {
    let server = Server::new(vec![
        Reply::json(200, metadata_with_icon()),
        Reply {
            status: 200,
            body: raster_png(),
            chunked: false,
            redirect_host: None,
            content_type: Some("image/png"),
        },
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
    let first = server.client(true).with_assets(assets.clone()).unwrap();
    let TrackerIssueOutcome::Found { issue } = first.issue_preview("NGG-303").await.unwrap() else {
        panic!("issue missing")
    };
    let first_id = issue.project.icon.unwrap().asset_id;
    first.asset("NGG-303", &first_id).await.unwrap();

    let second = server
        .client_for_host_with_token("localhost", true, "different-fixture-token")
        .with_assets(assets)
        .unwrap();
    let TrackerIssueOutcome::Found { issue } = second.issue_preview("NGG-303").await.unwrap()
    else {
        panic!("issue missing")
    };
    let second_id = issue.project.icon.unwrap().asset_id;
    assert_ne!(first_id, second_id);
    second.asset("NGG-303", &second_id).await.unwrap();

    let requests = server.captured();
    let population = requests.len();
    assert!(population >= 2);
    assert_eq!(population, 4);
    assert!(
        requests[3].to_ascii_lowercase().contains("authorization: bearer different-fixture-token")
    );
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
        json!("https://[malformed"),
        json!("avatar.png#fragment"),
        json!("avatar\\other.png"),
        json!("https://outside.example/avatar.png"),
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

#[tokio::test]
async fn malformed_asset_field_shapes_are_rejected() {
    const ASSET_FIELDS: [&str; 2] = ["iconUrl", "avatarUrl"];
    let invalid_values = [
        json!(false),
        json!(42),
        json!([]),
        json!({"unexpected": "object"}),
        json!("x".repeat(2049)),
    ];
    assert!(invalid_values.len() >= ASSET_FIELDS.len());
    let mut cases = Vec::new();
    for field in ASSET_FIELDS {
        for value in &invalid_values {
            let mut issue = issue();
            match field {
                "iconUrl" => issue["project"][field] = value.clone(),
                "avatarUrl" => {
                    let mut user = json!({"login": "alice", "fullName": "Alice"});
                    user[field] = value.clone();
                    issue["customFields"] = json!([{"name": "Assignee", "value": [user]}]);
                }
                _ => unreachable!(),
            }
            cases.push(Reply::json(200, issue));
        }
    }
    assert!(cases.len() >= ASSET_FIELDS.len());
    let expected_responses = cases.len();
    let server = Server::new(cases);
    let client = server.client(true);
    let mut rejected = 0;
    for _ in 0..expected_responses {
        match client.issue_preview("NGG-303").await {
            Err(Error::Validation { .. }) => rejected += 1,
            result => panic!("malformed asset field was accepted: {result:?}"),
        }
    }
    assert!(rejected >= ASSET_FIELDS.len());
    assert_eq!(rejected, expected_responses);
    assert_eq!(server.captured().len(), expected_responses);
}

#[tokio::test]
async fn optional_asset_fields_allow_absent_and_null_values() {
    const ASSET_FIELDS: [&str; 2] = ["iconUrl", "avatarUrl"];
    let mut absent = issue();
    absent["project"].as_object_mut().unwrap().remove("iconUrl");
    absent["customFields"] = json!([{
        "name": "Assignee",
        "value": [{"login": "alice", "fullName": "Alice", "avatarUrl": null}]
    }]);
    let mut null = issue();
    null["project"]["iconUrl"] = json!(null);
    null["customFields"] = json!([{
        "name": "Assignee",
        "value": [{"login": "alice", "fullName": "Alice"}]
    }]);
    let server = Server::new(vec![Reply::json(200, absent), Reply::json(200, null)]);
    let client = server.client(true);
    let outcomes = [client.issue_preview("NGG-303").await, client.issue_preview("NGG-303").await];
    assert!(outcomes.len() >= ASSET_FIELDS.len());
    let expected_responses = outcomes.len();
    for outcome in outcomes {
        assert!(matches!(outcome, Ok(TrackerIssueOutcome::Found { .. })));
    }
    assert_eq!(server.captured().len(), expected_responses);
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
            server.client(true).issue_preview("NGG-303").await.unwrap()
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
        let TrackerIssueOutcome::Found { issue } = client.issue_preview("NGG-303").await.unwrap()
        else {
            panic!("issue missing")
        };
        client.asset("NGG-303", &issue.project.icon.unwrap().asset_id).await.unwrap();
        let requests = server.captured();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].starts_with(request));
        assert!(
            requests[1].to_ascii_lowercase().contains(&format!("authorization: bearer {TOKEN}"))
        );
    }
}

#[tokio::test]
async fn nested_percent_encoded_asset_paths_are_refused_before_fetch() {
    let mut metadata = issue();
    metadata["project"]["iconUrl"] = json!("avatars/%252e%252e/secret.png");
    let server = Server::new(vec![Reply::json(200, metadata)]);

    let result = server.client(true).issue_preview("NGG-303").await;

    assert!(matches!(
        result,
        Err(Error::Provider { detail, .. })
            if detail == "tracker asset path contains nested encoding"
    ));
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
        let TrackerIssueOutcome::Found { issue } = client.issue_preview("NGG-303").await.unwrap()
        else {
            panic!("issue missing")
        };
        let result = client.asset("NGG-303", &issue.project.icon.unwrap().asset_id).await;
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
    let TrackerIssueOutcome::Found { issue } = client.issue_preview("NGG-303").await.unwrap()
    else {
        panic!("issue missing")
    };
    let normalized = client.asset("NGG-303", &issue.project.icon.unwrap().asset_id).await.unwrap();
    assert_eq!(image::guess_format(&normalized).unwrap(), image::ImageFormat::Png);
}

#[tokio::test]
async fn opaque_ids_are_issue_and_connection_scoped_and_registry_is_bounded() {
    let evicting: Vec<String> = (0..256).map(|index| format!("NGG-{}", index + 1000)).collect();
    assert_eq!(evicting.len(), 256);
    let mut replies = vec![Reply::json(200, metadata_with_icon())];
    replies.extend(evicting.iter().map(|issue_id| {
        let mut value = metadata_with_icon();
        value["idReadable"] = json!(issue_id);
        Reply::json(200, value)
    }));
    let server = Server::new(replies);
    let assets = Arc::new(TrackerAssets::default());
    let client = server.client(true).with_assets(Arc::clone(&assets)).unwrap();
    let TrackerIssueOutcome::Found { issue } = client.issue_preview("NGG-303").await.unwrap()
    else {
        panic!("issue missing")
    };
    let id = issue.project.icon.unwrap().asset_id;
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(client.asset("NGG-404", &id).await.is_err());
    let other_connection = ValidatedTrackerConnection::new(&TrackerConnection {
        connection_id: "another-tracker".into(),
        base_url: format!("https://localhost:{}/youtrack/", server.address.port()),
        label: "Test".into(),
        source: Default::default(),
    })
    .unwrap();
    let other = TrackerClient::new(other_connection, ApiToken::new(TOKEN).unwrap())
        .unwrap()
        .with_assets(assets)
        .unwrap();
    assert!(other.asset("NGG-303", &id).await.is_err());
    for issue_id in &evicting {
        assert!(matches!(
            client.issue_preview(issue_id).await.unwrap(),
            TrackerIssueOutcome::Found { .. }
        ));
    }
    assert!(client.asset("NGG-303", &id).await.is_err());
    assert_eq!(server.captured().len(), 257);
}

#[tokio::test]
async fn invalidation_fences_old_metadata_registration_and_asset_completion() {
    let server = Server::new(vec![
        Reply::json(200, metadata_with_icon()),
        Reply::json(200, metadata_with_icon()),
        Reply::json(200, metadata_with_icon()),
    ]);
    let assets = Arc::new(TrackerAssets::default());
    let client = server.client(true).with_assets(assets.clone()).unwrap();
    let TrackerIssueOutcome::Found { issue } = client.issue_preview("NGG-303").await.unwrap()
    else {
        panic!("issue missing")
    };
    let id = issue.project.icon.unwrap().asset_id;
    assets.invalidate_connection("test-tracker").unwrap();
    assert!(client.asset("NGG-303", &id).await.is_err());
    assert!(client.issue_preview("NGG-303").await.is_err());
    let fresh = server.client(true).with_assets(assets).unwrap();
    let TrackerIssueOutcome::Found { issue } = fresh.issue_preview("NGG-303").await.unwrap() else {
        panic!("fresh connection did not register metadata")
    };
    assert_ne!(issue.project.icon.unwrap().asset_id, id);
    assert_eq!(server.captured().len(), 3);
}

#[tokio::test]
async fn metadata_registers_project_icon_and_multiple_assignee_avatars() {
    let mut metadata = metadata_with_icon();
    metadata["customFields"] = json!([{"name": "Assignee", "value": [
        {"login": "alice", "avatarUrl": "avatars/alice.png"},
        {"login": "bob", "avatarUrl": "https://external.example/bob.png"}
    ]}]);
    let server = Server::new(vec![Reply::json(200, metadata)]);
    let TrackerIssueOutcome::Found { issue } =
        server.client(true).issue_preview("NGG-303").await.unwrap()
    else {
        panic!("issue missing")
    };
    assert!(issue.project.icon.is_some());
    assert_eq!(issue.assignees.len(), 2);
    assert!(issue.assignees[0].avatar.is_some());
    assert!(issue.assignees[1].avatar.is_none());
    assert_eq!(server.captured().len(), 1);
}

#[tokio::test]
async fn bounded_reader_parses_real_http_json_and_rejects_malformed_json() {
    let server = Server::new(vec![
        Reply::json(200, issue()),
        Reply {
            status: 200,
            body: b"not JSON".to_vec(),
            chunked: false,
            redirect_host: None,
            content_type: Some("application/json"),
        },
    ]);
    let client = server.client(true);
    assert!(matches!(
        client.issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Found { .. }
    ));
    assert!(matches!(
        client.issue_preview("NGG-303").await.unwrap(),
        TrackerIssueOutcome::Unavailable { reason: TrackerUnavailableReason::InvalidResponse, .. }
    ));
    assert_eq!(server.captured().len(), 2);
}

#[tokio::test]
async fn bounded_reader_rejects_declared_and_chunked_oversized_bodies() {
    let server = Server::new(
        [false, true]
            .into_iter()
            .map(|chunked| Reply {
                status: 200,
                body: vec![b'x'; MAX_RESPONSE_BYTES + 1],
                chunked,
                redirect_host: None,
                content_type: Some("application/json"),
            })
            .collect(),
    );
    let client = server.client(true);
    for _ in 0..2 {
        assert!(matches!(
            client.issue_preview("NGG-303").await.unwrap(),
            TrackerIssueOutcome::Unavailable {
                reason: TrackerUnavailableReason::InvalidResponse,
                ..
            }
        ));
    }
    assert_eq!(server.captured().len(), 2);
}

#[tokio::test]
async fn comment_posts_to_the_issue_comments_path_with_bearer() {
    let server = Server::new(vec![Reply::json(200, json!({ "id": "4-1" }))]);
    server.client(true).add_comment("NGG-1", "done").await.unwrap();
    let requests = server.captured();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /youtrack/api/issues/NGG-1/comments?"));
    assert!(requests[0].contains(&format!("Bearer {TOKEN}")));
}

#[tokio::test]
async fn oversized_comment_is_rejected_before_any_request() {
    let server = Server::new(Vec::new());
    let body = "a".repeat(MAX_COMMENT_BYTES + 1);
    assert!(matches!(
        server.client(true).add_comment("NGG-1", &body).await,
        Err(Error::TrackerCommentTooLarge { .. })
    ));
    assert!(server.captured().is_empty());
}

#[tokio::test]
async fn link_posts_a_typed_command_to_the_commands_path() {
    let server = Server::new(vec![Reply::json(200, json!({}))]);
    server.client(true).link_issues("NGG-1", TrackerLinkType::DependsOn, "NGG-2").await.unwrap();
    let requests = server.captured();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /youtrack/api/commands?"));
}
