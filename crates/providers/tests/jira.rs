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
use providers::contract::time::Timestamp;
use providers::issue_tracker::{PreviewCache, PreviewFetcher, ValidatedTrackerConnection};
use providers::jira::{
    JiraClient, JiraCredential, JiraCredentialBackend, adf_to_markdown, delete_credential,
    load_credential, parse_issue_preview, parse_search_results, save_credential,
};
use providers::transport::rate_limit::{RateLimitLedger, RateLimitStatus};
use reqwest::{
    StatusCode,
    header::{HeaderMap, RETRY_AFTER},
};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::{
    TrackerConnection, TrackerIssueOutcome, TrackerIssuePreview, TrackerSource,
    TrackerStateCategory, TrackerUnavailableReason,
};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

const JIRA_HOST: &str = "fixture.atlassian.net";
const JIRA_RATE_LIMIT_SCOPE: &str = "jira-cloud";
const TEST_TOKEN: &str = "fixture-token";
const TEST_TIMEOUT: Duration = Duration::from_secs(3);
const OVERLONG_FIELD_BYTES: usize = 8_193;
const MAX_REQUEST_HEADER_BYTES: usize = 16_384;
const PARTIAL_COMMENT_CAP: usize = 500;
const PARTIAL_COMMENT_PAGE_SIZE: usize = 100;
const PARTIAL_COMMENT_TOTAL: usize = PARTIAL_COMMENT_CAP + 1;
const WARM_DETAIL_COMMENT_TOTAL: usize = PARTIAL_COMMENT_PAGE_SIZE + 1;
const WARM_DETAIL_REQUEST_COUNT: usize = 4;

#[derive(Default)]
struct MemoryJiraCredentials {
    records: Mutex<HashMap<(String, String), Vec<u8>>>,
}

impl JiraCredentialBackend for MemoryJiraCredentials {
    fn read(&self, service: &str, account: &str) -> shared_errors::Result<Option<Vec<u8>>> {
        Ok(self
            .records
            .lock()
            .expect("credential records")
            .get(&(service.to_owned(), account.to_owned()))
            .cloned())
    }

    fn write(&self, service: &str, account: &str, bytes: &[u8]) -> shared_errors::Result<()> {
        self.records
            .lock()
            .expect("credential records")
            .insert((service.to_owned(), account.to_owned()), bytes.to_vec());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> shared_errors::Result<()> {
        self.records
            .lock()
            .expect("credential records")
            .remove(&(service.to_owned(), account.to_owned()));
        Ok(())
    }
}

struct FixtureTls {
    acceptor: Arc<SslAcceptor>,
    certificate: Vec<u8>,
}

fn fixture_tls() -> &'static FixtureTls {
    static TLS: OnceLock<FixtureTls> = OnceLock::new();
    TLS.get_or_init(|| {
        let key = PKey::from_ec_key(
            EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("curve"))
                .expect("key"),
        )
        .expect("private key");
        let mut name = X509NameBuilder::new().expect("name");
        name.append_entry_by_text("CN", JIRA_HOST).expect("common name");
        let name = name.build();
        let mut certificate = X509::builder().expect("certificate");
        certificate.set_version(2).expect("version");
        certificate
            .set_serial_number(
                &BigNum::from_u32(1).expect("serial").to_asn1_integer().expect("integer"),
            )
            .expect("serial number");
        certificate.set_subject_name(&name).expect("subject");
        certificate.set_issuer_name(&name).expect("issuer");
        certificate.set_pubkey(&key).expect("public key");
        certificate
            .set_not_before(&Asn1Time::days_from_now(0).expect("start"))
            .expect("start time");
        certificate.set_not_after(&Asn1Time::days_from_now(1).expect("end")).expect("end time");
        certificate
            .append_extension(BasicConstraints::new().critical().ca().build().expect("CA"))
            .expect("CA extension");
        let names = SubjectAlternativeName::new()
            .dns(JIRA_HOST)
            .build(&certificate.x509v3_context(None, None))
            .expect("host name");
        certificate.append_extension(names).expect("host extension");
        certificate.sign(&key, MessageDigest::sha256()).expect("signature");
        let certificate = certificate.build();
        let mut acceptor =
            SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).expect("TLS server");
        acceptor.set_certificate(&certificate).expect("TLS certificate");
        acceptor.set_private_key(&key).expect("TLS key");
        acceptor.check_private_key().expect("matching key");
        FixtureTls {
            acceptor: Arc::new(acceptor.build()),
            certificate: certificate.to_pem().expect("certificate PEM"),
        }
    })
}

struct Reply {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

struct Server {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn new(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let address = listener.local_addr().expect("address");
        listener.set_nonblocking(true).expect("nonblocking listener");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let captured = requests.clone();
        let stopping = stop.clone();
        let acceptor = fixture_tls().acceptor.clone();
        let worker = thread::spawn(move || {
            let mut replies = VecDeque::from(replies);
            while !stopping.load(Ordering::Acquire) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                };
                stream.set_read_timeout(Some(TEST_TIMEOUT)).expect("read timeout");
                stream.set_write_timeout(Some(TEST_TIMEOUT)).expect("write timeout");
                let mut stream = acceptor.accept(stream).expect("TLS handshake");
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).expect("request headers");
                    request.extend_from_slice(&byte);
                    assert!(request.len() < MAX_REQUEST_HEADER_BYTES);
                }
                let headers = String::from_utf8(request.clone()).expect("UTF-8 headers");
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length];
                stream.read_exact(&mut body).expect("request body");
                request.extend(body);
                captured
                    .lock()
                    .expect("captured requests")
                    .push(String::from_utf8(request).expect("UTF-8 request"));
                let reply = replies.pop_front().expect("unexpected Jira request");
                let body = reply.body;
                let location = if reply.status == 303 { "Location: /other\r\n" } else { "" };
                let response = format!(
                    "HTTP/1.1 {} Fixture\r\n{location}Content-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.status,
                    reply.content_type,
                    body.len()
                );
                stream.write_all(response.as_bytes()).expect("response headers");
                stream.write_all(&body).expect("response body");
            }
            assert!(replies.is_empty(), "unused Jira replies");
        });
        Self { address, requests, stop, worker: Some(worker) }
    }

    fn client(&self) -> JiraClient {
        let connection = TrackerConnection {
            base_url: format!("https://{JIRA_HOST}:{}/", self.address.port()),
            ..connection()
        };
        let connection = ValidatedTrackerConnection::new(&connection).expect("connection");
        let certificate = reqwest::Certificate::from_pem(&fixture_tls().certificate)
            .expect("trusted certificate");
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .add_root_certificate(certificate)
            .resolve(JIRA_HOST, self.address)
            .timeout(TEST_TIMEOUT)
            .build()
            .expect("HTTP client");
        JiraClient::with_client(
            connection,
            JiraCredential::new("fixture@example.com", ApiToken::new(TEST_TOKEN).expect("token"))
                .expect("credentials"),
            client,
        )
        .expect("Jira client")
    }

    fn captured(&self, expected: usize) -> Vec<String> {
        let requests = self.requests.lock().expect("captured requests").clone();
        assert_eq!(requests.len(), expected);
        requests
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.take().expect("fixture worker").join().expect("fixture result");
    }
}

