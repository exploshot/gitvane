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
use providers::issue_tracker::ValidatedTrackerConnection;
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
    TrackerConnection, TrackerIssueOutcome, TrackerSource, TrackerStateCategory,
    TrackerUnavailableReason,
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
    body: Value,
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
                let body = serde_json::to_vec(&reply.body).expect("response JSON");
                let response = format!(
                    "HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.status,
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
    Reply { status, body }
}

fn fixture_issue() -> Value {
    serde_json::from_str(include_str!("fixtures/jira/cloud_v3_issue.json")).expect("fixture")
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
    assert_eq!(details.custom_fields.expect("fields")[0].values, vec!["Review ready"]);
    assert_eq!(details.linked_issues.expect("relations")[0].id, "PROJ-124");
}

#[tokio::test]
async fn issue_preview_retains_bounded_comments_when_total_exceeds_cap() {
    let mut issue = fixture_issue();
    issue["fields"].as_object_mut().expect("issue fields").remove("customfield_10001");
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
fn valid_custom_field_shapes_keep_issue_preview_available() {
    let fields = [
        (json!(true), vec!["true"]),
        (json!(42), vec!["42"]),
        (json!({"value": 42}), vec!["42"]),
        (json!([{"id": "100"}]), vec!["{\"id\":\"100\"}"]),
        (
            json!(["Ready", null, {"name": "Review"}, {"id": "100"}]),
            vec!["Ready", "null", "Review", "{\"id\":\"100\"}"],
        ),
    ];
    assert_eq!(fields.len(), 5);
    for (value, expected) in fields {
        let mut issue = fixture_issue();
        issue["fields"]["customfield_10001"] = value;
        let preview = parse_issue_preview(&connection(), "PROJ-123", &issue).expect("issue");
        assert_eq!(preview.issue_id, "PROJ-123");
        let custom_fields = preview.details.expect("details").custom_fields.expect("fields");
        assert_eq!(custom_fields.len(), 1);
        assert_eq!(custom_fields[0].values, expected);
    }
}

#[test]
fn cloud_v3_custom_field_shapes_preserve_every_value() {
    let custom_fields: Value =
        serde_json::from_str(include_str!("fixtures/jira/cloud_v3_custom_fields.json"))
            .expect("custom fields fixture");
    let rows = custom_fields.as_object().expect("custom fields object");
    assert_eq!(rows.len(), 10);
    let mut issue = fixture_issue();
    for (name, value) in rows {
        issue["fields"][name] = value.clone();
    }
    let preview = parse_issue_preview(&connection(), "PROJ-123", &issue).expect("issue");
    let values = preview.details.expect("details").custom_fields.expect("custom fields");
    assert_eq!(values.len(), 10);
    let field = |name: &str| {
        values.iter().find(|field| field.name == name).expect("fixture field").values.clone()
    };
    assert_eq!(field("customfield_10001"), vec!["Ready \\*literal\\* ** now**"]);
    assert_eq!(field("customfield_10002"), vec!["Ready"]);
    assert_eq!(field("customfield_10003"), vec!["42"]);
    assert_eq!(field("customfield_10004"), vec!["Approved"]);
    assert_eq!(field("customfield_10005"), vec!["First", "Reviewer", "null"]);
    assert_eq!(field("customfield_10006"), vec!["{\"accountId\":\"account-1\"}"]);
    assert_eq!(field("customfield_10007"), vec!["null"]);
    assert_eq!(field("customfield_10008"), vec!["[]"]);
    assert_eq!(field("customfield_10009"), vec!["\"\""]);
    assert_eq!(field("customfield_10010"), vec!["[empty document]"]);
}

#[test]
fn oversized_custom_field_array_keeps_issue_and_reports_partial() {
    let mut issue = fixture_issue();
    issue["fields"]["customfield_10001"] = json!(vec!["Ready"; wire_list_limit_plus_one()]);
    let preview = parse_issue_preview(&connection(), "PROJ-123", &issue).expect("issue");
    let details = preview.details.expect("details");
    assert!(details.partial);
    let fields = details.custom_fields.expect("custom fields");
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].values.len(), wire_list_limit_plus_one() - 1);
}

#[test]
fn oversized_custom_field_string_keeps_issue_and_reports_partial() {
    let fields: Value =
        serde_json::from_str(include_str!("fixtures/jira/cloud_v3_oversized_custom_field.json"))
            .expect("oversized custom field fixture");
    let mut issue = fixture_issue();
    issue["fields"]["customfield_10001"] = fields["customfield_10001"].clone();
    let preview = parse_issue_preview(&connection(), "PROJ-123", &issue).expect("issue");
    assert_eq!(preview.summary, "Ship the Jira adapter");
    let details = preview.details.expect("details");
    assert!(details.partial);
    let values = &details.custom_fields.expect("custom fields")[0].values;
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].len(), providers::jira::JIRA_CUSTOM_FIELD_TEXT_LIMIT - 1);
    assert_eq!(values[0], "a".repeat(providers::jira::JIRA_CUSTOM_FIELD_TEXT_LIMIT - 1));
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

