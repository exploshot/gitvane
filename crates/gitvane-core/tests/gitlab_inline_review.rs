use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gitvane_core::provider_adapter::{Adapter, ReviewSubmission, submit_review};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{ApiClient, ReqwestTransport, SpendCaller, TransportConfig};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::provider::ProviderRepository;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const START: &str = "cccccccccccccccccccccccccccccccccccccccc";
const CREATED: &str = "2026-09-06T12:00:00Z";
const TOKEN: &str = "fixture-token";
const NUMBER: u64 = 7;
const SERVER_POLL: Duration = Duration::from_millis(2);
const SOCKET_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_REQUEST_BYTES: usize = 16_384;

struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    fn ok(body: Value) -> Self {
        Self { status: 200, body }
    }

    fn no_content() -> Self {
        Self { status: 204, body: Value::Null }
    }

    fn rejected(message: &str) -> Self {
        Self { status: 400, body: json!({"message":message}) }
    }
}

struct CapturedRequest {
    method: String,
    path: String,
    body: Value,
}

struct MockGitlab {
    port: u16,
    certificate: Vec<u8>,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl MockGitlab {
    fn new(replies: Vec<Reply>) -> Self {
        let (acceptor, certificate) = certificate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&requests);
        let stopping = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let mut replies: VecDeque<_> = replies.into();
            while !stopping.load(Ordering::Acquire) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(SERVER_POLL);
                        continue;
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                };
                stream.set_read_timeout(Some(SOCKET_TIMEOUT)).unwrap();
                stream.set_write_timeout(Some(SOCKET_TIMEOUT)).unwrap();
                let mut stream = acceptor.accept(stream).unwrap();
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    bytes.extend(byte);
                    assert!(bytes.len() < MAX_REQUEST_BYTES);
                }
                let headers = String::from_utf8(bytes).unwrap();
                let method = headers.split_whitespace().next().unwrap().to_string();
                let path = headers.split_whitespace().nth(1).unwrap().to_string();
                let content_length: usize = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(str::to_owned)
                    })
                    .map(|length| length.trim().parse().unwrap())
                    .unwrap_or(0);
                assert!(content_length < MAX_REQUEST_BYTES);
                let mut body = vec![0; content_length];
                stream.read_exact(&mut body).unwrap();
                let body = if body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&body).unwrap()
                };
                observed.lock().unwrap().push(CapturedRequest { method, path, body });
                let reply = replies.pop_front().expect("unexpected provider request");
                let payload = if reply.status == 204 {
                    Vec::new()
                } else {
                    reply
                        .body
                        .to_string()
                        .replace("https://gitlab.com/", &format!("https://localhost:{port}/"))
                        .into_bytes()
                };
                let headers = format!(
                    "HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.status,
                    payload.len()
                );
                stream.write_all(headers.as_bytes()).unwrap();
                stream.write_all(&payload).unwrap();
            }
        });
        Self { port, certificate, requests, stop, worker: Some(worker) }
    }

    fn adapter(&self) -> (Adapter, ProviderRepository) {
        let web = format!("https://localhost:{}", self.port);
        let api = format!("{web}/api/v4");
        let instance = ProviderInstance::new(
            ProviderKind::GitLab,
            Deployment::SelfHosted,
            InstanceOrigin::parse(&api).unwrap(),
            InstanceOrigin::parse(&web).unwrap(),
        );
        let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
        let credential = BoundCredential::new(
            scope.clone(),
            scope.instance().origin().clone(),
            AuthScheme::default_for(ProviderKind::GitLab),
            ApiToken::new(TOKEN).unwrap(),
        )
        .unwrap();
        let transport = ReqwestTransport::new(TransportConfig {
            trusted_root_pem: vec![self.certificate.clone()],
            ..Default::default()
        })
        .unwrap();
        let adapter = Adapter::for_kind(
            ProviderKind::GitLab,
            ApiClient::new(credential, Arc::new(transport), SpendCaller::ManualRefresh).unwrap(),
        )
        .unwrap();
        let repository = ProviderRepository {
            connection_id: scope.id(),
            remote_id: "42".into(),
            full_path: "group/project".into(),
            web_url: format!("{web}/group/project"),
            can_write: true,
        };
        (adapter, repository)
    }

    fn captured(mut self) -> Vec<CapturedRequest> {
        self.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
        self.requests.lock().unwrap().drain(..).collect()
    }
}

impl Drop for MockGitlab {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}

fn certificate() -> (SslAcceptor, Vec<u8>) {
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
    certificate
        .append_extension(
            SubjectAlternativeName::new()
                .dns("localhost")
                .build(&certificate.x509v3_context(None, None))
                .unwrap(),
        )
        .unwrap();
    certificate.sign(&key, MessageDigest::sha256()).unwrap();
    let certificate = certificate.build();
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).unwrap();
    acceptor.set_certificate(&certificate).unwrap();
    acceptor.set_private_key(&key).unwrap();
    acceptor.check_private_key().unwrap();
    (acceptor.build(), certificate.to_pem().unwrap())
}

