use crate::common;
use common::json_in;

use clap::{Parser, ValueEnum};
use gitvane_cli::Cli;
use gitvane_cli::commands::pr::{
    PrCommand, PrStateArg, await_browser_startup, browse_with_source,
    open_browser_url_with_launcher, start_with_source,
};
use gitvane_core::provider_commands::{
    ProviderCommandConnection, ProviderCommandSource, ProviderFuture,
};
use gitvane_core::repository_provider_links::{
    PullRequestStartSource, RemoteBranchReviewProviderTarget, RemoteBranchReviewSnapshot,
    RemoteBranchReviewSnapshotOutcome, RemoteBranchReviewSource, ReviewFuture,
};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{BranchAnchor, ChangeRequest, ChangeRequestState};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryIdentity, RepositoryLocator,
};
use providers::contract::time::Timestamp;
use providers::token_scope::TokenWriteAccess;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{Page, PageCursor};
use serde_json::Value;
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderAccount, ProviderCheckPage, ProviderCommentPage, ProviderDeployment, ProviderFilePage,
    ProviderIssue, ProviderIssueState, ProviderOAuthGrant, ProviderOAuthGrantRecord,
    ProviderProfile, ProviderPullRequestAction, ProviderPullRequestActionReceipt,
    ProviderRepository, ProviderReviewReceipt, ProviderTokenKind,
};
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution,
};
use std::future::Future;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use store::{PullRequestObservation, PullRequestPage, PullRequestState, PullRequestSyncScope};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const REMOTE_REF: &str = "refs/remotes/origin/topic";
pub(crate) const REMOTE_URL: &str = "https://github.com/owner/repo.git";
const EXPECTED_STATES: usize = 4;
const START_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const START_URL: &str = "https://github.com/owner/repo/compare/main...topic";
const BROWSE_NUMBER: u64 = 17;
const BROWSE_ACCOUNT_ID: &str = "00000000000000000000000000000042";
const LAUNCHER_WAIT: Duration = Duration::from_secs(5);
const LAUNCHER_POLL: Duration = Duration::from_millis(10);
const LAUNCHER_PROBE_ENV: &str = "GV_LAUNCHER_PROBE";
const LONG_LAUNCHER_RUN: u64 = 5;
const MAX_LAUNCH_TIME: Duration = Duration::from_secs(2);
const FIXTURE_TOKEN_ENV: &str = "GV_PR_FIXTURE_TOKEN";
const FIXTURE_TOKEN: &str = "fixture-token";
const FIXTURE_SERVER_WAIT: Duration = Duration::from_secs(10);
const FIXTURE_SERVER_POLL: Duration = Duration::from_millis(10);
const FIXTURE_REQUEST_BYTES: usize = 16_384;
const FIXTURE_CERTIFICATE_SERIAL: u32 = 1622;
const FIXTURE_NO_PROXY: &str = "localhost,127.0.0.1";
const EXPECTED_BROWSE_REQUESTS: usize = 3;
const EXPECTED_START_REQUESTS: usize = 2;
const FIXTURE_CERTIFICATE_VERSION: i32 = 2;
const FIXTURE_CERTIFICATE_VALID_DAYS: u32 = 1;
const OAUTH_FIXTURE_CLIENT_ID: &str = "fixture-client";
const OAUTH_FIXTURE_SCOPE: &str = "repo";
const EXPIRED_BROWSER_DEADLINE_OFFSET: Duration = Duration::from_secs(1);

fn unused<'a, T>() -> ProviderFuture<'a, T> {
    Box::pin(async { Err(Error::Validation { reason: "unused operation".to_owned() }) })
}

struct BrowseConnection {
    scope: AccountScope,
    returned_number: u64,
}

impl ProviderCommandConnection for BrowseConnection {
    fn scope(&self) -> &AccountScope {
        &self.scope
    }

    fn can_review(&self) -> bool {
        false
    }

