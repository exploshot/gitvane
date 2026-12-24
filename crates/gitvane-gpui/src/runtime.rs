pub mod account_watch;
pub mod dashboard_startup;
pub mod index_ready;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::{Future, ready};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::task::{Context, Poll};

use crate::instrumentation::{
    GRAPH_PAGE_DONE_OPERATION, REPOSITORY_BRANCH_REFS_READ_EVENT, REPOSITORY_LOAD_STARTED_EVENT,
    REPOSITORY_SECONDARY_READS_EVENT, StartupClock,
};
use git_engine::{GitEnvironmentPolicy, RepositoryCredentials};
use gitvane_core::account_email_logins::{
    CachedAccountEmails, cached_account_emails, refresh_account_emails,
};
use gitvane_core::cli_provider::CreatedPullRequest;
use gitvane_core::conflict_agent::{self, ConflictAgentReadout, PausedNodeTarget};
use gitvane_core::conflict_host::{
    self, HostClient, HostDispatchError, HostHandle, HostServices, RunHost,
};
use gitvane_core::dependency_config::{self, ConfigPreview};
use gitvane_core::dependency_corpus::{AdvisoryCorpusSync, run_corpus_refresh};
use gitvane_core::dependency_local::{
    DependencyCompareOutcome, DependencyDetail, DependencyDiffSummary, InventoryDetailRequest,
    LoadedRows, MatchedInventory, ReleaseFetch, ReleaseLookup, compare_inventories,
    configured_settings, diff_summary, fetch_release_rows, inventory_detail, listed_inventory,
    matched_inventory, require_online, working_tree_summary,
};
use gitvane_core::dependency_policy::{self, PolicyChange, PolicyOutcome, read as read_policies};
use gitvane_core::flow_start;
use gitvane_core::forge_repositories::list_forge_repositories;
use gitvane_core::issue_intake::{
    IssueCursor, IssueIntake, IssueListing, IssueMarks, IssueScope, cached_provider_issue_page,
    post_provider_issue_comment, read_tracker_bindings, refresh_provider_issue_page,
};
use gitvane_core::issue_trackers::JiraIssueAction;
use gitvane_core::lfs_download::{LfsDownloads, download_lfs_object as run_lfs_download};
use gitvane_core::model_providers;
use gitvane_core::multiplan_pull_request::{
    MultiplanPullRequestRequest, prepare_multiplan_pull_request,
};
use gitvane_core::outbox_provider::{
    queue_review_submission, replay_pull_request_outbox, replay_repository_outbox,
};
use gitvane_core::provider_adapter::ProviderCommentWrite;
use gitvane_core::provider_commands::{
    ReferenceUrls, change_request_browser_url_impl, get_provider_issue_impl,
    get_provider_job_log_impl, get_provider_reference_impl, get_provider_review_files_impl,
    get_provider_review_status_impl, load_provider_review_comments_impl,
    provider_issue_browser_url_impl, repository_browser_url, repository_identity,
    run_provider_pull_request_action_impl, transition_provider_issue_impl,
    write_provider_review_comment_impl,
};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_service::{Connection, ProviderService};
use gitvane_core::pull_request_issue_links::{
    connected_pull_request_scope, set_pull_request_issue,
};
use gitvane_core::pull_request_snapshots::{LedgerSyncBudget, ProviderSnapshotSources};
use gitvane_core::pull_request_sync::SyncProgressSender;
use gitvane_core::pull_request_teams::{ConnectionViewerTeams, load_stored_viewer_teams};
use gitvane_core::remote_stacks::{adopt_remote_stack, checkout_remote_tip};
use gitvane_core::remote_worktrees::remote_worktree_listing;
use gitvane_core::repository_provider_links::{
    resolve_ownership_provider_kind, start_pull_request_url_for_local,
};
use gitvane_core::repository_pull_requests::{
    RepositoryPullRequests, RepositorySource, cached_pull_request_reference,
    load_repository_pull_requests, load_repository_pull_requests_page, repository_ci_insights,
    resolve_linked_repository, sync_repository_pull_requests,
};
use gitvane_core::review_analysis::{current_review_analysis_scope, review_mark_scope};
use gitvane_core::review_analysis_start::{
    ReviewObservers, ReviewPageSink, ReviewProgressSink, start_review_analysis,
};
use gitvane_core::review_marks::{
    clear_review_mark_impl, list_review_marks_impl, set_review_mark_impl,
};
use gitvane_core::run_host;
use gitvane_core::saved_pr_views::{
    delete_saved_pr_view_impl, list_saved_pr_views_impl, upsert_saved_pr_view_impl,
};
use gitvane_core::snapshot_quota::StoreSnapshotBudgetEnforcer;
use gitvane_core::stack_journal::block_on;
use gitvane_core::stack_panel::{self, StackImportReadout, StackPanelData};
use gitvane_core::stack_submission_session::CredentialWarningSink;
use gpui::SvgRenderer;
use providers::advisory::{FirstRequestAnnouncer, ReqwestAdvisoryTransport};
use providers::contract::time::SystemClock;
use providers::git_config_credentials::{GitConfigCredentialSource, GitConfigCredentials};
use providers::github_account_emails::EmailLoginsOutcome;
use providers::lfs::LfsProgress;
use providers::release::{RegistryReleaseTransport, ReqwestReleaseHttp};
use shared_errors::{Error, JobCancellationCause, Result, RunHostUnavailableReason};
use shared_types::ContextTargetState;
use shared_types::DependencyInsightSettings;
use shared_types::RepositoryAgentChoice;
use shared_types::WorktreeStateRead;
use shared_types::agent_bus::BusReviewBridge;
use shared_types::dependency_policy::DependencyPolicyState;
use shared_types::endpoint::{REMOTE_SCHEME, is_remote_endpoint};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowPackage};
use shared_types::forge_repository::{ForgeRepositoryPage, ForgeRepositoryQuery};
use shared_types::history_purge::{PurgeManifest, PurgeReport, PurgeRequest, RefScope};
use shared_types::history_reorder::HistoryReorderPreflight;
use shared_types::outbox::{OutboxEntry, ReplayReport};
use shared_types::pr_query::PrQueryState;
use shared_types::preview::{
    PreviewAdapterSnapshot, PreviewApproval, PreviewConfigurationEdit, PreviewExportOutcome,
    PreviewIdentity, PreviewProposal, PreviewSessionOutcome,
};
use shared_types::provider::{
    ProviderChangedFile, ProviderCheck, ProviderCommentPage, ProviderIssue,
    ProviderIssueCommentOutcome, ProviderIssueCommentRequest, ProviderIssuePage,
    ProviderIssueState, ProviderJobLog, ProviderJobLogRequest, ProviderKind,
    ProviderPullRequestActionReceipt, ProviderPullRequestActionRequest, ProviderRepository,
    ProviderReviewComment, ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewStatus,
    ProviderReviewSubmit,
};
use shared_types::pull_request_ipc::{PrPageResponse, PrSyncSummary};
use shared_types::pull_request_issue_links::PullRequestIssueScope;
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneJobUpdate, CloneStartOutcome, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use shared_types::repository_insights::{GraphDateMap, GraphDateSelection, HistorySizeOutcome};
use shared_types::repository_insights::{GraphHeatMetric, GraphHeatRange};
use shared_types::repository_insights::{OwnershipGaps, RepositoryActivity};
use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::review_marks::{ReviewMarkRequest, ReviewMarkSet};
use shared_types::saved_pr_view_ipc::{SavedPrViewInput, SavedPrViewOrigin};
use shared_types::{
    AdvisoryCorpusSyncOutcome, BranchHygieneReport, BranchIntegrationOutcome,
    BranchIntegrationPreview, BranchIntegrationRequest, BranchIntegrationSession, CommitIdentity,
    CreateLocalPullRequestRequest, DestructiveOperation, DiffContextRequest, DiffFile,
    DiffFileStats, DiffFileSummary, DiffLine, DiffTarget, DiscardListing, GraphPage,
    GraphPageRequest, GraphSeedFilter, HistorySearchHit, HistorySearchOutcome,
    HistorySearchRequest, IssueTransition, JobId, JobProgress, LfsDownloadRequest,
    LfsDownloadResult, LocalPullRequestCreateOutcome, LocalPullRequestCreateRefusal,
    LocalPullRequestId, LocalPullRequestSource, MergeConflict, MergeRecoveryToken,
    OperationConsequence, ProjectFileWrite, RebasePlan, RebaseRecoveryEntry,
    RepositoryCommandOptions, RepositorySettings, RepositoryStatus, ReviewAnalysisManifest,
    ReviewAnalysisPage, ReviewAnalysisScope, ReviewRepositoryProgress, StackListing,
    SubmoduleInspection, SuggestionApplyRequest, SwitchWithChangesOutcome,
    SwitchWithChangesRequest, SyncAdvisoryCorpusRequest, UassetSummaryRead, WorkingFileRead,
    WorkingFileSave, WorkingFileSaveRequest, WorkspaceReview,
};
use shared_types::{
    AgentRunId, AgentWorktreeLease, BranchRef, CiInsights, ConflictAgentProposal,
    RepositoryTrackerBinding, TrackerIssueOutcome,
};
use shared_types::{
    BumpTarget, DependencyBumpPlan, DependencyIdentity, DependencyInsight, DependencyOriginOutcome,
    DependencyRevision, DependencyUsageQuery,
};
use shared_types::{FileBlame, FileHistoryEntry};
use shared_types::{StashEntry, SubmoduleListing, SubtreeListing, Worktree};
use tokio::runtime::Handle;
use tokio::sync::{Notify, Semaphore, broadcast, mpsc, watch};
use tokio::task::JoinHandle;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_leases::parse_agent_lease_id;
use workspace_runtime::agent_runs::{IsolationPreflight, RunServices};
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::build_window::{DueBuildReport, run_all_due_builds};
use workspace_runtime::clone_operation::CloneProgressPublisher;
use workspace_runtime::code_index::{CodeIndexReport, CodeSearchReport, MAX_CODE_SEARCH_LIMIT};
use workspace_runtime::commit_diff::{commit_diff_target, diff_path_matches};
use workspace_runtime::conflict_agent::ConflictAgentAdmission;
use workspace_runtime::credential_settlement::CredentialSettlement;
use workspace_runtime::dashboard::{
    DashboardFailure, DashboardService, DashboardSnapshot, READS_FAILURE_SOURCE, RowFailureSource,
};
use workspace_runtime::dashboard_reopen::{RemoteReopen, ReopenOutcome};
use workspace_runtime::dashboard_session::{DashboardSession, ProviderAccounts};
use workspace_runtime::dashboard_watch::DashboardWatches;
use workspace_runtime::dependency_reads::{
    fetch_dependency_bump_plan, fetch_dependency_locations, fetch_dependency_origin,
    fetch_dependency_paths, fetch_dependency_tree, fetch_dependency_usages,
};
use workspace_runtime::flow_execution::FlowNodeRunner;
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::history_reorder::history_reorder_preflight;
use workspace_runtime::history_reveal::{
    RevealOutcome, index_page, open_index, reveal_window, unreachable_commits,
};
use workspace_runtime::jobs::{JobLane, MutationInterruption, ReadStarted, announcing_start};
use workspace_runtime::local_clone::{LocalCloneConsent, LocalCloneRegistry};
use workspace_runtime::local_review_quality;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::open_reviews::{OpenReviewEnforcer, OpenReviews};
use workspace_runtime::operational_repository::RepositoryGrantList;
use workspace_runtime::preview::{PreviewPairStart, PreviewReview, PreviewService};
use workspace_runtime::pull_request_snapshot::{SnapshotPriority, stored_files_at_head};
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;
use workspace_runtime::pull_request_sync_coordinator::{PullRequestSyncCoordinator, SyncEvent};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_watch_hub::{HubSubscription, RepositoryWatchHub};
use workspace_runtime::review_inventory::LocalReviewFile;
use workspace_runtime::review_precompute::in_background_lane;
use workspace_runtime::transport::{TransportOperation, TransportResult};
use workspace_runtime::workdir_files::{
    WorkdirFileAction, open_in_system, open_workdir_file, reveal_in_system, reveal_workdir_file,
};

use crate::jobs::{is_cancelled, retry_superseded};
use crate::model::{
    AccountViews, ConversationComment, DiffRead, ExploreData, ExploreKind, FileState, FlowDecision,
    ImageNotice, ImagePreview, InspectionRequest, Listing, LoadedImage, LocalPullRequestDraft,
    MarkChange, PageRequest, ParsedSources, PictureId, PreviewTarget, ProviderReference,
    PullRequestCheckoutTarget, RangeSummary, RepositoryData, RepositoryOfflineMarks,
    ReviewMarksSnapshot, ReviewTarget, RunGroup, SourceOrigin, SourceRequest, SourceSyntax,
    StackOutcome, StackPlan, SubmodulePage, commit_range, conversation_comments, image_preview,
};
use crate::preview_host::{self, PreviewHost};
use crate::pull_requests::{
    OfflineSet, ProviderRequestMode, load_offline_marks, load_outbox_entries, open_review_snapshot,
    provider_offline_syncer, release_offline_set, resolve_outbox_operation,
    sync_listed_pull_requests, take_offline_set,
};
use crate::remote::RemoteRuntime;
use workspace_runtime::pull_request_offline::{
    OfflineRelease, OfflineReport, stored_review_comments,
};

mod branch_review;
pub mod companion;
pub mod jira_media;
mod local_review;
mod pull_request_checkout;
mod review_drafts;
pub(crate) mod review_hotspots;
mod team_document;

const HISTORY_RANGE_LIMIT: u32 = 200;
const HEAD_REVISION: &str = "HEAD";
const DIFF_SUMMARY_WITHOUT_PATH: &str = "diff summary names neither an old nor a new path";
const DIVERGENCE_RETRY_LIMIT: u32 = 1;
const PROVIDER_REFERENCE_OPERATION: &str = "provider_reference";
const RUN_HOST_OPERATION: &str = "run_host";
const WATCH_OPERATION: &str = "repository_watch";
const PANE_LAYOUT_OPERATION: &str = "repository_pane_layout";
const PICTURE_OPERATION: &str = "read_picture";
static PICTURE_SLOTS: Semaphore = Semaphore::const_new(2);
const HIGHLIGHT_OPERATION: &str = "diff_highlight_sources";
const EXPLORER_SECTIONS_PATCH_FIELD: &str = "explorerSections";
const BRANCH_INTEGRATION_SETTINGS_OPERATION: &str = "branch_integration_settings";
const DEPENDENCY_OPERATION: &str = "dependency_summary";
const FLOW_ISOLATION_OPERATION: &str = "flow_isolation_preflight";
const DEPENDENCY_SYNC_OPERATION: &str = "dependency_corpus_sync";
const DEPENDENCY_CONFIG_OPERATION: &str = "dependency_config";
const DEPENDENCY_RELEASE_OPERATION: &str = "dependency_releases";
const DEPENDENCY_RELEASE_SUPERSEDED: &str = "superseded by a newer release fetch";
const LOCAL_PR_ID_PREFIX: &str = "local-";
const COMMENT_PAGES_QUERY_KEY: &str = "review-comment-pages";
const COMMENT_PAGES_CLOSED: &str = "review comment pages are no longer awaited";
const WORKDIR_FILE_OPERATION: &str = "workdir_file_path";
const CORPUS_EVENTS_CLOSED: &str = "the dependency corpus event receiver closed";
const DEPENDENCY_SOURCE_MISSING: &str = "dependency insights are not configured";
const RUNTIME_TASK_FAILED: &str = "dashboard runtime task did not complete";
const PROVIDERS_UNAVAILABLE: &str = "repository providers are not configured";
const REVIEW_ANALYSIS_TABLE: &str = "review_analysis";
const REVIEW_ANALYSIS_PAGE_ABSENT: &str = "a stored review analysis page is absent";

const CLONE_UNAVAILABLE: &str = "local clones are not configured";
const CLONE_PROGRESS_DELIVERY_FAILED: &str = "local clone progress receiver closed";
const PREVIEW_SERVICE_UNAVAILABLE: &str = "pull request previews are not configured";
const ISSUE_INTAKE_UNAVAILABLE: &str = "issue intake is not configured";
const GRAPH_POSITION_UNRESOLVED: &str =
    "the selected date range has no commit at its first position";
const EXPORT_OPERATION: &str = "export_text";
const READ_PATCH_OPERATION: &str = "read_patch_file";
const STACK_PLAN_TRUNK_OPERATION: &str = "read_stack_plan_trunk";
const PATCH_FILE_NOT_REGULAR: &str = "the patch source is not a regular file";
const PATCH_FILE_TOO_LARGE: &str = "the patch file exceeds the size limit";
const CREDENTIAL_WARNING_DROPPED: &str = "credential warning receiver closed";
const REPOSITORY_PATH_NOT_TEXT: &str = "repository path is not valid text";

pub fn credential_warning_sink() -> (CredentialWarningSink, mpsc::UnboundedReceiver<String>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let sink: CredentialWarningSink = Arc::new(move |warning| {
        if let Err(error) = sender.send(warning) {
            tracing::warn!(%error, "{CREDENTIAL_WARNING_DROPPED}");
        }
    });
    (sink, receiver)
}

pub fn drain_warnings(mut receiver: mpsc::UnboundedReceiver<String>) -> Vec<String> {
    std::iter::from_fn(|| receiver.try_recv().ok()).collect()
}

fn create_refusal(reason: &LocalPullRequestCreateRefusal) -> &'static str {
    match reason {
        LocalPullRequestCreateRefusal::Busy => crate::copy::REPO_PR_LOCAL_BUSY,
        LocalPullRequestCreateRefusal::AlreadyExists { .. } => crate::copy::REPO_PR_LOCAL_EXISTS,
    }
}

async fn target_scope(
    environment: &ProviderEnvironment,
    target: ReviewTarget,
) -> Result<PullRequestIssueScope> {
    connected_pull_request_scope(
        environment.provider(),
        &target.connection_id,
        target.remote_id,
        target.number,
    )
    .await
}

async fn tracker_bindings(
    session: &Arc<DashboardSession>,
    issues: &IssueIntake,
    path: &Path,
) -> Result<Vec<RepositoryTrackerBinding>> {
    let sources = read_retried(
        session,
        path,
        ReadOperation::IssuePrefixSources {},
        ReadResult::into_issue_prefix_sources,
    )
    .await?;
    read_tracker_bindings(issues, path_text(path)?, sources).await
}

async fn open_tracked_issue(
    session: Arc<DashboardSession>,
    issues: Result<Arc<IssueIntake>>,
    path: PathBuf,
    issue_id: String,
    connection_id: String,
) -> Result<()> {
    let issues = issues?;
    let repository = path_text(&path)?;
    let configured = tracker_bindings(&session, &issues, &path).await?;
    issues.open(repository, &connection_id, &issue_id, configured).await
}

fn comment_pages_closed() -> Error {
    Error::JobCancelled {
        query_key: COMMENT_PAGES_QUERY_KEY.to_owned(),
        sequence: 0,
        reason: COMMENT_PAGES_CLOSED.to_owned(),
        cause: JobCancellationCause::RequestedByUser,
    }
}

fn repository_text(path: &Path) -> Result<&str> {
    local_path(path)?;
    path_text(path)
}

pub(crate) fn path_text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_TEXT.to_owned() })
}

fn saved_view_state(
    store: &store::SqlStore,
    path: &Path,
) -> Result<Option<shared_types::WorktreeViewState>> {
    let read = store::get_worktree_view_state(store, path)?;
    match (read.state, read.recovery) {
        (Some(state), _) => Ok(Some(state)),
        (None, Some(unreadable)) => Err(unreadable),
        (None, None) => Ok(None),
    }
}

