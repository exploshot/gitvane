use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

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
use providers::contract::capability::{Capability, CapabilityOutcome};
use providers::contract::dto::{DiffSide, DiffVersion, DraftComment, WriteOutcome};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RepositoryIdentity,
    RepositoryLocator,
};
use providers::gitlab::{GitlabAdapter, GitlabDraftNote, MINIMUM_GITLAB_VERSION};
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::PageCursor;
use providers::transport::{ApiClient, ReqwestTransport, SpendCaller, TransportConfig};
use serde_json::{Value, json};
use shared_errors::Error;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const START: &str = "cccccccccccccccccccccccccccccccccccccccc";
const TOKEN: &str = "self-managed-fixture-token";
const CREATED: &str = "2026-09-06T12:00:00Z";
const SOCKET_TIMEOUT: Duration = Duration::from_secs(2);

fn review_lock_dir() -> &'static Path {
    static DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIRECTORY.get_or_init(|| tempfile::tempdir().unwrap()).path()
}

struct FixtureReply {
    body: Value,
    link: Option<String>,
}

impl FixtureReply {
    fn json(body: Value) -> Self {
        Self { body, link: None }
    }
}

struct LocalGitlab {
    address: SocketAddr,
    certificate: Vec<u8>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    worker: thread::JoinHandle<()>,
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
        .set_serial_number(&BigNum::from_u32(199).unwrap().to_asn1_integer().unwrap())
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
    (acceptor.build(), certificate.to_pem().unwrap())
}

fn read_request(stream: &mut impl Read) -> Vec<u8> {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        assert!(request.len() < 16_384);
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
    }
    let headers = String::from_utf8(request.clone()).unwrap();
    let content_length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':').and_then(|(name, value)| {
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
        })
        .unwrap_or(0);
    let mut body = vec![0; content_length];
    stream.read_exact(&mut body).unwrap();
    request.extend(body);
    request
}