fn reply(status: u16, body: Value) -> Reply {
    Reply {
        status,
        content_type: "application/json",
        body: serde_json::to_vec(&body).expect("response JSON"),
    }
}

fn fixture_issue() -> Value {
    serde_json::from_str(include_str!("fixtures/jira/cloud_v3_issue.json")).expect("fixture")
}

async fn triage_sync(
    client: &JiraClient,
    jql: &str,
    previous: &[TrackerIssuePreview],
) -> Result<Vec<TrackerIssuePreview>, Error> {
    let (issues, has_more) = client.triage_window(jql, previous, 1_000).await?;
    assert!(!has_more);
    Ok(issues)
}

fn connection() -> TrackerConnection {
    TrackerConnection {
        connection_id: "jira-cloud".to_owned(),
        base_url: "https://fixture.atlassian.net/".to_owned(),
        label: "Fixture Jira".to_owned(),
        source: TrackerSource::Jira,
    }
}

#[test]
fn cloud_v3_issue_parses_adf_fields_and_comment() {
    let value = fixture_issue();
    let preview = parse_issue_preview(&connection(), "PROJ-123", &value).expect("issue");
    assert_eq!(preview.summary, "Ship the Jira adapter");
    assert_eq!(preview.state_category, TrackerStateCategory::InProgress);
    assert_eq!(preview.created_at_millis, Some(1_791_871_200_000));
    assert_eq!(preview.updated_at_millis, Some(1_791_876_600_000));
    assert_eq!(preview.due_date_millis, Some(1_792_454_400_000));
    assert_eq!(preview.linked_issues.len(), 1);
    assert_eq!(preview.linked_issues[0].issue_id, "PROJ-124");
    assert_eq!(preview.linked_issues[0].link_type, "blocks");
    let progress = preview.subtask_progress.expect("subtask progress");
    assert_eq!((progress.resolved, progress.total), (1, 2));
    let details = preview.details.expect("details");
    assert_eq!(details.description.as_deref(), Some("Implement **Cloud** issue support\\."));
    assert_eq!(details.comments.expect("comments")[0].body, "Reviewed");
    assert_eq!(details.linked_issues.expect("relations")[0].id, "PROJ-124");
}

#[tokio::test]
async fn issue_preview_retains_bounded_comments_when_total_exceeds_cap() {
    let mut issue = fixture_issue();
    issue["fields"]["comment"]["total"] = json!(PARTIAL_COMMENT_TOTAL);
    let template = issue["fields"]["comment"]["comments"][0].clone();
    let comments: Vec<Value> = (0..PARTIAL_COMMENT_CAP)
        .map(|index| {
            let mut comment = template.clone();
            comment["body"]["content"][0]["content"][0]["text"] = json!(format!("Reply {index}"));
            comment
        })
        .collect();
    assert_eq!(comments.len(), PARTIAL_COMMENT_CAP);
    let mut replies = vec![reply(200, issue)];
    replies.extend(
        comments
            .chunks(PARTIAL_COMMENT_PAGE_SIZE)
            .map(|page| reply(200, json!({"total": PARTIAL_COMMENT_TOTAL, "comments": page}))),
    );
    let server = Server::new(replies);
    let outcome = server.client().issue_preview("PROJ-123").await.expect("issue preview");
    let TrackerIssueOutcome::Found { issue } = outcome else {
        panic!("expected issue preview");
    };
    assert_eq!(issue.comment_count, Some(PARTIAL_COMMENT_TOTAL as u64));
    let comments =
        issue.details.as_ref().expect("issue details").comments.as_ref().expect("comments");
    assert!(issue.details.as_ref().expect("issue details").partial);
    assert_eq!(comments.len(), PARTIAL_COMMENT_CAP);
    assert_eq!(comments[0].body, "Reply 0");
    assert_eq!(comments[PARTIAL_COMMENT_CAP - 1].body, "Reply 499");
    let expected_requests = 1 + PARTIAL_COMMENT_CAP / PARTIAL_COMMENT_PAGE_SIZE;
    let requests = server.captured(expected_requests);
    for (page, request) in requests[1..].iter().enumerate() {
        let offset = page * PARTIAL_COMMENT_PAGE_SIZE;
        assert!(request.starts_with(&format!(
            "GET /rest/api/3/issue/PROJ-123/comment?startAt={offset}&maxResults={PARTIAL_COMMENT_PAGE_SIZE} "
        )));
    }
}

#[test]
fn oversized_issue_lists_keep_issue_and_report_partial() {
    let mut issue = fixture_issue();
    let relation = issue["fields"]["issuelinks"][0].clone();
    let subtask = issue["fields"]["subtasks"][0].clone();
    issue["fields"]["issuelinks"] = json!(vec![relation; providers::jira::JIRA_RELATION_LIMIT + 1]);
    issue["fields"]["subtasks"] = json!(vec![subtask; providers::jira::JIRA_RELATION_LIMIT + 1]);
    issue["fields"]["labels"] = json!(vec!["Ready"; providers::jira::JIRA_FIELD_VALUE_LIMIT + 1]);
    let preview = parse_issue_preview(&connection(), "PROJ-123", &issue).expect("issue");
    assert_eq!(preview.linked_issues.len(), providers::jira::JIRA_RELATION_LIMIT);
    assert_eq!(preview.labels.len(), providers::jira::JIRA_FIELD_VALUE_LIMIT);
    assert!(preview.subtask_progress.is_none());
    assert!(preview.details.expect("details").partial);
}

#[test]
fn person_names_and_labels_are_bounded() {
    let fields = ["assignee", "reporter", "comment"];
    assert_eq!(fields.len(), 3);
    for field in fields {
        let mut issue = fixture_issue();
        if field == "comment" {
            issue["fields"][field]["comments"][0]["author"]["displayName"] = json!("Bad\nName");
        } else {
            issue["fields"][field] = json!({"accountId": "account", "displayName": "Bad\nName"});
        }
        assert!(parse_issue_preview(&connection(), "PROJ-123", &issue).is_err());
    }
    let mut issue = fixture_issue();
    issue["fields"]["labels"] = json!(["Bad\nLabel"]);
    assert!(parse_issue_preview(&connection(), "PROJ-123", &issue).is_err());
    let mut issue = fixture_issue();
    issue["fields"]["assignee"]["displayName"] = json!("x".repeat(OVERLONG_FIELD_BYTES));
    assert!(parse_issue_preview(&connection(), "PROJ-123", &issue).is_err());
}

#[tokio::test]
async fn recorded_search_request_and_response() {
    let search: Value = serde_json::from_str(include_str!("fixtures/jira/cloud_v3_search.json"))
        .expect("search fixture");
    let server = Server::new(vec![reply(200, search)]);
    let (issues, more) =
        server.client().search_issues_page("project = PROJ", 20, 0).await.expect("search");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].issue_id, "PROJ-123");
    assert!(!more);
    let requests = server.captured(1);
    assert!(requests[0].starts_with("POST /rest/api/3/search/jql HTTP/1.1"));
    assert!(
        requests[0].contains("Authorization: Basic ")
            || requests[0].contains("authorization: Basic ")
    );
    assert!(requests[0].contains("\"jql\":\"project = PROJ\""));
    assert!(requests[0].contains("\"maxResults\":20"));
}