fn review_analysis_page_absent() -> Error {
    Error::RecordNotFound {
        table: REVIEW_ANALYSIS_TABLE,
        detail: REVIEW_ANALYSIS_PAGE_ABSENT.to_owned(),
    }
}

fn agent_bus_unavailable() -> Error {
    Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::InitializationFailed }
}

async fn complete_review_analysis(
    review: &WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
) -> Result<Option<(ReviewAnalysisScope, ReviewAnalysisManifest)>> {
    let scope = match current_review_analysis_scope(review, store, provider).await {
        Ok(scope) => scope,
        Err(Error::RecordNotFound { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let manifest = store.get_review_analysis_manifest(scope.clone()).await?;
    Ok(manifest.filter(|manifest| manifest.complete).map(|manifest| (scope, manifest)))
}

async fn each_stored_page(
    store: &Arc<store::SqlStore>,
    scope: &ReviewAnalysisScope,
    manifest: &ReviewAnalysisManifest,
    mut visit: impl FnMut(ReviewAnalysisPage) -> Result<()>,
) -> Result<()> {
    let mut read = 0;
    let mut ordinal = Some(0);
    while let Some(current) = ordinal.filter(|_| read < manifest.stack_ids.len()) {
        let page = store
            .get_review_analysis_page(scope.clone(), current)
            .await?
            .ok_or_else(review_analysis_page_absent)?;
        ordinal = page.next_ordinal;
        read += 1;
        visit(page)?;
    }
    Ok(())
}

fn forward_page(
    pages: &mpsc::UnboundedSender<ReviewAnalysisPage>,
    page: ReviewAnalysisPage,
) -> Result<()> {
    pages.send(page).map_err(|_| Error::ReviewAnalysisCancelled)
}

pub use team_document::{PresenceTick, SyncTick, TeamDocumentRuntime};

pub type RuntimeFuture<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;
pub type OpenedRepository = (PathBuf, Option<String>);
pub type OpenFuture = RuntimeFuture<OpenedRepository>;

pub trait RepositoryActions: Send + Sync + 'static {
    fn open(&self, path: PathBuf) -> OpenFuture;
    fn remove(&self, path: String) -> RuntimeFuture<RecentRepositoryEntry>;
    fn restore(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<Option<String>>;
    fn relocate(&self, path: String, to: PathBuf) -> RuntimeFuture<()>;
    fn pinned(&self) -> RuntimeFuture<HashSet<String>>;
    fn set_pinned(&self, path: String, pinned: bool) -> RuntimeFuture<HashSet<String>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusRequest {
    Passive,
    Explicit,
}

pub struct SessionActions(pub Arc<DashboardSession>);

impl RepositoryActions for SessionActions {
    fn open(&self, path: PathBuf) -> OpenFuture {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.open_recorded(path).await })
    }

    fn remove(&self, path: String) -> RuntimeFuture<RecentRepositoryEntry> {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.remove_recent(&path).await })
    }

    fn relocate(&self, path: String, to: PathBuf) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.relocate_recent(&path, to).await })
    }

    fn restore(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<Option<String>> {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.restore_recent(entry).await })
    }

    fn pinned(&self) -> RuntimeFuture<HashSet<String>> {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.pinned().await })
    }

    fn set_pinned(&self, path: String, pinned: bool) -> RuntimeFuture<HashSet<String>> {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.set_pinned(&path, pinned).await })
    }
}

pub(crate) fn is_remote_path(path: &Path) -> bool {
    path.to_str().is_some_and(is_remote_endpoint)
}

pub(crate) fn local_path(path: &Path) -> Result<()> {
    if is_remote_path(path) {
        Err(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME })
    } else {
        Ok(())
    }
}

fn repository_path_str(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.to_path_buf() })
}

async fn run_mutations(
    session: &DashboardSession,
    path: PathBuf,
    operations: Vec<MutationOperation>,
    stop_at_failure: bool,
) -> Vec<Result<MutationResult>> {
    let mut results = Vec::with_capacity(operations.len());
    for operation in operations {
        let result = session.mutate(path.clone(), operation).await;
        let failed = result.is_err();
        results.push(result);
        if failed && stop_at_failure {
            break;
        }
    }
    results
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub struct ReadFuture<T> {
    pub started: Arc<Notify>,
    pub work: RuntimeFuture<T>,
}

impl<T> Future for ReadFuture<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.work.as_mut().poll(cx)
    }
}

pub trait ReadStart {
    fn read_start(&self) -> Option<Arc<Notify>>;
}

impl<T> ReadStart for RuntimeFuture<T> {
    fn read_start(&self) -> Option<Arc<Notify>> {
        None
    }
}

impl<T> ReadStart for ReadFuture<T> {
    fn read_start(&self) -> Option<Arc<Notify>> {
        Some(Arc::clone(&self.started))
    }
}

fn spawned<T: Send + 'static>(
    handle: &Handle,
    task: impl Future<Output = Result<T>> + Send + 'static,
    abort_on_drop: bool,
) -> ReadFuture<T> {
    let started = Arc::new(Notify::new());
    let announce: ReadStarted = {
        let started = Arc::clone(&started);
        Arc::new(move || started.notify_one())
    };
    let joined = handle.spawn(announcing_start(announce, task));
    let abort = abort_on_drop.then(|| AbortOnDrop(joined.abort_handle()));
    let work = Box::pin(async move {
        let _held = abort;
        joined
            .await
            .map_err(|error| Error::Ipc { detail: format!("{RUNTIME_TASK_FAILED}: {error}") })?
    });
    ReadFuture { started, work }
}

pub fn run_on<T: Send + 'static>(
    handle: &Handle,
    task: impl Future<Output = Result<T>> + Send + 'static,
) -> RuntimeFuture<T> {
    spawned(handle, task, false).work
}

pub fn run_read_on<T: Send + 'static>(
    handle: &Handle,
    task: impl Future<Output = Result<T>> + Send + 'static,
) -> RuntimeFuture<T> {
    spawned(handle, task, true).work
}

pub fn both_started<A: Send + 'static, B: Send + 'static>(
    first: ReadFuture<A>,
    second: ReadFuture<B>,
) -> ReadFuture<(Result<A>, Result<B>)> {
    let started = Arc::new(Notify::new());
    let announce = Arc::clone(&started);
    let (first_started, second_started) = (Arc::clone(&first.started), Arc::clone(&second.started));
    let work = Box::pin(async move {
        let results = async { (first.await, second.await) };
        let both = async {
            tokio::join!(first_started.notified(), second_started.notified());
            announce.notify_one();
        };
        tokio::pin!(results, both);
        let mut announced = false;
        loop {
            tokio::select! {
                () = &mut both, if !announced => announced = true,
                pair = &mut results => return Ok(pair),
            }
        }
    });
    ReadFuture { started, work }
}

pub fn run_started_on<T: Send + 'static>(
    handle: &Handle,
    task: impl Future<Output = Result<T>> + Send + 'static,
) -> ReadFuture<T> {
    spawned(handle, task, true)
}

async fn source_text(
    session: &Arc<DashboardSession>,
    path: PathBuf,
    origin: SourceOrigin,
) -> Result<Option<String>> {
    Ok(match origin {
        SourceOrigin::Blob(object) => {
            let read = ReadOperation::ReadObject { object, content: true };
            match session.load(path, read).await {
                Err(Error::FileInspectionRefused { .. }) => None,
                read => Some(read?.into_read_object()?.pretty),
            }
        }
        SourceOrigin::WorkingFile(file) => {
            let read = ReadOperation::WorkingFile { path: file };
            match session.load(path, read).await?.into_working_file()? {
                WorkingFileRead::Editable { content, .. } => Some(content),
                WorkingFileRead::Unavailable { .. } => None,
            }
        }
        SourceOrigin::Revision { revision, path: file } => {
            revision_text(session, path, revision, file).await?
        }
        SourceOrigin::ForkPoint { base, head, path: file } => {
            let read = ReadOperation::ResolveMergeBase { base_sha: base, head_sha: head };
            let fork = session.load(path.clone(), read).await?.into_resolve_merge_base()?;
            revision_text(session, path, fork, file).await?
        }
    })
}

async fn revision_text(
    session: &Arc<DashboardSession>,
    path: PathBuf,
    revision: String,
    file: String,
) -> Result<Option<String>> {
    let read = ReadOperation::FileAtRevision { path: file, revision };
    match session.load(path, read).await {
        Err(Error::RevisionFileNotFound { .. } | Error::FileInspectionRefused { .. }) => Ok(None),
        read => Ok(String::from_utf8(read?.into_file_at_revision()?).ok()),
    }
}

async fn read_superseding(
    session: &Arc<DashboardSession>,
    path: PathBuf,
    operation: ReadOperation,
) -> Result<ReadResult> {
    retry_superseded(|| {
        let session = Arc::clone(session);
        let path = path.clone();
        let operation = operation.clone();
        Box::pin(async move { session.read(path, operation).await })
    })
    .await
}

trait Load {
    async fn load(&self, path: PathBuf, operation: ReadOperation) -> Result<ReadResult>;
}

impl Load for Arc<DashboardSession> {
    async fn load(&self, path: PathBuf, operation: ReadOperation) -> Result<ReadResult> {
        let mut failures = 0;
        loop {
            match read_superseding(self, path.clone(), operation.clone()).await {
                Err(error)
                    if error.is_transient_read_failure()
                        && failures < crate::theme::READ_FAILURE_RETRIES =>
                {
                    failures += 1;
                    tokio::time::sleep(crate::theme::READ_FAILURE_RETRY_DELAY).await;
                }
                result => return result,
            }
        }
    }
}

async fn read_retried<T: Send + 'static>(
    session: &Arc<DashboardSession>,
    path: &Path,
    operation: ReadOperation,
    extract: fn(ReadResult) -> Result<T>,
) -> Result<T> {
    extract(session.load(path.to_path_buf(), operation).await?)
}

pub struct DeferredListings {
    pub tags: Listing<Vec<String>>,
    pub worktrees: Listing<Vec<Worktree>>,
    pub submodules: Listing<SubmoduleListing>,
}

async fn read_listing<T: Send + 'static>(
    session: &Arc<DashboardSession>,
    path: &Path,
    operation: ReadOperation,
    extract: fn(ReadResult) -> Result<T>,
) -> Listing<T> {
    Listing::from_read(read_retried(session, path, operation, extract).await)
}

async fn read_worktree_listing(
    session: &Arc<DashboardSession>,
    path: &Path,
) -> Listing<Vec<Worktree>> {
    let read =
        read_retried(session, path, ReadOperation::Worktrees {}, ReadResult::into_list_worktrees)
            .await;
    Listing::from_read(remote_worktree_listing(path, read))
}

async fn discover_lease_host() -> Result<Option<HostClient>> {
    HostClient::discover(app_data_dir()?).await
}

async fn read_agent_leases(path: PathBuf) -> Result<Vec<AgentWorktreeLease>> {
    match discover_lease_host().await? {
        Some(host) => match host.agent_leases(path).await {
            Err(error) if error.repository_not_open() => Ok(Vec::new()),
            listed => listed.map_err(lease_host_error),
        },
        None => Ok(Vec::new()),
    }
}

fn lease_host_error(error: HostDispatchError) -> Error {
    match error {
        HostDispatchError::Unavailable(error) => error,
        HostDispatchError::Failure(failure) => Error::Validation { reason: failure.message },
    }
}

async fn diff_of_file(
    session: &Arc<DashboardSession>,
    path: PathBuf,
    target: DiffTarget,
    file: String,
    ignore_whitespace: bool,
) -> Result<DiffFile> {
    let read = ReadOperation::DiffPath { target, path: file.clone(), ignore_whitespace };
    let files = session.load(path, read).await?.into_diff_path()?;
    git_engine::select_diff_file(files, &file)
}

async fn with_configured_refspecs(
    session: &DashboardSession,
    path: &Path,
    operation: TransportOperation,
) -> Result<TransportOperation> {
    match operation {
        TransportOperation::Fetch { mut request } if request.refspecs.is_empty() => {
            let read =
                ReadOperation::ConfiguredFetchRefspecs { remote_name: request.remote_name.clone() };
            request.refspecs =
                session.read(path.to_path_buf(), read).await?.into_configured_fetch_refspecs()?;
            Ok(TransportOperation::Fetch { request })
        }
        operation => Ok(operation),
    }
}

pub type CloneUpdates = mpsc::UnboundedReceiver<CloneJobUpdate>;

struct CloneUpdateSink(mpsc::UnboundedSender<CloneJobUpdate>);

impl CloneProgressPublisher for CloneUpdateSink {
    fn publish(&self, _: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()> {
        self.0
            .send(update)
            .map_err(|_| Error::Ipc { detail: CLONE_PROGRESS_DELIVERY_FAILED.to_owned() })
    }
}

pub struct LocalClones {
    registry: LocalCloneRegistry,
    store: Arc<store::SqlStore>,
}

impl LocalClones {
    pub fn new(registry: LocalCloneRegistry, store: Arc<store::SqlStore>) -> Self {
        Self { registry, store }
    }

    fn start(&self, request: RemoteCloneRequest) -> Result<(CloneStartOutcome, CloneUpdates)> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let started = self.registry.start_with_store(
            request,
            Arc::new(CloneUpdateSink(sender)),
            LocalCloneConsent::Granted,
            Arc::clone(&self.store),
            store::DurableGrantee::Gui,
        )?;
        Ok((started, receiver))
    }

    fn cancel(&self, job_id: &RemoteCloneJobId) -> Result<CloneCancelOutcome> {
        self.registry.cancel(job_id)
    }
}

fn spawn_refresh(handle: &Handle, service: DashboardService) {
    handle.spawn(async move {
        service.refresh().await;
    });
}

fn spawn_fresh_refresh(handle: &Handle, service: DashboardService) {
    handle.spawn(async move {
        if let Err(error) = service.invalidate_reads() {
            service
                .set_watch_failure(READS_FAILURE_SOURCE.to_owned(), DashboardFailure::from(&error));
            return;
        }
        service.refresh().await;
    });
}

fn spawn_path_refresh(handle: &Handle, service: DashboardService, path: String) {
    handle.spawn(async move {
        if let Err(error) = service.invalidate_path(&path) {
            service.set_watch_failure(path.clone(), DashboardFailure::from(&error));
            return;
        }
        service.refresh().await;
    });
}

#[derive(Clone)]
pub struct DashboardRuntime {
    handle: Handle,
    service: DashboardService,
    reopen: Arc<RemoteReopen>,
    actions: Arc<dyn RepositoryActions>,
    clones: Option<Arc<LocalClones>>,
    suspended: Arc<AtomicBool>,
    watches: DashboardWatches,
}

impl DashboardRuntime {
    pub fn new(
        handle: Handle,
        service: DashboardService,
        reopen: Arc<RemoteReopen>,
        actions: Arc<dyn RepositoryActions>,
        hub: RepositoryWatchHub,
    ) -> Self {
        let watches = DashboardWatches::new(handle.clone(), service.clone(), hub);
        Self { handle, service, reopen, actions, clones: None, suspended: Arc::default(), watches }
    }

    pub fn with_clones(mut self, clones: LocalClones) -> Self {
        self.clones = Some(Arc::new(clones));
        self
    }

    pub fn pinned(&self) -> RuntimeFuture<HashSet<String>> {
        self.run(self.actions.pinned())
    }

    pub fn set_pinned(&self, path: String, pinned: bool) -> RuntimeFuture<HashSet<String>> {
        self.run(self.actions.set_pinned(path, pinned))
    }

    pub fn start_clone(
        &self,
        request: RemoteCloneRequest,
    ) -> RuntimeFuture<(CloneStartOutcome, CloneUpdates)> {
        let clones = self.clones.clone();
        self.run(async move {
            clones
                .ok_or_else(|| Error::Validation { reason: CLONE_UNAVAILABLE.to_owned() })?
                .start(request)
        })
    }

    pub fn cancel_clone(&self, job_id: RemoteCloneJobId) -> RuntimeFuture<CloneCancelOutcome> {
        let clones = self.clones.clone();
        self.run(async move {
            clones
                .ok_or_else(|| Error::Validation { reason: CLONE_UNAVAILABLE.to_owned() })?
                .cancel(&job_id)
        })
    }

    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    pub fn from_session(handle: Handle, session: Arc<DashboardSession>) -> Self {
        let registry =
            LocalCloneRegistry::new(session.repository_scope(), Arc::new(GitConfigCredentials));
        let clones = LocalClones::new(registry, session.store());
        Self::new(
            handle,
            session.service().clone(),
            session.reopen(),
            Arc::new(SessionActions(Arc::clone(&session))),
            session.watch_hub(),
        )
        .with_clones(clones)
    }

    fn run<T: Send + 'static>(
        &self,
        task: impl Future<Output = Result<T>> + Send + 'static,
    ) -> RuntimeFuture<T> {
        run_on(&self.handle, task)
    }

    pub fn subscribe(&self) -> watch::Receiver<DashboardSnapshot> {
        self.service.subscribe()
    }

    pub fn activate(&self) {
        let service = self.service.clone();
        self.handle.spawn(async move {
            service.activate().await;
        });
    }

    pub fn deactivate(&self) -> JoinHandle<()> {
        let service = self.service.clone();
        self.handle.spawn(async move {
            service.deactivate().await;
        })
    }

    pub fn refresh(&self) {
        if !self.suspended.load(Ordering::Acquire) {
            spawn_refresh(&self.handle, self.service.clone());
        }
    }

    pub fn refresh_path(&self, path: String) {
        if !self.suspended.load(Ordering::Acquire) {
            spawn_path_refresh(&self.handle, self.service.clone(), path);
        }
    }

    pub fn refresh_fresh(&self) {
        if !self.suspended.load(Ordering::Acquire) {
            spawn_fresh_refresh(&self.handle, self.service.clone());
        }
    }

    pub fn follow_snapshot(&self) {
        self.watches.reconcile();
    }

    pub fn set_suspended(&self, suspended: bool) {
        self.service.set_shown(!suspended);
        self.watches.set_shown(!suspended);
        if self.suspended.swap(suspended, Ordering::AcqRel) && !suspended {
            spawn_refresh(&self.handle, self.service.clone());
        }
    }

    pub fn reopen_remote(&self, path: String) -> RuntimeFuture<ReopenOutcome> {
        let reopen = Arc::clone(&self.reopen);
        self.run(async move { Ok(reopen.reopen(&path).await) })
    }

    pub fn open_repository(&self, path: PathBuf) -> OpenFuture {
        self.run(self.actions.open(path))
    }

    pub fn remove_recent(&self, path: String) -> RuntimeFuture<RecentRepositoryEntry> {
        self.run(self.actions.remove(path))
    }

    pub fn relocate_recent(&self, path: String, to: PathBuf) -> RuntimeFuture<()> {
        self.run(self.actions.relocate(path, to))
    }

    pub fn restore_recent(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<Option<String>> {
        self.run(self.actions.restore(entry))
    }

    pub fn report_row_failure(&self, path: &str, source: RowFailureSource, error: &Error) {
        self.service.report_row_failure(path, source, error);
    }

    pub fn clear_row_failure(&self, path: &str) -> bool {
        self.service.clear_row_failure(path)
    }
}

fn conflict_agent_admission(
    session: &DashboardSession,
    path: &Path,
) -> Result<ConflictAgentAdmission> {
    let scope = session.repository_scope();
    ConflictAgentAdmission::new(Arc::clone(&scope), scope.admit(path)?)
}

fn conflict_agent_profile_root() -> Result<PathBuf> {
    Ok(model_providers::model_provider_profile_root(&workspace_runtime::app_data::app_data_dir()?))
}

#[derive(Default)]
struct RunServicesSlot {
    cell: OnceLock<Arc<RunServices>>,
    bus: Option<BusService>,
}

struct RuntimeLfsProgress {
    cancelled: Arc<AtomicBool>,
}