    fn token_write_access<'a>(&'a self) -> ProviderFuture<'a, TokenWriteAccess> {
        Box::pin(async { Ok(TokenWriteAccess::Granted) })
    }

    fn repository<'a>(
        &'a self,
        _: &'a RepositoryLocator,
    ) -> ProviderFuture<'a, providers::contract::dto::RepositorySummary> {
        unused()
    }

    fn repository_by_remote_id<'a>(
        &'a self,
        _: &'a RemoteRepositoryId,
    ) -> ProviderFuture<'a, providers::contract::dto::RepositorySummary> {
        unused()
    }

    fn issues<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: PageCursor,
        _: ProviderIssueState,
    ) -> ProviderFuture<'a, Page<ProviderIssue>> {
        unused()
    }

    fn issue<'a>(&'a self, _: &'a RepositoryIdentity, _: u64) -> ProviderFuture<'a, ProviderIssue> {
        unused()
    }

    fn request<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: u64,
    ) -> ProviderFuture<'a, ChangeRequest> {
        Box::pin(async move {
            let timestamp = Timestamp::from_epoch_seconds(1)?;
            let branch = BranchAnchor {
                repository_id: Some(RemoteRepositoryId::new("42")?),
                full_path: None,
                ref_name: "topic".to_owned(),
                commit_oid: None,
            };
            Ok(ChangeRequest {
                id: "request-17".to_owned(),
                number: self.returned_number,
                title: "request".to_owned(),
                body: String::new(),
                state: ChangeRequestState::Open,
                draft: false,
                author: "tester".to_owned(),
                source: branch.clone(),
                target: branch,
                from_fork: false,
                head_oid: START_OID.to_owned(),
                base_oid: None,
                changed_files: None,
                commit_count: None,
                web_url: "https://evil.example.invalid/redirect".to_owned(),
                created_at: timestamp.clone(),
                updated_at: timestamp,
                native_stack: None,
            })
        })
    }

    fn review_decision<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: u64,
    ) -> ProviderFuture<'a, Option<shared_types::PrReviewDecision>> {
        unused()
    }

    fn pull_request_events<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<shared_types::provider::ProviderPullRequestTimeline>>
    {
        unused()
    }

    fn files<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: u64,
        _: PageCursor,
    ) -> ProviderFuture<'a, ProviderFilePage> {
        unused()
    }

    fn comments<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: u64,
        _: PageCursor,
    ) -> ProviderFuture<'a, ProviderCommentPage> {
        unused()
    }

    fn checks<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: &'a ChangeRequest,
        _: PageCursor,
        _: bool,
    ) -> ProviderFuture<'a, ProviderCheckPage> {
        unused()
    }

    fn approvals<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<()>> {
        unused()
    }

    fn job_log<'a>(
        &'a self,
        _: &'a RepositoryIdentity,
        _: &'a str,
        _: Option<&'a str>,
    ) -> ProviderFuture<'a, providers::contract::dto::JobLog> {
        unused()
    }

    fn write_review_comment<'a>(
        &'a self,
        _write: gitvane_core::provider_adapter::ProviderCommentWrite,
    ) -> ProviderFuture<'a, shared_types::provider::ProviderReviewReceipt> {
        unused()
    }
}

struct BrowseSource {
    connection: Arc<BrowseConnection>,
    registered: bool,
}

impl ProviderCommandSource for BrowseSource {
    fn connection<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ProviderFuture<'a, Arc<dyn ProviderCommandConnection>> {
        Box::pin(async move {
            assert_eq!(connection_id, CONNECTION_ID);
            let connection: Arc<dyn ProviderCommandConnection> = self.connection.clone();
            Ok(connection)
        })
    }

    fn registered_account_id<'a>(&'a self, _: &'a str) -> ProviderFuture<'a, store::RecordId> {
        Box::pin(async { store::RecordId::parse(BROWSE_ACCOUNT_ID) })
    }

    fn cached_repository_path(
        &self,
        _: store::RecordId,
        remote_id: String,
    ) -> ProviderFuture<'_, String> {
        Box::pin(async move {
            assert_eq!(remote_id, "42");
            Ok("owner/repo".to_owned())
        })
    }

    fn require_registered_account<'a>(
        &'a self,
        _: &'a str,
        _: &'a store::RecordId,
    ) -> ProviderFuture<'a, ()> {
        Box::pin(async move {
            if self.registered {
                Ok(())
            } else {
                Err(Error::Validation { reason: "account disconnected".to_owned() })
            }
        })
    }

    fn submit_review(
        &self,
        _: ProviderRepository,
        _: u64,
        _: String,
        _: providers::contract::dto::ReviewVerdict,
        _: String,
    ) -> ProviderFuture<'_, ProviderReviewReceipt> {
        unused()
    }
    fn pull_request_action(
        &self,
        _repository: ProviderRepository,
        _number: u64,
        _expected_head: String,
        _action: ProviderPullRequestAction,
    ) -> ProviderFuture<'_, ProviderPullRequestActionReceipt> {
        unused()
    }
}

fn browse_source(returned_number: u64, registered: bool) -> BrowseSource {
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").expect("api origin"),
        InstanceOrigin::parse("https://github.com").expect("web origin"),
    );
    BrowseSource {
        connection: Arc::new(BrowseConnection {
            scope: AccountScope::new(instance, AccountId::new("1").expect("account")),
            returned_number,
        }),
        registered,
    }
}

struct StartSource {
    snapshots: AtomicUsize,
    connected: bool,
}