fn wire_list_limit_plus_one() -> usize {
    providers::jira::JIRA_FIELD_VALUE_LIMIT + 1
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
async fn recorded_preview_request_resolves_custom_field_name() {
    let server = Server::new(vec![
        reply(200, fixture_issue()),
        reply(200, json!([{"id": "customfield_10001", "name": "Review gate"}])),
    ]);
    let result = server.client().issue_preview("PROJ-123").await.expect("preview");
    let TrackerIssueOutcome::Found { issue } = result else { panic!("issue unavailable") };
    assert_eq!(issue.summary, "Ship the Jira adapter");
    let fields = issue.details.expect("details").custom_fields.expect("custom fields");
    assert_eq!(fields[0].name, "Review gate");
    let requests = server.captured(2);
    assert!(requests[0].starts_with("GET /rest/api/3/issue/PROJ-123?fields="));
    let target = requests[0].split_whitespace().nth(1).expect("request target");
    let url =
        reqwest::Url::parse(&format!("https://{JIRA_HOST}{target}")).expect("preview request URL");
    assert_eq!(
        url.query_pairs()
            .find(|(key, _)| key == "fields")
            .map(|(_, value)| value.into_owned())
            .as_deref(),
        Some("*all")
    );
    assert!(requests[1].starts_with("GET /rest/api/3/field HTTP/1.1"));
}

#[tokio::test]
async fn field_definition_cap_marks_issue_partial() {
    let field_count = providers::jira::JIRA_FIELD_DEFINITION_LIMIT + 1;
    let fields: Vec<Value> = (0..field_count)
        .map(
            |index| json!({"id": format!("customfield_{index}"), "name": format!("Field {index}")}),
        )
        .collect();
    assert_eq!(fields.len(), field_count);
    let server = Server::new(vec![reply(200, fixture_issue()), reply(200, json!(fields))]);
    let outcome = server.client().issue_preview("PROJ-123").await.expect("preview");
    let TrackerIssueOutcome::Found { issue } = outcome else { panic!("issue unavailable") };
    assert!(issue.details.expect("details").partial);
    let _requests = server.captured(2);
}

#[tokio::test]
async fn retryable_read_retries_once_and_write_does_not_retry() {
    let read = Server::new(vec![reply(503, json!({})), reply(200, json!({}))]);
    read.client().verify_account().await.expect("retried read");
    let read_requests = read.captured(2);
    assert!(read_requests.iter().all(|request| request.starts_with("GET /rest/api/3/myself ")));

    let write = Server::new(vec![reply(503, json!({}))]);
    assert!(write.client().transition("PROJ-123", "31").await.is_err());
    let write_requests = write.captured(1);
    assert!(write_requests[0].starts_with("POST /rest/api/3/issue/PROJ-123/transitions "));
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
async fn forbidden_search_comments_and_fields_preserve_permission_denied() {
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

    let fields = Server::new(vec![reply(200, fixture_issue()), reply(403, json!({}))]);
    assert!(matches!(
        fields.client().issue_preview("PROJ-123").await,
        Ok(TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::PermissionDenied,
            ..
        })
    ));
    let _requests = fields.captured(2);
}

#[tokio::test]
async fn unauthorized_comments_and_fields_require_sign_in() {
    let mut issue = fixture_issue();
    issue["fields"]["comment"]["total"] = json!(2);
    let comments = Server::new(vec![reply(200, issue), reply(401, json!({}))]);
    assert!(matches!(
        comments.client().issue_preview("PROJ-123").await,
        Ok(TrackerIssueOutcome::SignInRequired { .. })
    ));
    let requests = comments.captured(2);
    assert!(requests[1].starts_with("GET /rest/api/3/issue/PROJ-123/comment?"));

    let fields = Server::new(vec![reply(200, fixture_issue()), reply(401, json!({}))]);
    assert!(matches!(
        fields.client().issue_preview("PROJ-123").await,
        Ok(TrackerIssueOutcome::SignInRequired { .. })
    ));
    let requests = fields.captured(2);
    assert!(requests[1].starts_with("GET /rest/api/3/field HTTP/1.1"));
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
fn adf_rejects_non_https_links() {
    let unsafe_link = json!({"type": "doc", "version": 1, "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "click",
            "marks": [{"type": "link", "attrs": {"href": "javascript:alert(1)"}}]}]}
    ]});
    assert!(adf_to_markdown(&unsafe_link).is_err());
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
