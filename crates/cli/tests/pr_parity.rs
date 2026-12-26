use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::pr::{browse_with_source, start_with_source};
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
use providers::token_scope::TokenWriteAccess;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{Page, PageCursor};
use shared_errors::Error;
use shared_types::provider::{
    ProviderCheckPage, ProviderCommentPage, ProviderFilePage, ProviderIssue, ProviderIssueState,
    ProviderPullRequestAction, ProviderPullRequestActionReceipt, ProviderRepository,
    ProviderReviewReceipt,
};
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution,
};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const REMOTE_REF: &str = "refs/remotes/origin/topic";
const REMOTE_URL: &str = "https://github.com/owner/repo.git";
const START_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const START_URL: &str = "https://github.com/owner/repo/compare/main...topic";
const BROWSE_NUMBER: u64 = 17;
const BROWSE_ACCOUNT_ID: &str = "00000000000000000000000000000042";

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
                maintainers_can_edit: None,
                head_oid: START_OID.to_owned(),
                base_oid: None,
                changed_files: None,
                commit_count: None,
                web_url: "https://evil.example.invalid/redirect".to_owned(),
                created_at: timestamp.clone(),
                updated_at: timestamp,
                native_stack: None,
                display: Default::default(),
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

    fn post_issue_comment<'a>(
        &'a self,
        _request: shared_types::provider::ProviderIssueCommentRequest,
    ) -> ProviderFuture<'a, shared_types::provider::ProviderIssueCommentOutcome> {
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

#[cfg(unix)]
#[tokio::test]
async fn start_rejects_non_utf8_repository_with_typed_path_error() {
    use std::os::unix::ffi::OsStringExt;
    let path = std::path::PathBuf::from(std::ffi::OsString::from_vec(b"/repository-\xff".to_vec()));
    let source = StartSource { snapshots: AtomicUsize::new(0), connected: true };
    let cli = Cli::try_parse_from([
        "gv",
        "pr",
        "start",
        "--remote-ref-name",
        REMOTE_REF,
        "--expected-oid",
        START_OID,
    ])
    .expect("start command");
    let gitvane_cli::commands::Command::Pr { command } = cli.command else { panic!("PR command") };
    let result =
        gitvane_cli::commands::pr::start_command_with_source(command, &path, &source, |_| {
            panic!("must not open browser")
        })
        .await;
    assert!(
        matches!(result, Err(gitvane_cli::Failure::Local(Error::RepositoryPathUnavailable { path: rejected })) if rejected == path)
    );
    assert_eq!(source.snapshots.load(Ordering::SeqCst), 0);
}