impl RemoteBranchReviewSource<Error> for StartSource {
    fn snapshot(
        &self,
        repo_path: String,
        remote_ref_name: String,
    ) -> ReviewFuture<'_, RemoteBranchReviewSnapshotOutcome, Error> {
        assert_eq!(repo_path, "/repositories/project");
        assert_eq!(remote_ref_name, REMOTE_REF);
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(RemoteBranchReviewSnapshotOutcome::Snapshot(RemoteBranchReviewSnapshot {
                canonical_git_dir: "/repositories/project/.git".to_owned(),
                remote_ref_name: REMOTE_REF.to_owned(),
                remote_url: REMOTE_URL.to_owned(),
                source_branch: "topic".to_owned(),
                observed_oid: START_OID.to_owned(),
            }))
        })
    }

    fn target<'a>(
        &'a self,
        _: &'a RemoteBranchReviewSnapshot,
    ) -> ReviewFuture<
        'a,
        Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>,
        Error,
    > {
        Box::pin(async {
            Ok(Ok(RemoteBranchReviewProviderTarget {
                provider_account_id: store::RecordId::parse("00000000000000000000000000000042")?,
                repository: ProviderRepository {
                    connection_id: CONNECTION_ID.to_owned(),
                    remote_id: "42".to_owned(),
                    full_path: "owner/repo".to_owned(),
                    web_url: START_URL.to_owned(),
                    can_write: false,
                },
            }))
        })
    }

    fn resolve_live<'a>(
        &'a self,
        _: &'a RemoteBranchReviewProviderTarget,
        _: &'a str,
        _: &'a str,
    ) -> ReviewFuture<'a, ResolveRemoteBranchReviewResolution, Error> {
        Box::pin(async { Err(Error::Validation { reason: "unused operation".to_owned() }) })
    }

    fn account_connected<'a>(
        &'a self,
        _: &'a RemoteBranchReviewProviderTarget,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { self.connected })
    }
}

impl PullRequestStartSource<Error> for StartSource {
    fn start_url<'a>(
        &'a self,
        _: &'a RemoteBranchReviewProviderTarget,
        _: &'a str,
    ) -> ReviewFuture<'a, String, Error> {
        Box::pin(async { Ok(START_URL.to_owned()) })
    }
}

fn start_request(expected_oid: &str) -> ResolveRemoteBranchReviewRequest {
    ResolveRemoteBranchReviewRequest {
        repo_path: "/repositories/project".to_owned(),
        remote_ref_name: REMOTE_REF.to_owned(),
        expected_oid: expected_oid.to_owned(),
    }
}

pub(crate) fn json_command(data_dir: &Path, args: &[&str]) -> (i32, Value) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(args)
        .arg("--json")
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .expect("gv output");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("gv exit code"),
        serde_json::from_slice(&output.stdout).expect("gv JSON reply"),
    )
}

fn assert_captured_url(path: &Path, expected: &str) {
    let deadline = Instant::now() + LAUNCHER_WAIT;
    loop {
        match std::fs::read_to_string(path) {
            Ok(url) if url == expected => return,
            Ok(url) if Instant::now() >= deadline => assert_eq!(url, expected),
            Ok(_) => std::thread::sleep(LAUNCHER_POLL),
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && Instant::now() < deadline =>
            {
                std::thread::sleep(LAUNCHER_POLL);
            }
            Err(error) => panic!("browser URL was not captured: {error}"),
        }
    }
}

fn launcher_script(path: &Path, body: &str) {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(path)
        .expect("launcher");
    write!(file, "#!/bin/sh\n[ -z \"${LAUNCHER_PROBE_ENV}\" ] || exit 0\n{body}")
        .expect("launcher");
    file.sync_all().expect("launcher synced");
    drop(file);
    let deadline = Instant::now() + LAUNCHER_WAIT;
    loop {
        match std::process::Command::new(path).env(LAUNCHER_PROBE_ENV, "1").status() {
            Ok(_) => return,
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(LAUNCHER_POLL);
            }
            Err(error) => panic!("launcher not executable: {error}"),
        }
    }
}

fn browser_launcher(directory: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let launcher = directory.join("browser");
    let capture = directory.join("url");
    launcher_script(&launcher, &format!("printf '%s' \"$1\" > '{}'\n", capture.display()));
    (launcher, capture)
}

