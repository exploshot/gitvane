mod automatic_reviews;
mod ci_runs;
mod code_notes;
mod dependency_insights;
mod issue_intake;
mod local_fit;
mod pull_request_text;
pub use pull_request_text::PullRequestTextAccess;
mod palette_search;
mod previews;
mod provider_reviews;
mod repository_preferences;
mod repository_reads;
mod stacks;

pub mod account_watch;
pub mod dashboard_startup;
pub mod index_ready;
#[cfg(target_os = "linux")]
pub mod web_view;

pub use automatic_reviews::{load_review_settings, save_review_settings};
pub use ci_runs::CiLogRequest;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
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
use crate::model::{ReleaseStopRequest, ReleaseSubject};
use crate::space_backend::SpaceBackend;
use engine_git::{GitEnvironmentPolicy, LeftPointer, LfsFile, LfsPermission};
use gitvane_core::account_email_logins::{
    CachedAccountEmails, cached_account_emails, refresh_account_emails,
};
use gitvane_core::cli_provider::CreatedPullRequest;
use gitvane_core::commit_pull_requests::commit_pull_requests as core_commit_pull_requests;
use gitvane_core::conflict_agent::{self, ConflictAgentReadout, PausedNodeTarget};
use gitvane_core::conflict_host::{
    self, HostClient, HostDispatchError, HostHandle, HostServices, RunHost,
};
use gitvane_core::dependency_config::{self, ConfigPreview};
use gitvane_core::dependency_corpus::{AdvisoryCorpusSync, run_corpus_refresh};
use gitvane_core::dependency_local::{
    DependencyCompareOutcome, DependencyDetail, DependencyDiffSummary, InstalledLicense,
    InventoryDetailRequest, LoadedRows, MatchedInventory, ReleaseFetch, ReleaseLookup,
    WORKING_BASE_REVISION, compare_inventories, configured_settings, diff_summary,
    fetch_release_rows, installed_license, inventory_detail, judge_release_licenses,
    listed_inventory, matched_inventory, period_summary, stored_inventory, working_tree_summary,
};
use gitvane_core::dependency_policy::{self, PolicyChange, PolicyOutcome, read as read_policies};
use gitvane_core::deployed_preview::deployed_preview;
use gitvane_core::flow_start;
use gitvane_core::forge_repositories::list_forge_repositories;
use gitvane_core::issue_intake::{
    IssueCursor, IssueIntake, IssueListing, IssueMarks, IssueScope, cached_provider_issue_page,
    post_provider_issue_comment, read_tracker_bindings, refresh_provider_issue_page,
    stored_tracker_bindings,
};
use gitvane_core::issue_trackers::JiraIssueAction;
use gitvane_core::lfs_checkout::LfsQuestion;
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
use gitvane_core::provider_service::{
    Connection, ProviderService, announce_keychain_answer, ask_keychain_again, keychain_answers,
    set_unopened_sign_ins_aside,
};
pub use gitvane_core::provider_service::{keychain_answer_count, keychain_still_waiting};
use gitvane_core::pull_request_issue_links::{
    connected_pull_request_scope, set_pull_request_issue,
};
use gitvane_core::pull_request_snapshots::{LedgerSyncBudget, ProviderSnapshotSources};
use gitvane_core::pull_request_sync::SyncProgressSender;
use gitvane_core::pull_request_teams::{ConnectionViewerTeams, load_stored_viewer_teams};
use gitvane_core::remote_lfs::RemoteWorkspace;
use gitvane_core::remote_stacks::{adopt_remote_stack, checkout_remote_tip};
use gitvane_core::remote_worktrees::remote_worktree_listing;
use gitvane_core::repository_provider_links::{
    resolve_ownership_provider_kind, start_pull_request_url_for_local,
};
use gitvane_core::repository_pull_requests::{
    BranchProtection, NotLinkedReason, ProviderLink, RepositoryPullRequests, RepositorySource,
    cached_pull_request_reference, live_or_stored_link, load_repository_pull_requests,
    load_repository_pull_requests_page, remote_branch_protection, repository_ci_insights,
    resolve_linked_repository, stored_or_resolved_repository, stored_pull_request,
    stored_repository_pull_requests, sync_repository_pull_requests,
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
use gitvane_core::stack_panel::{self, StackImportReadout, StackPanelData};
use gitvane_core::stack_submission_session::{
    CredentialWarningSink, account_clone_credentials, clone_credentials, session_credentials,
};
use gitvane_core::stored_reads::{self, Stored, StoredItem};
use gpui::SvgRenderer;
use providers::advisory::{FirstRequestAnnouncer, ReqwestAdvisoryTransport};
use providers::contract::capability::CapabilityOutcome;
use providers::contract::commit_pull_requests::CommitPullRequests;
use providers::contract::time::SystemClock;
use providers::github_account_emails::EmailLoginsOutcome;
use providers::lfs::LfsProgress;
use providers::release::{RegistryReleaseTransport, ReqwestReleaseHttp};
use shared_errors::{
    Error, FlowRejection, InvalidRequestSite, JobCancellationCause, Result,
    RunHostUnavailableReason,
};
use shared_types::CommitNode;
use shared_types::DependencyInsightSettings;
use shared_types::PushRefspecRequest;
use shared_types::RepositoryAgentChoice;
use shared_types::RunState;
use shared_types::WorktreeStateRead;
use shared_types::agent_bus::BusReviewBridge;
use shared_types::automatic_fetch::AutomaticFetchChoice;
use shared_types::dependency_policy::DependencyPolicyState;
use shared_types::endpoint::{REMOTE_SCHEME, is_remote_endpoint};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowPackage};
use shared_types::forge_repository::{ForgeRepositoryPage, ForgeRepositoryQuery};
use shared_types::history_purge::{PurgeReport, PurgeRequest};
use shared_types::history_reorder::HistoryReorderPreflight;
use shared_types::outbox::{OutboxEntry, ReplayReport};
use shared_types::pr_query::PrQueryState;
use shared_types::preview::DeployedPreview;
use shared_types::preview::{
    PreviewAdapterSnapshot, PreviewApproval, PreviewConfigurationEdit, PreviewExportOutcome,
    PreviewIdentity, PreviewProposal, PreviewSessionOutcome,
};
use shared_types::preview_images::PreviewImagesState;
use shared_types::provider::{
    ProviderAccountListing, ProviderChangedFile, ProviderCheck, ProviderCommentPage, ProviderIssue,
    ProviderIssueCommentOutcome, ProviderIssueCommentRequest, ProviderIssuePage,
    ProviderIssueState, ProviderJobLog, ProviderJobLogRequest, ProviderKind,
    ProviderPullRequestActionReceipt, ProviderPullRequestActionRequest, ProviderRepository,
    ProviderReviewComment, ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewStatus,
    ProviderReviewSubmit,
};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrPageResponse, PrSyncSummary};
use shared_types::pull_request_issue_links::PullRequestIssueScope;
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::release_flow::ReleasePreview;
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneJobUpdate, CloneStartOutcome, CloneTransport, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use shared_types::repository_insights::GraphDateSelection;
use shared_types::repository_insights::{OwnershipGaps, RepositoryActivity};
use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::review_marks::{ReviewMarkRequest, ReviewMarkSet};
use shared_types::saved_pr_view_ipc::{SavedPrViewInput, SavedPrViewOrigin};
use shared_types::{
    AdvisoryCorpusSyncOutcome, BranchIntegrationSession, CommitIdentity,
    CreateLocalPullRequestRequest, DestructiveOperation, DiffContextRequest, DiffFile,
    DiffFileStats, DiffFileSummary, DiffLine, DiffTarget, DiscardListing, GraphPage,
    GraphPageRequest, GraphSeedFilter, HistorySearchHit, HistorySearchOutcome,
    HistorySearchRequest, IssueTransition, JobId, JobProgress, LfsDownloadRequest,
    LfsDownloadResult, LocalPullRequestCreateOutcome, LocalPullRequestCreateRefusal,
    LocalPullRequestId, LocalPullRequestSource, MergeConflict, MergeRecoveryToken,
    OperationConsequence, ProjectFileWrite, RebaseRecoveryEntry, RepositoryCommandOptions,
    RepositorySettings, RepositoryStatus, ReviewAnalysisManifest, ReviewAnalysisPage,
    ReviewAnalysisScope, ReviewRepositoryProgress, StackListing, SuggestionApplyRequest,
    SwitchWithChangesOutcome, SwitchWithChangesRequest, SyncAdvisoryCorpusRequest, WorkingFileRead,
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
use workspace_runtime::agent_commit_marks::{LoadedCommitMarks, agent_commit_marks};
use workspace_runtime::agent_leases::parse_agent_lease_id;
use workspace_runtime::agent_runs::{IsolationPreflight, KeptRow, RunServices};
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::build_window::{DueBuildReport, run_all_due_builds};
use workspace_runtime::clone_operation::CloneProgressPublisher;
use workspace_runtime::code_index::{
    CodeIndexReport, CodeSearchReport, CodeShare, MAX_CODE_SEARCH_LIMIT,
};
use workspace_runtime::commit_diff::{commit_diff_target, diff_path_matches};
use workspace_runtime::conflict_agent::ConflictAgentAdmission;
use workspace_runtime::credential_settlement::CredentialSettlement;
use workspace_runtime::dashboard::{
    DashboardFailure, DashboardService, DashboardSnapshot, READS_FAILURE_SOURCE, RowFailureSource,
};
use workspace_runtime::dashboard_reopen::{RemoteReopen, ReopenOutcome};
use workspace_runtime::dashboard_session::{DashboardSession, ProviderAccounts, RemovedRecent};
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
use workspace_runtime::lfs_files::SessionHost;
use workspace_runtime::local_clone::{LocalCloneConsent, LocalCloneRegistry};
use workspace_runtime::local_review_quality;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::open_reviews::{OpenReviewEnforcer, OpenReviews};
use workspace_runtime::operational_repository::RepositoryGrantList;
use workspace_runtime::preview::{PreviewPairStart, PreviewReview, PreviewService};
use workspace_runtime::pull_request_checkout::PullRequestCheckedOut;
use workspace_runtime::pull_request_snapshot::{
    SnapshotPriority, commits_at_head, stored_files_at_head,
};
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;
use workspace_runtime::pull_request_sync_coordinator::{PullRequestSyncCoordinator, SyncEvent};
use workspace_runtime::reads::{HistoryHits, ReadOperation, ReadResult};
use workspace_runtime::release_execution::ReleaseFlowRunner;
use workspace_runtime::release_local::LocalReleaseHost;
use workspace_runtime::release_service::ReleaseStart;
use workspace_runtime::repository_instructions::{InstructionsChange, RepositoryInstructions};
use workspace_runtime::repository_watch_hub::{HubSubscription, RepositoryWatchHub};
use workspace_runtime::review_inventory::LocalReviewFile;
use workspace_runtime::review_precompute::in_background_lane;
use workspace_runtime::tool_permissions::{AgentToolSettings, ToolGroup, ToolPermission};
use workspace_runtime::transport::{TransportOperation, TransportResult};
use workspace_runtime::workdir_files::{
    WorkdirFileAction, open_in_system, open_workdir_file, reveal_in_system, reveal_workdir_file,
};

use crate::jobs::{is_cancelled, retry_superseded};
use crate::model::{
    AccountViews, ConversationComment, DiffRead, ExploreData, ExploreKind, FileState, FlowDecision,
    ImageNotice, ImagePreview, InspectionRequest, Listing, LoadedImage, LoadedSound, LoadedUasset,
    LocalPullRequestDraft, MarkChange, PageRequest, ParsedSources, PcmSound, PictureId,
    PreviewTarget, ProviderReference, PullRequestCheckoutTarget, RangeSummary, RepositoryData,
    RepositoryOfflineMarks, ReviewMarksSnapshot, ReviewTarget, RunGroup, SoundPreview,
    SoundSamples, SourceOrigin, SourceRequest, SourceSyntax, StackOutcome, StackPlan,
    SubmodulePage, TableRequest, TableSheet, UassetPreview, commit_range, conversation_comments,
    image_preview, sound_preview, sound_samples, stoppable, uasset_preview,
};
use crate::preview_host::{self, PreviewHost, PreviewImagesFetched};
use crate::pull_requests::{
    OfflineSet, ProviderRequestMode, load_offline_marks, load_outbox_entries, open_review_snapshot,
    provider_offline_syncer, release_offline_set, resolve_outbox_operation,
    sync_listed_pull_requests, take_offline_set,
};
use crate::remote::RemoteRuntime;
use workspace_runtime::pull_request_offline::{
    OfflineRelease, OfflineReport, stored_review_comments,
};

pub(crate) mod bisect;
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
const LORE_SERVER_OPERATION: &str = "lore_server";
const LFS_FILL_OPERATION: &str = "fill_lfs_pointers";
const LFS_ADDRESS_OPERATION: &str = "confirmed_lfs_address";
const WATCH_OPERATION: &str = "repository_watch";
const PANE_LAYOUT_OPERATION: &str = "repository_pane_layout";
const PICTURE_OPERATION: &str = "read_picture";
static PICTURE_SLOTS: Semaphore = Semaphore::const_new(2);
const HIGHLIGHT_OPERATION: &str = "diff_highlight_sources";
const TABLE_OPERATION: &str = "diff_text_tables";
const CODE_SHARING_ALREADY_ATTACHED: &str = "code index sharing is already attached";
const EXPLORER_SECTIONS_PATCH_FIELD: &str = "explorerSections";
const WORKTREE_SETTINGS_OPERATION: &str = "worktree_settings";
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
const LAST_STATUS_OPERATION: &str = "last_status";
const STACK_PLAN_TRUNK_OPERATION: &str = "read_stack_plan_trunk";
const PATCH_FILE_NOT_REGULAR: &str = "the patch source is not a regular file";
const PATCH_FILE_TOO_LARGE: &str = "the patch file exceeds the size limit";
const REPOSITORY_PATH_NOT_TEXT: &str = "repository path is not valid text";

pub type CacheFaults = mpsc::UnboundedSender<(&'static str, Error)>;

fn report_fault(faults: &CacheFaults, summary: &'static str, error: Error) -> Result<()> {
    faults.send((summary, error)).map_err(|unsent| unsent.0.1)
}

pub fn credential_warning_sink() -> (CredentialWarningSink, mpsc::UnboundedReceiver<String>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let sink: CredentialWarningSink = Arc::new(move |warning| {
        if let Err(error) = sender.send(warning) {
            tracing::warn!(%error, "credential warning receiver closed");
        }
    });
    (sink, receiver)
}

pub fn drain_warnings(mut receiver: mpsc::UnboundedReceiver<String>) -> Vec<String> {
    std::iter::from_fn(|| receiver.try_recv().ok()).collect()
}

fn create_refusal(reason: &LocalPullRequestCreateRefusal) -> ::texts::Text {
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
    fn remove(&self, path: String) -> RuntimeFuture<RemovedRecent>;
    fn restore(&self, entry: RecentRepositoryEntry) -> RuntimeFuture<Option<String>>;
    fn relocate(&self, path: String, to: PathBuf) -> RuntimeFuture<()>;
    fn pinned(&self) -> RuntimeFuture<HashSet<String>>;
    fn set_pinned(&self, path: String, pinned: bool) -> RuntimeFuture<HashSet<String>>;
}

#[derive(Debug, Clone)]
pub enum StatusRequest {
    Passive,
    Explicit,
    Named { previous: RepositoryStatus, paths: BTreeSet<PathBuf>, merged: Arc<AtomicBool> },
}

pub struct SessionActions(pub Arc<DashboardSession>);

impl RepositoryActions for SessionActions {
    fn open(&self, path: PathBuf) -> OpenFuture {
        let session = Arc::clone(&self.0);
        Box::pin(async move { session.open_recorded(path).await })
    }

    fn remove(&self, path: String) -> RuntimeFuture<RemovedRecent> {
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
        joined.await.map_err(|error| Error::Ipc {
            detail: format!("dashboard runtime task did not complete: {error}"),
        })?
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
    pub tags: Listing<engine_git::TagList>,
    pub worktrees: Listing<Vec<Worktree>>,
    pub submodules: Listing<SubmoduleListing>,
    pub history_cut: Result<Vec<String>>,
    pub push_target: Result<PushRefspecRequest>,
}

async fn read_push_target(
    session: &Arc<DashboardSession>,
    path: &Path,
    branch: Option<String>,
) -> Result<PushRefspecRequest> {
    let remembered = session.command_options(path.to_path_buf()).await?.push_remote;
    session
        .load(path.to_path_buf(), ReadOperation::BranchPushTarget { branch, remembered })
        .await?
        .into_branch_push_target()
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

async fn read_agent_leases(data_dir: PathBuf, path: PathBuf) -> Result<Vec<AgentWorktreeLease>> {
    match HostClient::discover(data_dir).await? {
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
    engine_git::select_diff_file(files, &file)
}

async fn confirm_lore_host(store: Arc<store::SqlStore>, host: String) -> Result<()> {
    run_blocking(LORE_SERVER_OPERATION, move || {
        gitvane_core::lore_server::confirm_host(&store, &host).map(drop)
    })
    .await
}

pub(crate) async fn transport_on(
    session: &DashboardSession,
    path: PathBuf,
    operation: TransportOperation,
    unattended: bool,
    job: Option<JobId>,
) -> Result<CredentialSettlement<TransportResult>> {
    if let Some(lore) = session.repository_scope().lore_repository(&path)? {
        if unattended {
            return Err(lore.refusal());
        }
        let (store, asked) = (session.store(), lore.clone());
        let server = run_blocking(LORE_SERVER_OPERATION, move || {
            gitvane_core::lore_server::server_of(&store, &asked)
        })
        .await?;
        let result = session.lore_transport(lore, operation, server, job).await;
        return Ok(CredentialSettlement { result, warning: None });
    }
    let credentials = session_credentials(session, &path, unattended)?;
    let operation = with_configured_refspecs(session, &path, operation).await?;
    Ok(session
        .transport(
            path,
            operation,
            credentials,
            Arc::new(gitvane_core::team_document_endpoint::local_key_vault()),
            job,
        )
        .await)
}

async fn with_configured_refspecs(
    session: &DashboardSession,
    path: &Path,
    operation: TransportOperation,
) -> Result<TransportOperation> {
    let mut operation = operation;
    if let TransportOperation::Fetch { request } | TransportOperation::Unshallow { request } =
        &mut operation
        && request.refspecs.is_empty()
    {
        let read =
            ReadOperation::ConfiguredFetchRefspecs { remote_name: request.remote_name.clone() };
        request.refspecs =
            session.read(path.to_path_buf(), read).await?.into_configured_fetch_refspecs()?;
    }
    Ok(operation)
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

    fn start(
        &self,
        request: RemoteCloneRequest,
        account: Option<&str>,
    ) -> Result<(CloneStartOutcome, CloneUpdates)> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let chosen = match account {
            Some(account) => Some(
                self.registry.with_credentials(account_clone_credentials(&self.store, account)?),
            ),
            None => None,
        };
        let lore = match request.url().transport() {
            CloneTransport::Lore => {
                let server =
                    gitvane_core::lore_server::server_at(&self.store, request.url().as_str())?;
                Some(self.registry.with_lore_server(server))
            }
            _ => None,
        };
        let registry = match lore.as_ref().or(chosen.as_ref()) {
            Some(chosen) => chosen,
            None => &self.registry,
        };
        let started = registry.start_with_store(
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
        account: Option<String>,
    ) -> RuntimeFuture<(CloneStartOutcome, CloneUpdates)> {
        let clones = self.clones.clone();
        self.run(async move {
            clones
                .ok_or_else(|| Error::Validation { reason: CLONE_UNAVAILABLE.to_owned() })?
                .start(request, account.as_deref())
        })
    }

    pub fn confirm_lore_host(&self, host: String) -> RuntimeFuture<()> {
        let clones = self.clones.clone();
        self.run(async move {
            let clones =
                clones.ok_or_else(|| Error::Validation { reason: CLONE_UNAVAILABLE.to_owned() })?;
            confirm_lore_host(Arc::clone(&clones.store), host).await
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
        let store = session.store();
        let credentials = clone_credentials(Box::new(move || Ok(Arc::clone(&store))));
        let registry = LocalCloneRegistry::new(session.repository_scope(), credentials)
            .creating_missing_folders();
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

    pub fn set_open(&self, open: &[PathBuf]) {
        let open = open.iter().filter_map(|path| path.to_str().map(str::to_owned)).collect();
        if self.service.set_open(open) {
            self.refresh();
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

    pub fn remove_recent(&self, path: String) -> RuntimeFuture<RemovedRecent> {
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
    bytes: Arc<AtomicU64>,
}

impl LfsProgress for RuntimeLfsProgress {
    fn received(&self, bytes: u64) {
        self.bytes.store(bytes, Ordering::Relaxed);
    }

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

async fn branch_protection(
    providers: Option<RepositoryProviders>,
    remote: shared_types::RemoteEntry,
    branch: &str,
) -> Result<bool> {
    let providers = providers.ok_or_else(|| Error::Validation {
        reason: crate::copy::REJECTED_PUSH_NO_PROVIDER.to_owned(),
    })?;
    match remote_branch_protection(&providers.environment, remote, branch).await? {
        BranchProtection::Known(protected) => Ok(protected),
        BranchProtection::Unverified => {
            Err(Error::Validation { reason: crate::copy::REJECTED_PUSH_UNVERIFIED.to_owned() })
        }
        BranchProtection::NotLinked => {
            Err(Error::Validation { reason: crate::copy::REJECTED_PUSH_NOT_LINKED.to_owned() })
        }
        BranchProtection::Unsupported => {
            Err(Error::Validation { reason: crate::copy::REJECTED_PUSH_UNSUPPORTED.to_owned() })
        }
    }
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

fn release_service(
    session: &DashboardSession,
    remote: bool,
    path: &str,
) -> Result<(FlowService, LocalReleaseHost)> {
    if remote {
        return Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere });
    }
    let host = LocalReleaseHost::new(
        path.to_owned(),
        session_credentials(session, Path::new(path), false)?,
        session.store(),
        flow_start::installed_worker_backend,
        session.release_jobs(Arc::new(gitvane_core::team_document_endpoint::local_key_vault()))?,
    );
    let runner = ReleaseFlowRunner::new(Arc::new(host.clone()));
    Ok((FlowService::new(session.store(), Arc::new(runner)), host))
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
) -> Result<Vec<(AgentRunId, u64, RunState)>> {
    local_path(&path)?;
    let repository = repository_path_str(&path)?;
    let services = resolve_run_services(slot, session)?;
    let page = services.list(repository, None, store::AGENT_RUN_PAGE_LIMIT).await?;
    Ok(page
        .rows()
        .iter()
        .filter(|run| stoppable(run.state))
        .map(|run| (run.run_id, run.revision, run.state))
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
    code_share: Arc<OnceLock<SpaceBackend>>,
    pub(crate) runs_ending: Arc<tokio::sync::watch::Sender<bool>>,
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
    data_dir: PathBuf,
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

    fn on_services_at<T, Operation, Pending>(
        &self,
        path: PathBuf,
        operation: Operation,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Operation: FnOnce(Arc<RunServices>, String) -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            local_path(&path)?;
            let path = repository_path_str(&path)?;
            operation(resolve_run_services(&cell, &session)?, path).await
        })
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

    pub(crate) fn expire_discards(&self, path: PathBuf) -> RuntimeFuture<usize> {
        self.on_session(move |session| async move { session.expire_discards(path).await })
    }

    pub(crate) fn mutation_operation<T: Send + 'static>(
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
            code_share: Arc::default(),
            runs_ending: Arc::default(),
        }
    }

    pub fn with_bus(mut self, bus: BusService) -> Self {
        self.run_services = Arc::new(RunServicesSlot { cell: OnceLock::new(), bus: Some(bus) });
        self
    }

    pub fn agent_run_services(&self) -> Result<Arc<RunServices>> {
        resolve_run_services(&self.run_services, &self.session)
    }

    pub fn cache_engine(&self) -> Option<Arc<store::engine::Engine>> {
        self.session.read_services().graph_cache?.cache_engine_handle()
    }

    pub fn bridge_review_comment(
        &self,
        target: Option<PathBuf>,
        review: workspace_runtime::agent_bus::ReviewedPullRequest,
        comment: (String, String, String, String, bool),
    ) -> RuntimeFuture<(BusReviewBridge, Option<String>)> {
        let bus = self.run_services.bus.clone();
        let store = self.session.store();
        let providers = self.providers();
        run_on(&self.handle, async move {
            let bus = bus.ok_or_else(agent_bus_unavailable)?;
            let (review_ref, comment_id, body, author, edited) = comment;
            let mut reason = None;
            let lookup = async {
                let Some(repository) = target else {
                    reason = Some(crate::copy::REVIEW_AGENT_BRIDGE_NOT_LOOKED_UP.to_owned());
                    return Ok(Vec::new());
                };
                let accounts = providers?.environment.provider().accounts().await?;
                let runs = workspace_runtime::agent_bus::lookup_review_comment_runs(
                    &store,
                    repository_text(&repository)?.to_owned(),
                    &accounts.accounts,
                    review,
                    Some((&author, edited)),
                )
                .await?;
                Ok(match runs {
                    Some(runs) => runs,
                    None => {
                        reason = Some(crate::copy::REVIEW_AGENT_BRIDGE_OTHER.to_owned());
                        Vec::new()
                    }
                })
            }
            .await;
            let (bridge, failure) =
                bus.bridge_review_comment(review_ref, comment_id, body, lookup).await?;
            if let Some(error) = failure {
                reason = Some(crate::copy::review_agent_bridge_lookup_failed(&error));
            }
            Ok((bridge, reason))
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

    pub fn take_over_left_behind_runs(&self) -> RuntimeFuture<()> {
        let (cell, session) = (Arc::clone(&self.run_services), Arc::clone(&self.session));
        run_on(&self.handle, async move {
            if RunServices::any_waiting_run(&session.store(), |_| true).await? {
                resolve_run_services(&cell, &session)?.take_over_left_behind().await;
            }
            Ok(())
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

    pub fn share_code_with(&self, spaces: SpaceBackend) {
        if self.code_share.set(spaces).is_err() {
            tracing::debug!("{CODE_SHARING_ALREADY_ATTACHED}");
        }
    }

    pub fn share_code_index(&self, path: &Path) -> Option<RuntimeFuture<CodeShare>> {
        let spaces = self.code_share.get()?;
        let index = self.session.read_services().code_index?;
        let path = path.to_str()?.to_owned();
        Some(spaces.call(move |service| async move { service.share_code_index(index, path).await }))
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
            FlowService::new(session.store(), runner)
                .start_remote(flow_id, version, package, None)
                .await
        })
    }

    pub fn release_preview(
        &self,
        subject: ReleaseSubject,
        path: String,
        tag_name: Option<String>,
    ) -> RuntimeFuture<(ReleasePreview, String)> {
        let remote = self.remote.is_some();
        self.on_session(move |session| async move {
            let (service, host) = release_service(&session, remote, &path)?;
            match subject {
                ReleaseSubject::New { flow_id, version } => {
                    service.preview_release(&host, flow_id, version, tag_name).await
                }
                ReleaseSubject::Continue { id, .. } => service.preview_remaining(&host, id).await,
            }
        })
    }

    pub fn release_approve(
        &self,
        subject: ReleaseSubject,
        path: String,
        tag_name: Option<String>,
        digest: String,
        commands: Vec<String>,
    ) -> RuntimeFuture<FlowExecution> {
        let remote = self.remote.is_some();
        self.on_session(move |session| async move {
            let (service, host) = release_service(&session, remote, &path)?;
            match subject {
                ReleaseSubject::New { flow_id, version } => {
                    service
                        .start_release(
                            &host,
                            ReleaseStart {
                                flow_id,
                                version,
                                repository_path: path,
                                tag_name,
                                digest,
                                commands,
                            },
                        )
                        .await
                }
                ReleaseSubject::Continue { id, revision } => {
                    service.resume_release(&host, id, revision, Some(digest), commands).await
                }
            }
        })
    }

    pub fn release_close(&self, request: ReleaseStopRequest) -> RuntimeFuture<FlowExecution> {
        let remote = self.remote.is_some();
        self.on_session(move |session| async move {
            let ReleaseStopRequest { id, revision, path, put_back } = request;
            let (service, host) = release_service(&session, remote, &path)?;
            service.close_release(id, revision, put_back, &host).await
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
        self.on_services_at(path, |services, path| async move { services.repository_choice(&path) })
    }

    pub fn set_repository_agent_choice(
        &self,
        path: PathBuf,
        choice: RepositoryAgentChoice,
    ) -> RuntimeFuture<()> {
        self.on_services_at(path, move |services, path| async move {
            services.set_repository_choice(&path, choice)
        })
    }

    pub fn repository_tool_settings(&self, path: PathBuf) -> RuntimeFuture<AgentToolSettings> {
        self.on_services_at(
            path,
            |services, path| async move { services.tool_settings(&path).await },
        )
    }

    pub fn set_repository_tool_permission(
        &self,
        path: PathBuf,
        group: ToolGroup,
        permission: ToolPermission,
    ) -> RuntimeFuture<AgentToolSettings> {
        self.on_services_at(path, move |services, path| async move {
            services.set_tool_permission(&path, group, permission)?;
            services.tool_settings(&path).await
        })
    }

    pub fn repository_instructions(&self, path: PathBuf) -> RuntimeFuture<RepositoryInstructions> {
        self.on_services_at(path, |services, path| async move {
            services.repository_instructions(&path)
        })
    }

    pub fn change_repository_instructions(
        &self,
        path: PathBuf,
        change: InstructionsChange,
    ) -> RuntimeFuture<RepositoryInstructions> {
        self.on_services_at(path, move |services, path| async move {
            services.change_repository_instructions(&path, &change)
        })
    }

    pub fn set_repository_agent_notes(
        &self,
        path: PathBuf,
        allowed: bool,
    ) -> RuntimeFuture<AgentToolSettings> {
        self.on_services_at(path, move |services, path| async move {
            services.set_agent_notes(&path, allowed)?;
            services.tool_settings(&path).await
        })
    }

    pub fn set_repository_provider_web(
        &self,
        path: PathBuf,
        allowed: bool,
    ) -> RuntimeFuture<AgentToolSettings> {
        self.on_services_at(path, move |services, path| async move {
            services.set_provider_web(&path, allowed)?;
            services.tool_settings(&path).await
        })
    }

    pub fn confirm_fork_run(&self, path: PathBuf, head_commit: String) -> RuntimeFuture<()> {
        self.on_services_at(path, move |services, path| async move {
            services.confirm_fork_run(&path, &head_commit)
        })
    }

    pub fn repository_active_agent_runs(&self, path: PathBuf) -> RuntimeFuture<(usize, usize)> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let runs = active_agent_runs(&cell, &session, path).await?;
            let working =
                runs.iter().filter(|(.., state)| RunGroup::of(*state) != RunGroup::Finished);
            Ok((runs.len(), working.count()))
        })
    }

    pub fn kept_worktrees(&self, path: PathBuf) -> RuntimeFuture<Vec<KeptRow>> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let path = path
                .into_os_string()
                .into_string()
                .map_err(|_| Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
            resolve_run_services(&cell, &session)?.kept_worktrees(path).await
        })
    }

    pub fn discard_kept_worktree(&self, run_id: AgentRunId) -> RuntimeFuture<()> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            resolve_run_services(&cell, &session)?.discard_kept_worktree(run_id).await?;
            Ok(())
        })
    }

    pub fn stop_active_agent_runs(&self, path: PathBuf) -> RuntimeFuture<StopActiveRunsOutcome> {
        let cell = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let services = resolve_run_services(&cell, &session)?;
            let active = active_agent_runs(&cell, &session, path).await?;
            let mut outcome = StopActiveRunsOutcome::default();
            for (run_id, revision, _) in active {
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
        draft: bool,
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
                draft,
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
            app_data_dir: app_data_dir.clone(),
        });
        let sync = PullRequestSyncCoordinator::new(
            Arc::clone(environment.store()),
            sources,
            Arc::new(LedgerSyncBudget),
            enforcer,
            self.handle.clone(),
            crate::theme::PULL_REQUEST_SYNC_CONCURRENCY,
        );
        self.providers = Some(RepositoryProviders {
            environment,
            cache,
            sync,
            open_reviews,
            data_dir: app_data_dir,
        });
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

    fn on_environment<T, Fut>(
        &self,
        body: impl FnOnce(Arc<ProviderEnvironment>) -> Fut + Send + 'static,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        self.on_providers(move |providers| async move { body(providers?.environment).await })
    }

    fn on_provider<T, Fut>(
        &self,
        body: impl FnOnce(Arc<ProviderService>) -> Fut + Send + 'static,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        self.on_environment(move |environment| async move {
            body(Arc::clone(environment.provider())).await
        })
    }

    pub fn with_remote(mut self, remote: Arc<RemoteRuntime>) -> Self {
        self.remote = Some(remote);
        self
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
            let repository = engine_git::StackRepository::open(
                repo_path,
                engine_git::STACK_ANCESTRY_MAX_COMMITS,
            )?;
            repository.default_trunk_branch()
        });
        self.on_session_started(move |session| async move {
            session.invalidate_reads()?;
            clock.emit(REPOSITORY_LOAD_STARTED_EVENT);
            if session.repository_scope().lore_repository(&path)?.is_some() {
                let read = ReadOperation::Remotes {};
                let remotes =
                    read_retried(&session, &path, read, ReadResult::into_list_remotes).await?;
                return Ok(RepositoryData::of_lore(remotes));
            }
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
            let (branches, remotes, stashes, progress, waiting_step, bisect_states, trunk) = tokio::join!(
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
                read_retried(
                    &session,
                    &path,
                    ReadOperation::WaitingRebaseStep {},
                    ReadResult::into_waiting_rebase_step
                ),
                read_retried(
                    &session,
                    &path,
                    ReadOperation::BisectStates {},
                    ReadResult::into_bisect_states
                ),
                trunk,
            );
            clock.emit(REPOSITORY_SECONDARY_READS_EVENT);
            let branches = branches?;
            let remotes = remotes?;
            let stashes = stashes?;
            let progress = progress?;
            let waiting_step = Listing::from_read(waiting_step);
            let bisect_states = bisect_states?;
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
                waiting_step,
                bisect_states,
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

    pub fn push_target(
        &self,
        path: PathBuf,
        branch: Option<String>,
    ) -> ReadFuture<PushRefspecRequest> {
        self.on_session_started(move |session| async move {
            read_push_target(&session, &path, branch).await
        })
    }

    pub fn load_listings(&self, path: PathBuf) -> ReadFuture<DeferredListings> {
        self.on_session_started(move |session| async move {
            let (tags, worktrees, submodules, history_cut, push_target) = tokio::join!(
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
                in_background_lane(async {
                    session
                        .load(path.clone(), ReadOperation::HistoryCut {})
                        .await?
                        .into_history_cut()
                }),
                in_background_lane(read_push_target(&session, &path, None)),
            );
            Ok(DeferredListings { tags, worktrees, submodules, history_cut, push_target })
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
            let credentials = session_credentials(&session, &path, false)?;
            let report = session
                .read_from_remote(
                    path,
                    ReadOperation::RejectedPush { request, list_limit },
                    credentials,
                )
                .await?
                .into_rejected_push()?;
            let policy = policy.await;
            let remote = shared_types::RemoteEntry {
                name: remote_name,
                sanitized_url: report.remote_url.clone(),
                for_pull_request: false,
            };
            let protection = branch_protection(providers, remote, &report.branch_name).await;
            Ok((report, protection, policy))
        })
    }

    pub fn branch_protection(
        &self,
        remote: shared_types::RemoteEntry,
        branch: String,
    ) -> RuntimeFuture<bool> {
        let providers = self.providers.clone();
        self.on_session(move |_| async move { branch_protection(providers, remote, &branch).await })
    }

    pub fn load_remotes(&self, path: PathBuf) -> RuntimeFuture<Vec<shared_types::RemoteEntry>> {
        self.read_operation(path, ReadOperation::Remotes {}, ReadResult::into_list_remotes)
    }

    pub fn automatic_fetch_choices(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<BTreeMap<String, AutomaticFetchChoice>> {
        self.on_session(move |session| async move {
            store::automatic_fetch_choices(&session.store(), &session.granted_common(&path)?)
        })
    }

    pub fn set_automatic_fetch_choice(
        &self,
        path: PathBuf,
        remote: String,
        choice: Option<AutomaticFetchChoice>,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let common = session.granted_common(&path)?;
            store::set_automatic_fetch_choice(&session.store(), &common, &remote, choice)
        })
    }

    pub fn automatic_fetch(
        &self,
        path: PathBuf,
        request: shared_types::FetchRequest,
    ) -> RuntimeFuture<CredentialSettlement<TransportResult>> {
        self.transport_with(path, TransportOperation::Fetch { request }, true, None)
    }

    pub fn transport(
        &self,
        path: PathBuf,
        operation: TransportOperation,
        job: Option<JobId>,
    ) -> RuntimeFuture<CredentialSettlement<TransportResult>> {
        self.transport_with(path, operation, false, job)
    }

    fn transport_with(
        &self,
        path: PathBuf,
        operation: TransportOperation,
        unattended: bool,
        job: Option<JobId>,
    ) -> RuntimeFuture<CredentialSettlement<TransportResult>> {
        self.on_session(move |session| async move {
            transport_on(&session, path, operation, unattended, job).await
        })
    }

    pub fn confirm_lore_host(&self, host: String) -> RuntimeFuture<()> {
        self.on_session(move |session| confirm_lore_host(session.store(), host))
    }

    pub fn cancel_job(&self, job: JobId) -> RuntimeFuture<JobProgress> {
        self.on_session(move |session| async move { session.cancel_job(job) })
    }

    pub fn commit_identity(&self, path: PathBuf) -> ReadFuture<Option<CommitIdentity>> {
        self.on_session_started(move |session| async move {
            in_background_lane(session.load(path, ReadOperation::CommitIdentity {}))
                .await?
                .into_get_commit_identity()
        })
    }

    pub fn agent_commit_marks(
        &self,
        path: PathBuf,
        known_clock: Option<u64>,
    ) -> RuntimeFuture<Option<LoadedCommitMarks>> {
        self.on_session(move |session| async move {
            let path = path_text(&path)?.to_owned();
            agent_commit_marks(&session.store(), path, known_clock).await
        })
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

    pub fn job_progress(&self, job: JobId) -> RuntimeFuture<JobProgress> {
        self.on_session(move |session| async move { session.job_progress(&job) })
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
        let data_dir = self.data_dir();
        run_started_on(&self.handle, async move { read_agent_leases(data_dir?, path).await })
    }

    fn data_dir(&self) -> Result<PathBuf> {
        match &self.providers {
            Some(providers) => Ok(providers.data_dir.clone()),
            None => app_data_dir(),
        }
    }

    pub fn break_agent_lease(&self, path: PathBuf, lease_id: String) -> RuntimeFuture<()> {
        let data_dir = self.data_dir();
        run_on(&self.handle, async move {
            parse_agent_lease_id(&lease_id)?;
            let missing = || Error::AgentLeaseNotFound { lease_id: lease_id.clone() };
            let host = HostClient::discover(data_dir?).await?.ok_or_else(missing)?;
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

    pub fn mutate_all_stoppable(
        &self,
        path: PathBuf,
        operations: Vec<MutationOperation>,
        stop: Arc<std::sync::atomic::AtomicBool>,
    ) -> RuntimeFuture<Vec<MutationResult>> {
        self.on_session(move |session| async move {
            let mut results = Vec::with_capacity(operations.len());
            for operation in operations {
                let stop = Arc::clone(&stop);
                results.push(session.mutate_stoppable(path.clone(), operation, stop).await?);
            }
            let (store, worktree) = (session.store(), path.to_str().map(str::to_owned));
            if let Some(worktree) = worktree {
                let cleared = run_blocking(PANE_LAYOUT_OPERATION, move || {
                    store::forget_committed_draft(&store, &worktree)
                });
                if let Err(error) = cleared.await {
                    tracing::warn!(%error, "the committed message is still stored");
                }
            }
            Ok(results)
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

    pub fn watch_baseline(&self, path: PathBuf) -> RuntimeFuture<String> {
        self.blocking(WATCH_OPERATION, move || {
            local_path(&path)?;
            engine_git::get_watch_token(path_text(&path)?)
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

pub(crate) async fn resolve_revision(
    session: &Arc<DashboardSession>,
    path: &Path,
    revision: String,
) -> Result<String> {
    session
        .load(path.to_path_buf(), ReadOperation::ResolveRevision { revision })
        .await?
        .into_resolve_revision()
}

async fn history_log(
    session: &Arc<DashboardSession>,
    path: PathBuf,
    hidden_refs: Vec<String>,
    positive_refs: Vec<String>,
    filter: engine_git::LogFilter,
) -> Result<HistorySearchOutcome> {
    let operation = ReadOperation::LogPage {
        request: GraphPageRequest {
            seed_filter: Some(GraphSeedFilter { hidden_refs, solo_ref: None }),
            pinned_sha: None,
            cursor: None,
            limit: HISTORY_RANGE_LIMIT,
        },
        positive_refs,
        filter,
        graph: false,
        oneline: false,
        cursor_budget_bytes: engine_git::MAX_STREAMED_LOG_CURSOR_BYTES,
    };
    let page = session.load(path, operation).await?.into_log_page()?;
    Ok(HistorySearchOutcome {
        examined: u32::try_from(page.nodes.len())
            .map_err(|error| Error::Validation { reason: error.to_string() })?,
        unread: 0,
        older_absent: false,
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

pub fn on_keychain_answer<V: 'static>(
    cx: &mut gpui::Context<V>,
    answered: impl Fn(&mut V, &mut gpui::Context<V>) + 'static,
) {
    let mut answers = keychain_answers();
    cx.spawn(async move |this: gpui::WeakEntity<V>, cx: &mut gpui::AsyncApp| {
        while answers.changed().await.is_ok() {
            if this.update(cx, |view, cx| answered(view, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}