fn merge_request() -> Value {
    json!({"id":900,"iid":NUMBER,"title":"Review","description":"body","state":"opened","draft":false,
        "author":{"username":"author"},"source_project_id":42,"target_project_id":42,
        "source_branch":"topic","target_branch":"main","sha":HEAD,
        "diff_refs":{"head_sha":HEAD,"base_sha":BASE,"start_sha":START},
        "web_url":"https://gitlab.com/group/project/-/merge_requests/7",
        "created_at":CREATED,"updated_at":CREATED})
}

fn changed_files() -> Value {
    json!([{"new_path":"src/new.rs","old_path":"src/old.rs",
        "renamed_file":true,"new_file":false,"deleted_file":false,
        "diff":"@@ -5,1 +7,1 @@\n-old\n+new\n"}])
}

fn source_branch() -> Value {
    json!({"name":"topic","commit":{"id":HEAD}})
}

fn approval() -> Value {
    json!({"approved":true,"approved_by":[{"user":{"id":1,"username":"reviewer"}}]})
}

fn submission() -> ReviewSubmission {
    ReviewSubmission {
        number: NUMBER,
        expected_head: HEAD.into(),
        expected_base: Some(BASE.into()),
        verdict: ReviewVerdict::Commented,
        body: "overall review".into(),
        comments: vec![DraftComment {
            path: "src/new.rs".into(),
            side: DiffSide::Modified,
            start_line: None,
            line: 7,
            body: "inline".into(),
        }],
    }
}

fn verified_head() -> Vec<Reply> {
    vec![Reply::ok(merge_request()), Reply::ok(source_branch())]
}

fn staging_prefix() -> Vec<Reply> {
    let mut replies = verified_head();
    replies.push(Reply::ok(changed_files()));
    replies.push(Reply::ok(json!([])));
    replies
}

fn draft_post_count(requests: &[CapturedRequest]) -> usize {
    requests
        .iter()
        .filter(|request| request.method == "POST" && request.path.ends_with("/draft_notes"))
        .count()
}

fn deletions(requests: &[CapturedRequest]) -> Vec<&CapturedRequest> {
    requests.iter().filter(|request| request.method == "DELETE").collect()
}

fn assert_nothing_published(requests: &[CapturedRequest]) {
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|request| !request.path.ends_with("/bulk_publish")));
    assert!(requests.iter().all(|request| !request.path.ends_with("/notes")));
    assert!(requests.iter().all(|request| !request.path.ends_with("/discussions")));
}

#[tokio::test]
async fn gitlab_review_stages_positioned_notes_then_publishes_them_once() {
    let mut replies = staging_prefix();
    replies.extend([
        Reply::ok(json!({"id":11})),
        Reply::ok(json!({"id":12})),
        Reply::ok(merge_request()),
        Reply::ok(source_branch()),
        Reply::no_content(),
    ]);
    let server = MockGitlab::new(replies);
    let (adapter, repository) = server.adapter();
    let receipt = submit_review(&adapter, true, &repository, submission()).await.unwrap();
    assert!(receipt.confirmed);
    let requests = server.captured();
    assert_eq!(requests.len(), 9);
    assert_eq!(draft_post_count(&requests), 2);
    assert_eq!(requests[4].body["note"], "inline");
    assert_eq!(
        requests[4].body["position"],
        json!({"position_type":"text","base_sha":BASE,
        "head_sha":HEAD,"start_sha":START,"old_path":"src/old.rs",
        "new_path":"src/new.rs","new_line":7})
    );
    assert_eq!(requests[5].body["note"], "overall review");
    assert!(requests[8].path.ends_with("/merge_requests/7/draft_notes/bulk_publish"));
    assert_eq!(requests[8].method, "POST");
    assert!(requests.iter().all(|request| !request.path.ends_with("/discussions")));
}

#[tokio::test]
async fn gitlab_second_staged_note_failure_discards_the_drafts_and_posts_nothing() {
    let mut replies = staging_prefix();
    replies.extend([
        Reply::ok(json!({"id":11})),
        Reply::rejected("invalid position"),
        Reply::no_content(),
    ]);
    let server = MockGitlab::new(replies);
    let (adapter, repository) = server.adapter();
    let mut review = submission();
    review.comments.push(DraftComment {
        path: "src/new.rs".into(),
        side: DiffSide::Original,
        start_line: None,
        line: 5,
        body: "second inline".into(),
    });
    let result = submit_review(&adapter, true, &repository, review).await;
    assert!(matches!(
        &result,
        Err(Error::ReviewDraftCleanupIncomplete { source, .. })
            if matches!(source.as_ref(), Error::Dispatch { source, .. }
                if matches!(source.as_ref(), Error::ProviderResponse { status_code: 400, .. }))
    ));
    let requests = server.captured();
    assert_eq!(requests.len(), 7);
    assert_eq!(draft_post_count(&requests), 2);
    assert_eq!(requests[5].body["position"]["old_line"], 5);
    assert!(requests[5].body["position"].get("new_line").is_none());
    let removed = deletions(&requests);
    assert_eq!(removed.len(), 1);
    assert!(removed[0].path.ends_with("/draft_notes/11"));
    assert_nothing_published(&requests);
}