fn provider_certificate() -> (SslAcceptor, String) {
    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("curve"))
            .expect("key"),
    )
    .expect("private key");
    let mut name = X509NameBuilder::new().expect("certificate name");
    name.append_entry_by_text("CN", "localhost").expect("common name");
    let name = name.build();
    let mut certificate = X509::builder().expect("certificate");
    certificate.set_version(FIXTURE_CERTIFICATE_VERSION).expect("certificate version");
    certificate
        .set_serial_number(
            &BigNum::from_u32(FIXTURE_CERTIFICATE_SERIAL)
                .expect("serial")
                .to_asn1_integer()
                .expect("ASN.1 serial"),
        )
        .expect("certificate serial");
    certificate.set_subject_name(&name).expect("subject");
    certificate.set_issuer_name(&name).expect("issuer");
    certificate.set_pubkey(&key).expect("public key");
    certificate
        .set_not_before(&Asn1Time::days_from_now(0).expect("valid from"))
        .expect("certificate start");
    certificate
        .set_not_after(&Asn1Time::days_from_now(FIXTURE_CERTIFICATE_VALID_DAYS).expect("valid to"))
        .expect("certificate expiry");
    certificate
        .append_extension(BasicConstraints::new().critical().ca().build().expect("CA"))
        .expect("CA extension");
    certificate
        .append_extension(
            SubjectAlternativeName::new()
                .dns("localhost")
                .build(&certificate.x509v3_context(None, None))
                .expect("subject alternative name"),
        )
        .expect("subject alternative name extension");
    certificate.sign(&key, MessageDigest::sha256()).expect("signature");
    let certificate = certificate.build();
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).expect("TLS");
    acceptor.set_certificate(&certificate).expect("TLS certificate");
    acceptor.set_private_key(&key).expect("TLS key");
    acceptor.check_private_key().expect("matching TLS key");
    (acceptor.build(), String::from_utf8(certificate.to_pem().expect("PEM")).expect("PEM UTF-8"))
}

fn provider_response(path: &str) -> Value {
    match path {
        "/user" => serde_json::json!({ "id": 1 }),
        "/repos/owner/repo" => serde_json::json!({
            "id": 42,
            "full_name": "owner/repo",
            "default_branch": "main",
            "fork": false,
            "html_url": "https://github.com/owner/repo"
        }),
        "/repositories/42/pulls/17" => serde_json::json!({
            "id": 17,
            "number": 17,
            "title": "fixture pull request",
            "body": "",
            "state": "open",
            "head": { "ref": "topic", "sha": START_OID, "repo": { "id": 42, "full_name": "owner/repo" } },
            "base": { "ref": "main", "sha": START_OID, "repo": { "id": 42, "full_name": "owner/repo" } },
            "user": { "login": "tester" },
            "html_url": "https://github.com/owner/repo/pull/17",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }),
        other => panic!("unexpected provider request: {other}"),
    }
}

struct ProviderFixture {
    origin: String,
    trusted_root: String,
    stop: mpsc::Sender<()>,
    thread: std::thread::JoinHandle<Vec<String>>,
}

impl ProviderFixture {
    fn start() -> Self {
        let (acceptor, trusted_root) = provider_certificate();
        let listener = TcpListener::bind("127.0.0.1:0").expect("provider listener");
        listener.set_nonblocking(true).expect("nonblocking listener");
        let origin =
            format!("https://localhost:{}", listener.local_addr().expect("address").port());
        let (stop, stopped) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let deadline = Instant::now() + FIXTURE_SERVER_WAIT;
            let mut requests = Vec::new();
            while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let mut stream = acceptor.accept(stream).expect("provider TLS");
                        let mut header = Vec::new();
                        while !header.ends_with(b"\r\n\r\n") {
                            assert!(header.len() < FIXTURE_REQUEST_BYTES);
                            let mut byte = [0_u8];
                            stream.read_exact(&mut byte).expect("provider request");
                            header.push(byte[0]);
                        }
                        let request = String::from_utf8(header).expect("request UTF-8");
                        assert!(request.contains(&format!("Bearer {FIXTURE_TOKEN}")));
                        let path = request
                            .lines()
                            .next()
                            .expect("request line")
                            .split_whitespace()
                            .nth(1)
                            .expect("request path")
                            .to_owned();
                        let body = provider_response(&path).to_string();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        stream.write_all(response.as_bytes()).expect("provider response");
                        requests.push(path);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "provider fixture timed out");
                        std::thread::sleep(FIXTURE_SERVER_POLL);
                    }
                    Err(error) => panic!("provider listener failed: {error}"),
                }
            }
            requests
        });
        Self { origin, trusted_root, stop, thread }
    }

    fn finish(self) -> Vec<String> {
        self.stop.send(()).expect("stop provider fixture");
        self.thread.join().expect("provider fixture")
    }
}

fn register_provider_fixture(sql: &store::SqlStore, fixture: &ProviderFixture) -> String {
    let connection_id = format!("github|{}|1", fixture.origin);
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: connection_id.clone(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: fixture.origin.clone(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: Some(fixture.trusted_root.clone()),
        oauth: None,
    };
    store::put_provider_profile(sql, &profile).expect("provider profile");
    let scope = gitvane_core::provider_commands::profile_scope(&profile).expect("provider scope");
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&scope)
        .reference()
        .expect("credential reference");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let registered = runtime
        .block_on(sql.register_pull_request_cache(store::PullRequestCacheRegistration {
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "1".to_owned(),
            credential_reference:
                store::CredentialReference::parse(&reference).expect("credential reference"),
            login: Some("tester".to_owned()),
            remote_repository_id: "42".to_owned(),
            display_name: "owner/repo".to_owned(),
            full_path: "owner/repo".to_owned(),
        }))
        .expect("cached provider repository");
    assert_eq!(registered.repository.remote_repository_id, "42");
    connection_id
}