#[tokio::test]
async fn bulk_warm_uses_one_jql_request_and_caches_rich_jira_previews() {
    let first = fixture_issue();
    let mut second = fixture_issue();
    second["key"] = json!("PROJ-124");
    let server = Server::new(vec![reply(200, json!({"issues": [first, second]}))]);
    let cache = PreviewCache::default();
    let generation = cache.snapshot("jira-cloud").expect("generation");
    let client = Arc::new(server.client());
    let requested = vec!["PROJ-124".into(), "PROJ-123".into()];
    let outcomes = cache
        .warm_outcomes(client.clone(), &requested, generation.clone())
        .await
        .expect("bulk previews");
    assert!(outcomes.len() > 1);
    assert_eq!(outcomes.len(), requested.len());
    for (issue_id, outcome) in requested.iter().zip(outcomes) {
        let TrackerIssueOutcome::Found { issue } = outcome else {
            panic!("expected found preview")
        };
        assert_eq!(&issue.issue_id, issue_id);
        assert!(issue.description_excerpt.is_some());
        assert!(issue.details.as_ref().is_some_and(|details| details.description.is_some()));
    }
    for issue_id in &requested {
        assert!(matches!(
            cache
                .lookup(client.clone(), issue_id, generation.clone())
                .await
                .expect("cached preview"),
            TrackerIssueOutcome::Found { .. }
        ));
    }
    let requests = server.captured(1);
    assert!(requests[0].starts_with("POST /rest/api/3/search/jql HTTP/1.1"));
    assert!(requests[0].contains("\"jql\":\"key in (PROJ-124, PROJ-123)\""));
}

#[tokio::test]
async fn warm_then_select_paginates_jira_comments_and_reuses_full_detail()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut payload = fixture_issue();
    payload["fields"]["comment"]["total"] = json!(WARM_DETAIL_COMMENT_TOTAL);
    let template = payload["fields"]["comment"]["comments"][0].clone();
    let comments: Vec<Value> = (0..WARM_DETAIL_COMMENT_TOTAL)
        .map(|index| {
            let mut comment = template.clone();
            comment["body"]["content"][0]["content"][0]["text"] = json!(format!("Reply {index}"));
            comment
        })
        .collect();
    let mut replies = vec![reply(200, json!({"issues": [payload.clone()]})), reply(200, payload)];
    replies.extend(
        comments
            .chunks(PARTIAL_COMMENT_PAGE_SIZE)
            .map(|page| reply(200, json!({"total": WARM_DETAIL_COMMENT_TOTAL, "comments": page}))),
    );
    let server = Server::new(replies);
    let cache = PreviewCache::default();
    let client = Arc::new(server.client());
    let generation = cache.snapshot("jira-cloud")?;
    let warmed =
        cache.warm_outcomes(client.clone(), &["PROJ-123".into()], generation.clone()).await?;
    assert!(!warmed.is_empty());
    assert_eq!(warmed.len(), 1);
    let TrackerIssueOutcome::Found { issue } = &warmed[0] else {
        return Err("bulk preview missing".into());
    };
    assert!(issue.details.as_ref().ok_or("bulk details missing")?.partial);
    assert_eq!(cache.lookup(client.clone(), "PROJ-123", generation.clone()).await?, warmed[0]);
    assert_eq!(cache.lookup_detail_fresh(client.connection(), "PROJ-123", &generation)?, None);
    let warmed_requests = server.captured(1);
    assert!(!warmed_requests.is_empty());
    assert_eq!(warmed_requests.len(), 1);
    let detail = cache.lookup_detail(client.clone(), "PROJ-123", generation.clone()).await?;
    let TrackerIssueOutcome::Found { issue } = &detail else {
        return Err("selected issue missing".into());
    };
    let details = issue.details.as_ref().ok_or("details missing")?;
    let actual_comments = details.comments.as_ref().ok_or("complete comments missing")?;
    assert!(actual_comments.len() > PARTIAL_COMMENT_PAGE_SIZE);
    assert_eq!(actual_comments.len(), WARM_DETAIL_COMMENT_TOTAL);
    for (index, comment) in actual_comments.iter().enumerate() {
        assert_eq!(comment.body, format!("Reply {index}"));
    }
    assert!(!details.partial);
    assert_eq!(
        cache.lookup_detail_fresh(client.connection(), "PROJ-123", &generation)?,
        Some(detail.clone())
    );
    assert_eq!(cache.lookup_detail(client.clone(), "PROJ-123", generation.clone()).await?, detail);
    assert_eq!(cache.lookup(client, "PROJ-123", generation).await?, detail);
    let requests = server.captured(WARM_DETAIL_REQUEST_COUNT);
    assert!(requests.len() >= WARM_DETAIL_REQUEST_COUNT);
    assert!(requests[0].starts_with("POST /rest/api/3/search/jql HTTP/1.1"));
    assert!(requests[1].starts_with("GET /rest/api/3/issue/PROJ-123?"));
    for (page, request) in requests[2..].iter().enumerate() {
        let offset = page * PARTIAL_COMMENT_PAGE_SIZE;
        let size = (WARM_DETAIL_COMMENT_TOTAL - offset).min(PARTIAL_COMMENT_PAGE_SIZE);
        assert!(request.starts_with(&format!(
            "GET /rest/api/3/issue/PROJ-123/comment?startAt={offset}&maxResults={size} "
        )));
    }
    Ok(())
}

#[tokio::test]
async fn project_short_names_follow_fixture_pages() {
    let first = json!({"values": [{"key": "PROJ"}], "isLast": false});
    let second = json!({"values": [{"key": "NEXT"}], "isLast": true});
    let server = Server::new(vec![reply(200, first), reply(200, second)]);
    let names = server.client().list_project_short_names().await.expect("projects");
    assert_eq!(names.len(), 2);
    assert!(names.contains("PROJ"));
    assert!(names.contains("NEXT"));
    let requests = server.captured(2);
    assert!(requests[0].contains("startAt=0"));
    assert!(requests[1].contains("startAt=1"));
}

#[tokio::test]
async fn account_verification_preserves_authentication_failure() {
    let server = Server::new(vec![reply(401, json!({}))]);
    assert!(matches!(server.client().verify_account().await, Err(Error::Authentication { .. })));
    let requests = server.captured(1);
    assert!(requests[0].starts_with("GET /rest/api/3/myself "));
}

#[tokio::test]
async fn search_second_page_follows_jira_token() {
    let first = json!({"issues": [fixture_issue()], "nextPageToken": "next-page"});
    let mut second_issue = fixture_issue();
    second_issue["key"] = json!("PROJ-124");
    let second = json!({"issues": [second_issue], "isLast": true});
    let server = Server::new(vec![reply(200, first), reply(200, second)]);
    let (issues, more) = server
        .client()
        .search_issues_page("project = PROJ", 1, 1)
        .await
        .expect("second search page");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].issue_id, "PROJ-124");
    assert!(!more);
    let requests = server.captured(2);
    assert!(!requests[0].contains("nextPageToken"));
    assert!(requests[1].contains("\"nextPageToken\":\"next-page\""));
}