impl LfsProgress for RuntimeLfsProgress {
    fn received(&self, _bytes: u64) {}

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

async fn repository_source(
    session: &Arc<DashboardSession>,
    path: PathBuf,
) -> Result<RepositorySource> {
    if !is_remote_path(&path) {
        return Ok(RepositorySource::Local(path));
    }
    let remotes = session
        .load(path, ReadOperation::ResolveRepositoryProviderLink {})
        .await?
        .into_resolve_repository_provider_link()?;
    Ok(RepositorySource::Remote { remotes })
}

async fn linked_connection(
    providers: Option<RepositoryProviders>,
    source: impl Future<Output = Result<RepositorySource>>,
) -> Result<Option<(ProviderRepository, Arc<Connection>)>> {
    let Some(providers) = providers else {
        return Ok(None);
    };
    let Some(repository) = resolve_linked_repository(&providers.environment, source.await?).await?
    else {
        return Ok(None);
    };
    let connection = providers.environment.provider().connection(&repository.connection_id).await?;
    Ok(Some((repository, connection)))
}

fn live_runner(
    slot: &RunServicesSlot,
    session: &DashboardSession,
    repository_path: &str,
) -> Result<Arc<dyn FlowNodeRunner>> {
    let services = resolve_run_services(slot, session)?;
    let guest = flow_start::installed_check_guest(services.as_ref(), repository_path)?;
    Ok(flow_start::live_flow_runner(services, session.store(), guest, session.repository_scope()))
}

fn resolve_run_services(
    slot: &RunServicesSlot,
    session: &DashboardSession,
) -> Result<Arc<RunServices>> {
    if let Some(services) = slot.cell.get() {
        return Ok(Arc::clone(services));
    }
    let built = gitvane_core::agent_run_setup::build_local_run_services(
        session.store(),
        session.repository_scope(),
        session.scheduler(),
        gitvane_core::agent_run_setup::discover_packaged_resource_directory(),
        slot.bus.clone(),
    )?;
    Ok(Arc::clone(slot.cell.get_or_init(|| built)))
}

async fn active_agent_runs(
    slot: &RunServicesSlot,
    session: &DashboardSession,
    path: PathBuf,
) -> Result<Vec<(AgentRunId, u64)>> {
    local_path(&path)?;
    let repository = repository_path_str(&path)?;
    let services = resolve_run_services(slot, session)?;
    let page = services.list(repository, None, store::AGENT_RUN_PAGE_LIMIT).await?;
    Ok(page
        .rows()
        .iter()
        .filter(|run| RunGroup::of(run.state) != RunGroup::Finished)
        .map(|run| (run.run_id, run.revision))
        .collect())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StopActiveRunsOutcome {
    pub stopped: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseSource {
    Cache,
    Registry,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WatchBaseline {
    refs: git_engine::RepositoryWatchSnapshot,
    token: String,
}

impl WatchBaseline {
    pub fn holds(&self, current: &Self) -> bool {
        !self.refs.truncated && self == current
    }
}

pub struct SavedGraphView {
    pub pinned_ref: Option<String>,
    pub open_summary: Option<shared_types::RepositoryOpenSummary>,
    pub seed_filter: Option<GraphSeedFilter>,
}

#[derive(Clone)]
pub struct RepositoryRuntime {
    pub(crate) handle: Handle,
    pub(crate) session: Arc<DashboardSession>,
    remote: Option<Arc<RemoteRuntime>>,
    issues: Option<Arc<IssueIntake>>,
    providers: Option<RepositoryProviders>,
    dependencies: Option<Arc<DependencySource>>,
    preview: Option<Arc<PreviewHost>>,
    run_services: Arc<RunServicesSlot>,
    watches: RepositoryWatchHub,
    lfs_downloads: Arc<LfsDownloads>,
}

pub enum CorpusRefreshEvent {
    Syncing,
    Settled {
        ecosystem: Option<shared_types::Ecosystem>,
        result: Result<Option<AdvisoryCorpusSyncOutcome>>,
    },
}

async fn summary_context(
    source: Option<Arc<DependencySource>>,
) -> Result<(Arc<DependencySource>, DependencyInsightSettings)> {
    let source =
        source.ok_or_else(|| Error::Ipc { detail: DEPENDENCY_SOURCE_MISSING.to_owned() })?;
    let store = Arc::clone(&source.store);
    let settings = run_blocking(DEPENDENCY_OPERATION, move || configured_settings(&store)).await?;
    Ok((source, settings))
}

struct DependencySource {
    store: Arc<store::SqlStore>,
    directory: PathBuf,
}

#[derive(Clone)]
struct RepositoryProviders {
    environment: Arc<ProviderEnvironment>,
    cache: Arc<store::StoreHandle>,
    sync: Arc<PullRequestSyncCoordinator>,
    open_reviews: Arc<OpenReviews>,
}

impl RepositoryProviders {
    fn open_reviews(&self) -> Arc<OpenReviews> {
        Arc::clone(&self.open_reviews)
    }
}

pub struct ConversationReads {
    pub stored: RuntimeFuture<Vec<ConversationComment>>,
    pub live: RuntimeFuture<Vec<ConversationComment>>,
}

pub struct ReviewStream {
    pub key: PullRequestSnapshotKey,
    pub events: broadcast::Receiver<SyncEvent>,
}

#[derive(Debug, Clone)]
pub struct DependencyDetailRequest {
    pub path: PathBuf,
    pub head: String,
    pub base: Option<String>,
    pub manifest: String,
    pub scan: bool,
    pub loaded: Option<LoadedRows>,
}

impl RepositoryRuntime {
    fn on_session<T, Fut>(
        &self,
        body: impl FnOnce(Arc<DashboardSession>) -> Fut,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        run_on(&self.handle, body(Arc::clone(&self.session)))
    }

    fn on_session_read<T, Fut>(
        &self,
        body: impl FnOnce(Arc<DashboardSession>) -> Fut,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        run_read_on(&self.handle, body(Arc::clone(&self.session)))
    }

    fn on_session_started<T, Fut>(
        &self,
        body: impl FnOnce(Arc<DashboardSession>) -> Fut,
    ) -> ReadFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        run_started_on(&self.handle, body(Arc::clone(&self.session)))
    }

    pub(crate) fn read_operation<T: Send + 'static>(
        &self,
        path: PathBuf,
        operation: ReadOperation,
        convert: fn(ReadResult) -> Result<T>,
    ) -> RuntimeFuture<T> {
        self.on_session(move |session| async move { convert(session.load(path, operation).await?) })
    }

    fn mutation_operation<T: Send + 'static>(
        &self,
        path: PathBuf,
        operation: MutationOperation,
        convert: fn(MutationResult) -> Result<T>,
    ) -> RuntimeFuture<T> {
        self.on_session(
            move |session| async move { convert(session.mutate(path, operation).await?) },
        )
    }

    pub fn new(handle: Handle, session: Arc<DashboardSession>) -> Self {
        Self {
            watches: session.watch_hub(),
            handle,
            session,
            remote: None,
            issues: None,
            providers: None,
            dependencies: None,
            preview: None,
            run_services: Arc::new(RunServicesSlot::default()),
            lfs_downloads: Arc::new(LfsDownloads::new()),
        }
    }

    pub fn with_bus(mut self, bus: BusService) -> Self {
        self.run_services = Arc::new(RunServicesSlot { cell: OnceLock::new(), bus: Some(bus) });
        self
    }

    pub fn agent_run_services(&self) -> Result<Arc<RunServices>> {
        resolve_run_services(&self.run_services, &self.session)
    }

    pub fn bridge_review_comment(
        &self,
        review_ref: String,
        comment_id: String,
        body: String,
    ) -> RuntimeFuture<BusReviewBridge> {
        let bus = self.run_services.bus.clone();
        run_on(&self.handle, async move {
            let bus = bus.ok_or_else(agent_bus_unavailable)?;
            bus.bridge_review_comment(review_ref, comment_id, body).await
        })
    }

    pub fn start_run_host(&self, data_dir: PathBuf) -> RuntimeFuture<Option<HostHandle>> {
        let (running, starting) = (Arc::clone(&self.run_services), Arc::clone(&self.run_services));
        let session = Arc::clone(&self.session);
        let host = HostServices {
            store: self.session.store(),
            runs: RunHost {
                running: Box::new(move || running.cell.get().cloned()),
                start: Box::new(move || resolve_run_services(&starting, &session)),
            },
            scope: self.session.repository_scope(),
            scheduler: self.session.scheduler(),
            reads: self.session.read_services(),
        };
        let handle = self.handle.clone();
        run_on(&self.handle, async move {
            run_blocking(RUN_HOST_OPERATION, move || {
                let resources =
                    gitvane_core::agent_run_setup::discover_packaged_resource_directory()?;
                conflict_host::start(&handle, &data_dir, resources, host)
            })
            .await
        })
    }

    pub fn indexes_code(&self, path: &Path) -> bool {
        !is_remote_path(path) && self.session.read_services().code_index.is_some()
    }

    pub fn build_code_index(&self, path: PathBuf, job: JobId) -> RuntimeFuture<CodeIndexReport> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            session
                .read_as(path, ReadOperation::CodeIndexBuild {}, Some(job))
                .await?
                .into_code_index_build()
        })
    }

    pub fn code_search(&self, path: PathBuf, query: String) -> RuntimeFuture<CodeSearchReport> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let read = ReadOperation::CodeSearch { query, limit: MAX_CODE_SEARCH_LIMIT };
            session.load(path, read).await?.into_code_search()
        })
    }

    pub fn agent_tooling(&self) -> gitvane_core::agent_tooling::SharedToolingService {
        gitvane_core::agent_tooling::tooling_service(
            self.session.repository_scope(),
            self.session.store(),
        )
    }

    pub fn start_flow(
        &self,
        flow_id: String,
        version: u32,
        package: FlowPackage,
    ) -> RuntimeFuture<FlowExecution> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let runner = live_runner(&cell, &session, &package.repository_path)?;
            flow_start::start_flow(session.store(), runner, flow_id, version, package).await
        })
    }

    pub fn flow_isolation(
        &self,
        path: PathBuf,
        definition: FlowDefinition,
    ) -> RuntimeFuture<IsolationPreflight> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            run_blocking(FLOW_ISOLATION_OPERATION, move || {
                resolve_run_services(&cell, &session)?
                    .flow_isolation_preflight(&definition, repository_text(&path)?)
            })
            .await
        })
    }

    pub fn repository_agent_choice(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<RepositoryAgentChoice>> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            local_path(&path)?;
            let path = repository_path_str(&path)?;
            resolve_run_services(&cell, &session)?.repository_choice(&path)
        })
    }

    pub fn set_repository_agent_choice(
        &self,
        path: PathBuf,
        choice: RepositoryAgentChoice,
    ) -> RuntimeFuture<()> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            local_path(&path)?;
            let path = repository_path_str(&path)?;
            resolve_run_services(&cell, &session)?.set_repository_choice(&path, choice)
        })
    }

    pub fn confirm_fork_run(&self, path: PathBuf, head_commit: String) -> RuntimeFuture<()> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            local_path(&path)?;
            let path = repository_path_str(&path)?;
            resolve_run_services(&cell, &session)?.confirm_fork_run(&path, &head_commit)
        })
    }

    pub fn repository_active_agent_runs(&self, path: PathBuf) -> RuntimeFuture<usize> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            Ok(active_agent_runs(&cell, &session, path).await?.len())
        })
    }

    pub fn stop_active_agent_runs(&self, path: PathBuf) -> RuntimeFuture<StopActiveRunsOutcome> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let services = resolve_run_services(&cell, &session)?;
            let active = active_agent_runs(&cell, &session, path).await?;
            let mut outcome = StopActiveRunsOutcome::default();
            for (run_id, revision) in active {
                match run_host::cancel(&services, run_id, revision, |_| Ok(())).await {
                    Ok(_) => outcome.stopped += 1,
                    Err(_) => outcome.failed += 1,
                }
            }
            Ok(outcome)
        })
    }

    pub fn decide_flow(
        &self,
        id: String,
        revision: u64,
        decision: FlowDecision,
    ) -> RuntimeFuture<FlowExecution> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let execution = session.store().get_flow_execution(id.clone()).await?;
            let runner = live_runner(&cell, &session, &execution.package.repository_path)?;
            let service = FlowService::new(session.store(), runner);
            match decision {
                FlowDecision::Approve => service.approve_remote(id, revision).await,
                FlowDecision::Reject => service.reject_remote(id, revision).await,
                FlowDecision::Resume => service.resume_remote(id, revision).await,
                FlowDecision::Stop => service.stop_remote(id, revision).await,
            }
        })
    }

    pub fn start_multiplan_build(
        &self,
        multiplan_id: String,
        pr_key: String,
        repository_id: String,
        target_branch: String,
    ) -> RuntimeFuture<FlowExecution> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let services = resolve_run_services(&cell, &session)?;
            let guest = flow_start::installed_check_guest(services.as_ref(), &repository_id)?;
            let store = session.store();
            let scope = session.repository_scope();
            workspace_runtime::multiplan::start_approved_build(
                Arc::clone(&store),
                &scope,
                |_| Ok(flow_start::live_flow_runner(services, store, guest, Arc::clone(&scope))),
                &multiplan_id,
                &pr_key,
                &repository_id,
                Some(&target_branch),
            )
            .await
        })
    }

    pub fn run_due_builds(&self) -> RuntimeFuture<DueBuildReport> {
        let session = Arc::clone(&self.session);
        let cell = Arc::clone(&self.run_services);
        run_on(&self.handle, async move {
            let runner_for = |repository_path: &str| live_runner(&cell, &session, repository_path);
            run_all_due_builds(
                session.store(),
                &runner_for,
                &session.repository_scope(),
                &jiff::Timestamp::now,
            )
            .await
        })
    }

    pub fn open_multiplan_pull_request(
        &self,
        multiplan_id: String,
        pr_key: String,
        revision: i64,
        content_hash: String,
    ) -> RuntimeFuture<CreatedPullRequest> {
        self.on_session(move |session| async move {
            let store = session.store();
            let request = MultiplanPullRequestRequest {
                multiplan_id,
                pr_key,
                revision,
                content_hash,
                remote_name: None,
                base_branch: None,
                body: String::new(),
                draft: false,
            };
            let (path, prepared) =
                prepare_multiplan_pull_request(&store, request, |_| Ok::<_, Error>(None)).await?;
            prepared
                .create(&store, |operation| {
                    session.stack_mutation(path, MutationInterruption::Unsupported, operation)
                })
                .await
        })
    }

    pub fn with_dependency_insights(
        mut self,
        store: Arc<store::SqlStore>,
        directory: PathBuf,
    ) -> Self {
        self.dependencies = Some(Arc::new(DependencySource { store, directory }));
        self
    }

    pub fn with_providers(
        mut self,
        environment: Arc<ProviderEnvironment>,
        cache: Arc<store::StoreHandle>,
        app_data_dir: PathBuf,
    ) -> Self {
        let open_reviews = Arc::<OpenReviews>::default();
        let enforcer = Arc::new(OpenReviewEnforcer {
            inner: StoreSnapshotBudgetEnforcer {
                store: Arc::clone(environment.store()),
                app_data_dir: app_data_dir.clone(),
            },
            open_reviews: Arc::clone(&open_reviews),
        });
        let sources = Arc::new(ProviderSnapshotSources {
            provider: Arc::clone(environment.provider()),
            store: Arc::clone(environment.store()),
            app_data_dir,
        });
        let sync = PullRequestSyncCoordinator::new(
            Arc::clone(environment.store()),
            sources,
            Arc::new(LedgerSyncBudget),
            enforcer,
            self.handle.clone(),
            crate::theme::PULL_REQUEST_SYNC_CONCURRENCY,
        );
        self.providers = Some(RepositoryProviders { environment, cache, sync, open_reviews });
        self
    }

    fn providers(&self) -> Result<RepositoryProviders> {
        self.providers
            .clone()
            .ok_or_else(|| Error::Validation { reason: PROVIDERS_UNAVAILABLE.to_owned() })
    }

    fn dependency_source(&self) -> Result<Arc<DependencySource>> {
        self.dependencies
            .clone()
            .ok_or_else(|| Error::Ipc { detail: DEPENDENCY_SOURCE_MISSING.to_owned() })
    }

    fn on_providers<T, Fut>(
        &self,
        body: impl FnOnce(Result<RepositoryProviders>) -> Fut,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        run_on(&self.handle, body(self.providers()))
    }

    pub fn forge_repositories(
        &self,
        connection_id: String,
        query: ForgeRepositoryQuery,
    ) -> RuntimeFuture<ForgeRepositoryPage> {
        let local_repositories = self.recent_local_paths();
        self.on_providers(move |providers| async move {
            list_forge_repositories(
                providers?.environment.provider().as_ref(),
                &connection_id,
                query,
                local_repositories,
            )
            .await
        })
    }

    pub fn repository_pull_requests(
        &self,
        path: PathBuf,
        state: Option<PrQueryState>,
    ) -> RuntimeFuture<RepositoryPullRequests> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let providers = providers?;
            let source = repository_source(&session, path).await?;
            let mut loaded =
                load_repository_pull_requests(&providers.environment, source, state).await?;
            if let RepositoryPullRequests::Linked(linked) = &mut loaded {
                use shared_types::pull_request_ipc::{PrCacheFreshness, PrStaleReason};
                if let PrCacheFreshness::Fresh { fetched_at } = linked.page.freshness
                    && providers.sync.list_refresh_due(fetched_at)?
                {
                    linked.page.freshness = PrCacheFreshness::Stale {
                        fetched_at: Some(fetched_at),
                        reason: PrStaleReason::Expired,
                    };
                }
                sync_listed_pull_requests(&providers.sync, &linked.page.items).await?;
            }
            Ok(loaded)
        })
    }

    pub fn repository_pull_requests_page(
        &self,
        repository: ProviderRepository,
        state: Option<PrQueryState>,
        page: u32,
    ) -> RuntimeFuture<PrPageResponse> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let listed = load_repository_pull_requests_page(
                &providers.environment,
                &repository,
                state,
                page,
            )
            .await?;
            sync_listed_pull_requests(&providers.sync, &listed.items).await?;
            Ok(listed)
        })
    }

    pub fn outbox_entries(
        &self,
        connection_id: String,
        repository_remote_id: String,
        number: u64,
    ) -> RuntimeFuture<Vec<OutboxEntry>> {
        self.on_providers(move |providers| async move {
            load_outbox_entries(
                &providers?.environment,
                &connection_id,
                &repository_remote_id,
                number,
            )
            .await
        })
    }

    pub fn resolve_outbox(
        &self,
        connection_id: String,
        repository_remote_id: String,
        operation: PullRequestSnapshotOperation,
    ) -> RuntimeFuture<OutboxEntry> {
        let scheduler = self.session.scheduler();
        self.on_providers(move |providers| async move {
            let providers = providers?;
            resolve_outbox_operation(
                &providers.environment,
                scheduler,
                providers.open_reviews(),
                &connection_id,
                &repository_remote_id,
                operation,
            )
            .await
        })
    }

    pub fn offline_marks(
        &self,
        repository: ProviderRepository,
    ) -> RuntimeFuture<RepositoryOfflineMarks> {
        self.on_providers(move |providers| async move {
            load_offline_marks(
                &providers?.environment,
                vec![(repository.connection_id, repository.remote_id)],
            )
            .await
        })
    }

    pub fn release_offline(&self, set: OfflineSet) -> RuntimeFuture<OfflineRelease> {
        self.on_providers(move |providers| async move {
            release_offline_set(&providers?.environment, set).await
        })
    }

    pub fn take_offline(&self, set: OfflineSet) -> RuntimeFuture<OfflineReport> {
        let scheduler = self.session.scheduler();
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let environment = providers.environment.clone();
            let syncer =
                provider_offline_syncer(scheduler, &environment, providers.open_reviews())?;
            take_offline_set(&environment, &syncer, set).await
        })
    }

    pub fn viewer_teams(&self) -> RuntimeFuture<Vec<ConnectionViewerTeams>> {
        self.on_providers(move |providers| async move {
            load_stored_viewer_teams(&providers?.environment).await
        })
    }

    pub fn pr_views(&self, connection_id: String) -> RuntimeFuture<Option<AccountViews>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let accounts = environment.provider().registered_inbox_accounts().await?;
            let Some(account) =
                accounts.into_iter().find(|account| account.connection_id == connection_id)
            else {
                return Ok(None);
            };
            let account_id = account.provider_account_id.as_str().to_owned();
            let page =
                list_saved_pr_views_impl(environment.store(), account_id.clone(), &SystemClock)
                    .await?;
            let last_sort_order = page
                .views
                .iter()
                .map(|view| view.sort_order)
                .chain(page.rejected.iter().map(|rejected| rejected.sort_order))
                .max();
            let views = page
                .views
                .into_iter()
                .filter(|view| view.origin == SavedPrViewOrigin::Custom)
                .collect();
            Ok(Some(AccountViews { account_id, views, last_sort_order }))
        })
    }

    pub fn save_pr_view(&self, account_id: String, input: SavedPrViewInput) -> RuntimeFuture<()> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            upsert_saved_pr_view_impl(environment.store(), account_id, input, &SystemClock)
                .await
                .map(|_| ())
        })
    }

    pub fn delete_pr_view(&self, account_id: String, id: String) -> RuntimeFuture<()> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            delete_saved_pr_view_impl(environment.store(), account_id, id).await
        })
    }

    pub fn cached_provider_issue_page(
        &self,
        path: PathBuf,
        cursor: Option<String>,
        state: ProviderIssueState,
    ) -> RuntimeFuture<Option<(ProviderRepository, ProviderIssuePage, ProviderKind)>> {
        let providers = self.providers.clone();
        run_on(&self.handle, async move {
            let Some(providers) = providers.filter(|_| !is_remote_path(&path)) else {
                return Ok(None);
            };
            cached_provider_issue_page(&providers.environment, path, cursor, state).await
        })
    }

    pub fn provider_issue_page(
        &self,
        repository: ProviderRepository,
        cursor: Option<String>,
        state: ProviderIssueState,
    ) -> RuntimeFuture<ProviderIssuePage> {
        self.on_providers(move |providers| async move {
            refresh_provider_issue_page(&providers?.environment, repository, cursor, state).await
        })
    }

    pub fn provider_issue_detail(
        &self,
        repository: ProviderRepository,
        number: u64,
        pages: mpsc::UnboundedSender<ProviderIssue>,
    ) -> RuntimeFuture<ProviderIssue> {
        self.on_providers(move |providers| async move {
            get_provider_issue_impl(
                providers?.environment.provider().as_ref(),
                repository,
                number,
                &move |issue| pages.send(issue).map_err(|_| comment_pages_closed()),
            )
            .await
        })
    }

    pub fn transition_provider_issue(
        &self,
        repository: ProviderRepository,
        number: u64,
        transition_id: String,
    ) -> RuntimeFuture<ProviderIssue> {
        self.on_providers(move |providers| async move {
            transition_provider_issue_impl(
                providers?.environment.provider().as_ref(),
                repository,
                number,
                &transition_id,
            )
            .await
        })
    }

    pub fn post_issue_comment(
        &self,
        request: ProviderIssueCommentRequest,
    ) -> RuntimeFuture<ProviderIssueCommentOutcome> {
        self.on_providers(move |providers| async move {
            post_provider_issue_comment(&providers?.environment, request).await
        })
    }

    pub fn linked_provider(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<(ProviderRepository, ProviderKind)>> {
        let providers = self.providers.clone();
        self.on_session(move |session| async move {
            let Some((repository, connection)) =
                linked_connection(providers, repository_source(&session, path)).await?
            else {
                return Ok(None);
            };
            Ok(Some((repository, connection.account.kind)))
        })
    }

    pub fn cached_account_emails(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<CachedAccountEmails>> {
        let providers = self.providers.clone();
        self.on_session(move |session| async move {
            let Some(cache) = providers.as_ref().map(|providers| Arc::clone(&providers.cache))
            else {
                return Ok(None);
            };
            let Some((repository, _)) =
                linked_connection(providers, repository_source(&session, path)).await?
            else {
                return Ok(None);
            };
            cached_account_emails(cache, &repository).await
        })
    }

    pub fn linked_account_emails(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<EmailLoginsOutcome>> {
        let providers = self.providers.clone();
        self.on_session(move |session| async move {
            let Some(cache) = providers.as_ref().map(|providers| Arc::clone(&providers.cache))
            else {
                return Ok(None);
            };
            let Some((repository, connection)) =
                linked_connection(providers, repository_source(&session, path)).await?
            else {
                return Ok(None);
            };
            let identity = repository_identity(connection.adapter.scope(), &repository)?;
            refresh_account_emails(cache, &repository, &connection.adapter, &identity)
                .await
                .map(Some)
        })
    }

    pub fn provider_reference(
        &self,
        path: PathBuf,
        number: u64,
        merge_request: bool,
        named_repository: Option<String>,
    ) -> RuntimeFuture<ProviderReference> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let lookup_reference = async {
                let source = repository_source(&session, path).await?;
                if let Some(named) = named_repository {
                    let repository = resolve_linked_repository(&environment, source.clone())
                        .await?
                        .ok_or(Error::RepositoryProviderNotLinked)?;
                    if !repository.full_path.eq_ignore_ascii_case(&named) {
                        let provider = environment.provider();
                        let connection = provider.connection(&repository.connection_id).await?;
                        let instance = connection.adapter.scope().instance();
                        let locator =
                            providers::contract::identity::RepositoryLocator::parse(&named)?;
                        let web_url = repository_browser_url(instance, &locator)?;
                        let urls = ReferenceUrls::new(instance.kind(), &web_url);
                        let url = if merge_request {
                            urls.merge_request(number)?
                        } else {
                            urls.issue(number)?
                        };
                        return Ok(ProviderReference::Link(url));
                    }
                }
                let cached =
                    cached_pull_request_reference(&environment, &source, number, merge_request)
                        .await?;
                if let Some(outcome) = cached {
                    return Ok(ProviderReference::Preview(Box::new(outcome)));
                }
                let repository = resolve_linked_repository(&environment, source)
                    .await?
                    .ok_or(Error::RepositoryProviderNotLinked)?;
                let provider = environment.provider();
                let outcome = get_provider_reference_impl(
                    provider.as_ref(),
                    repository,
                    number,
                    merge_request,
                )
                .await?;
                Ok(ProviderReference::Preview(Box::new(outcome)))
            };
            tokio::time::timeout(crate::theme::PROVIDER_REFERENCE_TIMEOUT, lookup_reference)
                .await
                .map_err(|_| Error::OperationTimedOut {
                operation: PROVIDER_REFERENCE_OPERATION,
                budget: crate::theme::PROVIDER_REFERENCE_TIMEOUT,
            })?
        })
    }

    pub fn provider_review(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<ProviderReviewDetail> {
        self.on_providers(move |providers| async move {
            get_provider_review_files_impl(
                providers?.environment.provider().as_ref(),
                repository,
                number,
            )
            .await
        })
    }

    pub fn provider_review_status(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<ProviderReviewStatus> {
        self.on_providers(move |providers| async move {
            get_provider_review_status_impl(
                providers?.environment.provider().as_ref(),
                repository,
                number,
            )
            .await
        })
    }

    pub fn provider_review_comments(
        &self,
        repository: ProviderRepository,
        number: u64,
        pages: Option<mpsc::UnboundedSender<Vec<ProviderReviewComment>>>,
    ) -> RuntimeFuture<ProviderCommentPage> {
        self.on_providers(move |providers| async move {
            load_provider_review_comments_impl(
                providers?.environment.provider().as_ref(),
                repository,
                number,
                &move |items| match &pages {
                    Some(pages) => pages.send(items).map_err(|_| comment_pages_closed()),
                    None => Ok(()),
                },
            )
            .await
        })
    }

    pub fn stored_review_comments(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<Vec<ProviderReviewComment>> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let environment = &providers.environment;
            let account =
                environment.provider().connected_account_id(&repository.connection_id).await;
            match account {
                Some(account) => {
                    stored_review_comments(
                        environment.store(),
                        &account,
                        &repository.remote_id,
                        number,
                    )
                    .await
                }
                None => Ok(Vec::new()),
            }
        })
    }

    pub fn review_conversation(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> ConversationReads {
        let stored = self.stored_review_comments(repository.clone(), number);
        let live = self.provider_review_comments(repository, number, None);
        ConversationReads {
            stored: Box::pin(async move { conversation_comments(stored.await?) }),
            live: Box::pin(async move { conversation_comments(live.await?.items) }),
        }
    }

    pub fn write_provider_review_comment(
        &self,
        write: ProviderCommentWrite,
    ) -> RuntimeFuture<ProviderReviewReceipt> {
        self.on_providers(move |providers| async move {
            write_provider_review_comment_impl(providers?.environment.provider().as_ref(), write)
                .await
        })
    }

    pub fn provider_job_log(
        &self,
        repository: ProviderRepository,
        check_id: String,
        search_query: Option<String>,
    ) -> RuntimeFuture<ProviderJobLog> {
        self.on_providers(move |providers| async move {
            get_provider_job_log_impl(
                providers?.environment.provider().as_ref(),
                ProviderJobLogRequest { repository, check_id, search_query },
            )
            .await
        })
    }

    pub fn open_review_stream(
        &self,
        repository: ProviderRepository,
        number: u64,
        priority: SnapshotPriority,
    ) -> RuntimeFuture<ReviewStream> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let events = providers.sync.subscribe();
            let key = open_review_snapshot(&providers.environment, &repository, number).await?;
            providers.open_reviews.register(key.clone())?;
            providers.sync.prioritize(key.clone(), priority)?;
            Ok(ReviewStream { key, events })
        })
    }

    pub fn update_review_priority(
        &self,
        key: &PullRequestSnapshotKey,
        priority: SnapshotPriority,
    ) -> Result<()> {
        self.providers()?.sync.update_hint(key, priority)
    }

    pub fn close_review_stream(&self, key: &PullRequestSnapshotKey) -> Result<()> {
        let providers = self.providers()?;
        if providers.open_reviews.release(key)? {
            providers.sync.cancel(key)?;
        }
        Ok(())
    }

    pub fn subscribe_sync_events(&self) -> Option<broadcast::Receiver<SyncEvent>> {
        self.providers.as_ref().map(|providers| providers.sync.subscribe())
    }

    pub fn sync_state_events(&self) -> Result<[SyncEvent; 2]> {
        self.providers()?.sync.current_states()
    }

    pub fn open_reviews(&self) -> Result<Arc<OpenReviews>> {
        Ok(self.providers()?.open_reviews())
    }

    pub fn review_snapshot_files(
        &self,
        key: PullRequestSnapshotKey,
        head_oid: String,
    ) -> RuntimeFuture<Vec<ProviderChangedFile>> {
        self.on_providers(move |providers| async move {
            stored_files_at_head(providers?.environment.store(), key, head_oid).await
        })
    }

    pub fn review_snapshot_head(
        &self,
        key: PullRequestSnapshotKey,
    ) -> RuntimeFuture<Option<String>> {
        self.on_providers(move |providers| async move {
            let manifest = providers?.environment.store().read_pull_request_snapshot(key).await?;
            Ok(manifest.map(|manifest| manifest.head_oid))
        })
    }

    pub fn review_snapshot_checks(
        &self,
        key: PullRequestSnapshotKey,
    ) -> RuntimeFuture<Vec<ProviderCheck>> {
        self.on_providers(move |providers| async move {
            providers?.environment.store().read_pull_request_snapshot_bodies(key).await
        })
    }

    pub fn review_analysis_pages(
        &self,
        review: WorkspaceReview,
        progress: watch::Sender<Option<ReviewRepositoryProgress>>,
        pages: mpsc::UnboundedSender<ReviewAnalysisPage>,
    ) -> RuntimeFuture<ReviewAnalysisManifest> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let store = environment.store();
            let provider = environment.provider();
            if let Some((scope, manifest)) =
                complete_review_analysis(&review, store, provider).await?
            {
                each_stored_page(store, &scope, &manifest, |page| forward_page(&pages, page))
                    .await?;
                return Ok(manifest);
            }
            let sink: ReviewProgressSink = Arc::new(move |update| {
                progress.send_replace(Some(update));
                Ok(())
            });
            let forwarded = Arc::new(AtomicUsize::new(0));
            let tap: ReviewPageSink = {
                let (pages, forwarded) = (pages.clone(), Arc::clone(&forwarded));
                Arc::new(move |page| {
                    let delivered = pages.send(page).is_ok();
                    forwarded.fetch_add(usize::from(delivered), Ordering::SeqCst);
                    Ok(())
                })
            };
            let manifest = start_review_analysis(
                review,
                app_data_dir()?,
                store,
                provider,
                session.repository_scope(),
                ReviewObservers { progress: sink, pages: Some(tap) },
            )
            .await?;
            if forwarded.load(Ordering::SeqCst) < manifest.stack_ids.len() {
                each_stored_page(store, &manifest.scope, &manifest, |page| {
                    forward_page(&pages, page)
                })
                .await?;
            }
            Ok(manifest)
        })
    }

    pub fn pull_request_issues(&self, target: ReviewTarget) -> RuntimeFuture<Vec<String>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let scope = target_scope(&environment, target).await?;
            environment.store().list_pull_request_issues(scope).await
        })
    }

    pub fn set_pull_request_issue(
        &self,
        target: ReviewTarget,
        issue_key: String,
        linked: bool,
    ) -> RuntimeFuture<Vec<String>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let scope = target_scope(&environment, target).await?;
            set_pull_request_issue(environment.store(), scope, &issue_key, linked).await
        })
    }

    pub fn review_marks_snapshot(
        &self,
        review: WorkspaceReview,
    ) -> RuntimeFuture<ReviewMarksSnapshot> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let store = environment.store();
            let provider = environment.provider();
            let scope = review_mark_scope(&review, store, provider).await?;
            let mut paths = HashMap::new();
            if let Some((analysis_scope, manifest)) =
                complete_review_analysis(&review, store, provider).await?
            {
                each_stored_page(store, &analysis_scope, &manifest, |page| {
                    paths.extend(page.files.into_iter().map(|file| (file.id, file.path)));
                    Ok(())
                })
                .await?;
            }
            let marks = list_review_marks_impl(store, provider, &review, scope.clone()).await?;
            Ok(ReviewMarksSnapshot { scope, paths, marks })
        })
    }

    pub fn set_review_marks(
        &self,
        review: WorkspaceReview,
        scope: ReviewAnalysisScope,
        changes: Vec<MarkChange>,
    ) -> RuntimeFuture<ReviewMarkSet> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let (store, provider) = (environment.store(), environment.provider());
            let mut marks = None;
            for (node_id, reviewed) in changes {
                let request =
                    ReviewMarkRequest { review: review.clone(), scope: scope.clone(), node_id };
                marks = Some(if reviewed {
                    set_review_mark_impl(store, provider, request).await?
                } else {
                    clear_review_mark_impl(store, provider, request).await?
                });
            }
            match marks {
                Some(marks) => Ok(marks),
                None => list_review_marks_impl(store, provider, &review, scope).await,
            }
        })
    }

    pub fn queue_provider_review(&self, request: ProviderReviewSubmit) -> RuntimeFuture<String> {
        self.on_providers(move |providers| async move {
            queue_review_submission(&providers?.environment, request).await
        })
    }

    pub fn replay_pull_request_outbox(
        &self,
        repository: ProviderRepository,
        pull_request_id: String,
        number: u64,
    ) -> RuntimeFuture<ReplayReport> {
        self.on_providers(move |providers| async move {
            replay_pull_request_outbox(
                &providers?.environment,
                repository,
                &pull_request_id,
                number,
            )
            .await
        })
    }

    pub fn merge_options(
        &self,
        row: &crate::model::PullRequestRowView,
    ) -> RuntimeFuture<shared_types::provider::ProviderMergeOptions> {
        let repository = ReviewTarget::from_row(row).repository();
        let number = row.number;
        let head = row.head.as_ref().map(|head| head.oid.clone());
        self.on_providers(move |providers| async move {
            gitvane_core::provider_service::merge_options_on_provider(
                providers?.environment.provider().as_ref(),
                repository?,
                number,
                &head.ok_or_else(|| shared_errors::Error::Validation {
                    reason: crate::copy::PR_ACTION_NO_HEAD.to_owned(),
                })?,
            )
            .await
        })
    }

    pub fn reviewer_candidates(
        &self,
        row: &crate::model::PullRequestRowView,
        query: String,
    ) -> RuntimeFuture<Vec<shared_types::provider::ProviderReviewerCandidate>> {
        let repository = ReviewTarget::from_row(row).repository();
        self.on_providers(move |providers| async move {
            gitvane_core::provider_service::reviewer_candidates_on_provider(
                providers?.environment.provider().as_ref(),
                repository?,
                &query,
            )
            .await
        })
    }

    pub fn pull_request_action(
        &self,
        request: ProviderPullRequestActionRequest,
    ) -> RuntimeFuture<ProviderPullRequestActionReceipt> {
        self.on_providers(move |providers| async move {
            run_provider_pull_request_action_impl(
                providers?.environment.provider().as_ref(),
                request,
            )
            .await
        })
    }

    pub fn checkout_pull_request(
        &self,
        path: PathBuf,
        target: PullRequestCheckoutTarget,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            pull_request_checkout::check_out_pull_request(session, path, target).await
        })
    }

    pub fn switch_with_changes(
        &self,
        path: PathBuf,
        request: SwitchWithChangesRequest,
    ) -> RuntimeFuture<SwitchWithChangesOutcome> {
        self.on_session(move |session| async move {
            session
                .mutate(path, MutationOperation::SwitchWithChanges { request })
                .await?
                .into_switch_with_changes()
        })
    }

    pub fn provider_issue_url(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<String> {
        self.on_providers(move |providers| async move {
            provider_issue_browser_url_impl(
                providers?.environment.provider().as_ref(),
                repository,
                number,
            )
            .await
        })
    }

    pub fn review_browser_url(
        &self,
        connection_id: String,
        remote_id: String,
        number: u64,
    ) -> RuntimeFuture<String> {
        self.on_providers(move |providers| async move {
            change_request_browser_url_impl(
                providers?.environment.provider().as_ref(),
                connection_id,
                remote_id,
                number,
            )
            .await
        })
    }

    pub fn create_local_pull_request(
        &self,
        path: PathBuf,
        draft: LocalPullRequestDraft,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let store = session.store();
            let id = LocalPullRequestId::new(format!(
                "{LOCAL_PR_ID_PREFIX}{}",
                store::RecordId::generate()?.as_str()
            ));
            let request = CreateLocalPullRequestRequest {
                repository_path: repository_text(&path)?.to_owned(),
                id,
                title: draft.title,
                base: LocalPullRequestSource::Branch { name: draft.base },
                head: LocalPullRequestSource::Branch { name: draft.head },
            };
            let outcome = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    block_on(local_review_quality::create(
                        &canonical,
                        &store,
                        request,
                        GitEnvironmentPolicy::ScrubInherited,
                    ))
                })
                .await?;
            match outcome {
                LocalPullRequestCreateOutcome::Created { .. } => Ok(()),
                LocalPullRequestCreateOutcome::Refused { reason } => {
                    Err(Error::Validation { reason: create_refusal(&reason).to_owned() })
                }
            }
        })
    }

    pub fn sync_repository_pull_requests(
        &self,
        repository: ProviderRepository,
        progress: Option<SyncProgressSender>,
        mode: ProviderRequestMode,
    ) -> RuntimeFuture<PrSyncSummary> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let sync = sync_repository_pull_requests(&providers.environment, repository, progress);
            mode.run(sync).await
        })
    }

    pub fn replay_repository_outbox(
        &self,
        repository: ProviderRepository,
        provider_account_id: String,
    ) -> RuntimeFuture<ReplayReport> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            replay_repository_outbox(&providers.environment, repository, &provider_account_id).await
        })
    }

    pub fn repository_ci_insights(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<CiInsights> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            repository_ci_insights(&providers.environment, &providers.cache, repository, number)
                .await
        })
    }

    pub fn with_preview(mut self, store: Arc<store::SqlStore>, directory: PathBuf) -> Self {
        self.preview = Some(Arc::new(PreviewHost::new(store, directory)));
        self
    }

    pub(crate) fn preview_host(&self) -> Result<Arc<PreviewHost>> {
        self.preview
            .clone()
            .ok_or_else(|| Error::Validation { reason: PREVIEW_SERVICE_UNAVAILABLE.to_owned() })
    }

    fn preview_operation<T, Fut>(
        &self,
        operation: impl FnOnce(Arc<PreviewService>, Arc<DashboardSession>) -> Fut + Send + 'static,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let host = self.preview_host();
        let dashboard = Arc::clone(&self.session);
        run_on(&self.handle, async move { operation(host?.service(&dashboard)?, dashboard).await })
    }

    pub fn preview_preflight(
        &self,
    ) -> RuntimeFuture<Vec<shared_types::preview::PreviewUnavailable>> {
        let host = self.preview_host();
        let dashboard = Arc::clone(&self.session);
        run_on(
            &self.handle,
            async move { preview_host::preflight(host?.service(&dashboard)?).await },
        )
    }

    pub fn preview_guest_install(&self) -> RuntimeFuture<()> {
        let host = self.preview_host();
        run_on(&self.handle, async move { host?.install_guest().await })
    }

    pub fn preview_open(
        &self,
        path: PathBuf,
        target: PreviewTarget,
    ) -> RuntimeFuture<PreviewReview> {
        self.preview_operation(move |service, dashboard| {
            let PreviewTarget { pull_request_id, revision } = target;
            preview_host::open(service, dashboard, path, pull_request_id, revision)
        })
    }

    pub fn preview_approve(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        digest: String,
        approval: PreviewApproval,
    ) -> RuntimeFuture<PreviewReview> {
        self.preview_operation(move |service, dashboard| {
            preview_host::approve(service, dashboard, path, identity, digest, approval)
        })
    }

    pub fn preview_configuration_has_comments(&self, path: PathBuf) -> RuntimeFuture<bool> {
        self.preview_operation(move |service, _| {
            preview_host::configuration_has_comments(service, path)
        })
    }

    pub fn preview_edit(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        edit: PreviewConfigurationEdit,
    ) -> RuntimeFuture<PreviewReview> {
        self.preview_operation(move |service, dashboard| {
            preview_host::edit(service, dashboard, path, identity, edit)
        })
    }

    pub fn preview_export(
        &self,
        path: PathBuf,
        proposal: PreviewProposal,
    ) -> RuntimeFuture<PreviewExportOutcome> {
        self.preview_operation(move |service, _| preview_host::export(service, path, proposal))
    }

    pub fn preview_start(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
    ) -> RuntimeFuture<PreviewSessionOutcome> {
        self.preview_operation(move |service, _| preview_host::start(service, path, identity))
    }

    pub fn preview_start_pair(
        &self,
        path: PathBuf,
        identities: [PreviewIdentity; 2],
    ) -> RuntimeFuture<PreviewPairStart> {
        self.preview_operation(move |service, _| {
            preview_host::start_pair(service, path, identities)
        })
    }

    pub fn preview_close(&self, identity: PreviewIdentity) -> RuntimeFuture<()> {
        self.preview_operation(move |service, _| preview_host::close(service, identity))
    }

    pub fn preview_page_address(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> RuntimeFuture<Option<(String, String)>> {
        self.preview_operation(move |service, _| {
            preview_host::page_address(service, identity, generation)
        })
    }

    pub fn preview_report(
        &self,
        source_prefix: String,
        message: String,
        changed: Vec<String>,
    ) -> RuntimeFuture<PreviewAdapterSnapshot> {
        run_on(&self.handle, preview_host::report(source_prefix, message, changed))
    }

    pub fn preview_publish(
        &self,
        session: (PreviewIdentity, u64),
        snapshot: PreviewAdapterSnapshot,
        changed: Vec<String>,
    ) -> RuntimeFuture<bool> {
        self.preview_operation(move |service, _| {
            preview_host::publish(service, session, snapshot, changed)
        })
    }

    pub fn preview_stop(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        generation: u64,
    ) -> RuntimeFuture<PreviewSessionOutcome> {
        self.preview_operation(move |service, _| {
            preview_host::stop(service, path, identity, generation)
        })
    }

    pub fn preview_session(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
    ) -> RuntimeFuture<PreviewSessionOutcome> {
        self.preview_operation(move |service, _| preview_host::session(service, path, identity))
    }

    pub fn with_remote(mut self, remote: Arc<RemoteRuntime>) -> Self {
        self.remote = Some(remote);
        self
    }

    pub fn with_issues(mut self, store: Arc<store::SqlStore>) -> Self {
        self.issues = Some(Arc::new(IssueIntake::new(store)));
        self
    }

    pub fn issue_intake(&self) -> Result<Arc<IssueIntake>> {
        self.issues
            .clone()
            .ok_or_else(|| Error::Validation { reason: ISSUE_INTAKE_UNAVAILABLE.to_owned() })
    }

    fn on_issue_intake<T, Fut>(
        &self,
        body: impl FnOnce(Result<Arc<IssueIntake>>) -> Fut,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        run_on(&self.handle, body(self.issue_intake()))
    }

    fn blocking<T: Send + 'static>(
        &self,
        label: &'static str,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        run_on(&self.handle, run_blocking(label, work))
    }

    pub fn issue_marks(&self, path: PathBuf) -> RuntimeFuture<IssueMarks> {
        let providers = self.providers.clone().filter(|_| !is_remote_path(&path));
        self.on_issue_intake(move |issues| async move {
            let environment = providers.as_ref().map(|provider| provider.environment.as_ref());
            issues?.issue_marks(path_text(&path)?, environment).await
        })
    }

    pub fn mark_issue(
        &self,
        path: PathBuf,
        connection_id: String,
        key: String,
        observed_update: Option<i64>,
    ) -> RuntimeFuture<()> {
        let providers = self.providers.clone().filter(|_| !is_remote_path(&path));
        self.on_issue_intake(move |issues| async move {
            let environment = providers.as_ref().map(|provider| provider.environment.as_ref());
            issues?
                .mark_issue(path_text(&path)?, environment, connection_id, key, observed_update)
                .await
        })
    }

    pub fn cached_issue_listing(
        &self,
        path: PathBuf,
        scope: IssueScope,
        cursor: IssueCursor,
    ) -> RuntimeFuture<Option<IssueListing>> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.cached_list(path_text(&path)?, scope, &cursor, configured).await
        })
    }

    pub fn issue_listing(
        &self,
        path: PathBuf,
        scope: IssueScope,
        cursor: IssueCursor,
    ) -> RuntimeFuture<IssueListing> {
        self.issue_window(path, scope, cursor, IssueCursor::new())
    }

    pub fn issue_window(
        &self,
        path: PathBuf,
        scope: IssueScope,
        cursor: IssueCursor,
        depth: IssueCursor,
    ) -> RuntimeFuture<IssueListing> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let repository = path_text(&path)?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.list_window(repository, scope, &cursor, configured, &depth).await
        })
    }

    pub fn open_issue(
        &self,
        path: PathBuf,
        connection_id: String,
        issue_id: String,
    ) -> RuntimeFuture<()> {
        let issues = self.issue_intake();
        self.on_session(move |session| {
            open_tracked_issue(session, issues, path, issue_id, connection_id)
        })
    }

    pub fn issue_preview(
        &self,
        path: PathBuf,
        issue_id: String,
        connection_id: String,
    ) -> RuntimeFuture<TrackerIssueOutcome> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let repository = repository_text(&path)?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.preview(repository, &connection_id, &issue_id, configured).await
        })
    }

    pub fn issue_sources(
        &self,
        path: PathBuf,
        issue_id: String,
    ) -> RuntimeFuture<Vec<TrackerIssueOutcome>> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let repository = repository_text(&path)?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.preview_sources(repository, &issue_id, configured).await
        })
    }

    pub fn read_patch_file(&self, source: PathBuf) -> RuntimeFuture<String> {
        self.blocking(READ_PATCH_OPERATION, move || {
            let refuse = |detail: String| Error::Repo {
                operation: READ_PATCH_OPERATION,
                path: Some(source.clone()),
                detail,
            };
            let file = std::fs::File::open(&source).map_err(|error| refuse(error.to_string()))?;
            if !file.metadata().map_err(|error| refuse(error.to_string()))?.is_file() {
                return Err(refuse(PATCH_FILE_NOT_REGULAR.to_owned()));
            }
            let mut text = String::new();
            let read = file
                .take(git_engine::MAX_PATCH_BYTES as u64 + 1)
                .read_to_string(&mut text)
                .map_err(|error| refuse(error.to_string()))?;
            if read > git_engine::MAX_PATCH_BYTES {
                return Err(refuse(PATCH_FILE_TOO_LARGE.to_owned()));
            }
            Ok(text)
        })
    }

    pub fn inspect_context_target(
        &self,
        path: PathBuf,
        commit_oid: String,
    ) -> RuntimeFuture<ContextTargetState> {
        self.read_operation(
            path,
            ReadOperation::ContextTarget { commit_oid, branch_name: None },
            ReadResult::into_context_target,
        )
    }

    pub fn unmerged_branches(
        &self,
        path: PathBuf,
        names: Vec<String>,
    ) -> RuntimeFuture<Vec<String>> {
        self.on_session(move |session| async move {
            session
                .load(path, ReadOperation::UnmergedBranches { names })
                .await?
                .into_unmerged_branches()
        })
    }

    pub fn rebase_availability(
        &self,
        path: PathBuf,
        upstream_oid: String,
        head_oid: String,
    ) -> RuntimeFuture<shared_types::RebaseAvailability> {
        self.read_operation(
            path,
            ReadOperation::RebaseAvailability { upstream_oid, head_oid },
            ReadResult::into_rebase_availability,
        )
    }

    pub fn start_pull_request_url(
        &self,
        path: PathBuf,
        remote_ref_name: String,
        expected_oid: String,
    ) -> RuntimeFuture<String> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let repo_path = repository_text(&path)?.to_owned();
            let metadata = git_engine::repository_metadata(&repo_path)?;
            start_pull_request_url_for_local(
                environment.store(),
                environment.provider(),
                metadata.common(),
                shared_types::ResolveRemoteBranchReviewRequest {
                    repo_path,
                    remote_ref_name,
                    expected_oid,
                },
            )
            .await
        })
    }

    pub fn head_oid(&self, path: PathBuf) -> RuntimeFuture<String> {
        self.revision_oid(path, HEAD_REVISION.to_owned())
    }

    pub fn revision_oid(&self, path: PathBuf, revision: String) -> RuntimeFuture<String> {
        self.on_session(
            move |session| async move { resolve_revision(&session, &path, revision).await },
        )
    }

    pub fn submodule_history(
        &self,
        path: PathBuf,
        submodule_path: String,
        head: String,
        limit: u32,
    ) -> RuntimeFuture<SubmodulePage> {
        self.on_session(move |session| async move {
            let refs = ReadOperation::SubmoduleRefs { submodule_path: submodule_path.clone() };
            let operation = ReadOperation::SubmoduleHistory { submodule_path, head, limit };
            let (refs, page) =
                tokio::join!(session.load(path.clone(), refs), session.load(path, operation));
            let page = page?.into_log_page()?;
            let refs = Listing::from_read(refs.and_then(ReadResult::into_submodule_refs));
            Ok(SubmodulePage { nodes: page.nodes, more: page.has_more, refs })
        })
    }

    pub fn commit_patch(&self, path: PathBuf, commit_oid: String) -> RuntimeFuture<String> {
        self.read_operation(
            path,
            ReadOperation::CommitPatch { commit_oid },
            ReadResult::into_create_patch_from_commit,
        )
    }

    pub fn stash_patch(&self, path: PathBuf, stash: &StashEntry) -> RuntimeFuture<String> {
        let operation = ReadOperation::StashShowPatch {
            old_sha: Some(stash.parent_oid.clone()),
            new_sha: stash.oid.clone(),
            untracked_sha: stash.untracked_parent_oid.clone(),
        };
        self.on_session(move |session| async move {
            session.load(path, operation).await?.into_stash_show_patch()
        })
    }

    pub fn export_text(&self, destination: PathBuf, contents: String) -> RuntimeFuture<()> {
        self.blocking(EXPORT_OPERATION, move || {
            std::fs::write(&destination, contents).map_err(|error| Error::Repo {
                operation: EXPORT_OPERATION,
                path: Some(destination.clone()),
                detail: error.to_string(),
            })
        })
    }

    pub fn jira_action(
        &self,
        path: PathBuf,
        connection_id: String,
        issue_id: String,
        action: JiraIssueAction,
    ) -> RuntimeFuture<Vec<IssueTransition>> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let repository = path_text(&path)?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.jira(repository, &connection_id, &issue_id, action, configured).await
        })
    }

    pub fn link_issues(
        &self,
        path: PathBuf,
        connection_id: String,
        prefix: String,
    ) -> RuntimeFuture<()> {
        let issues = self.issue_intake();
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let issues = issues?;
            let repository = path_text(&path)?.to_owned();
            session
                .with_repository_lease(path, || async move {
                    issues.link(&repository, &connection_id, &prefix).await
                })
                .await
        })
    }

    pub fn remote(&self) -> Option<&Arc<RemoteRuntime>> {
        self.remote.as_ref()
    }

    pub fn common_directory(&self, path: &Path) -> Result<PathBuf> {
        self.session.granted_common(path)
    }

    pub fn restore_grants(&self) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            session.restore_grants().await;
            Ok(())
        })
    }

    pub fn load(&self, path: PathBuf, clock: StartupClock) -> ReadFuture<RepositoryData> {
        let trunk_path = path.clone();
        let trunk = self.blocking(STACK_PLAN_TRUNK_OPERATION, move || {
            let repo_path = repository_text(&trunk_path)?;
            let repository = git_engine::StackRepository::open(
                repo_path,
                git_engine::STACK_ANCESTRY_MAX_COMMITS,
            )?;
            repository.default_trunk_branch()
        });
        self.on_session_started(move |session| async move {
            session.invalidate_reads()?;
            clock.emit(REPOSITORY_LOAD_STARTED_EVENT);
            let branches = async {
                let branches = read_retried(
                    &session,
                    &path,
                    ReadOperation::BranchRefs {},
                    ReadResult::into_branches,
                )
                .await;
                clock.emit(REPOSITORY_BRANCH_REFS_READ_EVENT);
                branches
            };
            let (branches, remotes, stashes, progress, trunk) = tokio::join!(
                branches,
                read_retried(
                    &session,
                    &path,
                    ReadOperation::Remotes {},
                    ReadResult::into_list_remotes
                ),
                read_retried(
                    &session,
                    &path,
                    ReadOperation::Stashes {},
                    ReadResult::into_list_stashes
                ),
                read_retried(
                    &session,
                    &path,
                    ReadOperation::InProgressOperations {},
                    ReadResult::into_in_progress_operations
                ),
                trunk,
            );
            clock.emit(REPOSITORY_SECONDARY_READS_EVENT);
            let branches = branches?;
            let remotes = remotes?;
            let stashes = stashes?;
            let progress = progress?;
            let uncounted = RepositoryData::uncounted_branches(&branches);
            Ok(RepositoryData {
                trunk: Listing::from_read(trunk),
                common_directory: if is_remote_path(&path) {
                    None
                } else {
                    Some(session.granted_common(&path)?)
                },
                branches,
                tags: Listing::Pending,
                remotes,
                fetch_status: Listing::Pending,
                stashes: stashes.entries,
                worktrees: Listing::Pending,
                submodules: Listing::Pending,
                subtrees: Listing::Listed(SubtreeListing {
                    entries: Vec::new(),
                    complete: true,
                    malformed_count: 0,
                }),
                uncounted,
                merging: progress.merging,
                rebasing: progress.rebasing,
                cherry_picking: progress.cherry_picking,
                reverting: progress.reverting,
                open_sequence: progress.open_sequence,
            })
        })
    }

    pub fn first_window_preview(
        &self,
        path: PathBuf,
        seed_filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<GraphPage> {
        self.on_session_read(move |session| async move {
            session
                .load(path, ReadOperation::FirstWindowPreview { seed_filter })
                .await?
                .into_first_window_preview()
        })
    }

    pub fn load_listings(&self, path: PathBuf) -> ReadFuture<DeferredListings> {
        self.on_session_started(move |session| async move {
            let (tags, worktrees, submodules) = tokio::join!(
                in_background_lane(read_listing(
                    &session,
                    &path,
                    ReadOperation::Tags {},
                    ReadResult::into_tags
                )),
                read_worktree_listing(&session, &path),
                in_background_lane(read_listing(
                    &session,
                    &path,
                    ReadOperation::Submodules {},
                    ReadResult::into_list_submodules
                )),
            );
            Ok(DeferredListings { tags, worktrees, submodules })
        })
    }

    pub fn load_subtrees(&self, path: PathBuf) -> ReadFuture<SubtreeListing> {
        self.on_session_started(move |session| async move {
            session.load(path, ReadOperation::Subtrees {}).await?.into_list_subtrees()
        })
    }

    pub fn branch_divergence(&self, path: PathBuf) -> ReadFuture<Vec<BranchRef>> {
        self.on_session_started(move |session| async move {
            local_path(&path)?;
            let mut retries = 0;
            loop {
                let counted = session
                    .load(path.clone(), ReadOperation::Branches {})
                    .await
                    .and_then(ReadResult::into_branches);
                match counted {
                    Err(error) if !is_cancelled(&error) && retries < DIVERGENCE_RETRY_LIMIT => {
                        retries += 1;
                    }
                    result => return result,
                }
            }
        })
    }

    pub fn rejected_push(
        &self,
        path: PathBuf,
        request: shared_types::PushRefspecRequest,
        list_limit: usize,
    ) -> RuntimeFuture<(
        shared_types::RejectedPush,
        Result<bool>,
        Result<Option<shared_types::PullPolicy>>,
    )> {
        let providers = self.providers.clone();
        let remote_name = request.remote_name.clone();
        let policy = self.read_operation(
            path.clone(),
            ReadOperation::ConfiguredPullPolicy {},
            ReadResult::into_configured_pull_policy,
        );
        self.on_session(move |session| async move {
            let credentials = GitConfigCredentials.for_repository(&path, Arc::default());
            let report = session
                .read_from_remote(
                    path,
                    ReadOperation::RejectedPush { request, list_limit },
                    credentials,
                )
                .await?
                .into_rejected_push()?;
            let policy = policy.await;
            let protection = async {
                let providers = providers.ok_or_else(|| Error::Validation {
                    reason: crate::copy::REJECTED_PUSH_NO_PROVIDER.to_owned(),
                })?;
                let source = RepositorySource::Remote {
                    remotes: vec![shared_types::RemoteEntry {
                        name: remote_name,
                        sanitized_url: report.remote_url.clone(),
                    }],
                };
                let linked = linked_connection(Some(providers), ready(Ok(source))).await?;
                let (repository, connection) = linked.ok_or_else(|| Error::Validation {
                    reason: crate::copy::REJECTED_PUSH_NOT_LINKED.to_owned(),
                })?;
                let identity = repository_identity(connection.adapter.scope(), &repository)?;
                connection
                    .adapter
                    .branch_protected(&identity, &report.branch_name)
                    .await?
                    .ok_or_else(|| Error::Validation {
                        reason: crate::copy::REJECTED_PUSH_UNSUPPORTED.to_owned(),
                    })
            }
            .await;
            Ok((report, protection, policy))
        })
    }

    pub fn load_remotes(&self, path: PathBuf) -> RuntimeFuture<Vec<shared_types::RemoteEntry>> {
        self.read_operation(path, ReadOperation::Remotes {}, ReadResult::into_list_remotes)
    }

    pub fn read_stacks(&self, path: PathBuf, wanted: Option<String>) -> ReadFuture<StackPanelData> {
        self.on_session_started(move |session| async move {
            stack_panel::read_stack_panel(&session, path, wanted).await
        })
    }

    pub fn recent_local_paths(&self) -> Vec<String> {
        self.session.service().with_snapshot(|snapshot| {
            snapshot
                .rows
                .iter()
                .filter(|row| !row.is_remote())
                .map(|row| row.path().to_owned())
                .collect()
        })
    }

    pub fn read_stack_listing(&self, path: PathBuf) -> RuntimeFuture<StackListing> {
        self.on_session(move |session| async move {
            stack_panel::read_stack_listing(&session, path).await
        })
    }

    pub fn read_stack_plan(&self, path: PathBuf) -> RuntimeFuture<Option<store::StackPlanDraft>> {
        self.on_session(
            move |session| async move { stack_panel::load_stack_plan(&session, path).await },
        )
    }

    pub fn save_stack_plan(
        &self,
        path: PathBuf,
        draft: store::StackPlanDraft,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            stack_panel::save_stack_plan(&session, path, draft).await
        })
    }

    pub fn discard_stack_plan(&self, path: PathBuf) -> RuntimeFuture<bool> {
        self.on_session(move |session| async move {
            stack_panel::discard_stack_plan(&session, path).await
        })
    }

    pub fn create_stack_from_plan(&self, path: PathBuf) -> RuntimeFuture<shared_types::Stack> {
        self.on_session(move |session| async move {
            stack_panel::create_stack_from_plan(&session, path).await
        })
    }

    pub fn read_stack_imports(&self, path: PathBuf) -> RuntimeFuture<StackImportReadout> {
        self.on_session(move |session| async move {
            stack_panel::read_import_offers(&session, path).await
        })
    }

    pub fn read_conflict_agent(
        &self,
        path: PathBuf,
        operation_id: String,
        branch_name: String,
    ) -> RuntimeFuture<ConflictAgentReadout> {
        let run_services = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let repository = conflict_agent_admission(&session, &path)?;
            conflict_agent::readout(
                session.store(),
                resolve_run_services(&run_services, &session)?.as_ref(),
                &conflict_agent_profile_root()?,
                PausedNodeTarget {
                    repository: &repository,
                    operation_id,
                    branch_name: &branch_name,
                },
            )
            .await
        })
    }

    pub fn follow_conflict_agent(
        &self,
        path: PathBuf,
        operation_id: String,
        branch_name: String,
        run_id: AgentRunId,
    ) -> RuntimeFuture<ConflictAgentProposal> {
        let run_services = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let repository = conflict_agent_admission(&session, &path)?;
            conflict_agent::follow(
                session.store(),
                resolve_run_services(&run_services, &session)?.as_ref(),
                &workspace_runtime::app_data::app_data_dir()?,
                PausedNodeTarget {
                    repository: &repository,
                    operation_id,
                    branch_name: &branch_name,
                },
                run_id,
            )
            .await
        })
    }

    pub fn run_stack_plan(
        &self,
        path: PathBuf,
        plan: StackPlan,
        sink: CredentialWarningSink,
    ) -> RuntimeFuture<StackOutcome> {
        let run_services = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            match plan {
                StackPlan::AdoptTip(stack) => {
                    stack_panel::update_stack(&session, path, stack).await?;
                }
                StackPlan::Preview(stack, root_branch) => {
                    let preview =
                        stack_panel::preview_restack(&session, path, stack, root_branch).await?;
                    return Ok(StackOutcome::Previewed(Box::new(preview)));
                }
                StackPlan::PreviewSubmission(stack_id, root_branch) => {
                    let preview = stack_panel::preview_submission(
                        &session,
                        path,
                        stack_id.as_str().to_owned(),
                        root_branch,
                        sink,
                    )
                    .await?;
                    return Ok(StackOutcome::SubmissionPreviewed(Box::new(preview)));
                }
                StackPlan::Submit(preview) => {
                    let receipt =
                        stack_panel::confirm_submission(&session, path, *preview, sink).await?;
                    return Ok(StackOutcome::Submitted(Box::new(receipt)));
                }
                StackPlan::RecoverSubmission(stack_id) => {
                    stack_panel::recover_submission(&session, path, stack_id, sink).await?;
                    return Ok(StackOutcome::Recovered);
                }
                StackPlan::CheckUpstream(stacks, summaries, scan) => {
                    let check =
                        stack_panel::check_upstream_merges(&session, path, stacks, summaries, scan)
                            .await?;
                    return Ok(StackOutcome::UpstreamChecked(Box::new(check)));
                }
                StackPlan::Reparent(plan) => {
                    stack_panel::reparent_onto_upstream(&session, path, *plan).await?;
                }
                StackPlan::Apply(stack, preview) => {
                    stack_panel::apply_restack(&session, path, stack, *preview).await?;
                }
                StackPlan::Continue { operation_id, branch_name } => {
                    stack_panel::continue_restack(&session, path, operation_id, branch_name)
                        .await?;
                }
                StackPlan::Skip { operation_id, branch_name } => {
                    stack_panel::skip_restack_node(&session, path, operation_id, branch_name)
                        .await?;
                }
                StackPlan::ConflictAgent { operation_id, branch_name } => {
                    let repository = conflict_agent_admission(&session, &path)?;
                    let run = conflict_agent::start(
                        session.store(),
                        resolve_run_services(&run_services, &session)?.as_ref(),
                        &conflict_agent_profile_root()?,
                        PausedNodeTarget {
                            repository: &repository,
                            operation_id,
                            branch_name: &branch_name,
                        },
                        || repository.validate(),
                    )
                    .await?;
                    return Ok(StackOutcome::ConflictAgentStarted(run.run_id));
                }
                StackPlan::AcceptConflictAgent { operation_id, branch_name, run_id } => {
                    stack_panel::accept_conflict_agent(
                        &session,
                        path,
                        operation_id,
                        branch_name,
                        run_id,
                    )
                    .await?;
                    return Ok(StackOutcome::ConflictAgentSettled);
                }
                StackPlan::RejectConflictAgent { operation_id, branch_name, run_id } => {
                    let repository = conflict_agent_admission(&session, &path)?;
                    conflict_agent::discard_draft(
                        session.store().as_ref(),
                        &repository,
                        &operation_id,
                        &branch_name,
                        run_id,
                    )
                    .await?;
                    return Ok(StackOutcome::ConflictAgentSettled);
                }
                StackPlan::Abort(operation_id) => {
                    stack_panel::abort_restack(&session, path, operation_id).await?;
                }
                StackPlan::Restore(operation_id) => {
                    stack_panel::restore_backup(&session, path, operation_id).await?;
                }
                StackPlan::RefreshCheckout(operation_id) => {
                    let refresh =
                        stack_panel::refresh_checkouts(&session, path, operation_id).await?;
                    return Ok(StackOutcome::CheckoutsRefreshed(refresh.refreshed_checkouts.len()));
                }
                StackPlan::Adopt(candidate_id, into_stack_id) => {
                    stack_panel::adopt_candidate(&session, path, candidate_id, into_stack_id)
                        .await?;
                }
                StackPlan::AdoptRemote { remote_name, branches } => {
                    adopt_remote_stack(&session, path, remote_name, branches, sink).await?;
                }
                StackPlan::CheckoutRemote { remote_name, branch_name } => {
                    checkout_remote_tip(&session, path, remote_name, branch_name, sink).await?;
                }
                StackPlan::Rename(stack, name) => {
                    stack_panel::rename_stack(&session, path, stack, name).await?;
                }
                StackPlan::Import(tool, preview) => {
                    let outcome =
                        stack_panel::confirm_import(&session, path, tool, *preview, sink).await?;
                    return Ok(StackOutcome::Imported(Box::new(outcome)));
                }
            }
            Ok(StackOutcome::Done)
        })
    }

    pub fn review_pane_widths(&self) -> RuntimeFuture<Option<store::SavedPaneWidths>> {
        let store = self.session.store();
        run_on(&self.handle, async move { store::get_review_panes(&store) })
    }

    pub fn save_review_pane_widths(&self, widths: store::SavedPaneWidths) -> RuntimeFuture<()> {
        let store = self.session.store();
        run_on(&self.handle, async move { store::put_review_panes(&store, &widths) })
    }

    pub fn pane_layout(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<shared_types::RepositoryPaneLayout>> {
        self.on_session(move |session| async move {
            let store = session.store();
            let state =
                run_blocking(PANE_LAYOUT_OPERATION, move || saved_view_state(&store, &path))
                    .await?;
            Ok(state.map(|state| state.layout))
        })
    }

    pub fn branch_integration_settings(
        &self,
    ) -> RuntimeFuture<shared_types::BranchIntegrationSettings> {
        self.on_session(move |session| async move {
            let store = session.store();
            let settings = run_blocking(BRANCH_INTEGRATION_SETTINGS_OPERATION, move || {
                workspace_runtime::operational_settings::app_settings(&store)
            })
            .await?;
            Ok(settings.branch_integration)
        })
    }

    pub fn graph_view(&self, path: PathBuf) -> RuntimeFuture<SavedGraphView> {
        self.on_session(move |session| async move {
            let store = session.store();
            let state =
                run_blocking(PANE_LAYOUT_OPERATION, move || saved_view_state(&store, &path))
                    .await?;
            Ok(SavedGraphView {
                pinned_ref: state.as_ref().and_then(|state| state.pinned_ref.clone()),
                open_summary: state.as_ref().and_then(|state| state.open_summary.clone()),
                seed_filter: state.and_then(|state| state.graph_seed_filter),
            })
        })
    }

    pub fn set_open_summary(
        &self,
        path: PathBuf,
        summary: shared_types::RepositoryOpenSummary,
    ) -> RuntimeFuture<()> {
        self.patch_view(path, move |worktree_path| {
            shared_types::WorktreeViewPatch::open_summary(worktree_path, &summary)
        })
    }

    pub fn explorer_sections(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<std::collections::BTreeMap<String, bool>>> {
        self.on_session(move |session| async move {
            let store = session.store();
            let state =
                run_blocking(PANE_LAYOUT_OPERATION, move || saved_view_state(&store, &path))
                    .await?;
            Ok(state.map(|state| state.explorer_sections))
        })
    }

    pub fn set_explorer_sections(
        &self,
        path: PathBuf,
        edits: std::collections::BTreeMap<String, Option<bool>>,
    ) -> RuntimeFuture<()> {
        self.patch_view(path, move |worktree_path| {
            let sections = edits
                .into_iter()
                .map(|(key, expanded)| (key, serde_json::Value::from(expanded)))
                .collect::<serde_json::Map<_, _>>();
            Ok(shared_types::WorktreeViewPatch {
                worktree_path,
                changes: std::collections::BTreeMap::from([(
                    EXPLORER_SECTIONS_PATCH_FIELD.to_owned(),
                    serde_json::Value::Object(sections),
                )]),
            })
        })
    }

    pub fn set_pinned_ref(&self, path: PathBuf, pinned_ref: Option<String>) -> RuntimeFuture<()> {
        self.patch_view(path, move |worktree_path| {
            Ok(shared_types::WorktreeViewPatch::pinned_ref(worktree_path, pinned_ref))
        })
    }

    pub fn set_graph_seed_filter(
        &self,
        path: PathBuf,
        filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<()> {
        self.patch_view(path, move |worktree_path| {
            shared_types::WorktreeViewPatch::graph_seed_filter(worktree_path, filter.as_ref())
        })
    }

    fn patch_view(
        &self,
        path: PathBuf,
        build: impl FnOnce(String) -> Result<shared_types::WorktreeViewPatch> + Send + 'static,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let patch = build(path_text(&path)?.to_owned())?;
            let store = session.store();
            run_blocking(PANE_LAYOUT_OPERATION, move || {
                store::patch_worktree_view_state(&store, &patch)
            })
            .await
        })
    }

    pub fn set_pane_layout(
        &self,
        path: PathBuf,
        layout: shared_types::RepositoryPaneLayout,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let worktree_path = path_text(&path)?.to_owned();
            let store = session.store();
            let patch = shared_types::WorktreeViewPatch::pane_layout(worktree_path, &layout)?;
            run_blocking(PANE_LAYOUT_OPERATION, move || {
                store::patch_worktree_view_state(&store, &patch)
            })
            .await
        })
    }

    pub fn command_options(&self, path: PathBuf) -> ReadFuture<RepositoryCommandOptions> {
        self.on_session_started(move |session| async move {
            local_path(&path)?;
            session.command_options(path).await
        })
    }

    pub fn set_command_options(
        &self,
        path: PathBuf,
        options: RepositoryCommandOptions,
    ) -> RuntimeFuture<RepositoryCommandOptions> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session.set_command_options(path, options).await
        })
    }

    pub fn repository_settings(&self, path: PathBuf) -> RuntimeFuture<RepositorySettings> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session.repository_settings(path).await
        })
    }

    pub fn set_repository_setting(
        &self,
        path: PathBuf,
        operation: RepositorySettingsOperation,
    ) -> RuntimeFuture<RepositorySettings> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session.execute_repository_settings(path, operation).await
        })
    }

    pub fn repository_grants(&self) -> RuntimeFuture<RepositoryGrantList> {
        self.on_session(move |session| async move { session.repository_grants().await })
    }

    pub fn authorize_repository(&self, path: PathBuf) -> OpenFuture {
        self.on_session(move |session| async move { session.open_recorded(path).await })
    }

    pub fn refresh_recents(&self) {
        spawn_refresh(&self.handle, self.session.service().clone());
    }

    pub fn revoke_repository_grant(&self, identity: String) -> RuntimeFuture<bool> {
        self.on_session(
            move |session| async move { session.revoke_repository_grant(identity).await },
        )
    }

    pub fn provider_accounts(&self) -> RuntimeFuture<ProviderAccounts> {
        self.on_session(move |session| async move { session.provider_accounts().await })
    }

    pub fn automatic_fetch(
        &self,
        path: PathBuf,
        request: shared_types::FetchRequest,
    ) -> RuntimeFuture<CredentialSettlement<TransportResult>> {
        let credentials = Arc::new(GitConfigCredentialSource::unattended(path.clone()));
        self.transport_with(path, TransportOperation::Fetch { request }, credentials, None)
    }

    pub fn transport(
        &self,
        path: PathBuf,
        operation: TransportOperation,
        job: Option<JobId>,
    ) -> RuntimeFuture<CredentialSettlement<TransportResult>> {
        let credentials = GitConfigCredentials.for_repository(&path, Arc::default());
        self.transport_with(path, operation, credentials, job)
    }

    fn transport_with(
        &self,
        path: PathBuf,
        operation: TransportOperation,
        credentials: Arc<dyn git_engine::CredentialSource>,
        job: Option<JobId>,
    ) -> RuntimeFuture<CredentialSettlement<TransportResult>> {
        self.on_session(move |session| async move {
            let operation = with_configured_refspecs(&session, &path, operation).await?;
            Ok(session
                .transport(
                    path,
                    operation,
                    credentials,
                    Arc::new(gitvane_core::team_document_endpoint::local_key_vault()),
                    job,
                )
                .await)
        })
    }

    pub fn cancel_job(&self, job: JobId) -> RuntimeFuture<JobProgress> {
        self.on_session(move |session| async move { session.cancel_job(job) })
    }

    pub fn graph_page(
        &self,
        path: PathBuf,
        request: PageRequest,
        clock: Option<StartupClock>,
    ) -> RuntimeFuture<GraphPage> {
        self.on_session(move |session| async move {
            let read = |operation: ReadOperation| {
                let name = operation.command_name();
                let loading = session.load(path.clone(), operation);
                async move {
                    let result = loading.await;
                    if let Some(clock) = clock {
                        clock.emit_read(name);
                    }
                    result
                }
            };
            let page = index_page(
                &read,
                request.cursor.as_ref(),
                request.limit,
                request.pinned_sha.as_deref(),
                request.seed_filter.as_ref(),
            )
            .await?;
            if let Some(clock) = clock {
                clock.emit_read(GRAPH_PAGE_DONE_OPERATION);
            }
            Ok(page)
        })
    }

    pub fn history_reorder_preflight(
        &self,
        path: PathBuf,
        branch_name: String,
    ) -> RuntimeFuture<HistoryReorderPreflight> {
        self.on_session(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            history_reorder_preflight(&read, branch_name).await
        })
    }

    pub fn reveal_commit(
        &self,
        path: PathBuf,
        revision: String,
        snapshot: Option<String>,
        pinned_sha: Option<String>,
        seed_filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<(String, RevealOutcome)> {
        self.on_session(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            reveal_window(
                &read,
                snapshot.as_deref(),
                &revision,
                pinned_sha.as_deref(),
                seed_filter.as_ref(),
            )
            .await
        })
    }

    pub fn with_repository_lease<T, Work, Pending>(
        &self,
        path: PathBuf,
        work: Work,
    ) -> impl Future<Output = Result<T>> + Send + 'static
    where
        T: Send + 'static,
        Work: FnOnce() -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        let session = Arc::clone(&self.session);
        async move { session.with_repository_lease(path, work).await }
    }

    pub fn history_snapshot(
        &self,
        path: PathBuf,
        seed_filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<String> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let read = |operation| session.load(path.clone(), operation);
            open_index(&read, seed_filter.as_ref()).await
        })
    }

    pub fn unreachable_commits(
        &self,
        path: PathBuf,
        shas: Vec<String>,
        seed_filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<Vec<String>> {
        self.on_session(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            unreachable_commits(&read, &shas, seed_filter.as_ref()).await
        })
    }

    pub fn download_lfs_object(
        &self,
        path: PathBuf,
        request: LfsDownloadRequest,
        cancelled: Arc<AtomicBool>,
    ) -> RuntimeFuture<LfsDownloadResult> {
        let downloads = Arc::clone(&self.lfs_downloads);
        self.on_session(move |session| async move {
            let repo_path = path_text(&path)?.to_owned();
            let common_directory = session.granted_common(&path)?;
            let store = session.store();
            let open_store: gitvane_core::stack_submission_session::StoreOpener =
                Box::new(move || Ok(Arc::clone(&store)));
            let progress = RuntimeLfsProgress { cancelled };
            run_lfs_download(
                &downloads,
                open_store,
                common_directory,
                &repo_path,
                &request,
                &progress,
            )
            .await
        })
    }

    pub fn file_diff(
        &self,
        path: PathBuf,
        target: DiffTarget,
        file: String,
        ignore_whitespace: bool,
    ) -> RuntimeFuture<Vec<DiffFile>> {
        self.on_session_read(move |session| async move {
            Ok(vec![diff_of_file(&session, path, target, file, ignore_whitespace).await?])
        })
    }

    pub fn scoped_diff(
        &self,
        path: PathBuf,
        target: DiffTarget,
        read: DiffRead,
        ignore_whitespace: bool,
    ) -> RuntimeFuture<Vec<DiffFile>> {
        self.on_session_read(move |session| async move {
            match read {
                DiffRead::File(None) => return Ok(Vec::new()),
                DiffRead::File(Some(file)) => {
                    let read =
                        ReadOperation::DiffPath { target, path: file.clone(), ignore_whitespace };
                    let files = session.load(path, read).await?.into_diff_path()?;
                    let wanted = files.into_iter().find(|entry| {
                        [&entry.old_path, &entry.new_path]
                            .into_iter()
                            .flatten()
                            .any(|at| *at == file)
                    });
                    return Ok(wanted.into_iter().collect());
                }
                DiffRead::Everything if !ignore_whitespace => {
                    return session.load(path, ReadOperation::Diff { target }).await?.into_diff();
                }
                DiffRead::Everything => {}
            }
            let read = ReadOperation::DiffFiles { target: target.clone(), tracked_only: false };
            let summaries = session.load(path.clone(), read).await?.into_diff_files()?;
            let mut files = Vec::with_capacity(summaries.len());
            for summary in summaries {
                let file = summary
                    .new_path
                    .or(summary.old_path)
                    .ok_or_else(|| Error::Diff { detail: DIFF_SUMMARY_WITHOUT_PATH.to_owned() })?;
                files.push(
                    diff_of_file(&session, path.clone(), target.clone(), file, ignore_whitespace)
                        .await?,
                );
            }
            Ok(files)
        })
    }

    pub fn file_at_revision(
        &self,
        path: PathBuf,
        file: String,
        revision: String,
    ) -> RuntimeFuture<FileState> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let read = ReadOperation::FileAtRevision { path: file.clone(), revision };
            let bytes = session.load(path, read).await?.into_file_at_revision()?;
            run_blocking(PICTURE_OPERATION, move || Ok(FileState::read(&file, bytes))).await
        })
    }

    pub fn list_tree(
        &self,
        path: PathBuf,
        revision: String,
    ) -> RuntimeFuture<Vec<git_engine::TreeEntry>> {
        self.read_operation(
            path,
            ReadOperation::ListTree { revision, path: None, recursive: true },
            ReadResult::into_list_tree,
        )
    }

    pub fn grep_tree(
        &self,
        path: PathBuf,
        revision: String,
        pattern: String,
    ) -> RuntimeFuture<git_engine::GrepReport> {
        self.on_session(move |session| async move {
            let read = ReadOperation::GrepTree {
                pattern,
                revision: Some(revision),
                pathspecs: Vec::new(),
            };
            session.load(path, read).await?.into_grep_tree()
        })
    }

    pub fn compare_files(
        &self,
        path: PathBuf,
        old_sha: String,
        new_sha: String,
        limit: Option<String>,
    ) -> RuntimeFuture<RangeSummary> {
        self.on_session(move |session| async move {
            let old_sha = resolve_revision(&session, &path, old_sha).await?;
            let new_sha = resolve_revision(&session, &path, new_sha).await?;
            let ancestry = ReadOperation::IsAncestor {
                ancestor_sha: old_sha.clone(),
                descendant_sha: new_sha.clone(),
            };
            let target = DiffTarget::TreeToTree { old_sha, new_sha };
            let read = ReadOperation::DiffFiles { target: target.clone(), tracked_only: false };
            let (files, old_is_ancestor) =
                tokio::join!(session.load(path.clone(), read), session.load(path, ancestry));
            let mut files = files?.into_diff_files()?;
            let old_is_ancestor = old_is_ancestor.and_then(|read| read.into_is_ancestor());
            if let Some(limit) = limit {
                files.retain(|file| {
                    diff_path_matches(file.old_path.as_deref(), file.new_path.as_deref(), &limit)
                });
            }
            Ok(RangeSummary { target, files, old_is_ancestor })
        })
    }

    pub fn branches_containing(
        &self,
        path: PathBuf,
        revision: String,
    ) -> ReadFuture<Vec<BranchRef>> {
        self.on_session_started(move |session| async move {
            session
                .load(path, ReadOperation::BranchesContaining { revision })
                .await?
                .into_branches()
        })
    }

    pub fn history_search(
        &self,
        path: PathBuf,
        request: HistorySearchRequest,
    ) -> RuntimeFuture<HistorySearchOutcome> {
        self.on_session(move |session| async move {
            if let Some((base, head)) = commit_range(&request.pattern) {
                let base = resolve_revision(&session, &path, base.to_owned()).await?;
                let head = resolve_revision(&session, &path, head.to_owned()).await?;
                return history_range(&session, path, base, head).await;
            }
            session
                .load(path, ReadOperation::HistorySearch { request })
                .await?
                .into_history_search()
        })
    }

    pub fn commit_files(
        &self,
        path: PathBuf,
        sha: String,
        parents: Vec<String>,
    ) -> RuntimeFuture<Vec<DiffFileSummary>> {
        self.on_session(move |session| async move {
            let target = commit_diff_target(&sha, &parents);
            session
                .load(path, ReadOperation::DiffFiles { target, tracked_only: false })
                .await?
                .into_diff_files()
        })
    }

    pub fn commit_stats(
        &self,
        path: PathBuf,
        sha: String,
        parents: Vec<String>,
    ) -> ReadFuture<Vec<DiffFileStats>> {
        self.diff_stats(path, commit_diff_target(&sha, &parents), Vec::new())
    }

    pub fn diff_stats(
        &self,
        path: PathBuf,
        target: DiffTarget,
        paths: Vec<String>,
    ) -> ReadFuture<Vec<DiffFileStats>> {
        self.on_session_started(move |session| async move {
            session
                .load(path, ReadOperation::DiffStats { target, paths, tracked_only: false })
                .await?
                .into_diff_stats()
        })
    }

    pub fn file_history(
        &self,
        path: PathBuf,
        request: InspectionRequest,
    ) -> ReadFuture<Vec<FileHistoryEntry>> {
        self.on_session_started(move |session| async move {
            let InspectionRequest { path: file, revision, .. } = request;
            session
                .load(path, ReadOperation::FileHistory { path: file, revision: Some(revision) })
                .await?
                .into_file_history()
        })
    }

    pub fn file_blame(&self, path: PathBuf, request: InspectionRequest) -> ReadFuture<FileBlame> {
        self.on_session_started(move |session| async move {
            let InspectionRequest { path: file, revision, .. } = request;
            session
                .load(path, ReadOperation::FileBlame { path: file, revision: Some(revision) })
                .await?
                .into_file_blame()
        })
    }

    pub fn status(
        &self,
        path: PathBuf,
        lane: JobLane,
        request: StatusRequest,
    ) -> ReadFuture<RepositoryStatus> {
        self.on_session_started(move |session| async move {
            retry_superseded(|| {
                let session = Arc::clone(&session);
                let path = path.clone();
                Box::pin(async move {
                    match request {
                        StatusRequest::Passive => session.read_status(path, lane).await,
                        StatusRequest::Explicit => session.read_refreshing_status(path, lane).await,
                    }
                })
            })
            .await
        })
    }

    pub fn worktree_states(
        &self,
        path: PathBuf,
        paths: Vec<String>,
    ) -> ReadFuture<Vec<WorktreeStateRead>> {
        self.on_session_started(move |session| async move {
            local_path(&path)?;
            session
                .read(path, ReadOperation::WorktreeStates { paths })
                .await?
                .into_get_worktree_states()
        })
    }

    pub fn working_diff(&self, path: PathBuf, target: DiffTarget) -> RuntimeFuture<Vec<DiffFile>> {
        self.on_session_read(move |session| async move {
            session.load(path, ReadOperation::Diff { target }).await?.into_diff()
        })
    }

    pub fn worktree_wip_diff(
        &self,
        path: PathBuf,
        target_ref: String,
    ) -> RuntimeFuture<Vec<DiffFile>> {
        self.read_operation(
            path,
            ReadOperation::WorktreeWipDiff { target_ref },
            ReadResult::into_diff,
        )
    }

    pub fn open_workdir_file(
        &self,
        path: PathBuf,
        file: String,
        action: WorkdirFileAction,
    ) -> RuntimeFuture<()> {
        self.blocking(WORKDIR_FILE_OPERATION, move || {
            let repository = repository_text(&path)?;
            match action {
                WorkdirFileAction::Open => open_workdir_file(repository, &file, open_in_system),
                WorkdirFileAction::Reveal => {
                    reveal_workdir_file(repository, &file, reveal_in_system)
                }
            }
        })
    }

    pub fn commit_identity(&self, path: PathBuf) -> ReadFuture<Option<CommitIdentity>> {
        self.on_session_started(move |session| async move {
            in_background_lane(session.load(path, ReadOperation::CommitIdentity {}))
                .await?
                .into_get_commit_identity()
        })
    }

    pub fn integration_preview(
        &self,
        path: PathBuf,
        source_ref: String,
        target_ref: Option<String>,
    ) -> RuntimeFuture<BranchIntegrationPreview> {
        self.read_operation(
            path,
            ReadOperation::PreviewBranchIntegration { source_ref, target_ref },
            ReadResult::into_preview_branch_integration,
        )
    }

    pub fn integration_sessions(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Vec<BranchIntegrationSession>> {
        self.read_operation(
            path,
            ReadOperation::BranchIntegrationSessions {},
            ReadResult::into_branch_integration_sessions,
        )
    }

    pub fn integration_moved_commits(
        &self,
        path: PathBuf,
        source_oid: String,
        target_oid: String,
        offset: u32,
        limit: u32,
    ) -> RuntimeFuture<Vec<String>> {
        self.read_operation(
            path,
            ReadOperation::BranchIntegrationMovedCommits { source_oid, target_oid, offset, limit },
            ReadResult::into_branch_integration_moved_commits,
        )
    }

    pub fn rebase_recoveries(&self, path: PathBuf) -> RuntimeFuture<Vec<RebaseRecoveryEntry>> {
        self.on_session(move |session| async move {
            let listing = session
                .load(path, ReadOperation::RebaseRecoveries {})
                .await?
                .into_list_rebase_recoveries()?;
            Ok(listing.entries)
        })
    }

    pub fn list_discards(&self, path: PathBuf) -> RuntimeFuture<DiscardListing> {
        self.read_operation(path, ReadOperation::Discards {}, ReadResult::into_list_discards)
    }

    pub fn integrate(
        &self,
        path: PathBuf,
        request: BranchIntegrationRequest,
    ) -> RuntimeFuture<BranchIntegrationOutcome> {
        self.mutation_operation(
            path,
            MutationOperation::IntegrateBranches { request },
            MutationResult::into_integrate_branches,
        )
    }

    pub fn rebase_plan(
        &self,
        path: PathBuf,
        upstream_oid: String,
        head_oid: String,
    ) -> RuntimeFuture<RebasePlan> {
        self.read_operation(
            path,
            ReadOperation::BuildRebase { upstream_oid, head_oid },
            ReadResult::into_build_rebase_plan,
        )
    }

    pub fn merge_conflicts(&self, path: PathBuf) -> RuntimeFuture<Vec<MergeConflict>> {
        self.read_operation(
            path,
            ReadOperation::MergeConflicts {},
            ReadResult::into_get_merge_conflicts,
        )
    }

    pub fn session_conflicts(
        &self,
        path: PathBuf,
        integration: BranchIntegrationSession,
    ) -> RuntimeFuture<Vec<MergeConflict>> {
        self.read_operation(
            path,
            ReadOperation::BranchIntegrationConflicts {
                source_worktree_path: integration.source_worktree_path,
                worktree_path: integration.worktree_path,
                request: integration.request,
                pause: integration.pause,
            },
            ReadResult::into_branch_integration_conflicts,
        )
    }

    pub fn merge_token(&self, path: PathBuf) -> RuntimeFuture<Option<MergeRecoveryToken>> {
        self.on_session(move |session| async move {
            let state =
                session.load(path, ReadOperation::MergeRecovery {}).await?.into_merge_recovery()?;
            Ok(state.session().cloned())
        })
    }

    pub fn inspect_submodule(
        &self,
        path: PathBuf,
        submodule_path: String,
    ) -> RuntimeFuture<SubmoduleInspection> {
        self.read_operation(
            path,
            ReadOperation::SubmoduleInspection { submodule_path },
            ReadResult::into_inspect_submodule,
        )
    }

    pub fn preview_destructive(
        &self,
        path: PathBuf,
        operation: DestructiveOperation,
    ) -> RuntimeFuture<OperationConsequence> {
        self.read_operation(
            path,
            ReadOperation::DestructivePreview { operation },
            ReadResult::into_preview_destructive_operation,
        )
    }

    pub fn branch_hygiene(
        &self,
        path: PathBuf,
        base_ref: String,
        stale_after_days: u32,
    ) -> RuntimeFuture<BranchHygieneReport> {
        self.read_operation(
            path,
            ReadOperation::BranchHygiene { base_ref, stale_after_days },
            ReadResult::into_branch_hygiene,
        )
    }

    pub fn coupling(
        &self,
        path: PathBuf,
        paths: Vec<String>,
    ) -> ReadFuture<shared_types::repository_insights::CouplingReport> {
        self.on_session_started(move |session| async move {
            session
                .load(path, ReadOperation::Coupling { paths: paths.clone() })
                .await?
                .coupling_report(&paths)
        })
    }

    pub fn ownership_gaps(
        &self,
        path: PathBuf,
        since: i64,
    ) -> index_ready::IndexRead<OwnershipGaps> {
        let session = Arc::clone(&self.session);
        let source = self.dependencies.clone();
        index_ready::subscribed(&self.handle, async move {
            let remotes = session
                .load(path.clone(), ReadOperation::ResolveRepositoryProviderLink {})
                .await?
                .into_resolve_repository_provider_link()?;
            let provider_kind = match source {
                Some(source) => resolve_ownership_provider_kind(&source.store, &remotes).await?,
                None => None,
            };
            index_ready::read_indexed(
                index_ready::IndexSignal::of(&session, &path),
                || async {
                    session
                        .load(
                            path.clone(),
                            ReadOperation::CurrentOwnershipGaps { since, provider_kind },
                        )
                        .await?
                        .into_ownership_gaps()
                },
                |gaps| {
                    matches!(gaps, OwnershipGaps::IndexBuilding | OwnershipGaps::SnapshotReplaced)
                },
                |_| Ok(()),
            )
            .await
        })
    }

    pub fn message_insights(
        &self,
        path: PathBuf,
        message: Option<String>,
    ) -> ReadFuture<shared_types::MessageInsights> {
        self.on_session_started(move |session| async move {
            let signal = index_ready::IndexSignal::of(&session, &path);
            let mut wake = index_ready::IndexWake::new(signal);
            let mut waiting = true;
            loop {
                wake.mark();
                let insights = session
                    .load(path.clone(), ReadOperation::MessageInsights { message: message.clone() })
                    .await
                    .and_then(|output| output.into_message_insights())?;
                if insights.availability != shared_types::MessageAvailability::Indexing || !waiting
                {
                    return Ok(insights);
                }
                waiting = wake.wait(crate::theme::MESSAGE_INSIGHTS_IDLE_LIMIT).await?;
            }
        })
    }

    pub fn changelog(
        &self,
        path: PathBuf,
        from_ref: String,
        to_ref: String,
    ) -> RuntimeFuture<shared_types::ChangelogReport> {
        self.read_operation(
            path,
            ReadOperation::Changelog { from_ref, to_ref },
            ReadResult::into_changelog,
        )
    }

    pub fn history_purges(&self, path: PathBuf) -> RuntimeFuture<Vec<PurgeManifest>> {
        self.read_operation(
            path,
            ReadOperation::HistoryPurges {},
            ReadResult::into_list_history_purges,
        )
    }

    pub fn history_size(
        &self,
        path: PathBuf,
        scope: RefScope,
    ) -> RuntimeFuture<HistorySizeOutcome> {
        self.read_operation(
            path,
            ReadOperation::HistorySize { scope },
            ReadResult::into_history_size,
        )
    }

    pub fn purge_history(
        &self,
        path: PathBuf,
        request: PurgeRequest,
        job: JobId,
    ) -> RuntimeFuture<PurgeReport> {
        self.on_session(move |session| async move {
            session
                .mutate_with_job(path, MutationOperation::PurgeHistory { request }, job)
                .await?
                .into_purge_history()
        })
    }

    pub fn undo_history_purge(
        &self,
        path: PathBuf,
        purge_id: String,
    ) -> RuntimeFuture<PurgeReport> {
        self.mutation_operation(
            path,
            MutationOperation::UndoHistoryPurge { purge_id },
            MutationResult::into_undo_history_purge,
        )
    }

    pub fn finalize_history_purge(&self, path: PathBuf, purge_id: String) -> RuntimeFuture<()> {
        self.mutation_operation(
            path,
            MutationOperation::FinalizeHistoryPurge { purge_id },
            MutationResult::into_finalize_history_purge,
        )
    }

    pub fn job_progress(&self, job: JobId) -> RuntimeFuture<JobProgress> {
        self.on_session(move |session| async move { session.job_progress(&job) })
    }

    pub fn dependency_summary(
        &self,
        path: PathBuf,
        head: String,
        paths: Vec<String>,
    ) -> RuntimeFuture<DependencyDiffSummary> {
        let source = self.dependencies.clone();
        self.on_session(move |session| async move {
            let (source, settings) = summary_context(source).await?;
            let read = |operation| session.load(path.clone(), operation);
            diff_summary(&read, &path, &head, &paths, &source.directory, &settings).await
        })
    }

    pub fn working_dependency_summary(
        &self,
        path: PathBuf,
        paths: Vec<String>,
    ) -> RuntimeFuture<DependencyDiffSummary> {
        let source = self.dependencies.clone();
        run_on(&self.handle, async move {
            let (source, settings) = summary_context(source).await?;
            working_tree_summary(&path, &paths, &source.directory, &settings).await
        })
    }

    pub fn dependency_detail(
        &self,
        request: DependencyDetailRequest,
    ) -> RuntimeFuture<DependencyDetail> {
        let source = self.dependency_source();
        self.on_session_read(move |session| async move {
            let source = source?;
            let read = |operation| session.load(request.path.clone(), operation);
            inventory_detail(
                &read,
                &source.store,
                InventoryDetailRequest {
                    repository: &request.path,
                    directory: &source.directory,
                    manifest: &request.manifest,
                    head: request.head,
                    base: request.base,
                    scan: request.scan,
                    loaded: request.loaded,
                },
            )
            .await
        })
    }

    pub fn dependency_inventory(
        &self,
        path: PathBuf,
        head: String,
    ) -> RuntimeFuture<(MatchedInventory, MatchedInventory)> {
        let source = self.dependency_source();
        self.on_session(move |session| async move {
            let source = source?;
            let read = |operation| session.load(path.clone(), operation);
            let listed = listed_inventory(&read, &source.store, head).await?;
            Ok((listed.clone(), listed))
        })
    }

    pub fn dependency_matching(&self, listed: MatchedInventory) -> RuntimeFuture<MatchedInventory> {
        let source = self.dependency_source();
        run_on(&self.handle, async move {
            let source = source?;
            matched_inventory(&source.store, &source.directory, listed).await
        })
    }

    pub fn dependency_policies(&self, path: &Path) -> RuntimeFuture<DependencyPolicyState> {
        let source = self.dependency_source();
        let common = self.common_directory(path);
        run_on(&self.handle, async move {
            let source = source?;
            let common = common?;
            let store = Arc::clone(&source.store);
            run_blocking(DEPENDENCY_OPERATION, move || read_policies(&store, &common)).await
        })
    }

    pub fn dependency_policy_update(
        &self,
        path: &Path,
        change: PolicyChange,
        today: i64,
    ) -> RuntimeFuture<PolicyOutcome> {
        let source = self.dependency_source();
        let common = self.common_directory(path);
        run_on(&self.handle, async move {
            let source = source?;
            let common = common?;
            let store = Arc::clone(&source.store);
            run_blocking(DEPENDENCY_OPERATION, move || {
                dependency_policy::apply(&store, &common, change, today)
            })
            .await
        })
    }

    pub fn dependency_releases(
        &self,
        path: &Path,
        direct: Vec<DependencyInsight>,
        latest: Arc<AtomicU64>,
        generation: u64,
        source_of_releases: ReleaseSource,
    ) -> RuntimeFuture<ReleaseFetch> {
        let source = self.dependency_source();
        let common = self.common_directory(path);
        self.on_providers(move |providers| async move {
            let source = source?;
            let common = common?;
            let cache = providers?.cache;
            let transport = match source_of_releases {
                ReleaseSource::Cache => None,
                ReleaseSource::Registry => {
                    Some(RegistryReleaseTransport::new(ReqwestReleaseHttp::new()?))
                }
            };
            let lookup = match &transport {
                Some(transport) => ReleaseLookup::Network(transport),
                None => ReleaseLookup::Cached,
            };
            let store = Arc::clone(&source.store);
            let policies = {
                let store = Arc::clone(&store);
                run_blocking(DEPENDENCY_RELEASE_OPERATION, move || read_policies(&store, &common))
                    .await?
            };
            fetch_release_rows(
                &direct,
                &policies,
                &cache,
                lookup,
                || {
                    let store = Arc::clone(&store);
                    async move {
                        run_blocking(DEPENDENCY_RELEASE_OPERATION, move || {
                            configured_settings(&store)
                        })
                        .await
                    }
                },
                || {
                    if latest.load(Ordering::SeqCst) == generation {
                        Ok(())
                    } else {
                        Err(Error::JobCancelled {
                            query_key: DEPENDENCY_RELEASE_OPERATION.to_owned(),
                            sequence: 0,
                            reason: DEPENDENCY_RELEASE_SUPERSEDED.to_owned(),
                            cause: JobCancellationCause::SupersededByNewerRequest,
                        })
                    }
                },
            )
            .await
        })
    }

    pub fn dependency_compare(
        &self,
        path: PathBuf,
        base: String,
        head: String,
    ) -> RuntimeFuture<DependencyCompareOutcome> {
        let source = self.dependency_source();
        self.on_session(move |session| async move {
            let source = source?;
            let read = |operation| session.load(path.clone(), operation);
            compare_inventories(&read, &source.store, &source.directory, base, head).await
        })
    }

    pub fn dependency_origin(
        &self,
        path: PathBuf,
        head: String,
        identity: DependencyIdentity,
    ) -> RuntimeFuture<DependencyOriginOutcome> {
        self.on_session_read(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            fetch_dependency_origin(&read, DependencyRevision::try_new(head)?, identity).await
        })
    }

    pub fn dependency_explore(
        &self,
        path: PathBuf,
        head: String,
        identity: DependencyIdentity,
        kind: ExploreKind,
    ) -> RuntimeFuture<ExploreData> {
        self.on_session_read(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            let revision = DependencyRevision::try_new(head)?;
            Ok(match kind {
                ExploreKind::Tree => ExploreData::Tree(
                    fetch_dependency_tree(&read, revision, identity.manifest_path).await?,
                ),
                ExploreKind::Paths => {
                    ExploreData::Paths(fetch_dependency_paths(&read, revision, identity).await?)
                }
                ExploreKind::Locations => ExploreData::Locations(
                    fetch_dependency_locations(&read, revision, identity).await?,
                ),
                ExploreKind::Usages => ExploreData::Usages(
                    fetch_dependency_usages(
                        &read,
                        DependencyUsageQuery {
                            revision: Some(revision.as_str().to_owned()),
                            identity,
                            roots: Vec::new(),
                        },
                    )
                    .await?,
                ),
            })
        })
    }

    pub fn dependency_bump_plan(
        &self,
        path: PathBuf,
        head: String,
        identity: DependencyIdentity,
        target: BumpTarget,
    ) -> RuntimeFuture<DependencyBumpPlan> {
        self.on_session(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            fetch_dependency_bump_plan(&read, DependencyRevision::try_new(head)?, identity, target)
                .await
        })
    }

    pub fn dependency_bump_apply(
        &self,
        path: PathBuf,
        plan: DependencyBumpPlan,
    ) -> RuntimeFuture<usize> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session
                .mutate(path, MutationOperation::WriteDependencyBump { plan })
                .await?
                .into_write_dependency_bump()
        })
    }

    pub fn dependency_corpus_refresh(
        &self,
        stop: watch::Receiver<bool>,
        events: mpsc::UnboundedSender<CorpusRefreshEvent>,
    ) -> RuntimeFuture<()> {
        let source = self.dependency_source();
        run_on(&self.handle, async move {
            let source = source?;
            let sync = AdvisoryCorpusSync::new()?;
            let load_settings = || {
                let store = Arc::clone(&source.store);
                run_blocking(DEPENDENCY_SYNC_OPERATION, move || configured_settings(&store))
            };
            let announce = events.clone();
            let announcer: FirstRequestAnnouncer = Arc::new(move || {
                if announce.send(CorpusRefreshEvent::Syncing).is_err() {
                    tracing::warn!("{CORPUS_EVENTS_CLOSED}");
                }
            });
            let publisher = events.clone();
            let refresh = run_corpus_refresh(
                stop,
                &sync,
                source.directory.clone(),
                load_settings,
                || {
                    Ok(ReqwestAdvisoryTransport::new()?
                        .announcing_first_request(Arc::clone(&announcer)))
                },
                move |ecosystem, result| {
                    if publisher.send(CorpusRefreshEvent::Settled { ecosystem, result }).is_err() {
                        tracing::warn!("{CORPUS_EVENTS_CLOSED}");
                    }
                },
            );
            tokio::select! {
                () = refresh => Ok(()),
                () = events.closed() => Err(Error::Ipc { detail: CORPUS_EVENTS_CLOSED.to_owned() }),
            }
        })
    }

    pub fn dependency_sync_corpus(
        &self,
        enable_lookups: bool,
    ) -> RuntimeFuture<AdvisoryCorpusSyncOutcome> {
        let source = self.dependency_source();
        run_on(&self.handle, async move {
            let source = source?;
            let store = Arc::clone(&source.store);
            let settings = run_blocking(DEPENDENCY_SYNC_OPERATION, move || {
                if enable_lookups {
                    workspace_runtime::operational_settings::update_app_settings(
                        &store,
                        |settings| {
                            settings.dependency_insights.network_mode =
                                shared_types::DependencyNetworkMode::Online;
                            Ok(())
                        },
                    )?;
                }
                let settings = configured_settings(&store)?;
                require_online(&settings)?;
                Ok(settings)
            })
            .await?;
            let request = SyncAdvisoryCorpusRequest {
                ecosystems: settings.enabled_ecosystems.clone(),
                budget_bytes: settings.corpus_budget_bytes,
                force: false,
            };
            let transport = ReqwestAdvisoryTransport::new()?;
            AdvisoryCorpusSync::new()?.sync(source.directory.clone(), request, &transport).await
        })
    }

    pub fn dependency_config_preview(
        &self,
        path: PathBuf,
        today: i64,
        advisory_packages: BTreeSet<String>,
    ) -> RuntimeFuture<ConfigPreview> {
        let source = self.dependency_source();
        let common = self.common_directory(&path);
        run_on(&self.handle, async move {
            let source = source?;
            let common = common?;
            run_blocking(DEPENDENCY_CONFIG_OPERATION, move || {
                dependency_config::preview(&source.store, &common, &path, today, advisory_packages)
            })
            .await
        })
    }

    pub fn dependency_config_write(
        &self,
        path: PathBuf,
        files: Vec<ProjectFileWrite>,
    ) -> RuntimeFuture<usize> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session
                .mutate(path, MutationOperation::WriteProjectConfig { files })
                .await?
                .into_write_project_config()
        })
    }

    pub fn activity(
        &self,
        path: PathBuf,
        query: shared_types::repository_insights::ActivityQuery,
        seed_filter: Option<GraphSeedFilter>,
        updates: tokio::sync::mpsc::UnboundedSender<RepositoryActivity>,
    ) -> index_ready::IndexRead<RepositoryActivity> {
        let session = Arc::clone(&self.session);
        index_ready::subscribed(&self.handle, async move {
            index_ready::read_indexed(
                index_ready::IndexSignal::of(&session, &path),
                || async {
                    let operation = ReadOperation::CommitIndexStatus {
                        seed_filter: seed_filter.clone(),
                        retry_failed: false,
                    };
                    let status =
                        session.load(path.clone(), operation).await?.into_commit_index_status()?;
                    let operation = ReadOperation::RepositoryActivity {
                        snapshot: status.snapshot,
                        query: query.clone(),
                    };
                    session.load(path.clone(), operation).await?.into_repository_activity()
                },
                |activity| {
                    matches!(
                        activity,
                        RepositoryActivity::Building
                            | RepositoryActivity::Ready { is_complete: false, .. }
                    )
                },
                |activity| updates.send(activity.clone()).map_err(|_| Error::HistoryIndexCancelled),
            )
            .await
        })
    }

    pub fn graph_date_map(&self, path: PathBuf, snapshot: String) -> RuntimeFuture<GraphDateMap> {
        self.read_operation(
            path,
            ReadOperation::GraphDateMap { snapshot },
            ReadResult::into_graph_date_map,
        )
    }

    pub fn graph_heat_range(
        &self,
        path: PathBuf,
        snapshot: String,
        start: u64,
        count: u32,
        metric: GraphHeatMetric,
    ) -> RuntimeFuture<GraphHeatRange> {
        self.read_operation(
            path,
            ReadOperation::GraphHeatRange { snapshot, start, count, metric },
            ReadResult::into_graph_heat_range,
        )
    }

    pub fn graph_range_first_commit(
        &self,
        path: PathBuf,
        snapshot: String,
        from_timestamp: i64,
        to_timestamp: i64,
    ) -> RuntimeFuture<(GraphDateSelection, Option<String>)> {
        self.on_session(move |session| async move {
            let selection = session
                .load(
                    path.clone(),
                    ReadOperation::GraphDateSelection {
                        snapshot: snapshot.clone(),
                        from_timestamp,
                        to_timestamp,
                    },
                )
                .await?
                .into_graph_date_selection()?;
            let Some(start) = selection.first_position else {
                return Ok((selection, None));
            };
            let range = session
                .load(
                    path,
                    ReadOperation::CommitRange { snapshot, start, count: 1, pinned_sha: None },
                )
                .await?
                .into_commit_range()?;
            let node = range.nodes.into_iter().next().ok_or_else(|| Error::Validation {
                reason: GRAPH_POSITION_UNRESOLVED.to_owned(),
            })?;
            Ok((selection, Some(node.sha)))
        })
    }

    pub fn agent_leases(&self, path: PathBuf) -> ReadFuture<Vec<AgentWorktreeLease>> {
        run_started_on(&self.handle, read_agent_leases(path))
    }

    pub fn break_agent_lease(&self, path: PathBuf, lease_id: String) -> RuntimeFuture<()> {
        run_on(&self.handle, async move {
            parse_agent_lease_id(&lease_id)?;
            let missing = || Error::AgentLeaseNotFound { lease_id: lease_id.clone() };
            let host = discover_lease_host().await?.ok_or_else(missing)?;
            host.break_agent_lease(path, lease_id.clone()).await.map_err(|error| match error {
                HostDispatchError::Failure(failure) if failure.code == missing().code() => {
                    missing()
                }
                other => lease_host_error(other),
            })
        })
    }

    pub fn mutate_all(
        &self,
        path: PathBuf,
        operations: Vec<MutationOperation>,
    ) -> RuntimeFuture<Vec<MutationResult>> {
        self.on_session(move |session| async move {
            run_mutations(&session, path, operations, true).await.into_iter().collect()
        })
    }

    pub fn mutate_each(
        &self,
        path: PathBuf,
        operations: Vec<MutationOperation>,
    ) -> RuntimeFuture<Vec<Result<MutationResult>>> {
        self.on_session(move |session| async move {
            Ok(run_mutations(&session, path, operations, false).await)
        })
    }

    pub fn working_file(&self, path: PathBuf, file: String) -> RuntimeFuture<WorkingFileRead> {
        self.read_operation(
            path,
            ReadOperation::WorkingFile { path: file },
            ReadResult::into_working_file,
        )
    }

    pub fn save_working_file(
        &self,
        path: PathBuf,
        request: WorkingFileSaveRequest,
    ) -> RuntimeFuture<WorkingFileSave> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session
                .mutate(path, MutationOperation::SaveWorkingFile { request })
                .await?
                .into_save_working_file()
        })
    }

    pub fn apply_suggestion(
        &self,
        path: PathBuf,
        request: SuggestionApplyRequest,
    ) -> RuntimeFuture<WorkingFileSave> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session
                .mutate(path, MutationOperation::ApplySuggestion { request })
                .await?
                .into_apply_suggestion()
        })
    }

    pub fn diff_context(
        &self,
        path: PathBuf,
        request: DiffContextRequest,
    ) -> RuntimeFuture<Vec<DiffLine>> {
        self.read_operation(
            path,
            ReadOperation::DiffContext { request },
            ReadResult::into_diff_context,
        )
    }

    pub fn diff_sources(
        &self,
        path: PathBuf,
        requests: Vec<SourceRequest>,
    ) -> RuntimeFuture<ParsedSources> {
        self.on_session(move |session| async move {
            let mut texts = Vec::with_capacity(requests.len());
            for SourceRequest { key, language, origin } in requests {
                let text = source_text(&session, path.clone(), origin).await;
                if !matches!(text, Err(Error::RevisionNotFound { .. })) {
                    texts.push((key, language, text));
                }
            }
            run_blocking(HIGHLIGHT_OPERATION, move || {
                let parse = |(key, language, text): (String, _, Result<Option<String>>)| {
                    let source =
                        text.map(|text| text.and_then(|text| SourceSyntax::parse(language, &text)));
                    (key, source)
                };
                Ok(texts.into_iter().map(parse).collect())
            })
            .await
        })
    }

    pub fn image_blob(
        &self,
        path: PathBuf,
        PictureId { oid, drawing }: PictureId,
        wanted: Weak<()>,
        renderer: SvgRenderer,
    ) -> RuntimeFuture<LoadedImage> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let read = session.load(path, ReadOperation::ImageBlob { oid }).await?;
            let blob = read.into_image_blob()?;
            let slot = PICTURE_SLOTS
                .acquire()
                .await
                .map_err(|error| Error::Validation { reason: error.to_string() })?;
            if wanted.strong_count() == 0 {
                return Ok((ImagePreview::Notice(ImageNotice::Loading), None));
            }
            run_blocking(PICTURE_OPERATION, move || {
                let _slot = slot;
                Ok(image_preview(blob, drawing, renderer))
            })
            .await
        })
    }

    pub fn uasset_summary(
        &self,
        path: PathBuf,
        source: shared_types::DiffBlob,
    ) -> RuntimeFuture<UassetSummaryRead> {
        self.on_session(move |session| async move {
            session.load(path, ReadOperation::UassetSummary { source }).await?.into_uasset_summary()
        })
    }

    pub fn review_file_diff(
        &self,
        path: PathBuf,
        base_oid: String,
        head_oid: String,
        file: String,
        previous_path: Option<String>,
    ) -> RuntimeFuture<Option<DiffFile>> {
        self.read_operation(
            path,
            ReadOperation::ReviewFileDiff { base_oid, head_oid, path: file, previous_path },
            ReadResult::into_review_file_diff,
        )
    }

    pub fn review_files(
        &self,
        path: PathBuf,
        base_oid: String,
        head_oid: String,
    ) -> RuntimeFuture<Vec<LocalReviewFile>> {
        self.read_operation(
            path,
            ReadOperation::ReviewFiles { base_oid, head_oid },
            ReadResult::into_review_files,
        )
    }

    pub fn watch_baseline(&self, path: PathBuf) -> RuntimeFuture<WatchBaseline> {
        self.blocking(WATCH_OPERATION, move || {
            local_path(&path)?;
            let repo_path = path_text(&path)?;
            Ok(WatchBaseline {
                refs: git_engine::repository_watch_snapshot(repo_path)?,
                token: git_engine::get_checkout_change_token(repo_path)?,
            })
        })
    }

    pub fn watch(&self, path: PathBuf) -> RuntimeFuture<HubSubscription> {
        let hub = self.watches.clone();
        self.blocking(WATCH_OPERATION, move || {
            local_path(&path)?;
            hub.subscribe(&path)
        })
    }
}