fn executable_browser_launcher(directory: &Path) -> std::path::PathBuf {
    let (launcher, capture) = browser_launcher(directory);
    let system_name = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    std::os::unix::fs::symlink(launcher, directory.join(system_name)).expect("system launcher");
    capture
}

fn controlled_json_command(data_dir: &Path, args: &[&str], launcher_dir: &Path) -> (i32, Value) {
    let mut paths = vec![launcher_dir.to_path_buf()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").expect("PATH")));
    let path = std::env::join_paths(paths).expect("launcher PATH");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(args)
        .arg("--json")
        .env("GITVANE_DATA_DIR", data_dir)
        .env(FIXTURE_TOKEN_ENV, FIXTURE_TOKEN)
        .env("PATH", path)
        .env("NO_PROXY", FIXTURE_NO_PROXY)
        .env("no_proxy", FIXTURE_NO_PROXY)
        .output()
        .expect("gv output");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("gv exit code"),
        serde_json::from_slice(&output.stdout).expect("gv JSON reply"),
    )
}

pub(crate) fn profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn register_oauth_profile(sql: &store::SqlStore) {
    let mut profile = profile();
    profile.token_kind = ProviderTokenKind::OAuth;
    profile.oauth = Some(ProviderOAuthGrantRecord {
        grant: ProviderOAuthGrant::DeviceCode,
        client_id: OAUTH_FIXTURE_CLIENT_ID.to_owned(),
        scopes: vec![OAUTH_FIXTURE_SCOPE.to_owned()],
        expires_at: None,
        refreshable: false,
    });
    store::put_provider_profile(sql, &profile).expect("OAuth profile");
    let scope = gitvane_core::provider_commands::profile_scope(&profile).expect("OAuth scope");
    let reference = providers::contract::credential_owner::CredentialOwner::for_oauth(&scope)
        .reference()
        .expect("OAuth credential reference");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime
        .block_on(sql.register_pull_request_cache(store::PullRequestCacheRegistration {
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "1".to_owned(),
            credential_reference:
                store::CredentialReference::parse(&reference).expect("credential reference"),
            login: Some("tester".to_owned()),
            remote_repository_id: "42".to_owned(),
            display_name: "owner/repo".to_owned(),
            full_path: "owner/repo".to_owned(),
        }))
        .expect("cached OAuth repository");
}

#[test]
fn pr_list_forwards_all_four_state_filters_to_cached_listing() {
    let fixture = common::repository();
    fixture.repo.remote("origin", REMOTE_URL).expect("origin remote");
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    let profile = profile();
    store::put_provider_profile(&sql, &profile).expect("profile");
    let account_scope = gitvane_core::provider_commands::profile_scope(&profile).expect("scope");
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&account_scope)
        .reference()
        .expect("credential reference");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let registered = runtime
        .block_on(sql.register_pull_request_cache(store::PullRequestCacheRegistration {
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "1".to_owned(),
            credential_reference:
                store::CredentialReference::parse(&reference).expect("credential reference"),
            login: Some("tester".to_owned()),
            remote_repository_id: "42".to_owned(),
            display_name: "owner/repo".to_owned(),
            full_path: "owner/repo".to_owned(),
        }))
        .expect("cache registration");
    let scope = PullRequestSyncScope {
        provider_account_id: registered.account.id,
        provider_repository_id: registered.repository.id,
    };
    let refresh =
        runtime.block_on(sql.begin_pull_request_refresh(scope.clone(), 10)).expect("refresh");
    let observations: Vec<_> = [
        ("open", PullRequestState::Open),
        ("merged", PullRequestState::Merged),
        ("closed", PullRequestState::Closed),
        ("locked", PullRequestState::Locked),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (title, state))| PullRequestObservation {
        remote_pull_request_id: (index + 1).to_string(),
        number: (index + 1) as i32,
        title: title.to_owned(),
        state,
        head_oid: store::CommitOid::parse(&"a".repeat(40)).expect("head oid"),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    })
    .collect();
    assert_eq!(observations.len(), EXPECTED_STATES);
    runtime
        .block_on(sql.ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: refresh.generation,
            expected_revision: refresh.revision,
            items: observations,
            next_cursor: None,
            observed_at: 11,
        }))
        .expect("cached page");
    let cached = runtime
        .block_on(sql.list_pull_requests(scope.provider_repository_id))
        .expect("cached records");
    assert_eq!(cached.len(), EXPECTED_STATES);
    runtime.block_on(sql.close()).expect("close GUI owner");
    #[cfg(unix)]
    assert!(common::gui_owner_lock_is_free(&data_dir));
    drop(sql);
    drop(runtime);
    let repo = fixture.path.to_str().expect("repository path");
    let (all_exit, all) = json_command(&data_dir, &["pr", "list", "--repo", repo]);
    assert_eq!(all_exit, 0, "{all}");
    assert_eq!(all["result"]["returned"], EXPECTED_STATES);
    for state in ["open", "merged", "closed", "locked"] {
        let (exit, reply) =
            json_command(&data_dir, &["pr", "list", "--state", state, "--repo", repo]);
        assert_eq!(exit, 0, "{state}: {reply}");
        assert_eq!(reply["command"], "pr.list");
        assert_eq!(reply["result"]["returned"], 1, "{state}: {reply}");
        let items = reply["result"]["items"].as_array().expect("items");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["state"], state);
    }
    let (exit, refusal) =
        json_command(&data_dir, &["pr", "list", "--state", "draft", "--repo", repo]);
    assert_eq!(exit, 2, "{refusal}");
    assert_eq!(refusal["code"], "validation");
}