#[tokio::test]
async fn sequential_jira_issue_pages_use_one_request_each() {
    let pages = 5;
    let top = providers::jira::JIRA_PAGE_SIZE;
    let mut replies = Vec::new();
    for page in 0..pages {
        let issues: Vec<_> = (1..=top)
            .map(|index| {
                let mut issue = fixture_issue();
                issue["key"] = json!(format!("PROJ-{}", page * top + index));
                issue
            })
            .collect();
        let mut body = json!({"issues":issues});
        if page + 1 < pages {
            body["nextPageToken"] = json!(format!("cursor-{}", page + 1));
        }
        replies.push(reply(200, body));
    }
    let server = Server::new(replies);
    let mut cursor = None;
    let mut ids = std::collections::HashSet::new();
    for page in 0..pages {
        let (issues, next) = server
            .client()
            .search_issues_from_cursor("project = PROJ", top, page * top, cursor)
            .await
            .expect("sequential page");
        ids.extend(issues.into_iter().map(|issue| issue.issue_id));
        cursor = next;
    }
    assert_eq!(ids.len(), (pages * top) as usize);
    assert!(cursor.is_none());
    let requests = server.captured(pages as usize);
    assert!(!requests[0].contains("nextPageToken"));
    for (index, request) in requests.iter().enumerate().skip(1) {
        assert!(request.contains(&format!(r#""nextPageToken":"cursor-{index}""#)));
    }
}

#[tokio::test]
async fn expired_jira_cursor_restarts_search_and_other_queries_never_receive_it() {
    let page = |token: &str| reply(200, json!({"issues":[fixture_issue()],"nextPageToken":token}));
    let last = || reply(200, json!({"issues":[fixture_issue()],"isLast":true}));
    let server = Server::new(vec![
        page("expired"),
        reply(400, json!({})),
        page("replacement"),
        last(),
        page("other"),
        last(),
    ]);
    let client = server.client();
    let query = "project = PROJ";
    let (_, cursor) = client.search_issues_from_cursor(query, 1, 0, None).await.unwrap();
    client.search_issues_from_cursor(query, 1, 1, cursor.clone()).await.unwrap();
    client
        .search_issues_from_cursor("project = PROJ ORDER BY updated", 1, 1, cursor)
        .await
        .unwrap();
    let requests = server.captured(6);
    assert!(requests[1].contains(r#""nextPageToken":"expired""#));
    assert!(!requests[2].contains("nextPageToken"));
    assert!(requests[3].contains(r#""nextPageToken":"replacement""#));
    assert!(!requests[4].contains("nextPageToken"));
    assert!(requests[5].contains(r#""nextPageToken":"other""#));
}

#[tokio::test]
async fn search_cursor_is_never_sent_to_another_jira_connection() {
    let first = Server::new(vec![reply(
        200,
        json!({"issues":[fixture_issue()],"nextPageToken":"first-site-only"}),
    )]);
    let other = Server::new(vec![
        reply(200, json!({"issues":[fixture_issue()],"nextPageToken":"other-site-only"})),
        reply(200, json!({"issues":[fixture_issue()],"isLast":true})),
    ]);
    let query = "project = PROJ";
    let (_, cursor) = first.client().search_issues_from_cursor(query, 1, 0, None).await.unwrap();
    other.client().search_issues_from_cursor(query, 1, 1, cursor).await.unwrap();
    let requests = other.captured(2);
    assert!(!requests[0].contains("nextPageToken"));
    assert!(requests[1].contains(r#""nextPageToken":"other-site-only""#));
}

#[tokio::test]
async fn retryable_read_retries_once_and_write_does_not_retry() {
    let read = Server::new(vec![reply(503, json!({})), reply(200, json!({}))]);
    read.client().verify_account().await.expect("retried read");
    let read_requests = read.captured(2);
    assert!(read_requests.iter().all(|request| request.starts_with("GET /rest/api/3/myself ")));

    let write = Server::new(vec![reply(503, json!({})), reply(504, json!({}))]);
    let client = write.client();
    assert!(matches!(client.transition("PROJ-123", "31").await, Err(Error::Provider { .. })));
    assert!(matches!(client.comment("PROJ-123", "Reviewed").await, Err(Error::Provider { .. })));
    let write_requests = write.captured(2);
    assert!(write_requests[0].starts_with("POST /rest/api/3/issue/PROJ-123/transitions "));
    assert!(write_requests[1].starts_with("POST /rest/api/3/issue/PROJ-123/comment "));
}

#[tokio::test]
async fn jira_writes_distinguish_rejections_from_unconfirmed_responses() {
    let server = Server::new(vec![
        reply(400, json!({"errorMessages":["confidential detail"]})),
        reply(409, json!({})),
        reply(408, json!({})),
        reply(499, json!({})),
        reply(401, json!({})),
        reply(429, json!({})),
    ]);
    let client = server.client();
    let rejected = client.comment("PROJ-123", "Reviewed").await.expect_err("rejected comment");
    assert!(!rejected.to_string().contains("confidential detail"));
    assert!(matches!(rejected, Error::ProviderResponse { status_code: 400, .. }));
    assert!(matches!(
        client.transition("PROJ-123", "31").await,
        Err(Error::ProviderResponse { status_code: 409, .. })
    ));
    assert!(matches!(client.comment("PROJ-123", "Reviewed").await, Err(Error::Provider { .. })));
    assert!(matches!(client.transition("PROJ-123", "31").await, Err(Error::Provider { .. })));
    assert!(matches!(client.transition("PROJ-123", "31").await, Err(Error::Authentication { .. })));
    assert!(matches!(client.comment("PROJ-123", "Reviewed").await, Err(Error::RateLimited { .. })));
    server.captured(6);
}

#[tokio::test]
async fn recorded_transition_comment_and_pr_link_requests() {
    let server = Server::new(vec![
        reply(200, json!({"transitions": [{"id": "31", "name": "Done"}]})),
        reply(204, json!(null)),
        reply(201, json!({"id": "1"})),
        reply(201, json!({"id": "2"})),
    ]);
    let client = server.client();
    let transitions = client.transitions("PROJ-123").await.expect("transitions");
    assert_eq!(transitions.len(), 1);
    assert_eq!(transitions[0].id, "31");
    client.transition("PROJ-123", "31").await.expect("transition");
    client.comment("PROJ-123", "Reviewed").await.expect("comment");
    client
        .remote_pr_link("PROJ-123", "https://github.com/example/repo/pull/1", "Review PR")
        .await
        .expect("PR link");
    let requests = server.captured(4);
    assert!(requests[0].starts_with("GET /rest/api/3/issue/PROJ-123/transitions "));
    assert!(requests[1].starts_with("POST /rest/api/3/issue/PROJ-123/transitions "));
    assert!(requests[1].contains("\"id\":\"31\""));
    assert!(requests[2].starts_with("POST /rest/api/3/issue/PROJ-123/comment "));
    assert!(requests[2].contains("\"text\":\"Reviewed\""));
    assert!(requests[3].starts_with("POST /rest/api/3/issue/PROJ-123/remotelink "));
    assert!(requests[3].contains("https://github.com/example/repo/pull/1"));
    assert!(requests[3].contains("Review PR"));
}

#[tokio::test]
async fn transitions_return_entire_bounded_response() {
    let count = providers::jira::JIRA_FIELD_VALUE_LIMIT + 1;
    let transitions: Vec<Value> = (0..count)
        .map(|index| json!({"id": index.to_string(), "name": format!("State {index}")}))
        .collect();
    assert_eq!(transitions.len(), count);
    let server = Server::new(vec![reply(200, json!({"transitions": transitions}))]);
    let page = server.client().transitions("PROJ-123").await.expect("transitions");
    assert_eq!(page.len(), count);
    let _requests = server.captured(1);
}

#[tokio::test]
async fn forbidden_search_and_comments_preserve_permission_denied() {
    let search = Server::new(vec![reply(403, json!({}))]);
    assert!(matches!(
        search.client().search_issues("project = PROJ", 20).await,
        Err(Error::ProviderPermissionDenied { .. })
    ));
    let _requests = search.captured(1);

    let mut issue = fixture_issue();
    issue["fields"]["comment"]["total"] = json!(2);
    let comments = Server::new(vec![reply(200, issue), reply(403, json!({}))]);
    assert!(matches!(
        comments.client().issue_preview("PROJ-123").await,
        Ok(TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::PermissionDenied,
            ..
        })
    ));
    let _requests = comments.captured(2);
}

#[tokio::test]
async fn unauthorized_comments_require_sign_in() {
    let mut issue = fixture_issue();
    issue["fields"]["comment"]["total"] = json!(2);
    let comments = Server::new(vec![reply(200, issue), reply(401, json!({}))]);
    assert!(matches!(
        comments.client().issue_preview("PROJ-123").await,
        Ok(TrackerIssueOutcome::SignInRequired { .. })
    ));
    let requests = comments.captured(2);
    assert!(requests[1].starts_with("GET /rest/api/3/issue/PROJ-123/comment?"));
}

#[tokio::test]
async fn forbidden_project_and_write_requests_are_permission_denied() {
    let server = Server::new(vec![
        reply(403, json!({})),
        reply(403, json!({})),
        reply(403, json!({})),
        reply(403, json!({})),
        reply(403, json!({})),
    ]);
    let client = server.client();
    assert!(matches!(
        client.list_project_short_names().await,
        Err(Error::ProviderPermissionDenied { .. })
    ));
    assert!(matches!(
        client.transitions("PROJ-123").await,
        Err(Error::ProviderPermissionDenied { .. })
    ));
    assert!(matches!(
        client.transition("PROJ-123", "31").await,
        Err(Error::ProviderPermissionDenied { .. })
    ));
    assert!(matches!(
        client.comment("PROJ-123", "Reviewed").await,
        Err(Error::ProviderPermissionDenied { .. })
    ));
    assert!(matches!(
        client
            .remote_pr_link("PROJ-123", "https://github.com/example/repo/pull/1", "Review PR")
            .await,
        Err(Error::ProviderPermissionDenied { .. })
    ));
    let requests = server.captured(5);
    assert!(requests[0].starts_with("GET /rest/api/3/project/search?"));
    assert!(requests[1].starts_with("GET /rest/api/3/issue/PROJ-123/transitions "));
    assert!(requests[2].starts_with("POST /rest/api/3/issue/PROJ-123/transitions "));
    assert!(requests[3].starts_with("POST /rest/api/3/issue/PROJ-123/comment "));
    assert!(requests[4].starts_with("POST /rest/api/3/issue/PROJ-123/remotelink "));
}

#[test]
fn cloud_v3_search_rejects_mismatched_issue_identity() {
    let value: Value =
        serde_json::from_str(include_str!("fixtures/jira/cloud_v3_search.json")).expect("fixture");
    let issues = parse_search_results(&connection(), &value, 20).expect("search");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].issue_id, "PROJ-123");
    let mut changed = value;
    changed["issues"][0]["fields"]["project"]["key"] = json!("OTHER");
    assert!(parse_search_results(&connection(), &changed, 20).is_err());
}

#[test]
fn adf_keeps_labels_without_activating_invalid_or_non_https_targets() {
    for href in [
        json!("javascript:alert(1)"),
        json!("mailto:a@example.com"),
        json!("http://example.org"),
        json!("/relative"),
        json!("https://["),
        Value::Null,
    ] {
        let doc = json!({"type": "doc", "version": 1, "content": [
            {"type": "paragraph", "content": [
                {"type": "text", "text": "[click]", "marks": [{"type":"strong"}, {"type": "link", "attrs": {"href": href}}]},
                {"type": "text", "text": "safe", "marks": [{"type":"link","attrs":{"href":"https://example.org/"}}]}
            ]}
        ]});
        assert_eq!(
            adf_to_markdown(&doc).expect("markdown"),
            r"**\[click\]**[safe](https://example.org/)"
        );
    }
}

#[test]
fn search_keeps_issues_with_broken_links_in_descriptions_and_comments() {
    let mut value: Value =
        serde_json::from_str(include_str!("fixtures/jira/cloud_v3_search.json")).expect("fixture");
    let doc = json!({"type":"doc","version":1,"content":[{"type":"paragraph","content":[
        {"type":"text","text":"reference","marks":[{"type":"link"}]}
    ]}]});
    let fields = &mut value["issues"][0]["fields"];
    fields["description"] = doc.clone();
    fields["comment"] =
        json!({"total":1,"comments":[{"created":"2025-01-02T03:04:05.000+0000","body":doc}]});
    let issues = parse_search_results(&connection(), &value, 20).expect("search");
    let details = issues[0].details.as_ref().expect("issue details");
    assert_eq!(details.description.as_deref(), Some("reference"));
    assert_eq!(details.comments.as_ref().expect("comments")[0].body, "reference");
}

#[test]
fn adf_link_parentheses_cannot_break_markdown_target() {
    let value = json!({"type": "doc", "version": 1, "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "link",
            "marks": [{"type": "link", "attrs": {"href": "https://example.com/path(unsafe)"}}]}]}
    ]});
    assert_eq!(
        adf_to_markdown(&value).expect("markdown"),
        "[link](https://example.com/path%28unsafe%29)"
    );
}

#[test]
fn adf_literal_markdown_stays_literal_beside_marked_text() {
    let value = json!({"type": "doc", "version": 1, "content": [{"type": "paragraph", "content": [
        {"type": "text", "text": "*literal* [link](https://example.com) `code`"},
        {"type": "text", "text": " bold *literal*", "marks": [{"type": "strong"}]}
    ]}]});
    assert_eq!(
        adf_to_markdown(&value).expect("markdown"),
        "\\*literal\\* \\[link\\]\\(https\\:\\/\\/example\\.com\\) \\`code\\`** bold \\*literal\\***"
    );
}

#[test]
fn adf_list_items_keep_markers_on_paragraph_lines() {
    let value: Value = serde_json::from_str(include_str!("fixtures/jira/cloud_v3_adf_list.json"))
        .expect("list fixture");
    assert_eq!(adf_to_markdown(&value).expect("markdown"), "Before\n- First\n- Second\nAfter");
}

#[test]
fn adf_ordered_list_keeps_start_and_sequence() {
    let value: Value =
        serde_json::from_str(include_str!("fixtures/jira/cloud_v3_adf_ordered_list.json"))
            .expect("ordered list fixture");
    assert_eq!(adf_to_markdown(&value).expect("markdown"), "Before\n3. First\n4. Second\nAfter");
}

#[test]
fn adf_nested_lists_indent_from_their_parent_markers() {
    let value: Value =
        serde_json::from_str(include_str!("fixtures/jira/cloud_v3_adf_nested_list.json"))
            .expect("nested list fixture");
    assert_eq!(
        adf_to_markdown(&value).expect("markdown"),
        "- Parent\n  3. Child\n     - Grandchild\n  4. Sibling child\n- Other"
    );
}

#[test]
fn jira_credentials_require_a_valid_email() {
    let token = ApiToken::new("fixture-token").expect("token");
    assert!(JiraCredential::new("fixture@example.com", token).is_ok());
    let token = ApiToken::new("fixture-token").expect("token");
    assert!(JiraCredential::new("bad\nemail@example.com", token).is_err());
}

#[test]
fn jira_credential_save_load_delete_is_scoped_and_hides_tokens() {
    let backend = MemoryJiraCredentials::default();
    let first = ValidatedTrackerConnection::new(&connection()).expect("first connection");
    let second = ValidatedTrackerConnection::new(&TrackerConnection {
        connection_id: "jira-cloud-other".to_owned(),
        ..connection()
    })
    .expect("second connection");
    assert!(load_credential(&backend, &first).expect("missing credential").is_none());
    let credential =
        JiraCredential::new("fixture@example.com", ApiToken::new(TEST_TOKEN).expect("token"))
            .expect("Jira credential");
    save_credential(&backend, &first, &credential).expect("save credential");
    assert!(load_credential(&backend, &second).expect("isolated credential").is_none());
    let loaded =
        load_credential(&backend, &first).expect("load credential").expect("saved credential");
    save_credential(&backend, &second, &loaded).expect("save loaded credential");
    let records = backend.records.lock().expect("credential records");
    assert_eq!(records.len(), 2);
    let values = records.values().collect::<Vec<_>>();
    assert_eq!(values[0], values[1]);
    let first_key = records
        .keys()
        .find(|(_, account)| account == &first.credential_account())
        .expect("first key")
        .clone();
    drop(records);
    delete_credential(&backend, &first).expect("delete credential");
    assert!(load_credential(&backend, &first).expect("deleted credential").is_none());
    assert!(load_credential(&backend, &second).expect("other credential").is_some());
    let invalid = format!("bad-email\n{TEST_TOKEN}");
    backend.records.lock().expect("credential records").insert(first_key, invalid.into_bytes());
    let error = match load_credential(&backend, &first) {
        Err(error) => error,
        Ok(_) => panic!("invalid credential loaded"),
    };
    assert!(!format!("{error}").contains(TEST_TOKEN));
    assert!(!format!("{error:?}").contains(TEST_TOKEN));
}

#[test]
fn jira_scope_uses_the_shared_rate_limit_ledger() {
    let ledger = RateLimitLedger::new().expect("ledger");
    let now = Timestamp::from_epoch_seconds(1_791_876_600).expect("clock");
    let connection = ValidatedTrackerConnection::new(&connection()).expect("connection");
    let key = format!("{JIRA_RATE_LIMIT_SCOPE}:{}", connection.credential_account());
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, "30".parse().expect("header"));
    ledger.observe_key(&key, StatusCode::TOO_MANY_REQUESTS, &headers, &now).expect("observation");
    assert!(matches!(
        ledger.verdict_key(&key, &now).expect("verdict").status,
        RateLimitStatus::Limited { .. }
    ));
    assert_eq!(
        ledger.verdict_key(&connection.credential_account(), &now).expect("other scope").status,
        RateLimitStatus::Available { remaining: None }
    );
}

#[tokio::test]
async fn triage_preserves_jql_order_and_fetches_only_changed_members() {
    let first = fixture_issue();
    let mut second = first.clone();
    second["key"] = json!("PROJ-124");
    let mut third = first.clone();
    third["key"] = json!("PROJ-125");
    let mut updated = second.clone();
    updated["fields"]["summary"] = json!("Changed");
    updated["fields"]["updated"] = json!("2026-10-14T09:30:00.000+0200");
    let index =
        |row: &Value| json!({"key": row["key"], "fields": {"updated": row["fields"]["updated"]}});
    let server = Server::new(vec![
        reply(200, json!({"issues": [index(&first),index(&second),index(&third)]})),
        reply(200, json!({"issues": [third,second,first]})),
        reply(200, json!({"issues": [index(&updated)], "nextPageToken":"continue"})),
        reply(200, json!({"issues": [index(&first)], "isLast":true})),
        reply(200, json!({"issues": [updated]})),
        reply(200, json!({"issues": [index(&updated),index(&first)]})),
    ]);
    let client = server.client();
    let jql = "project = PROJ ORDER BY updated DESC";
    let initial = triage_sync(&client, jql, &[]).await.expect("initial");
    assert_eq!(initial.len(), 3);
    assert_eq!(initial[0].issue_id, "PROJ-123");
    let delta = triage_sync(&client, jql, &initial).await.expect("delta");
    assert_eq!(delta.len(), 2);
    assert_eq!(delta[0].issue_id, "PROJ-124");
    assert_eq!(delta[0].summary, "Changed");
    assert_eq!(delta[1], initial[0]);
    assert_eq!(triage_sync(&client, jql, &delta).await.expect("unchanged"), delta);
    let requests = server.captured(6);
    assert!(requests.iter().all(|request| request.starts_with("POST /rest/api/3/search/jql ")));
    assert!(requests[3].contains(r#""nextPageToken":"continue""#));
    assert!(requests[4].contains("key in (PROJ-124)"));
}

#[tokio::test]
async fn triage_rejects_malicious_keys_before_requesting_details() {
    let server = Server::new(vec![reply(
        200,
        json!({"issues": [
            {"key":"PROJ-123) OR status = Open", "fields":{"updated":"2026-10-14T09:30:00.000+0200"}}
        ]}),
    )]);
    assert!(triage_sync(&server.client(), "project = PROJ", &[]).await.is_err());
    server.captured(1);
}

#[tokio::test]
async fn triage_writes_use_validated_keys_and_explicit_account_ids() {
    let server = Server::new(vec![
        reply(204, Value::Null),
        reply(200, json!({"accountId": "my-id"})),
        reply(204, Value::Null),
        reply(204, Value::Null),
        reply(204, Value::Null),
    ]);
    let client = server.client();
    assert!(client.set_assignee("../myself", "me").await.is_err());
    client.set_priority("PROJ-123", "High").await.expect("priority");
    client.set_assignee("PROJ-123", "me").await.expect("self");
    client.set_assignee("PROJ-123", "agent").await.expect("other");
    client.set_assignee("PROJ-123", "").await.expect("unassigned");
    let requests = server.captured(5);
    assert!(requests[0].starts_with("PUT /rest/api/3/issue/PROJ-123 "));
    assert!(requests[0].ends_with(r#"{"fields":{"priority":{"name":"High"}}}"#));
    assert!(requests[1].starts_with("GET /rest/api/3/myself "));
    assert!(requests[2].starts_with("PUT /rest/api/3/issue/PROJ-123/assignee "));
    assert!(requests[2].ends_with(r#"{"accountId":"my-id"}"#));
    assert!(requests[3].ends_with(r#"{"accountId":"agent"}"#));
    assert!(requests[4].ends_with(r#"{"accountId":null}"#));
}

#[tokio::test]
async fn triage_sync_batches_a_hundred_issues_and_skips_unchanged_details() {
    let issues: Vec<_> = (1..=100)
        .map(|number| {
            let mut issue = fixture_issue();
            issue["key"] = json!(format!("PROJ-{number}"));
            issue
        })
        .collect();
    let index: Vec<_> = issues
        .iter()
        .map(
            |issue| json!({"key": issue["key"], "fields": {"updated": issue["fields"]["updated"]}}),
        )
        .collect();
    let pages = || {
        [
            reply(200, json!({"issues": &index[..50], "nextPageToken": "more"})),
            reply(200, json!({"issues": &index[50..], "isLast": true})),
        ]
    };
    let mut replies = Vec::from(pages());
    replies.extend(
        issues
            .chunks(providers::issue_tracker::PREVIEW_BATCH_CAPACITY)
            .map(|batch| reply(200, json!({"issues": batch}))),
    );
    replies.extend(pages());
    let server = Server::new(replies);
    let client = server.client();
    let initial = triage_sync(&client, "project = PROJ", &[]).await.expect("initial");
    assert_eq!(initial.len(), 100);
    let refreshed = triage_sync(&client, "project = PROJ", &initial).await.expect("refresh");
    assert_eq!(refreshed, initial);
    let requests = server.captured(11);
    assert!(requests.iter().all(|request| request.starts_with("POST /rest/api/3/search/jql ")));
}

#[tokio::test]
async fn jira_attachment_content_is_authenticated_bounded_and_never_redirects() {
    let binary =
        |status| Reply { status, content_type: "application/octet-stream", body: vec![0, 255, 4] };
    let server = Server::new(vec![binary(200), binary(200), binary(303), binary(403)]);
    let client = server.client();
    assert!(client.attachment_content("../other", 3).await.is_err());
    assert!(client.attachment_content("321?redirect=true", 3).await.is_err());
    assert_eq!(client.attachment_content("321", 3).await.expect("content"), [0, 255, 4]);
    assert!(client.attachment_content("321", 2).await.is_err());
    assert!(client.attachment_content("321", 3).await.is_err());
    assert!(matches!(
        client.attachment_content("321", 3).await,
        Err(Error::ProviderPermissionDenied { .. })
    ));
    for request in server.captured(4) {
        assert!(request.starts_with("GET /rest/api/3/attachment/content/321?redirect=false "));
        assert!(request.to_ascii_lowercase().contains("authorization: basic "));
    }
}

#[tokio::test]
async fn triage_upgrades_cached_issues_with_site_points_media_and_local_png() {
    let mut issue = fixture_issue();
    let previous = parse_issue_preview(&connection(), "PROJ-123", &issue).expect("old preview");
    let mut png = std::io::Cursor::new(Vec::new());
    let mut screenshot = image::RgbaImage::new(2, 1);
    screenshot.put_pixel(0, 0, image::Rgba([22, 33, 49, 255]));
    screenshot.put_pixel(1, 0, image::Rgba([115, 170, 235, 255]));
    image::DynamicImage::ImageRgba8(screenshot.clone())
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("encode screenshot");
    let bytes = png.into_inner();
    issue["fields"]["customfield_28041"] = json!(2.5);
    issue["fields"]["parent"] = json!({"key":"PROJ-9","fields":{"summary":"Rollout"}});
    issue["fields"]["components"] = json!([{"name":"Cloud"},{"name":"Backend"}]);
    issue["fields"]["fixVersions"] = json!([{"name":"2.1"}]);
    issue["fields"]["customfield_28042"] = json!([{"name":"Sprint 42"}]);
    issue["fields"]["customfield_39084"] = json!({"value":"Yes"});
    issue["fields"]["timetracking"] = json!({
        "originalEstimate":"3h","timeSpent":"1h","remainingEstimate":"2h"
    });
    issue["fields"]["attachment"] = json!([
        {"id":"321","filename":"screen.png","mimeType":"image/png","size":bytes.len(),
         "thumbnail":"https://untrusted.invalid/thumbnail","content":"https://untrusted.invalid/content"},
        {"id":"322","filename":"trace.txt","mimeType":"text/plain","size":70},
        {"id":"323","filename":"binary.png","mimeType":"image/png","size":bytes.len()}
    ]);
    issue["fields"]["comment"]["comments"][0]["body"]["content"]
        .as_array_mut()
        .expect("ADF content")
        .push(json!({
            "type":"mediaSingle","content":[{"type":"media","attrs":{"alt":"screenshot"}}]
        }));
    let index =
        json!({"issues":[{"key":"PROJ-123","fields":{"updated":issue["fields"]["updated"]}}]});
    let server = Server::new(vec![
        reply(200, index.clone()),
        reply(
            200,
            json!({"names":{
            "customfield_28041":"Story point estimate",
            "customfield_28042":"Sprint",
            "customfield_39084":"PDM feedback required?"
        },"issues":[issue]}),
        ),
        Reply { status: 200, content_type: "image/png", body: bytes.clone() },
        Reply { status: 200, content_type: "application/octet-stream", body: bytes },
        reply(200, index),
    ]);
    let client = server.client();
    let jql = "project = PROJ";
    let rows = triage_sync(&client, jql, &[previous]).await.expect("upgrade");
    assert_eq!(rows.len(), 1);
    let details = rows[0].details.as_ref().expect("details");
    let comments = details.comments.as_ref().expect("comments");
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].body, "Reviewed\nscreenshot");
    let jira = details.jira.as_ref().expect("Jira fields");
    assert_eq!(jira.story_points.as_deref(), Some("2.5"));
    let fields: Vec<_> =
        jira.more_fields.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
    assert_eq!(
        fields,
        [
            ("Parent", "PROJ-9 · Rollout"),
            ("Components", "Cloud, Backend"),
            ("Fix versions", "2.1"),
            ("Sprint", "Sprint 42"),
            ("Original estimate", "3h"),
            ("Time tracking", "1h logged · 2h remaining"),
            ("PDM Feedback required?", "Yes"),
        ]
    );
    assert_eq!(jira.attachments.len(), 3);
    assert_eq!(jira.attachments[2].thumbnail_png, jira.attachments[0].thumbnail_png);
    assert_eq!(jira.attachments[0].filename, "screen.png");
    let png = jira.attachments[0].thumbnail_png.as_ref().expect("thumbnail");
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png).expect("PNG");
    assert_eq!(image.to_rgba8(), screenshot);
    let cached: Vec<shared_types::TrackerIssuePreview> =
        serde_json::from_slice(&serde_json::to_vec(&rows).unwrap()).unwrap();
    assert_eq!(cached, rows);
    assert_eq!(
        providers::jira::attachment_url(&connection(), &jira.attachments[0].id).unwrap(),
        "https://fixture.atlassian.net/rest/api/3/attachment/content/321"
    );
    assert!(providers::jira::attachment_url(&connection(), "../other").is_err());
    assert_eq!(jira.attachments[1].size, 70);
    assert!(jira.attachments[1].thumbnail_png.is_none());
    assert_eq!(triage_sync(&client, jql, &rows).await.expect("cached"), rows);
    let requests = server.captured(5);
    assert!(requests[3].starts_with("GET /rest/api/3/attachment/thumbnail/323?redirect=false&"));
    assert!(requests[1].contains(r#""expand":"names""#));
    assert!(requests[2].starts_with("GET /rest/api/3/attachment/thumbnail/321?redirect=false&"));
    assert!(requests[2].to_ascii_lowercase().contains("authorization: basic "));
}

#[tokio::test]
async fn triage_keeps_attachment_metadata_when_thumbnail_is_invalid() {
    let mut issue = fixture_issue();
    issue["fields"]["attachment"] = json!([
        {"id":"412","filename":"broken.png","size":4,"mimeType":"image/png"}
    ]);
    issue["fields"]["customfield_181"] = json!(8);
    let server = Server::new(vec![
        reply(
            200,
            json!({"issues":[{"key":"PROJ-123","fields":{"updated":issue["fields"]["updated"]}}]}),
        ),
        reply(200, json!({"names":{"customfield_181":"Story Points"},"issues":[issue]})),
        Reply { status: 200, content_type: "image/png", body: vec![0; 4] },
    ]);
    let rows = triage_sync(&server.client(), "project = PROJ", &[]).await.expect("sync");
    assert_eq!(rows.len(), 1);
    let details = rows[0].details.as_ref().expect("details");
    assert!(details.partial);
    let jira = details.jira.as_ref().expect("Jira fields");
    assert_eq!(jira.story_points.as_deref(), Some("8"));
    assert_eq!(jira.attachments.len(), 1);
    assert_eq!(jira.attachments[0].filename, "broken.png");
    assert!(jira.attachments[0].thumbnail_png.is_none());
    server.captured(3);
}

#[tokio::test]
async fn triage_window_expands_past_a_thousand_and_reuses_cached_details() {
    let mut issue = fixture_issue();
    let mut cached = parse_issue_preview(&connection(), "PROJ-123", &issue).expect("preview");
    cached.details.as_mut().expect("details").jira = Some(shared_types::JiraDetails {
        rendering_version: shared_types::JiraDetails::CURRENT_RENDERING,
        story_points: None,
        attachments: Vec::new(),
        more_fields: Vec::new(),
    });
    let previous: Vec<_> = (1..=1_000)
        .map(|number| {
            let mut row = cached.clone();
            row.issue_id = format!("PROJ-{number}");
            row
        })
        .collect();
    issue["key"] = json!("PROJ-1001");
    let index: Vec<_> = (1..=1_001)
        .map(|number| {
            json!({
                "key":format!("PROJ-{number}"),"fields":{"updated":issue["fields"]["updated"]}
            })
        })
        .collect();
    let page = |rows: &[Value], token: usize| {
        reply(
            200,
            json!({
                "issues":rows, "isLast":false, "nextPageToken":format!("continue-{token}")
            }),
        )
    };
    let mut replies = vec![page(&index[..7], 0)];
    replies.extend(index[7..1_000].chunks(50).enumerate().map(|(i, rows)| page(rows, i + 1)));
    let first_pages = replies.len();
    replies.extend(index[..1_000].chunks(50).enumerate().map(|(i, rows)| page(rows, i)));
    replies.push(reply(200, json!({"issues":&index[1_000..],"isLast":true})));
    replies.push(reply(200, json!({"issues":[issue],"isLast":true})));
    let expected_requests = replies.len();
    let server = Server::new(replies);
    let client = server.client();
    let jql = "project = PROJ ORDER BY key ASC";
    let (first, more) = client.triage_window(jql, &previous, 1_000).await.expect("first window");
    assert!(more);
    assert_eq!(first, previous);
    let requests = server.captured(first_pages);
    assert!(requests[first_pages - 1].contains(r#""maxResults":43"#));
    let (expanded, more) = client.triage_window(jql, &first, 1_001).await.expect("expanded window");
    assert!(!more);
    assert_eq!(expanded.len(), 1_001);
    assert_eq!(&expanded[..1_000], first.as_slice());
    assert_eq!(expanded[1_000].issue_id, "PROJ-1001");
    let requests = server.captured(expected_requests);
    assert!(requests[expected_requests - 2].contains(r#""maxResults":1,"#));
    assert!(requests.last().expect("detail batch").contains("key in (PROJ-1001)"));
}

#[tokio::test]
async fn triage_window_rejects_an_unexpected_continuation_for_a_complete_detail_batch() {
    let issue = fixture_issue();
    let server = Server::new(vec![
        reply(
            200,
            json!({"issues":[{"key":"PROJ-123","fields":{"updated":issue["fields"]["updated"]}}]}),
        ),
        reply(200, json!({"issues":[issue],"nextPageToken":"extra"})),
    ]);
    assert!(server.client().triage_window("project = PROJ", &[], 50).await.is_err());
    server.captured(2);
}

#[test]
fn adf_code_keeps_literal_markdown_indentation_and_safe_fences() {
    let code = json!({"type":"codeBlock","attrs":{"language":"YML"},"content":[
        {"type":"text","text":"config:\n  name: *demo*\n``"},
        {"type":"text","text":"`\n[link](https://example.org)"}]});
    let doc = json!({"type":"doc","content":[
        {"type":"paragraph","content":[{"type":"text","text":"Before"}]},
        code,
        {"type":"paragraph","content":[{"type":"text","text":"After"}]}]});
    assert_eq!(
        adf_to_markdown(&doc).unwrap(),
        "Before\n````yaml\nconfig:\n  name: *demo*\n```\n[link](https://example.org)\n````\nAfter"
    );
    let nested = json!({"type":"doc","content":[{"type":"bulletList","content":[{"type":"listItem","content":[
        {"type":"paragraph","content":[{"type":"text","text":"Example"}]},
        {"type":"codeBlock","attrs":{"language":"sh\n```"},"content":[{"type":"text","text":"a\n  b"}]}]}]}]});
    assert_eq!(adf_to_markdown(&nested).unwrap(), "- Example\n  ```\n  a\n    b\n  ```");
}

#[tokio::test]
async fn jira_sync_upgrades_old_code_in_descriptions_and_comments_once() {
    let mut row = fixture_issue();
    let mut cached = parse_issue_preview(&connection(), "PROJ-123", &row).unwrap();
    cached.details.as_mut().unwrap().jira =
        Some(serde_json::from_value(json!({"attachments":[],"storyPoints":null})).unwrap());
    let doc = json!({"type":"doc","content":[{"type":"codeBlock","attrs":{"language":"python"},"content":[{"type":"text","text":"def test():\n    return 42"}]}]});
    row["fields"]["description"] = doc.clone();
    row["fields"]["comment"]["comments"][0]["body"] = doc;
    let index =
        json!({"issues":[{"key":"PROJ-123","fields":{"updated":row["fields"]["updated"]}}]});
    let server = Server::new(vec![
        reply(200, index.clone()),
        reply(200, json!({"issues":[row]})),
        reply(200, index),
    ]);
    let client = server.client();
    let jql = "project = PROJ";
    let rows = triage_sync(&client, jql, &[cached]).await.unwrap();
    let details = rows[0].details.as_ref().unwrap();
    let expected = "```python\ndef test():\n    return 42\n```";
    assert_eq!(details.description.as_deref(), Some(expected));
    assert_eq!(details.comments.as_ref().unwrap()[0].body, expected);
    assert_eq!(triage_sync(&client, jql, &rows).await.unwrap(), rows);
    assert_eq!(server.captured(3).len(), 3);
}
