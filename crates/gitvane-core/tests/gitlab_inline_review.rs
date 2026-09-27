use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gitvane_core::provider_adapter::{submit_review, Adapter, ReviewSubmission};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509NameBuilder, X509};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{ApiClient, ReqwestTransport, TransportConfig};
use serde_json::{json, Value};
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
                let payload = reply
                    .body
                    .to_string()
                    .replace("https://gitlab.com/", &format!("https://localhost:{port}/"));
                let payload = payload.into_bytes();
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
            ApiClient::new(credential, Arc::new(transport)).unwrap(),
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
        let captured = self.requests.lock().unwrap().drain(..).collect();
        captured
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
        "author":{"username":"author"},"source_project_id":99,"target_project_id":42,
        "source_branch":"topic","target_branch":"main","sha":HEAD,
        "diff_refs":{"head_sha":HEAD,"base_sha":BASE,"start_sha":START},
        "web_url":"https://gitlab.com/group/project/-/merge_requests/7",
        "created_at":CREATED,"updated_at":CREATED})
}

fn changed_files() -> Value {
    json!([{"new_path":"src/new.rs","old_path":"src/old.rs",
        "renamed_file":true,"new_file":false,"deleted_file":false}])
}

fn discussion() -> Value {
    json!({"id":"discussion","notes":[{"id":1,"author":{"username":"reviewer"},
        "body":"inline","created_at":CREATED,"resolvable":true,"resolved":false,
        "position":{"position_type":"text","head_sha":HEAD,"base_sha":BASE,
            "start_sha":START,"new_path":"src/new.rs","old_path":"src/old.rs",
            "new_line":7,"old_line":null}}]})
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
            line: 7,
            body: "inline".into(),
        }],
    }
}

#[tokio::test]
async fn gitlab_review_posts_positioned_discussion_before_body() {
    let server = MockGitlab::new(vec![
        Reply::ok(merge_request()),
        Reply::ok(changed_files()),
        Reply::ok(merge_request()),
        Reply::ok(discussion()),
        Reply::ok(merge_request()),
        Reply::ok(json!({"id":2,"author":{"username":"reviewer"},"body":"overall review",
            "created_at":CREATED})),
    ]);
    let (adapter, repository) = server.adapter();
    let receipt = submit_review(&adapter, true, &repository, submission()).await.unwrap();
    assert!(receipt.confirmed);
    let requests = server.captured();
    assert_eq!(requests.len(), 6);
    assert_eq!(requests[3].method, "POST");
    assert!(requests[3].path.ends_with("/merge_requests/7/discussions"));
    assert_eq!(requests[3].body["body"], "inline");
    assert_eq!(
        requests[3].body["position"],
        json!({"position_type":"text","base_sha":BASE,
        "head_sha":HEAD,"start_sha":START,"old_path":"src/old.rs",
        "new_path":"src/new.rs","new_line":7})
    );
    assert!(requests[5].path.ends_with("/merge_requests/7/notes"));
    assert_eq!(requests[5].method, "POST");
}

#[tokio::test]
async fn gitlab_second_discussion_failure_reports_partial_submission() {
    let server = MockGitlab::new(vec![
        Reply::ok(merge_request()),
        Reply::ok(changed_files()),
        Reply::ok(merge_request()),
        Reply::ok(discussion()),
        Reply::ok(merge_request()),
        Reply { status: 400, body: json!({"message":"invalid position"}) },
    ]);
    let (adapter, repository) = server.adapter();
    let mut review = submission();
    review.comments.push(DraftComment {
        path: "src/new.rs".into(),
        side: DiffSide::Original,
        line: 5,
        body: "second inline".into(),
    });
    let result = submit_review(&adapter, true, &repository, review).await;
    assert!(matches!(
        result,
        Err(Error::ReviewPartiallySubmitted { source })
            if matches!(&*source, Error::Dispatch { source, .. }
                if matches!(**source, Error::ProviderResponse { status_code: 400, .. }))
    ));
    let requests = server.captured();
    assert_eq!(requests.len(), 6);
    assert!(requests.iter().all(|request| !request.path.ends_with("/notes")));
    assert_eq!(requests[5].body["position"]["old_line"], 5);
    assert!(requests[5].body["position"].get("new_line").is_none());
}

#[tokio::test]
async fn gitlab_first_discussion_error_propagates_without_review_body() {
    let server = MockGitlab::new(vec![
        Reply::ok(merge_request()),
        Reply::ok(changed_files()),
        Reply::ok(merge_request()),
        Reply { status: 400, body: json!({"message":"invalid position"}) },
    ]);
    let (adapter, repository) = server.adapter();
    let result = submit_review(&adapter, true, &repository, submission()).await;
    assert!(matches!(
        result,
        Err(Error::Dispatch { source, .. })
            if matches!(*source, Error::ProviderResponse { status_code: 400, .. })
    ));
    let requests = server.captured();
    assert_eq!(requests.len(), 4);
    assert!(requests[3].path.ends_with("/discussions"));
    assert!(requests.iter().all(|request| !request.path.ends_with("/notes")));
}

#[tokio::test]
async fn gitlab_review_body_failure_reports_partial_submission() {
    let server = MockGitlab::new(vec![
        Reply::ok(merge_request()),
        Reply::ok(changed_files()),
        Reply::ok(merge_request()),
        Reply::ok(discussion()),
        Reply::ok(merge_request()),
        Reply { status: 400, body: json!({"message":"body rejected"}) },
    ]);
    let (adapter, repository) = server.adapter();
    let result = submit_review(&adapter, true, &repository, submission()).await;
    assert!(matches!(result, Err(Error::ReviewPartiallySubmitted { .. })));
    let requests = server.captured();
    assert_eq!(requests.len(), 6);
    assert!(requests[5].path.ends_with("/notes"));
}