#[test]
fn pr_state_arguments_map_to_every_core_query_state() {
    for (label, expected) in [
        ("open", PrQueryState::Open),
        ("merged", PrQueryState::Merged),
        ("closed", PrQueryState::Closed),
        ("locked", PrQueryState::Locked),
    ] {
        let cli =
            Cli::try_parse_from(["gv", "pr", "list", "--state", label]).expect("state parses");
        let gitvane_cli::Command::Pr { command: PrCommand::List { state: Some(state), .. } } =
            cli.command
        else {
            panic!("expected filtered PR listing");
        };
        let actual: PrQueryState = state.into();
        assert_eq!(actual, expected);
    }
    assert_eq!(PrStateArg::value_variants().len(), EXPECTED_STATES);
    let fixture = common::repository();
    let missing = fixture.path.join("missing-repository");
    let (status, reply) = json_in(&missing, ["insights", "prs"]);
    assert_eq!(status, 0);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "insights.prs");
    assert_eq!(reply["result"]["kind"], "unavailable");
    assert_eq!(reply["result"]["reason"], "repository");
}

#[test]
fn pr_browse_refuses_invalid_number_and_missing_connection_without_opening_browser() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let (invalid_exit, invalid) =
        json_command(&data_dir, &["pr", "browse", CONNECTION_ID, "42", "0"]);
    assert_eq!(invalid_exit, 2, "{invalid}");
    assert_eq!(invalid["code"], "validation");
    assert!(invalid["message"].as_str().expect("message").contains("positive"));
    assert!(invalid.get("result").is_none());
    let (missing_exit, missing) =
        json_command(&data_dir, &["pr", "browse", CONNECTION_ID, "42", "1"]);
    assert_ne!(missing_exit, 0, "{missing}");
    assert!(missing["message"].as_str().expect("message").contains("connected"));
    assert!(missing.get("result").is_none());
}

#[test]
fn pr_start_refuses_stale_remote_and_disconnected_account() {
    let fixture = common::repository();
    fixture.repo.remote("origin", REMOTE_URL).expect("origin remote");
    fixture.repo.reference(REMOTE_REF, fixture.head, true, "fixture").expect("remote tracking ref");
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let repo = fixture.path.to_str().expect("repository path");
    let (stale_exit, stale) = json_command(
        &data_dir,
        &[
            "pr",
            "start",
            "--remote-ref-name",
            REMOTE_REF,
            "--expected-oid",
            &"b".repeat(40),
            "--repo",
            repo,
        ],
    );
    assert_eq!(stale_exit, 4, "{stale}");
    assert_eq!(stale["code"], "pull_request_start");
    assert!(stale["message"].as_str().expect("message").contains("changed"));
    let oid = fixture.head.to_string();
    let (account_exit, account) = json_command(
        &data_dir,
        &["pr", "start", "--remote-ref-name", REMOTE_REF, "--expected-oid", &oid, "--repo", repo],
    );
    assert_eq!(account_exit, 4, "{account}");
    assert_eq!(account["code"], "pull_request_start");
    assert!(account["message"].as_str().expect("message").contains("connect"));
}

