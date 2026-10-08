use crate::common;

use clap::{Parser, ValueEnum};
use gitvane_cli::commands::pr::{
    PrCommand, PrStateArg, browse_command_with_source, browse_with_source,
    open_browser_url_with_launcher, start_command_with_source, start_with_source,
};
use gitvane_cli::{Cli, Command, Reply};
use gitvane_core::provider_commands::{
    ProviderCommandConnection, ProviderCommandSource, ProviderFuture,
};
use gitvane_core::repository_provider_links::{
    PullRequestStartSource, RemoteBranchReviewProviderTarget, RemoteBranchReviewSnapshot,
    RemoteBranchReviewSnapshotOutcome, RemoteBranchReviewSource, ReviewFuture,
};
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{BranchAnchor, ChangeRequest, ChangeRequestState};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryIdentity, RepositoryLocator,
};
use providers::contract::time::Timestamp;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{Page, PageCursor};
use serde_json::Value;
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderAccount, ProviderCheckPage, ProviderCommentPage, ProviderDeployment, ProviderFilePage,
    ProviderIssue, ProviderIssueState, ProviderProfile, ProviderRepository, ProviderReviewReceipt,
    ProviderTokenKind,
};
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution,
};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use store::{PullRequestObservation, PullRequestPage, PullRequestState, PullRequestSyncScope};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const REMOTE_REF: &str = "refs/remotes/origin/topic";
const REMOTE_URL: &str = "https://github.com/owner/repo.git";
const EXPECTED_STATES: usize = 4;
const START_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const START_URL: &str = "https://github.com/owner/repo/compare/main...topic";
const BROWSE_NUMBER: u64 = 17;
const BROWSE_ACCOUNT_ID: &str = "00000000000000000000000000000042";
const LAUNCHER_WAIT: Duration = Duration::from_secs(5);
const LAUNCHER_POLL: Duration = Duration::from_millis(10);
const LONG_LAUNCHER_RUN: u64 = 5;
const MAX_LAUNCH_TIME: Duration = Duration::from_secs(2);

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

    fn repository<'a>(
        &'a self,
        _: &'a RepositoryLocator,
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
                web_url: "https://evil.example.invalid/redirect".to_owned(),
                created_at: timestamp.clone(),
                updated_at: timestamp,
                native_stack: None,
            })
        })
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

fn json_command(data_dir: &Path, args: &[&str]) -> (i32, Value) {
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

fn browser_launcher(directory: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let launcher = directory.join("browser");
    let capture = directory.join("url");
    std::fs::write(&launcher, format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n", capture.display()))
        .expect("launcher");
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(&launcher).expect("launcher metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&launcher, permissions).expect("launcher executable");
    (launcher, capture)
}

fn profile() -> ProviderProfile {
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
}

#[test]
fn pr_browse_refuses_invalid_number_and_missing_connection_without_opening_browser() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app-data");
    drop(store::open_app_sql_store(&data_dir).expect("SQL store"));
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
    drop(store::open_app_sql_store(&data_dir).expect("SQL store"));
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

#[tokio::test]
async fn pr_browse_cli_success_dispatches_to_provider_and_browser() {
    let cli = Cli::try_parse_from(["gv", "pr", "browse", CONNECTION_ID, "42", "17", "--json"])
        .expect("browse command parses");
    let Command::Pr { command } = cli.command else {
        panic!("expected PR command");
    };
    assert!(command.detached());
    let directory = tempfile::tempdir().expect("directory");
    let (launcher, capture) = browser_launcher(directory.path());
    let source = browse_source(BROWSE_NUMBER, true);
    let output = browse_command_with_source(command, &source, |url| {
        open_browser_url_with_launcher(url, launcher.to_str().expect("launcher path"))
    })
    .await
    .expect("browse succeeds");
    let reply: Value =
        serde_json::from_str(&Reply::from_output(&output).to_json().expect("JSON")).expect("reply");
    assert_eq!(reply["command"], "pr.browse");
    assert_eq!(reply["result"], true);
    assert_captured_url(&capture, "https://github.com/owner/repo/pull/17");
}

#[tokio::test]
async fn pr_start_cli_success_dispatches_to_provider_and_browser() {
    let cli = Cli::try_parse_from([
        "gv",
        "pr",
        "start",
        "--remote-ref-name",
        REMOTE_REF,
        "--expected-oid",
        START_OID,
        "--json",
    ])
    .expect("start command parses");
    let Command::Pr { command } = cli.command else {
        panic!("expected PR command");
    };
    assert!(!command.detached());
    let directory = tempfile::tempdir().expect("directory");
    let (launcher, capture) = browser_launcher(directory.path());
    let source = StartSource { snapshots: AtomicUsize::new(0), connected: true };
    let output =
        start_command_with_source(command, Path::new("/repositories/project"), &source, |url| {
            open_browser_url_with_launcher(url, launcher.to_str().expect("launcher path"))
        })
        .await
        .expect("start succeeds");
    let reply: Value =
        serde_json::from_str(&Reply::from_output(&output).to_json().expect("JSON")).expect("reply");
    assert_eq!(reply["command"], "pr.start");
    assert_eq!(reply["result"], true);
    assert_eq!(source.snapshots.load(Ordering::SeqCst), 2);
    assert_captured_url(&capture, START_URL);
}

#[test]
fn browser_launcher_returns_before_a_long_running_handler_exits() {
    let directory = tempfile::tempdir().expect("directory");
    let launcher = directory.path().join("browser");
    let capture = directory.path().join("url");
    std::fs::write(
        &launcher,
        format!(
            "#!/bin/sh\nprintf '%s' \"$1\" > '{}'\nsleep {LONG_LAUNCHER_RUN}\n",
            capture.display()
        ),
    )
    .expect("launcher");
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(&launcher).expect("launcher metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&launcher, permissions).expect("launcher executable");
    let start = Instant::now();
    open_browser_url_with_launcher(START_URL, launcher.to_str().expect("launcher path"))
        .expect("browser launched");
    assert!(start.elapsed() < MAX_LAUNCH_TIME);
    assert_captured_url(&capture, START_URL);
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