impl LocalGitlab {
    fn start(replies: impl FnOnce(SocketAddr) -> Vec<FixtureReply>) -> Self {
        let (acceptor, certificate) = certificate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let replies = replies(address);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let worker = thread::spawn(move || {
            for reply in replies {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(SOCKET_TIMEOUT)).unwrap();
                stream.set_write_timeout(Some(SOCKET_TIMEOUT)).unwrap();
                let mut stream = acceptor.accept(stream).unwrap();
                recorded.lock().unwrap().push(read_request(&mut stream));
                let body = serde_json::to_vec(&reply.body).unwrap();
                let link = reply.link.map(|link| format!("Link: {link}\r\n")).unwrap_or_default();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{link}Connection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        Self { address, certificate, requests, worker }
    }

    fn scope(&self, account: &str) -> AccountScope {
        Self::scope_for(self.address, account)
    }

    fn scope_for(address: SocketAddr, account: &str) -> AccountScope {
        let api =
            InstanceOrigin::parse(&format!("https://localhost:{}/git/api/v4", address.port()))
                .unwrap();
        let web =
            InstanceOrigin::parse(&format!("https://localhost:{}/git", address.port())).unwrap();
        AccountScope::new(
            ProviderInstance::new(ProviderKind::GitLab, Deployment::SelfHosted, api, web),
            AccountId::new(account).unwrap(),
        )
    }

    fn adapter(&self, scope: AccountScope) -> GitlabAdapter {
        let credential = BoundCredential::new(
            scope.clone(),
            scope.instance().origin().clone(),
            AuthScheme::GitLabPrivateToken,
            ApiToken::new(TOKEN).unwrap(),
        )
        .unwrap();
        let transport = ReqwestTransport::new(TransportConfig {
            trusted_root_pem: vec![self.certificate.clone()],
            ..Default::default()
        })
        .unwrap();
        GitlabAdapter::new(
            ApiClient::new(credential, Arc::new(transport), SpendCaller::ManualRefresh).unwrap(),
        )
        .unwrap()
    }

    fn finish(self) -> Vec<Vec<u8>> {
        self.worker.join().unwrap();
        Arc::try_unwrap(self.requests).unwrap().into_inner().unwrap()
    }
}

fn project(scope: &AccountScope, path: &str) -> Value {
    json!({
        "id": 42,
        "path_with_namespace": path,
        "default_branch": "main",
        "web_url": format!("{}/{}", scope.instance().web_origin().canonical(), path),
        "forked_from_project": {"id": 41, "path_with_namespace": "group/upstream/project"},
        "permissions": {"project_access": {"access_level": 30}}
    })
}

fn merge_request(scope: &AccountScope, start: &str, draft: bool) -> Value {
    json!({
        "id": 900,
        "iid": 7,
        "target_project_id": 42,
        "source_project_id": 42,
        "title": "Review",
        "description": "body",
        "state": "opened",
        "draft": draft,
        "author": {"username": "author"},
        "source_branch": "topic",
        "target_branch": "main",
        "sha": HEAD,
        "diff_refs": {"head_sha": HEAD, "base_sha": BASE, "start_sha": start},
        "web_url": format!("{}/group/subgroup/project/-/merge_requests/7", scope.instance().web_origin().canonical()),
        "created_at": CREATED,
        "updated_at": CREATED
    })
}

fn identity(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        providers::contract::identity::RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/subgroup/project").unwrap(),
    )
}

#[tokio::test]
async fn private_origin_connects_and_maps_nested_project_and_merge_request() {
    let server = LocalGitlab::start(|address| {
        let scope = LocalGitlab::scope_for(address, "1");
        vec![
            FixtureReply::json(json!({"id": 1})),
            FixtureReply::json(json!({"version": "18.0.0-ee"})),
            FixtureReply::json(json!([project(&scope, "group/subgroup/project")])),
            FixtureReply::json(project(&scope, "group/subgroup/project")),
            FixtureReply::json(json!([merge_request(&scope, START, true)])),
            FixtureReply::json(merge_request(&scope, START, false)),
        ]
    });
    let scope = server.scope("1");
    let adapter = server.adapter(scope.clone());
    let compatibility = adapter.verify_compatibility().await.unwrap();
    assert!(compatibility.version.at_least(&MINIMUM_GITLAB_VERSION).unwrap());
    assert!(compatibility.supported.supports(Capability::ReviewThreads));
    assert_eq!(compatibility.unavailable.len(), 4);
    assert!(compatibility.unavailable.contains(&Capability::CheckRuns));
    assert!(
        compatibility
            .unavailable
            .iter()
            .all(|capability| !compatibility.supported.supports(*capability))
    );
    let repositories = adapter.repositories(PageCursor::First).await.unwrap();
    assert_eq!(repositories.items.len(), 1);
    assert_eq!(repositories.items[0].full_path, "group/subgroup/project");
    assert_eq!(repositories.items[0].upstream_full_path.as_deref(), Some("group/upstream/project"));
    let found = adapter.repository(identity(&scope).locator()).await.unwrap();
    assert_eq!(found.remote_id, repositories.items[0].remote_id);
    let merge_requests =
        adapter.list_change_requests(&identity(&scope), PageCursor::First).await.unwrap();
    assert_eq!(merge_requests.items.len(), 1);
    assert!(merge_requests.items[0].draft);
    let detail = adapter.change_request(&identity(&scope), 7).await.unwrap();
    assert!(!detail.draft);
    assert_eq!(detail.number, merge_requests.items[0].number);
    let requests = server.finish();
    assert_eq!(requests.len(), 6);
    assert!(
        requests
            .iter()
            .all(|request| request.windows(TOKEN.len()).any(|part| part == TOKEN.as_bytes()))
    );
    assert!(
        requests[3].starts_with(b"GET /git/api/v4/projects/group%2Fsubgroup%2Fproject HTTP/1.1")
    );
    assert!(requests[4].starts_with(b"GET /git/api/v4/projects/42/merge_requests?"));
}

const OTHER_TIP: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const DRAFT_NOTES_PATH: &str = "/git/api/v4/projects/42/merge_requests/7/draft_notes";

fn source_branch(tip: &str) -> Value {
    json!({"name":"topic","commit":{"id":tip}})
}

fn merge_request_with_diff_head(scope: &AccountScope, diff_head: &str) -> Value {
    let mut value = merge_request(scope, START, false);
    value["diff_refs"]["head_sha"] = json!(diff_head);
    value
}

fn version() -> DiffVersion {
    DiffVersion {
        head_oid: HEAD.into(),
        base_oid: Some(BASE.into()),
        start_oid: Some(START.into()),
    }
}

fn inline_note(body: &str) -> GitlabDraftNote {
    GitlabDraftNote::inline(
        &version(),
        DraftComment {
            path: "src/main.rs".into(),
            side: DiffSide::Modified,
            start_line: None,
            line: 7,
            body: body.into(),
        },
        None,
        Some("@@ -1,0 +7,1 @@\n+added\n"),
    )
    .unwrap()
}

fn request_line(request: &[u8]) -> String {
    let text = String::from_utf8(request.to_vec()).unwrap();
    text.lines().next().unwrap().to_owned()
}

#[tokio::test]
async fn review_head_is_verified_against_the_source_branch_tip_not_the_lagging_merge_request() {
    let server = LocalGitlab::start(|address| {
        let scope = LocalGitlab::scope_for(address, "1");
        vec![
            FixtureReply::json(merge_request(&scope, START, false)),
            FixtureReply::json(source_branch(OTHER_TIP)),
        ]
    });
    let scope = server.scope("1");
    let adapter = server.adapter(scope.clone());
    let refused = adapter.verified_review_head(&identity(&scope), 7, HEAD).await;
    assert!(
        matches!(&refused, Err(Error::Validation { reason }) if reason.contains("review head changed")),
        "{refused:?}"
    );
    let requests = server.finish();
    assert_eq!(requests.len(), 2);
    assert!(
        request_line(&requests[1])
            .starts_with("GET /git/api/v4/projects/42/repository/branches/topic ")
    );
    assert!(
        requests.iter().all(|request| !request_line(request).starts_with("POST")),
        "no write may precede head verification"
    );
}

#[tokio::test]
async fn review_head_refuses_retryably_while_diff_refs_lag_the_pushed_tip() {
    let server = LocalGitlab::start(|address| {
        let scope = LocalGitlab::scope_for(address, "1");
        vec![
            FixtureReply::json(merge_request_with_diff_head(&scope, OTHER_TIP)),
            FixtureReply::json(source_branch(HEAD)),
        ]
    });
    let scope = server.scope("1");
    let adapter = server.adapter(scope.clone());
    let refused = adapter.verified_review_head(&identity(&scope), 7, HEAD).await;
    assert!(
        matches!(&refused, Err(Error::Validation { reason }) if reason.contains("not refreshed")),
        "{refused:?}"
    );
    let requests = server.finish();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| !request_line(request).starts_with("POST")));
}