#[test]
fn browser_launcher_receives_core_generated_url_and_reports_spawn_failure() {
    let directory = tempfile::tempdir().expect("directory");
    let (launcher, capture) = browser_launcher(directory.path());
    let api = InstanceOrigin::parse("https://api.github.com").expect("api origin");
    let web = InstanceOrigin::parse("https://github.com").expect("web origin");
    let instance = ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api, web);
    let locator = RepositoryLocator::parse("owner/repo").expect("locator");
    let url = gitvane_core::provider_commands::change_request_browser_url(&instance, &locator, 17)
        .expect("validated URL");
    open_browser_url_with_launcher(&url, launcher.to_str().expect("launcher path"))
        .expect("browser launched");
    assert_captured_url(&capture, &url);
    let failure = open_browser_url_with_launcher(&url, "/nonexistent/gitvane-browser")
        .expect_err("missing browser must fail");
    assert_eq!(failure.code(), "ipc");
}

#[test]
fn gv_pr_browse_success_dispatches_to_provider_and_browser() {
    let provider = ProviderFixture::start();
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    let connection_id = register_provider_fixture(&sql, &provider);
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let capture = executable_browser_launcher(directory.path());
    let (exit, reply) = controlled_json_command(
        &data_dir,
        &["pr", "browse", &connection_id, "42", "17", "--token-env", FIXTURE_TOKEN_ENV],
        directory.path(),
    );
    let requests = provider.finish();
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["command"], "pr.browse");
    assert_eq!(reply["result"], true);
    assert_captured_url(&capture, "https://github.com/owner/repo/pull/17");
    assert_eq!(requests.len(), EXPECTED_BROWSE_REQUESTS);
    assert_eq!(
        requests,
        vec![
            "/user".to_owned(),
            "/repos/owner/repo".to_owned(),
            "/repositories/42/pulls/17".to_owned()
        ]
    );
}

#[test]
fn gv_pr_start_success_dispatches_to_provider_and_browser() {
    let provider = ProviderFixture::start();
    let repository = common::repository();
    repository.repo.remote("origin", REMOTE_URL).expect("origin remote");
    repository
        .repo
        .reference(REMOTE_REF, repository.head, true, "fixture")
        .expect("remote tracking ref");
    let data_dir = repository.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    register_provider_fixture(&sql, &provider);
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let capture = executable_browser_launcher(repository.temp.path());
    let oid = repository.head.to_string();
    let repo_path = repository.path.to_str().expect("repository path");
    let (exit, reply) = controlled_json_command(
        &data_dir,
        &[
            "pr",
            "start",
            "--remote-ref-name",
            REMOTE_REF,
            "--expected-oid",
            &oid,
            "--token-env",
            FIXTURE_TOKEN_ENV,
            "--repo",
            repo_path,
        ],
        repository.temp.path(),
    );
    let requests = provider.finish();
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["command"], "pr.start");
    assert_eq!(reply["result"], true);
    assert_captured_url(&capture, &format!("{START_URL}?expand=1"));
    assert_eq!(requests.len(), EXPECTED_START_REQUESTS);
    assert_eq!(requests, vec!["/user".to_owned(), "/repos/owner/repo".to_owned()]);
}

#[test]
fn gv_pr_browse_rejects_token_flags_for_oauth_profiles() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    register_oauth_profile(&sql);
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let capture = executable_browser_launcher(directory.path());
    let token_path = directory.path().join("token");
    std::fs::write(&token_path, FIXTURE_TOKEN).expect("token file");
    let token_path = token_path.to_str().expect("token path");
    for flag in [["--token-env", FIXTURE_TOKEN_ENV], ["--token-file", token_path]] {
        let (exit, reply) = controlled_json_command(
            &data_dir,
            &["pr", "browse", CONNECTION_ID, "42", "17", flag[0], flag[1]],
            directory.path(),
        );
        assert_eq!(exit, 2, "{reply}");
        assert_eq!(reply["code"], "validation");
        assert!(reply["message"].as_str().expect("message").contains("OAuth"));
        assert!(!capture.exists());
    }
}

#[test]
fn gv_pr_start_rejects_token_flags_for_oauth_profiles() {
    let repository = common::repository();
    repository.repo.remote("origin", REMOTE_URL).expect("origin remote");
    repository
        .repo
        .reference(REMOTE_REF, repository.head, true, "fixture")
        .expect("remote tracking ref");
    let data_dir = repository.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    register_oauth_profile(&sql);
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let capture = executable_browser_launcher(repository.temp.path());
    let token_path = repository.temp.path().join("token");
    std::fs::write(&token_path, FIXTURE_TOKEN).expect("token file");
    let token_path = token_path.to_str().expect("token path");
    let oid = repository.head.to_string();
    let repo_path = repository.path.to_str().expect("repository path");
    for flag in [["--token-env", FIXTURE_TOKEN_ENV], ["--token-file", token_path]] {
        let (exit, reply) = controlled_json_command(
            &data_dir,
            &[
                "pr",
                "start",
                "--remote-ref-name",
                REMOTE_REF,
                "--expected-oid",
                &oid,
                "--repo",
                repo_path,
                flag[0],
                flag[1],
            ],
            repository.temp.path(),
        );
        assert_eq!(exit, 2, "{reply}");
        assert_eq!(reply["code"], "validation");
        assert!(reply["message"].as_str().expect("message").contains("OAuth"));
        assert!(!capture.exists());
    }
}