async fn resolve_revision(
    session: &Arc<DashboardSession>,
    path: &Path,
    revision: String,
) -> Result<String> {
    session
        .load(path.to_path_buf(), ReadOperation::ResolveRevision { revision })
        .await?
        .into_resolve_revision()
}

async fn history_range(
    session: &Arc<DashboardSession>,
    path: PathBuf,
    base: String,
    head: String,
) -> Result<HistorySearchOutcome> {
    let operation = ReadOperation::LogPage {
        request: GraphPageRequest {
            seed_filter: Some(GraphSeedFilter { hidden_refs: vec![base], solo_ref: None }),
            pinned_sha: None,
            cursor: None,
            limit: HISTORY_RANGE_LIMIT,
        },
        positive_refs: vec![head],
        filter: git_engine::LogFilter::default(),
        graph: false,
        oneline: false,
        cursor_budget_bytes: git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
    };
    let page = session.load(path, operation).await?.into_log_page()?;
    Ok(HistorySearchOutcome {
        examined: u32::try_from(page.nodes.len())
            .map_err(|error| Error::Validation { reason: error.to_string() })?,
        truncated: page.has_more || page.truncation.is_some(),
        hits: page
            .nodes
            .into_iter()
            .map(|node| HistorySearchHit { sha: node.sha, summary: node.summary })
            .collect(),
    })
}