#[tokio::test]
async fn review_head_accepts_a_tip_that_matches_both_the_branch_and_the_diff_refs() {
    let server = LocalGitlab::start(|address| {
        let scope = LocalGitlab::scope_for(address, "1");
        vec![
            FixtureReply::json(merge_request(&scope, START, false)),
            FixtureReply::json(source_branch(HEAD)),
        ]
    });
    let scope = server.scope("1");
    let adapter = server.adapter(scope.clone());
    let value = adapter.verified_review_head(&identity(&scope), 7, HEAD).await.unwrap();
    assert_eq!(value["diff_refs"]["head_sha"], HEAD);
    assert_eq!(server.finish().len(), 2);
}

#[tokio::test]
async fn private_notes_publish_as_one_bulk_after_the_head_is_reverified() {
    let server = LocalGitlab::start(|address| {
        let scope = LocalGitlab::scope_for(address, "1");
        vec![
            FixtureReply::json(json!([])),
            FixtureReply::json(json!({"id":1})),
            FixtureReply::json(json!({"id":2})),
            FixtureReply::json(merge_request(&scope, START, false)),
            FixtureReply::json(source_branch(HEAD)),
            FixtureReply::json(json!({})),
            FixtureReply::json(json!({"approved":false,"approved_by":[]})),
            FixtureReply::json(
                json!([{"id":51,"sha":HEAD,"status":"success"},{"id":50,"sha":BASE,"status":"failed"}]),
            ),
            FixtureReply::json(
                json!({"approved":true,"approved_by":[{"user":{"id":1,"username":"reviewer"}}]}),
            ),
        ]
    });
    let scope = server.scope("1");
    let adapter = server.adapter(scope.clone());
    let notes = vec![inline_note("first"), GitlabDraftNote::body("summary").unwrap()];
    assert!(matches!(
        adapter
            .publish_review_notes(review_lock_dir(), &identity(&scope), 7, HEAD, notes)
            .await
            .unwrap(),
        WriteOutcome::Confirmed(())
    ));
    assert!(matches!(
        adapter.approvals(&identity(&scope), 7).await.unwrap(),
        CapabilityOutcome::Available(_)
    ));
    let pipelines = adapter
        .merge_request_pipelines(&identity(&scope), 7, HEAD, PageCursor::First)
        .await
        .unwrap();
    assert_eq!(pipelines.items.len(), 1);
    assert_eq!(pipelines.items[0].head_oid, HEAD);
    assert!(matches!(
        adapter.approve(&identity(&scope), 7, HEAD).await.unwrap(),
        WriteOutcome::Confirmed(())
    ));
    let requests = server.finish();
    assert_eq!(requests.len(), 9);
    let lines: Vec<String> = requests.iter().map(|request| request_line(request)).collect();
    let staged =
        lines.iter().filter(|line| line.starts_with(&format!("POST {DRAFT_NOTES_PATH} "))).count();
    assert_eq!(staged, 2);
    assert!(lines[0].starts_with(&format!("GET {DRAFT_NOTES_PATH}?per_page=")));
    assert!(lines[3].starts_with("GET /git/api/v4/projects/42/merge_requests/7 "));
    assert!(lines[4].starts_with("GET /git/api/v4/projects/42/repository/branches/topic "));
    assert!(lines[5].starts_with(&format!("POST {DRAFT_NOTES_PATH}/bulk_publish ")));
    assert!(lines.iter().all(|line| !line.contains("/discussions")));
    let inline = String::from_utf8(requests[1].clone()).unwrap();
    assert!(inline.contains(START));
    assert!(inline.contains(HEAD));
    let approval = String::from_utf8(requests[8].clone()).unwrap();
    assert!(approval.starts_with("POST /git/api/v4/projects/42/merge_requests/7/approve HTTP/1.1"));
    assert!(approval.contains(HEAD));
}

