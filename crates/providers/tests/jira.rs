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
use providers::issue_tracker::ValidatedTrackerConnection;
use providers::jira::{
    JiraClient, JiraCredential, JiraCredentialBackend, adf_text, adf_to_markdown,
    delete_credential, load_credential, parse_issue_preview, parse_search_results, save_credential,
};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::{TrackerConnection, TrackerIssuePreview, TrackerSource, TrackerStateCategory};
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
const TEST_TOKEN: &str = "fixture-token";
const TEST_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_REQUEST_HEADER_BYTES: usize = 16_384;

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
    assert_eq!(preview.linked_issues.len(), 3);
    assert_eq!(preview.linked_issues[0].issue_id, "PROJ-124");
    assert_eq!(preview.linked_issues[0].link_type, "blocks");
    let subtasks: Vec<_> = preview
        .linked_issues
        .iter()
        .filter(|link| link.link_type == "parent for")
        .map(|link| link.issue_id.as_str())
        .collect();
    assert_eq!(subtasks, ["PROJ-125", "PROJ-126"]);
    let progress = preview.subtask_progress.expect("subtask progress");
    assert_eq!((progress.resolved, progress.total), (1, 2));
    let details = preview.details.expect("details");
    assert_eq!(details.description.as_deref(), Some("Implement **Cloud** issue support\\."));
    assert_eq!(details.comments.expect("comments")[0].body, "Reviewed");
    assert_eq!(details.linked_issues, None);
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
fn a_comment_arrives_as_typed() {
    let cases: [(&str, &[&str], &str); 5] = [
        ("2024. We drop it\n3. x", &["paragraph"], "2024\\. We drop it\n3\\. x"),
        ("one\n\ntwo\n  - nested", &["paragraph"], "one\n\ntwo\n  \\- nested"),
        ("```x``` is wrong\nnext", &["paragraph"], "\\`\\`\\`x\\`\\`\\` is wrong\nnext"),
        ("````\nopen", &["paragraph"], "\\`\\`\\`\\`\nopen"),
        (
            "before\n```rust\nfn a() {}\n```\nafter",
            &["paragraph", "codeBlock", "paragraph"],
            "before\n```rust\nfn a() {}\n```\nafter",
        ),
    ];
    for (typed, blocks, read) in cases {
        let document = adf_text(typed);
        let sent = document["content"].as_array().expect("blocks");
        let kinds: Vec<&str> = sent.iter().filter_map(|block| block["type"].as_str()).collect();
        assert_eq!(kinds, blocks, "{typed}");
        assert_eq!(adf_to_markdown(&document).expect("markdown"), read, "{typed}");
    }
}

#[test]
fn mentions_statuses_dates_emoji_and_page_links_arrive_as_text() {
    let document = json!({"type": "doc", "content": [{"type": "paragraph", "content": [
        {"type": "mention", "attrs": {"text": "@Ada"}},
        {"type": "status", "attrs": {"text": "BLOCKED"}},
        {"type": "date", "attrs": {"timestamp": "1700000000000"}},
        {"type": "emoji", "attrs": {"shortName": ":tada:"}},
        {"type": "inlineCard", "attrs": {"url": "https://example.test/page"}}
    ]}]});
    let text = adf_to_markdown(&document).expect("markdown");
    for expected in ["Ada", "BLOCKED", "2023", "tada", "](https://example.test/page)"] {
        assert!(text.contains(expected), "{expected} in {text}");
    }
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