impl RepositoryRuntime {
    pub fn triage_connections(&self) -> RuntimeFuture<Vec<shared_types::TrackerConnection>> {
        self.on_issue_intake(move |intake| async move { intake?.triage_connections().await })
    }

    pub fn triage(
        &self,
        connection: shared_types::TrackerConnection,
        action: gitvane_core::issue_intake::TriageAction,
    ) -> RuntimeFuture<Vec<store::jira_triage::Snapshot>> {
        self.on_issue_intake(move |intake| async move { intake?.triage(connection, action).await })
    }
}

impl RepositoryRuntime {
    pub fn triage_links(
        &self,
        path: PathBuf,
        connection_id: String,
        only_tracker: bool,
    ) -> RuntimeFuture<Option<gitvane_core::repository_pull_requests::TriageLinks>> {
        let providers = self.providers.clone();
        let session = self.session.clone();
        self.on_issue_intake(move |intake| async move {
            let Some(providers) = providers else { return Ok(None) };
            let intake = intake?;
            let bindings = tracker_bindings(&session, &intake, &path).await?;
            let source = repository_source(&session, path).await?;
            let Some(mut links) = gitvane_core::repository_pull_requests::triage_links(
                &providers.environment,
                &source,
            )
            .await?
            else {
                return Ok(None);
            };
            links.links.retain(|key, _| {
                let Some((prefix, _)) = key.split_once('-') else { return false };
                let mut candidates = bindings.iter().filter(|binding| {
                    binding.prefixes.iter().any(|value| value.eq_ignore_ascii_case(prefix))
                });
                match candidates.next() {
                    Some(binding) => {
                        binding.connection_id == connection_id && candidates.next().is_none()
                    }
                    None => only_tracker,
                }
            });
            Ok(Some(links))
        })
    }
}

impl RepositoryRuntime {
    pub fn jira_queue(
        &self,
        connection: shared_types::TrackerConnection,
        action: shared_types::jira_outbox::JiraQueueAction,
    ) -> RuntimeFuture<gitvane_core::issue_trackers::JiraQueueRun> {
        self.on_issue_intake(
            move |intake| async move { intake?.jira_queue(connection, action).await },
        )
    }
}