#[tokio::test]
async fn a_head_that_moves_discards_only_this_submissions_drafts() {
    let server = LocalGitlab::start(|address| {
        let scope = LocalGitlab::scope_for(address, "1");
        vec![
            FixtureReply::json(json!([])),
            FixtureReply::json(json!({"id":11})),
            FixtureReply::json(json!({"id":12})),
            FixtureReply::json(merge_request(&scope, START, false)),
            FixtureReply::json(source_branch(OTHER_TIP)),
            FixtureReply::json(json!({})),
            FixtureReply::json(json!({})),
        ]
    });
    let scope = server.scope("1");
    let adapter = server.adapter(scope.clone());
    let notes = vec![inline_note("first"), GitlabDraftNote::body("summary").unwrap()];
    let refused =
        adapter.publish_review_notes(review_lock_dir(), &identity(&scope), 7, HEAD, notes).await;
    assert!(
        matches!(&refused, Err(Error::Validation { reason }) if reason.contains("review head changed")),
        "{refused:?}"
    );
    let requests = server.finish();
    assert_eq!(requests.len(), 7);
    let lines: Vec<String> = requests.iter().map(|request| request_line(request)).collect();
    assert!(lines.iter().all(|line| !line.contains("bulk_publish")));
    let deletions: Vec<&String> = lines.iter().filter(|line| line.starts_with("DELETE ")).collect();
    assert_eq!(deletions.len(), 2);
    assert!(deletions[0].contains("/draft_notes/11 "));
    assert!(deletions[1].contains("/draft_notes/12 "));
    assert!(lines.iter().filter(|line| line.starts_with("GET ")).count() == 3);
}

#[tokio::test]
async fn pre_existing_unpublished_draft_notes_block_the_submission_before_any_write() {
    let server = LocalGitlab::start(|_| vec![FixtureReply::json(json!([{"id":3}]))]);
    let scope = server.scope("1");
    let adapter = server.adapter(scope.clone());
    let refused = adapter
        .publish_review_notes(
            review_lock_dir(),
            &identity(&scope),
            7,
            HEAD,
            vec![inline_note("first")],
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Validation { reason }) if reason.contains("unpublished")),
        "{refused:?}"
    );
    let requests = server.finish();
    assert_eq!(requests.len(), 1);
    assert!(request_line(&requests[0]).starts_with("GET "));
}

#[tokio::test]
async fn cloud_and_private_credentials_and_repository_scopes_do_not_cross() {
    let server = LocalGitlab::start(|_| Vec::new());
    let private_scope = server.scope("1");
    let cloud_scope = AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitLab,
            Deployment::Cloud,
            InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
            InstanceOrigin::parse("https://gitlab.com").unwrap(),
        ),
        AccountId::new("1").unwrap(),
    );
    let private_credential = BoundCredential::new(
        private_scope.clone(),
        private_scope.instance().origin().clone(),
        AuthScheme::GitLabPrivateToken,
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    let cloud_credential = BoundCredential::new(
        cloud_scope.clone(),
        cloud_scope.instance().origin().clone(),
        AuthScheme::GitLabPrivateToken,
        ApiToken::new("cloud-fixture-token").unwrap(),
    )
    .unwrap();
    let private_url = private_scope.instance().origin().resolve(&["user"], &[]).unwrap();
    let cloud_url = cloud_scope.instance().origin().resolve(&["user"], &[]).unwrap();
    assert!(private_scope.isolates(&cloud_scope));
    assert!(private_credential.authorize(&cloud_url).is_err());
    assert!(cloud_credential.authorize(&private_url).is_err());
    let adapter = server.adapter(private_scope);
    assert!(adapter.change_request(&identity(&cloud_scope), 7).await.is_err());
    let requests = server.finish();
    assert_eq!(requests.len(), 0);
}