#[test]
fn browser_launcher_reports_immediate_nonzero_exit() {
    let directory = tempfile::tempdir().expect("directory");
    let launcher = directory.path().join("browser");
    launcher_script(&launcher, "exit 37\n");
    let failure =
        open_browser_url_with_launcher(START_URL, launcher.to_str().expect("launcher path"))
            .expect_err("failed browser handler");
    assert_eq!(failure.code(), "ipc");
}

#[test]
fn browser_launcher_returns_before_a_long_running_handler_exits() {
    let directory = tempfile::tempdir().expect("directory");
    let launcher = directory.path().join("browser");
    let capture = directory.path().join("url");
    launcher_script(
        &launcher,
        &format!("printf '%s' \"$1\" > '{}'\nsleep {LONG_LAUNCHER_RUN}\n", capture.display()),
    );
    let start = Instant::now();
    open_browser_url_with_launcher(START_URL, launcher.to_str().expect("launcher path"))
        .expect("browser launched");
    assert!(start.elapsed() < MAX_LAUNCH_TIME);
    assert_captured_url(&capture, START_URL);
}

#[test]
fn browser_launcher_ignores_nonzero_exit_after_startup_deadline() {
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "exit 37"])
        .spawn()
        .expect("browser handler");
    let status = child.wait().expect("handler exit");
    assert!(!status.success());
    let deadline = Instant::now() - EXPIRED_BROWSER_DEADLINE_OFFSET;
    await_browser_startup(&mut child, deadline).expect("startup window has elapsed");
}

#[tokio::test]
async fn pr_browse_opens_core_url_instead_of_untrusted_provider_web_url() {
    let source = browse_source(BROWSE_NUMBER, true);
    let mut opened = None;
    let output = browse_with_source(
        &source,
        CONNECTION_ID.to_owned(),
        "42".to_owned(),
        BROWSE_NUMBER,
        |url| {
            opened = Some(url.to_owned());
            Ok(())
        },
    )
    .await
    .expect("pull request opened");
    assert_eq!(output.command, "pr.browse");
    assert_eq!(opened.as_deref(), Some("https://github.com/owner/repo/pull/17"));
}

#[tokio::test]
async fn pr_browse_refuses_mismatched_request_and_disconnected_account_before_opening() {
    let mismatched = browse_source(BROWSE_NUMBER + 1, true);
    let rejected = browse_with_source(
        &mismatched,
        CONNECTION_ID.to_owned(),
        "42".to_owned(),
        BROWSE_NUMBER,
        |_| panic!("mismatched pull request opened a browser"),
    )
    .await
    .expect_err("different request number refused");
    assert_eq!(rejected.code(), "validation");
    let disconnected = browse_source(BROWSE_NUMBER, false);
    let rejected = browse_with_source(
        &disconnected,
        CONNECTION_ID.to_owned(),
        "42".to_owned(),
        BROWSE_NUMBER,
        |_| panic!("disconnected account opened a browser"),
    )
    .await
    .expect_err("disconnected account refused");
    assert_eq!(rejected.code(), "validation");
}

#[tokio::test]
async fn pr_start_opens_only_the_core_url_after_two_snapshots_and_account_check() {
    let source = StartSource { snapshots: AtomicUsize::new(0), connected: true };
    let mut opened = None;
    let output = start_with_source(&source, start_request(START_OID), |url| {
        opened = Some(url.to_owned());
        Ok(())
    })
    .await
    .expect("start page opened");
    assert_eq!(source.snapshots.load(Ordering::SeqCst), 2);
    assert_eq!(opened.as_deref(), Some(START_URL));
    assert_eq!(output.command, "pr.start");
}

#[tokio::test]
async fn pr_start_does_not_open_for_stale_ref_or_disconnected_account() {
    let source = StartSource { snapshots: AtomicUsize::new(0), connected: true };
    let stale = start_with_source(&source, start_request(&"b".repeat(40)), |_| {
        panic!("stale ref opened a browser")
    })
    .await
    .expect_err("stale ref refused");
    assert_eq!(stale.code(), "pull_request_start");
    assert_eq!(source.snapshots.load(Ordering::SeqCst), 1);
    let disconnected = StartSource { snapshots: AtomicUsize::new(0), connected: false };
    let refused = start_with_source(&disconnected, start_request(START_OID), |_| {
        panic!("disconnected account opened a browser")
    })
    .await
    .expect_err("disconnected account refused");
    assert_eq!(refused.code(), "pull_request_start");
    assert_eq!(disconnected.snapshots.load(Ordering::SeqCst), 1);
}