#[tokio::test]
async fn gitlab_first_staged_note_error_propagates_without_a_review_body() {
    let mut replies = staging_prefix();
    replies.push(Reply::rejected("invalid position"));
    let server = MockGitlab::new(replies);
    let (adapter, repository) = server.adapter();
    let result = submit_review(&adapter, true, &repository, submission()).await;
    assert!(matches!(
        result,
        Err(Error::ReviewDraftCleanupIncomplete { source, .. })
            if matches!(source.as_ref(), Error::Dispatch { source, .. }
                if matches!(source.as_ref(), Error::ProviderResponse { status_code: 400, .. }))
    ));
    let requests = server.captured();
    assert_eq!(requests.len(), 5);
    assert_eq!(draft_post_count(&requests), 1);
    assert!(deletions(&requests).is_empty());
    assert_nothing_published(&requests);
}

#[tokio::test]
async fn gitlab_bulk_publish_failure_discards_every_staged_draft() {
    let mut replies = staging_prefix();
    replies.extend([
        Reply::ok(json!({"id":11})),
        Reply::ok(json!({"id":12})),
        Reply::ok(merge_request()),
        Reply::ok(source_branch()),
        Reply::rejected("publish rejected"),
        Reply::no_content(),
        Reply::no_content(),
    ]);
    let server = MockGitlab::new(replies);
    let (adapter, repository) = server.adapter();
    let result = submit_review(&adapter, true, &repository, submission()).await;
    assert!(matches!(&result, Err(Error::Dispatch { .. })), "{result:?}");
    let requests = server.captured();
    assert_eq!(requests.len(), 11);
    assert!(requests[8].path.ends_with("/bulk_publish"));
    let removed = deletions(&requests);
    assert_eq!(removed.len(), 2);
    assert!(removed[0].path.ends_with("/draft_notes/11"));
    assert!(removed[1].path.ends_with("/draft_notes/12"));
}

#[tokio::test]
async fn gitlab_stale_head_at_publish_time_discards_the_drafts_and_publishes_nothing() {
    let mut replies = staging_prefix();
    replies.extend([
        Reply::ok(json!({"id":11})),
        Reply::ok(json!({"id":12})),
        Reply::ok(merge_request()),
        Reply::ok(json!({"name":"topic","commit":{"id":START}})),
        Reply::no_content(),
        Reply::no_content(),
    ]);
    let server = MockGitlab::new(replies);
    let (adapter, repository) = server.adapter();
    let result = submit_review(&adapter, true, &repository, submission()).await;
    assert!(
        matches!(&result, Err(Error::Validation { reason }) if reason.contains("review head changed")),
        "{result:?}"
    );
    let requests = server.captured();
    assert_eq!(requests.len(), 10);
    assert_eq!(deletions(&requests).len(), 2);
    assert_nothing_published(&requests);
}

#[tokio::test]
async fn gitlab_approval_failure_after_a_published_review_reports_partial_submission() {
    let mut replies = staging_prefix();
    replies.extend([
        Reply::ok(json!({"id":11})),
        Reply::ok(merge_request()),
        Reply::ok(source_branch()),
        Reply::no_content(),
        Reply::rejected("approval rejected"),
    ]);
    let server = MockGitlab::new(replies);
    let (adapter, repository) = server.adapter();
    let mut review = submission();
    review.verdict = ReviewVerdict::Approved;
    review.body.clear();
    let result = submit_review(&adapter, true, &repository, review).await;
    assert!(matches!(&result, Err(Error::ReviewPartiallySubmitted { .. })), "{result:?}");
    let requests = server.captured();
    assert_eq!(requests.len(), 9);
    assert!(requests[7].path.ends_with("/bulk_publish"));
    assert!(requests[8].path.ends_with("/merge_requests/7/approve"));
}

#[tokio::test]
async fn gitlab_approval_is_the_only_write_of_a_comment_free_approved_review() {
    let mut replies = verified_head();
    replies.push(Reply::ok(approval()));
    let server = MockGitlab::new(replies);
    let (adapter, repository) = server.adapter();
    let mut review = submission();
    review.verdict = ReviewVerdict::Approved;
    review.comments.clear();
    review.body.clear();
    let receipt = submit_review(&adapter, true, &repository, review).await.unwrap();
    assert!(receipt.confirmed);
    assert_eq!(receipt.receipt_id.as_deref(), Some("7"));
    let requests = server.captured();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].path.ends_with("/merge_requests/7/approve"));
    assert_eq!(draft_post_count(&requests), 0);
}
