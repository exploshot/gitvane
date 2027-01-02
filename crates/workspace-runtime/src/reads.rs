use shared_types::SubtreeListing;
use shared_types::WorktreeUnavailableReason;
use shared_types::automatic_fetch::AutomaticFetchStatus;
use shared_types::history_purge::{PurgeManifest, RefScope};
use shared_types::repository_insights::{ActivityQuery, HistorySizeOutcome, RepositoryActivity};
use shared_types::{BranchIntegrationPreview, BranchIntegrationRequest, BranchIntegrationSession};
use shared_types::{
    BumpTarget, DependencyBumpPlan, DependencyIdentity, DependencyInventoryOutcome,
    DependencyLocations, DependencyOriginOutcome, DependencyPath, DependencyRevision,
    DependencyTreeView, DependencyUsageQuery, DependencyUsageReport, Ecosystem,
};
use shared_types::{
    CommitIdentity, CommitMessageRule, ContextTargetState, DestructiveOperation,
    OperationConsequence,
};
use shared_types::{
    CommitRange, GraphDateMap, GraphDateSelection, GraphHeatMetric, GraphHeatRange,
    HistoryIndexStatus, RemoteEntry,
};
use shared_types::{DiscardListing, StashListing, UndoStepsListing};
use shared_types::{MergeConflict, RebasePause, RebasePlan, RebaseRecoveryListing};
use shared_types::{
    SubmoduleInspection, SubmoduleListing, Worktree, WorktreeState, WorktreeStateRead,
};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use text_sources::copy;

use engine_git::GitEnvironmentPolicy;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{
    BranchRef, CommitNode, DiffContextRequest, DiffFile, DiffFileStats, DiffFileSummary, DiffLine,
    DiffTarget, FileBlame, FileHistoryEntry, GraphPage, GraphPageRequest, GraphRefsPage,
    GraphRefsPageRequest, GraphSeedFilter, HistorySearchHit, HistorySearchOutcome,
    HistorySearchRequest, ImageBlobRead, JobId, RepositoryStatus, SoundBlobRead, UassetSummaryRead,
    WorkingFileRead,
};

use crate::code_index::{CodeIndexReport, CodeIndexService, CodeSearchReport};
use crate::dependency_reads::DependencyIndex;
use crate::diff_stats_cache::DiffStatsCache;
use crate::graph_cache::GraphCacheService;
use crate::history_index::{HistoryAdmission, HistoryIndexService, HistoryOwner};
use crate::jobs::{GitOperationKind, GitScheduler, JobContext, JobLane, named_job_for_request};
use crate::lore_missing::LoreServers;
use crate::message_insights::{MessageInsightsSample, analyze_sample};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use shared_types::MessageInsights;

const STARTUP_TARGET: &str = "gitvane::startup";
const RANGE_READ_EVENT: &str = "history_range_read";
const MILLIS_PER_SECOND: f64 = 1000.0;
const GRAPH_CACHE_UNAVAILABLE: &str = "graph cache service is unavailable for this read";
const GRAPH_PAGES_UNAVAILABLE: &str = "graph page service is unavailable for this read";
static DIFF_STATS_CACHE: LazyLock<DiffStatsCache> = LazyLock::new(DiffStatsCache::default);
static DEPENDENCY_INDEX: LazyLock<DependencyIndex> = LazyLock::new(DependencyIndex::default);
const GRAPH_PAGES_POISONED: &str = "graph page service lock is poisoned";
const REVIEW_STORE_UNAVAILABLE: &str = "review thread store is unavailable for this read";
const HISTORY_INDEX_UNAVAILABLE: &str = "indexed history service is unavailable for this read";
const CODE_INDEX_UNAVAILABLE: &str = "code index service is unavailable for this read";
const METADATA_REFRESH_RETRIES: usize = 3;
const METADATA_REFRESH_SETTLE: Duration = Duration::from_millis(40);

pub type InProgressOperations = engine_git::InProgressOperations;

pub const MAX_ISSUE_PREFIX_REFS: usize = 256;

pub use shared_types::default_remote_name;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssuePrefixSources {
    pub branches: Vec<BranchRef>,
    pub summaries: Vec<String>,
}

pub fn issue_prefix_sources(path: &str) -> Result<IssuePrefixSources, Error> {
    let branches = engine_git::list_branch_refs_bounded(path, MAX_ISSUE_PREFIX_REFS)?;
    let snapshot = engine_git::capture_commit_graph_refs_bounded(path, MAX_ISSUE_PREFIX_REFS)?;
    let commits = engine_git::get_commit_graph_from_snapshot_with_cache(&snapshot, Vec::new())?;
    let summaries = commits.nodes.into_iter().map(|commit| commit.summary).collect();
    Ok(IssuePrefixSources { branches, summaries })
}

pub fn retry_automatic_refresh<T>(
    mut read: impl FnMut() -> Result<T, Error>,
    validate: impl Fn() -> Result<(), Error>,
    checkpoint: impl Fn() -> Result<(), Error>,
) -> Result<T, Error> {
    let mut attempts = 0;
    loop {
        match read() {
            Err(Error::RepositoryMetadataChanged { .. }) => {
                match validate() {
                    Ok(()) | Err(Error::RepositoryMetadataChanged { .. }) => {}
                    Err(error) => return Err(error),
                }
                checkpoint()?;
                if attempts >= METADATA_REFRESH_RETRIES {
                    return Err(Error::RepositoryScopeBusy);
                }
                attempts += 1;
                std::thread::sleep(METADATA_REFRESH_SETTLE);
            }
            result => return result,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    content = "parameters",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReadOperation {
    HistoryCut {},
    LfsFilesLeft {
        only_failed: bool,
    },
    ReleasePlan {
        request: shared_types::release_flow::ReleasePlanRequest,
    },
    LfsDownloadInfo {
        blob_oid: String,
        preview: Option<shared_types::LfsPreviewUse>,
        remote_name: Option<String>,
    },
    CurrentOwnershipGaps {
        since: i64,
        provider_kind: Option<shared_types::provider::ProviderKind>,
    },
    MessageInsights {
        message: Option<String>,
    },
    MessageInsightsSample {},
    CurrentFileHotspots {
        since: i64,
    },
    FileHotspots {
        snapshot: String,
        since: i64,
    },
    Coupling {
        paths: Vec<String>,
    },
    CommitIndexStatus {
        seed_filter: Option<GraphSeedFilter>,
        retry_failed: bool,
    },
    CommitIndexProgress {
        snapshot: String,
    },
    FirstWindowPreview {
        seed_filter: Option<GraphSeedFilter>,
    },
    CommitRange {
        snapshot: String,
        start: u64,
        count: u32,
        pinned_sha: Option<String>,
    },
    CommitPosition {
        snapshot: String,
        sha: String,
    },
    RevealCommit {
        snapshot: String,
        revision: String,
    },
    RepositoryActivity {
        snapshot: String,
        query: ActivityQuery,
    },
    GraphDateMap {
        snapshot: String,
    },
    GraphDateSelection {
        snapshot: String,
        from_timestamp: i64,
        to_timestamp: i64,
    },
    GraphHeatRange {
        snapshot: String,
        start: u64,
        count: u32,
        metric: GraphHeatMetric,
    },
    Remotes {},
    AutomaticFetchStatus {},
    ResolveRepositoryProviderLink {},
    RejectedPush {
        request: shared_types::PushRefspecRequest,
        list_limit: usize,
    },
    RemoteShow {
        name: String,
    },
    ConfiguredFetchRefspecs {
        remote_name: String,
    },
    ConfiguredPullPolicy {},
    ConfiguredPushTarget {},
    PublishPushTarget {
        remote_name: Option<String>,
    },
    BranchPushTarget {
        branch: Option<String>,
        remembered: Option<String>,
    },
    PushMappedRemote {
        remote_name: String,
    },
    CommitPatch {
        commit_oid: String,
    },
    BuildRebase {
        upstream_oid: String,
        head_oid: String,
    },
    RebaseAvailability {
        upstream_oid: String,
        head_oid: String,
    },
    HistoryReorderPreflight {
        branch_name: String,
    },
    ParseRebase {
        plan: RebasePlan,
    },
    MergeRecovery {},
    MergeConflicts {},
    StructuralMergePaths {},
    RebaseRecoveries {},
    InProgressOperations {},
    WaitingRebaseStep {},
    PreviewBranchIntegration {
        source_ref: String,
        target_ref: Option<String>,
    },
    BranchIntegrationSessions {},
    BranchIntegrationMovedCommits {
        source_oid: String,
        target_oid: String,
        offset: u32,
        limit: u32,
    },
    BranchIntegrationConflicts {
        source_worktree_path: Option<String>,
        worktree_path: String,
        request: BranchIntegrationRequest,
        pause: Option<RebasePause>,
    },

    Worktrees {},
    WorktreeState {
        worktree_path: String,
    },
    WorktreeStates {
        paths: Vec<String>,
    },
    PreviewBisect {
        request: shared_types::bisect::BisectRequest,
    },
    BisectStates {},
    PossibleBisectCommits {
        bad: String,
        good: Vec<String>,
        skipped: Vec<String>,
        first_parent: bool,
        paths: Vec<String>,
    },
    Submodules {},
    SubmoduleInspection {
        submodule_path: String,
    },
    SubmoduleRefs {
        submodule_path: String,
    },
    SubmoduleHistory {
        submodule_path: String,
        head: String,
        limit: u32,
    },
    Subtrees {},
    Stashes {},
    Discards {},
    ListUndoSteps {},
    HistoryPurges {},
    HistorySize {
        scope: RefScope,
    },
    DependencyInventory {
        revision: DependencyRevision,
        ecosystems: Vec<Ecosystem>,
        #[serde(default)]
        installed: bool,
    },
    DependencyOrigin {
        revision: DependencyRevision,
        manifest: String,
        identity: DependencyIdentity,
    },
    DependencyTree {
        revision: DependencyRevision,
        manifest: String,
    },
    DependencyPaths {
        revision: DependencyRevision,
        identity: DependencyIdentity,
    },
    DependencyLocations {
        revision: DependencyRevision,
        identity: DependencyIdentity,
    },
    DependencyUsages {
        query: DependencyUsageQuery,
    },
    DependencyBumpPlan {
        revision: DependencyRevision,
        identity: DependencyIdentity,
        target: BumpTarget,
    },
    StashShowConfig {},
    StashShowPatch {
        old_sha: Option<String>,
        new_sha: String,
        untracked_sha: Option<String>,
    },

    ListSplitBlocks {},
    CommitIdentity {},
    CommitMessageRules {},
    DestructivePreview {
        operation: DestructiveOperation,
    },
    ContextTarget {
        commit_oid: String,
        branch_name: Option<String>,
    },
    UnmergedBranches {
        names: Vec<String>,
    },

    CommitGraph {
        seed_filter: Option<GraphSeedFilter>,
    },
    Branches {},
    BranchRefs {},
    IssuePrefixSources {},
    BranchRemoteContainment {},
    BranchesContaining {
        revision: String,
    },
    PrepareBranchCleanup {
        base_ref: String,
        stale_after_days: u32,
        include_ignored: bool,
        fresh_grace: Duration,
        leased_paths: std::collections::HashSet<String>,
        dry_run: bool,
    },
    BranchHygiene {
        base_ref: String,
        stale_after_days: u32,
    },
    Tags {},
    TagObject {
        name: String,
    },
    ResolveHeadState {},
    ResolveHeadCommit {},
    ResolveRevision {
        revision: String,
    },
    ResolveMergeBase {
        base_sha: String,
        head_sha: String,
    },
    IsAncestor {
        ancestor_sha: String,
        descendant_sha: String,
    },
    Status {},
    RefreshedStatus {},
    StatusSnapshot {
        paths: Vec<String>,
    },
    ChangeToken {},
    Diff {
        target: DiffTarget,
    },
    WorktreeWipDiff {
        target_ref: String,
    },
    DiffFiles {
        target: DiffTarget,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tracked_only: bool,
    },
    DiffStats {
        target: DiffTarget,
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tracked_only: bool,
    },
    DiffFile {
        target: DiffTarget,
        path: String,
    },
    ImageBlob {
        oid: String,
    },
    UassetSummary {
        source: shared_types::DiffBlob,
    },
    SoundBlob {
        source: shared_types::DiffBlob,
    },
    TableText {
        source: shared_types::DiffBlob,
    },
    ReviewFileDiff {
        base_oid: String,
        head_oid: String,
        path: String,
        previous_path: Option<String>,
    },
    ReviewFiles {
        base_oid: String,
        head_oid: String,
    },
    DiffPath {
        target: DiffTarget,
        path: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ignore_whitespace: bool,
    },
    DiffContext {
        request: DiffContextRequest,
    },
    WorkingFile {
        path: String,
    },
    FileHistory {
        path: String,
        revision: Option<String>,
    },
    FileAtRevision {
        path: String,
        revision: String,
    },
    ListFiles {
        revision: Option<String>,
        pathspecs: Vec<String>,
    },
    ReadObject {
        object: String,
        content: bool,
    },
    BundleVerify {
        file: String,
    },
    ListTree {
        revision: String,
        path: Option<String>,
        recursive: bool,
    },
    ArchiveTree {
        revision: String,
        format: engine_git::ArchiveFormat,
    },
    Describe {
        spec: engine_git::DescribeSpec,
    },
    GrepTree {
        pattern: String,
        revision: Option<String>,
        pathspecs: Vec<String>,
    },
    CodeSearch {
        query: String,
        limit: u32,
    },
    CodeIndexBuild {},
    FileBlame {
        path: String,
        revision: Option<String>,
    },
    GraphPage {
        request: GraphPageRequest,
    },
    GraphRefsPage {
        request: GraphRefsPageRequest,
    },
    LogPage {
        request: GraphPageRequest,
        positive_refs: Vec<String>,
        #[serde(default)]
        filter: engine_git::LogFilter,
        graph: bool,
        oneline: bool,
        cursor_budget_bytes: usize,
    },
    FormatCommits {
        commits: Vec<String>,
        template: String,
        date: Option<String>,
    },
    Changelog {
        from_ref: String,
        to_ref: String,
    },
    HistorySearch {
        request: HistorySearchRequest,
    },
    LocalReviewSnapshot {
        id: shared_types::LocalPullRequestId,
    },
    LocalReviewDiff {
        id: shared_types::LocalPullRequestId,
        expected_revision_oid: shared_types::LocalPullRequestRevisionOid,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RevealRead {
    pub sha: String,
    pub range: Option<CommitRange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReadResult {
    HistoryCut(Vec<String>),
    LfsFilesLeft(Vec<shared_types::LeftLfsFile>),
    ReleasePlan(Box<shared_types::release_flow::ReleasePreview>),
    LfsDownloadInfo(shared_types::RemoteLfsDownloadInfo),
    OwnershipGaps(shared_types::repository_insights::OwnershipGaps),
    MessageInsights(MessageInsights),
    MessageInsightsSample(MessageInsightsSample),
    FileHotspots(crate::file_hotspots::FileHotspots),
    Coupling(crate::repository_insights::CouplingSample),
    CommitIndexStatus(HistoryIndexStatus),
    CommitIndexProgress(HistoryIndexStatus),
    FirstWindowPreview(shared_types::GraphPage),
    CommitRange(CommitRange),
    CommitPosition(Option<u64>),
    RevealCommit(RevealRead),
    RepositoryActivity(RepositoryActivity),
    GraphDateMap(GraphDateMap),
    GraphDateSelection(GraphDateSelection),
    GraphHeatRange(GraphHeatRange),
    Remotes(Vec<RemoteEntry>),
    AutomaticFetchStatus(AutomaticFetchStatus),
    ResolveRepositoryProviderLink(Vec<RemoteEntry>),
    RejectedPush(shared_types::RejectedPush),
    RemoteShow(engine_git::RemoteShowOutcome),
    ConfiguredFetchRefspecs(Vec<String>),
    ConfiguredPullPolicy(Option<shared_types::PullPolicy>),
    ConfiguredPushTarget(shared_types::PushRefspecRequest),
    PublishPushTarget(shared_types::PushRefspecRequest),
    BranchPushTarget(shared_types::PushRefspecRequest),
    PushMappedRemote(()),
    BuildRebase(RebasePlan),
    HistoryReorderPreflight(shared_types::history_reorder::HistoryReorderPreflight),
    RebaseAvailability(shared_types::RebaseAvailability),
    ParseRebase(RebasePlan),
    MergeRecovery(shared_types::MergeRecoveryState),
    MergeConflicts(Vec<MergeConflict>),
    StructuralMergePaths(Vec<String>),
    RebaseRecoveries(RebaseRecoveryListing),
    InProgressOperations(engine_git::InProgressOperations),
    WaitingRebaseStep(Option<shared_types::RebaseStepMessage>),
    PreviewBranchIntegration(BranchIntegrationPreview),
    BranchIntegrationSessions(Vec<BranchIntegrationSession>),
    BranchIntegrationMovedCommits(Vec<String>),
    BranchIntegrationConflicts(Vec<MergeConflict>),

    Worktrees(Vec<Worktree>),
    WorktreeState(WorktreeState),
    WorktreeStates(Vec<WorktreeStateRead>),
    PreviewBisect(shared_types::bisect::BisectPreview),
    BisectStates(Vec<shared_types::bisect::BisectState>),
    PossibleBisectCommits(Vec<String>),
    Submodules(SubmoduleListing),
    SubmoduleInspection(SubmoduleInspection),
    Subtrees(SubtreeListing),
    Stashes(StashListing),
    Discards(DiscardListing),
    ListUndoSteps(UndoStepsListing),
    HistoryPurges(Vec<PurgeManifest>),
    HistorySize(HistorySizeOutcome),
    DependencyInventory(DependencyInventoryOutcome),
    DependencyOrigin(DependencyOriginOutcome),
    DependencyTree(DependencyTreeView),
    DependencyPaths(Vec<DependencyPath>),
    DependencyLocations(DependencyLocations),
    DependencyUsages(DependencyUsageReport),
    DependencyBumpPlan(DependencyBumpPlan),
    StashShowConfig(engine_git::StashShowConfig),
    StashShowPatch(String),
    CommitPatch(String),
    Changelog(crate::changelog::ChangelogReport),

    ListSplitBlocks(shared_types::split_changes::SplitBlocks),
    CommitIdentity(Option<CommitIdentity>),
    CommitMessageRules(Vec<CommitMessageRule>),
    DestructivePreview(OperationConsequence),
    ContextTarget(ContextTargetState),
    UnmergedBranches(Vec<String>),
    SubmoduleRefs(Vec<BranchRef>),

    CommitGraph(Arc<Vec<CommitNode>>),
    Branches(Vec<BranchRef>),
    IssuePrefixSources(IssuePrefixSources),
    BranchRemoteContainment(Vec<shared_types::BranchRemoteContainment>),
    PrepareBranchCleanup(crate::branch_hygiene::BranchCleanupPreparation),
    BranchHygiene(shared_types::BranchHygieneReport),
    Tags(engine_git::TagList),
    TagObject(String),
    ResolveHeadState((Option<String>, Option<String>)),
    ResolveHeadCommit(Option<String>),
    ResolveRevision(String),
    ResolveMergeBase(String),
    IsAncestor(bool),
    Status(RepositoryStatus),
    StatusSnapshot(engine_git::StatusSnapshot),
    ChangeToken(String),
    Diff(Vec<DiffFile>),
    DiffFiles(Vec<DiffFileSummary>),
    DiffStats(Vec<DiffFileStats>),
    DiffFile(DiffFile),
    ImageBlob(ImageBlobRead),
    UassetSummary(UassetSummaryRead),
    SoundBlob(SoundBlobRead),
    TableText(Option<String>),
    ReviewFileDiff(Option<DiffFile>),
    ReviewFiles(Vec<crate::review_inventory::LocalReviewFile>),
    DiffPath(Vec<DiffFile>),
    DiffContext(Vec<DiffLine>),
    WorkingFile(WorkingFileRead),
    FileHistory(Vec<FileHistoryEntry>),
    FileAtRevision(Vec<u8>),
    Archive(engine_git::ArchivedTree),
    ListFiles(Vec<String>),
    ReadObject(engine_git::ObjectRead),
    BundleVerify(shared_types::BundleReport),
    ListTree(Vec<engine_git::TreeEntry>),
    GrepTree(engine_git::GrepReport),
    Describe(engine_git::DescribeOutcome),
    CodeSearch(CodeSearchReport),
    CodeIndexBuild(CodeIndexReport),
    FileBlame(FileBlame),
    GraphPage(GraphPage),
    GraphRefsPage(GraphRefsPage),
    LogPage { page: GraphPage, text: Option<String> },
    FormattedCommits(Vec<String>),
    HistorySearch(HistorySearchOutcome),
    LocalReviewSnapshot(crate::local_review_quality::LocalReviewSnapshotRead),
    LocalReviewDiff(Box<shared_types::ReadLocalPullRequestDiffOutcome>),
}

impl shared_types::remote_protocol::RpcOperation for ReadOperation {
    fn method(&self) -> shared_types::remote_protocol::RpcMethod {
        shared_types::remote_protocol::RpcMethod::RepositoryRead
    }
}

impl ReadOperation {
    pub fn command_name(&self) -> &'static str {
        match self {
            Self::CurrentOwnershipGaps { .. } => "get_ownership_gaps",
            Self::MessageInsights { .. } | Self::MessageInsightsSample {} => "get_message_insights",
            Self::CurrentFileHotspots { .. } => "get_file_hotspots",
            Self::FileHotspots { .. } => "get_file_hotspots",
            Self::Coupling { .. } => "get_repository_coupling",
            Self::CommitIndexStatus { .. } => "get_commit_index_status",
            Self::CommitIndexProgress { .. } => "get_commit_index_progress",
            Self::FirstWindowPreview { .. } => "get_first_window_preview",
            Self::CommitRange { .. } => "get_commit_range",
            Self::CommitPosition { .. } => "get_commit_position",
            Self::RevealCommit { .. } => "reveal_commit",
            Self::RepositoryActivity { .. } => "get_repository_activity",
            Self::GraphDateMap { .. } => "get_graph_date_map",
            Self::GraphDateSelection { .. } => "get_graph_date_selection",
            Self::GraphHeatRange { .. } => "get_graph_heat_range",
            Self::Remotes { .. } => "list_remotes",
            Self::AutomaticFetchStatus {} => "automatic_fetch_status",
            Self::ResolveRepositoryProviderLink { .. } => "resolve_repository_provider_link",
            Self::ReleasePlan { .. } => "release_plan",
            Self::RejectedPush { .. } => "rejected_push",
            Self::RemoteShow { .. } => "show_remote",
            Self::ConfiguredFetchRefspecs { .. } => "configured_fetch_refspecs",
            Self::ConfiguredPullPolicy { .. } => "configured_pull_policy",
            Self::ConfiguredPushTarget { .. } => "configured_push_target",
            Self::PublishPushTarget { .. } => "publish_push_target",
            Self::BranchPushTarget { .. } => "branch_push_target",
            Self::PushMappedRemote { .. } => "push_mapped_remote",
            Self::CommitPatch { .. } => "create_patch_from_commit",
            Self::BuildRebase { .. } => "build_rebase_plan",
            Self::HistoryReorderPreflight { .. } => "get_history_reorder_preflight",
            Self::RebaseAvailability { .. } => "get_rebase_availability",
            Self::ParseRebase { .. } => "parse_rebase_plan",
            Self::MergeRecovery {} => "merge_recovery_state",
            Self::MergeConflicts { .. } => "get_merge_conflicts",
            Self::StructuralMergePaths { .. } => "structurally_resolved_merge_paths",
            Self::RebaseRecoveries { .. } => "list_rebase_recoveries",
            Self::InProgressOperations {} => "cherry_pick_in_progress",
            Self::WaitingRebaseStep {} => "waiting_rebase_step",
            Self::PreviewBranchIntegration { .. } => "preview_branch_integration",
            Self::BranchIntegrationSessions { .. } => "list_branch_integration_sessions",
            Self::BranchIntegrationMovedCommits { .. } => "list_branch_integration_moved_commits",
            Self::BranchIntegrationConflicts { .. } => "get_branch_integration_conflicts",
            Self::Worktrees { .. } => "list_worktrees",
            Self::WorktreeState { .. } => "get_worktree_state",
            Self::WorktreeStates { .. } => "get_worktree_states",
            Self::PreviewBisect { .. } => "preview_bisect",
            Self::BisectStates { .. } => "get_bisect_states",
            Self::PossibleBisectCommits { .. } => "possible_bisect_commits",
            Self::Submodules { .. } => "list_submodules",
            Self::SubmoduleInspection { .. } => "inspect_submodule",
            Self::SubmoduleHistory { .. } => "get_submodule_history",
            Self::Subtrees { .. } => "list_subtrees",
            Self::Stashes { .. } => "list_stashes",
            Self::Discards { .. } => "list_discards",
            Self::ListUndoSteps { .. } => "list_undo_steps",
            Self::HistoryPurges { .. } => "list_history_purges",
            Self::HistorySize { .. } => "get_history_size",
            Self::DependencyInventory { .. } => "get_dependency_inventory",
            Self::DependencyOrigin { .. } => "get_dependency_origin",
            Self::DependencyTree { .. } => "get_dependency_tree",
            Self::DependencyPaths { .. } => "get_dependency_paths",
            Self::DependencyLocations { .. } => "get_dependency_locations",
            Self::DependencyUsages { .. } => "get_dependency_usages",
            Self::DependencyBumpPlan { .. } => "get_dependency_bump_plan",
            Self::StashShowConfig { .. } => "stash_show_config",
            Self::StashShowPatch { .. } => "stash_show_patch",
            Self::ListSplitBlocks {} => "list_split_blocks",
            Self::CommitIdentity { .. } => "get_commit_identity",
            Self::CommitMessageRules { .. } => "get_commit_message_rules",
            Self::DestructivePreview { .. } => "preview_destructive_operation",
            Self::ContextTarget { .. } => "inspect_context_target",
            Self::UnmergedBranches { .. } => "get_unmerged_branches",
            Self::SubmoduleRefs { .. } => "get_submodule_refs",
            Self::CommitGraph { .. } => "get_commit_graph",
            Self::Branches { .. } => "list_branches",
            Self::BranchRefs { .. } => "list_branch_refs",
            Self::IssuePrefixSources { .. } => "issue_prefix_sources",
            Self::BranchRemoteContainment { .. } => "list_branch_remote_containment",
            Self::BranchesContaining { .. } => "list_branches_containing",
            Self::BranchHygiene { .. } => "classify_branch_hygiene",
            Self::PrepareBranchCleanup { .. } => "prepare_branch_cleanup",
            Self::Tags { .. } => "list_tags",
            Self::TagObject { .. } => "tag_object",
            Self::ResolveHeadState {} => "resolve_head_state",
            Self::ResolveHeadCommit {} => "resolve_head_commit",
            Self::ResolveRevision { .. } => "resolve_revision",
            Self::ResolveMergeBase { .. } => "resolve_merge_base",
            Self::IsAncestor { .. } => "is_ancestor",
            Self::Status { .. } => "get_repository_status",
            Self::RefreshedStatus { .. } => "get_refreshing_repository_status",
            Self::StatusSnapshot { .. } => "get_status_snapshot",
            Self::ChangeToken { .. } => "get_repository_change_token",
            Self::Diff { .. } => "get_diff",
            Self::WorktreeWipDiff { .. } => "get_worktree_wip_diff",
            Self::DiffFiles { .. } => "list_diff_files",
            Self::DiffStats { .. } => "get_diff_file_stats",
            Self::DiffFile { .. } => "get_diff_file",
            Self::LfsFilesLeft { .. } => "read_lfs_files_left",
            Self::HistoryCut { .. } => "read_history_cut",
            Self::LfsDownloadInfo { .. } => "read_lfs_download_info",
            Self::ImageBlob { .. } => "read_image_blob",
            Self::UassetSummary { .. } => "read_uasset_summary",
            Self::SoundBlob { .. } => "read_sound_blob",
            Self::TableText { .. } => "read_table_text",
            Self::ReviewFileDiff { .. } => "get_review_file_diff",
            Self::ReviewFiles { .. } => "get_review_files",
            Self::DiffPath { .. } => "get_diff_path",
            Self::DiffContext { .. } => "get_diff_context",
            Self::WorkingFile { .. } => "read_working_file",
            Self::FileHistory { .. } => "get_file_history",
            Self::FileAtRevision { .. } => "get_file_at_revision",
            Self::ListFiles { .. } => "list_files",
            Self::ReadObject { .. } => "read_object",
            Self::BundleVerify { .. } => "bundle_verify",
            Self::ListTree { .. } => "list_tree",
            Self::ArchiveTree { .. } => "archive_tree",
            Self::GrepTree { .. } => "grep_tree",
            Self::Describe { .. } => "describe",
            Self::CodeSearch { .. } => "search_code",
            Self::CodeIndexBuild {} => "build_code_index",
            Self::FileBlame { .. } => "get_file_blame",
            Self::GraphPage { .. } => "get_commit_graph_page",
            Self::GraphRefsPage { .. } => "get_commit_graph_refs_page",
            Self::LogPage { .. } => "get_log_page",
            Self::FormatCommits { .. } => "format_commits",
            Self::Changelog { .. } => "get_changelog",
            Self::HistorySearch { .. } => "search_history",
            Self::LocalReviewSnapshot { .. } => "read_local_review_snapshot",
            Self::LocalReviewDiff { .. } => "read_local_review_diff",
        }
    }

    fn kind(&self) -> GitOperationKind {
        match self {
            Self::CurrentOwnershipGaps { .. } => GitOperationKind::HeavyRead,
            Self::MessageInsights { .. } | Self::MessageInsightsSample {} => {
                GitOperationKind::IndexedRead
            }
            Self::CurrentFileHotspots { .. } | Self::FileHotspots { .. } => {
                GitOperationKind::HeavyRead
            }
            Self::Coupling { .. } => GitOperationKind::BackgroundRead,
            Self::CommitIndexStatus { .. }
            | Self::CommitPosition { .. }
            | Self::RevealCommit { .. }
            | Self::CommitIndexProgress { .. }
            | Self::CommitRange { .. }
            | Self::RepositoryActivity { .. }
            | Self::GraphDateMap { .. }
            | Self::GraphDateSelection { .. }
            | Self::GraphHeatRange { .. } => GitOperationKind::IndexedRead,
            Self::FirstWindowPreview { .. } => GitOperationKind::Read,
            Self::Remotes { .. }
            | Self::AutomaticFetchStatus {}
            | Self::BranchRefs {}
            | Self::Stashes {}
            | Self::InProgressOperations {}
            | Self::WaitingRebaseStep {} => GitOperationKind::StateRead,
            Self::ResolveRepositoryProviderLink { .. } => GitOperationKind::Read,
            Self::ReleasePlan { .. } => GitOperationKind::HeavyRead,
            Self::RejectedPush { .. } => GitOperationKind::HeavyRead,
            Self::RemoteShow { .. } => GitOperationKind::HeavyRead,
            Self::ConfiguredFetchRefspecs { .. }
            | Self::ConfiguredPullPolicy { .. }
            | Self::ConfiguredPushTarget {}
            | Self::PublishPushTarget { .. }
            | Self::BranchPushTarget { .. }
            | Self::PushMappedRemote { .. } => GitOperationKind::Read,
            Self::BuildRebase { .. } => GitOperationKind::Read,
            Self::HistoryReorderPreflight { .. } => GitOperationKind::Read,
            Self::RebaseAvailability { .. } => GitOperationKind::Read,
            Self::ParseRebase { .. } => GitOperationKind::Read,
            Self::MergeRecovery {} => GitOperationKind::Read,
            Self::MergeConflicts { .. } => GitOperationKind::Read,
            Self::StructuralMergePaths { .. } => GitOperationKind::Read,
            Self::RebaseRecoveries { .. } => GitOperationKind::Read,
            Self::PreviewBranchIntegration { .. }
            | Self::BranchIntegrationSessions { .. }
            | Self::BranchIntegrationMovedCommits { .. }
            | Self::BranchIntegrationConflicts { .. } => GitOperationKind::Read,
            Self::Worktrees { .. } => GitOperationKind::ListingRead,
            Self::WorktreeState { .. } => GitOperationKind::Read,
            Self::WorktreeStates { .. } => GitOperationKind::BackgroundRead,
            Self::PreviewBisect { .. } => GitOperationKind::Read,
            Self::BisectStates { .. } => GitOperationKind::BackgroundRead,
            Self::PossibleBisectCommits { .. } => GitOperationKind::BackgroundRead,
            Self::Submodules { .. } => GitOperationKind::Read,
            Self::SubmoduleInspection { .. } => GitOperationKind::HeavyRead,
            Self::Subtrees { .. } => GitOperationKind::BackgroundRead,
            Self::Discards { .. } => GitOperationKind::Read,
            Self::ListUndoSteps { .. } => GitOperationKind::ListingRead,
            Self::HistoryPurges { .. } => GitOperationKind::Read,
            Self::HistorySize { .. }
            | Self::DependencyInventory { .. }
            | Self::DependencyOrigin { .. }
            | Self::DependencyTree { .. }
            | Self::DependencyPaths { .. }
            | Self::DependencyLocations { .. }
            | Self::DependencyUsages { .. }
            | Self::DependencyBumpPlan { .. } => GitOperationKind::HeavyRead,
            Self::StashShowConfig { .. } => GitOperationKind::Read,
            Self::StashShowPatch { .. } => GitOperationKind::HeavyRead,
            Self::CommitPatch { .. } => GitOperationKind::HeavyRead,
            Self::ListSplitBlocks {} => GitOperationKind::HeavyRead,
            Self::CommitIdentity { .. } => GitOperationKind::Read,
            Self::CommitMessageRules { .. } => GitOperationKind::Read,
            Self::DestructivePreview { .. } => GitOperationKind::Read,
            Self::ContextTarget { .. }
            | Self::UnmergedBranches { .. }
            | Self::SubmoduleRefs { .. } => GitOperationKind::Read,
            Self::CommitGraph { .. } => GitOperationKind::InitialGraph,
            Self::Branches { .. } => GitOperationKind::BackgroundRead,
            Self::IssuePrefixSources { .. } => GitOperationKind::ListingRead,
            Self::BranchRemoteContainment { .. } => GitOperationKind::HeavyRead,
            Self::BranchesContaining { .. } => GitOperationKind::HeavyRead,
            Self::BranchHygiene { .. } => GitOperationKind::HeavyRead,
            Self::PrepareBranchCleanup { .. } => GitOperationKind::HeavyRead,
            Self::Tags { .. } => GitOperationKind::Read,
            Self::TagObject { .. } => GitOperationKind::Read,
            Self::ResolveHeadState {} => GitOperationKind::Read,
            Self::ResolveHeadCommit {} => GitOperationKind::Read,
            Self::ResolveRevision { .. } => GitOperationKind::Read,
            Self::ResolveMergeBase { .. } => GitOperationKind::Read,
            Self::IsAncestor { .. } => GitOperationKind::Read,
            Self::Status { .. } => GitOperationKind::Read,
            Self::RefreshedStatus { .. } => GitOperationKind::ExclusiveRead,
            Self::StatusSnapshot { .. } => GitOperationKind::Read,
            Self::ChangeToken { .. } => GitOperationKind::Refresh,
            Self::Diff { target } => match target {
                DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead => GitOperationKind::Read,
                DiffTarget::TreeToTree { .. }
                | DiffTarget::EmptyTreeToTree { .. }
                | DiffTarget::TreeToWorkdir { .. }
                | DiffTarget::TreeToIndex { .. } => GitOperationKind::BackgroundRead,
            },
            Self::WorktreeWipDiff { .. } => GitOperationKind::BackgroundRead,
            Self::DiffFiles { .. } => GitOperationKind::DiffFiles,
            Self::DiffStats { .. } => GitOperationKind::BackgroundRead,
            Self::DiffFile { .. } => GitOperationKind::Read,
            Self::LfsFilesLeft { .. } => GitOperationKind::Read,
            Self::HistoryCut { .. } => GitOperationKind::Read,
            Self::LfsDownloadInfo { .. } => GitOperationKind::Read,
            Self::ImageBlob { .. } => GitOperationKind::Read,
            Self::UassetSummary { .. } | Self::SoundBlob { .. } | Self::TableText { .. } => {
                GitOperationKind::Read
            }
            Self::ReviewFileDiff { .. } => GitOperationKind::Read,
            Self::ReviewFiles { .. } => GitOperationKind::HeavyRead,
            Self::DiffPath { .. } => GitOperationKind::Read,
            Self::DiffContext { .. } => GitOperationKind::HeavyRead,
            Self::WorkingFile { .. } => GitOperationKind::Read,
            Self::FileHistory { .. } | Self::FileAtRevision { .. } => GitOperationKind::HeavyRead,
            Self::ListFiles { .. }
            | Self::ReadObject { .. }
            | Self::BundleVerify { .. }
            | Self::ListTree { .. } => GitOperationKind::Read,
            Self::ArchiveTree { .. }
            | Self::GrepTree { .. }
            | Self::Describe { .. }
            | Self::FormatCommits { .. } => GitOperationKind::HeavyRead,
            Self::FileBlame { .. } => GitOperationKind::BackgroundRead,
            Self::GraphPage { .. }
            | Self::LogPage { .. }
            | Self::SubmoduleHistory { .. }
            | Self::CodeSearch { .. } => GitOperationKind::IndexedRead,
            Self::CodeIndexBuild {} => GitOperationKind::CodeIndexBuild,
            Self::GraphRefsPage { .. } => GitOperationKind::Read,
            Self::Changelog { .. } => GitOperationKind::HeavyRead,
            Self::HistorySearch { .. } => GitOperationKind::BackgroundRead,
            Self::LocalReviewSnapshot { .. } => GitOperationKind::Read,
            Self::LocalReviewDiff { .. } => GitOperationKind::HeavyRead,
        }
    }

    pub fn lane(&self) -> JobLane {
        self.kind().lane()
    }
}

impl ReadResult {
    crate::result_accessors::result_accessors!(copy::RESULT_MISMATCH_WORKSPACE_RUNTIME;
        into_ownership_gaps => OwnershipGaps: shared_types::repository_insights::OwnershipGaps,
        into_message_insights => MessageInsights: MessageInsights,
        into_file_hotspots => FileHotspots: crate::file_hotspots::FileHotspots,
        into_commit_index_status => CommitIndexStatus: HistoryIndexStatus,
        into_commit_index_progress => CommitIndexProgress: HistoryIndexStatus,
        into_first_window_preview => FirstWindowPreview: shared_types::GraphPage,
        into_commit_range => CommitRange: CommitRange,
        into_commit_position => CommitPosition: Option<u64>,
        into_reveal_commit => RevealCommit: RevealRead,
        into_repository_activity => RepositoryActivity: RepositoryActivity,
        into_graph_date_map => GraphDateMap: GraphDateMap,
        into_graph_date_selection => GraphDateSelection: GraphDateSelection,
        into_graph_heat_range => GraphHeatRange: GraphHeatRange,
        into_list_remotes => Remotes: Vec<RemoteEntry>,
        into_automatic_fetch_status => AutomaticFetchStatus: AutomaticFetchStatus,
        into_resolve_repository_provider_link => ResolveRepositoryProviderLink: Vec<RemoteEntry>,
        into_release_plan => ReleasePlan: Box<shared_types::release_flow::ReleasePreview>,
        into_rejected_push => RejectedPush: shared_types::RejectedPush,
        into_configured_pull_policy => ConfiguredPullPolicy: Option<shared_types::PullPolicy>,
        into_show_remote => RemoteShow: engine_git::RemoteShowOutcome,
        into_build_rebase_plan => BuildRebase: RebasePlan,
        into_history_reorder_preflight => HistoryReorderPreflight: shared_types::history_reorder::HistoryReorderPreflight,
        into_branch_push_target => BranchPushTarget: shared_types::PushRefspecRequest,
        into_rebase_availability => RebaseAvailability: shared_types::RebaseAvailability,
        into_parse_rebase_plan => ParseRebase: RebasePlan,
        into_merge_recovery => MergeRecovery: shared_types::MergeRecoveryState,
        into_get_merge_conflicts => MergeConflicts: Vec<MergeConflict>,
        into_structural_merge_paths => StructuralMergePaths: Vec<String>,
        into_list_rebase_recoveries => RebaseRecoveries: RebaseRecoveryListing,
        into_in_progress_operations => InProgressOperations: engine_git::InProgressOperations,
        into_waiting_rebase_step => WaitingRebaseStep: Option<shared_types::RebaseStepMessage>,
        into_preview_branch_integration => PreviewBranchIntegration: BranchIntegrationPreview,
        into_branch_integration_sessions => BranchIntegrationSessions: Vec<BranchIntegrationSession>,
        into_branch_integration_moved_commits => BranchIntegrationMovedCommits: Vec<String>,
        into_branch_integration_conflicts => BranchIntegrationConflicts: Vec<MergeConflict>,
        into_list_worktrees => Worktrees: Vec<Worktree>,
        into_history_search => HistorySearch: HistorySearchOutcome,
        into_get_worktree_state => WorktreeState: WorktreeState,
        into_get_worktree_states => WorktreeStates: Vec<WorktreeStateRead>,
        into_preview_bisect => PreviewBisect: shared_types::bisect::BisectPreview,
        into_bisect_states => BisectStates: Vec<shared_types::bisect::BisectState>,
        into_possible_bisect_commits => PossibleBisectCommits: Vec<String>,
        into_list_submodules => Submodules: SubmoduleListing,
        into_inspect_submodule => SubmoduleInspection: SubmoduleInspection,
        into_list_subtrees => Subtrees: SubtreeListing,
        into_list_stashes => Stashes: StashListing,
        into_list_discards => Discards: DiscardListing,
        into_list_undo_steps => ListUndoSteps: UndoStepsListing,
        into_list_history_purges => HistoryPurges: Vec<PurgeManifest>,
        into_history_size => HistorySize: HistorySizeOutcome,
        into_dependency_inventory => DependencyInventory: DependencyInventoryOutcome,
        into_dependency_origin => DependencyOrigin: DependencyOriginOutcome,
        into_dependency_tree => DependencyTree: DependencyTreeView,
        into_dependency_paths => DependencyPaths: Vec<DependencyPath>,
        into_dependency_locations => DependencyLocations: DependencyLocations,
        into_dependency_usages => DependencyUsages: DependencyUsageReport,
        into_dependency_bump_plan => DependencyBumpPlan: DependencyBumpPlan,
        into_stash_show_config => StashShowConfig: engine_git::StashShowConfig,
        into_stash_show_patch => StashShowPatch: String,
        into_create_patch_from_commit => CommitPatch: String,
        into_list_split_blocks => ListSplitBlocks: shared_types::split_changes::SplitBlocks,
        into_get_commit_identity => CommitIdentity: Option<CommitIdentity>,
        into_commit_message_rules => CommitMessageRules: Vec<CommitMessageRule>,
        into_preview_destructive_operation => DestructivePreview: OperationConsequence,
        into_context_target => ContextTarget: ContextTargetState,
        into_unmerged_branches => UnmergedBranches: Vec<String>,
        into_submodule_refs => SubmoduleRefs: Vec<BranchRef>,
        into_commit_graph => CommitGraph: Arc<Vec<CommitNode>>,
        into_branches => Branches: Vec<BranchRef>,
        into_issue_prefix_sources => IssuePrefixSources: IssuePrefixSources,
        into_branch_remote_containment => BranchRemoteContainment: Vec<shared_types::BranchRemoteContainment>,
        into_branch_hygiene => BranchHygiene: shared_types::BranchHygieneReport,
        into_prepare_branch_cleanup => PrepareBranchCleanup: crate::branch_hygiene::BranchCleanupPreparation,
        into_tags => Tags: engine_git::TagList,
        into_tag_object => TagObject: String,
        into_configured_fetch_refspecs => ConfiguredFetchRefspecs: Vec<String>,
        into_resolve_merge_base => ResolveMergeBase: String,
        into_is_ancestor => IsAncestor: bool,
        into_resolve_head_state => ResolveHeadState: (Option<String>, Option<String>),
        into_resolve_head_commit => ResolveHeadCommit: Option<String>,
        into_resolve_revision => ResolveRevision: String,
        into_status => Status: RepositoryStatus,
        into_status_snapshot => StatusSnapshot: engine_git::StatusSnapshot,
        into_change_token => ChangeToken: String,
        into_diff => Diff: Vec<DiffFile>,
        into_diff_files => DiffFiles: Vec<DiffFileSummary>,
        into_diff_stats => DiffStats: Vec<DiffFileStats>,
        into_diff_file => DiffFile: DiffFile,
        into_history_cut => HistoryCut: Vec<String>,
        into_lfs_files_left => LfsFilesLeft: Vec<shared_types::LeftLfsFile>,
        into_lfs_download_info => LfsDownloadInfo: shared_types::RemoteLfsDownloadInfo,
        into_image_blob => ImageBlob: ImageBlobRead,
        into_uasset_summary => UassetSummary: UassetSummaryRead,
        into_sound_blob => SoundBlob: SoundBlobRead,
        into_table_text => TableText: Option<String>,
        into_review_file_diff => ReviewFileDiff: Option<DiffFile>,
        into_review_files => ReviewFiles: Vec<crate::review_inventory::LocalReviewFile>,
        into_diff_path => DiffPath: Vec<DiffFile>,
        into_diff_context => DiffContext: Vec<DiffLine>,
        into_working_file => WorkingFile: WorkingFileRead,
        into_file_history => FileHistory: Vec<FileHistoryEntry>,
        into_file_at_revision => FileAtRevision: Vec<u8>,
        into_archive => Archive: engine_git::ArchivedTree,
        into_list_files => ListFiles: Vec<String>,
        into_read_object => ReadObject: engine_git::ObjectRead,
        into_bundle_verify => BundleVerify: shared_types::BundleReport,
        into_list_tree => ListTree: Vec<engine_git::TreeEntry>,
        into_grep_tree => GrepTree: engine_git::GrepReport,
        into_describe => Describe: engine_git::DescribeOutcome,
        into_formatted_commits => FormattedCommits: Vec<String>,
        into_code_search => CodeSearch: CodeSearchReport,
        into_code_index_build => CodeIndexBuild: CodeIndexReport,
        into_file_blame => FileBlame: FileBlame,
        into_graph_page => GraphPage: GraphPage,
        into_graph_refs_page => GraphRefsPage: GraphRefsPage,
        into_changelog => Changelog: crate::changelog::ChangelogReport,
        into_local_review_snapshot => LocalReviewSnapshot: crate::local_review_quality::LocalReviewSnapshotRead,
        into_local_review_diff => LocalReviewDiff: Box<shared_types::ReadLocalPullRequestDiffOutcome>,
    );

    pub fn into_log_page(self) -> Result<shared_types::GraphPage, Error> {
        match self {
            Self::LogPage { page, .. } => Ok(page),
            _ => Err(Error::Validation {
                reason: copy::RESULT_MISMATCH_WORKSPACE_RUNTIME.to_owned(),
            }),
        }
    }

    pub fn coupling_report(
        self,
        paths: &[String],
    ) -> Result<shared_types::repository_insights::CouplingReport, Error> {
        if !matches!(&self, Self::Coupling(_)) {
            return Err(Error::Validation {
                reason: copy::RESULT_MISMATCH_WORKSPACE_RUNTIME.to_owned(),
            });
        }
        self.validate_indexed_history(&ReadOperation::Coupling { paths: paths.to_vec() })?;
        match self {
            Self::Coupling(sample) => Ok(sample.report(paths)),
            _ => Err(Error::Validation {
                reason: copy::RESULT_MISMATCH_WORKSPACE_RUNTIME.to_owned(),
            }),
        }
    }

    pub fn matches(&self, operation: &ReadOperation) -> bool {
        matches!(
            (self, operation),
            (Self::OwnershipGaps(_), ReadOperation::CurrentOwnershipGaps { .. })
                | (Self::MessageInsights(_), ReadOperation::MessageInsights { .. })
                | (Self::MessageInsightsSample(_), ReadOperation::MessageInsightsSample {})
                | (Self::FileHotspots(_), ReadOperation::CurrentFileHotspots { .. })
                | (Self::FileHotspots(_), ReadOperation::FileHotspots { .. })
                | (Self::CommitIndexStatus(_), ReadOperation::CommitIndexStatus { .. })
                | (Self::Coupling(_), ReadOperation::Coupling { .. })
                | (Self::CommitIndexProgress(_), ReadOperation::CommitIndexProgress { .. })
                | (Self::FirstWindowPreview(_), ReadOperation::FirstWindowPreview { .. })
                | (Self::CommitRange(_), ReadOperation::CommitRange { .. })
                | (Self::CommitPosition(_), ReadOperation::CommitPosition { .. })
                | (Self::RevealCommit(_), ReadOperation::RevealCommit { .. })
                | (Self::RepositoryActivity(_), ReadOperation::RepositoryActivity { .. })
                | (Self::GraphDateMap(_), ReadOperation::GraphDateMap { .. })
                | (Self::GraphDateSelection(_), ReadOperation::GraphDateSelection { .. })
                | (Self::GraphHeatRange(_), ReadOperation::GraphHeatRange { .. })
                | (Self::Remotes(_), ReadOperation::Remotes {})
                | (Self::AutomaticFetchStatus(_), ReadOperation::AutomaticFetchStatus {})
                | (
                    Self::ResolveRepositoryProviderLink(_),
                    ReadOperation::ResolveRepositoryProviderLink {},
                )
                | (Self::ReleasePlan(_), ReadOperation::ReleasePlan { .. })
                | (Self::RejectedPush(_), ReadOperation::RejectedPush { .. })
                | (Self::RemoteShow(_), ReadOperation::RemoteShow { .. })
                | (Self::ConfiguredFetchRefspecs(_), ReadOperation::ConfiguredFetchRefspecs { .. })
                | (Self::ConfiguredPullPolicy(_), ReadOperation::ConfiguredPullPolicy { .. })
                | (Self::ConfiguredPushTarget(_), ReadOperation::ConfiguredPushTarget {})
                | (Self::PublishPushTarget(_), ReadOperation::PublishPushTarget { .. })
                | (Self::BranchPushTarget(_), ReadOperation::BranchPushTarget { .. })
                | (Self::PushMappedRemote(_), ReadOperation::PushMappedRemote { .. })
                | (Self::BuildRebase(_), ReadOperation::BuildRebase { .. })
                | (Self::HistoryReorderPreflight(_), ReadOperation::HistoryReorderPreflight { .. })
                | (Self::RebaseAvailability(_), ReadOperation::RebaseAvailability { .. })
                | (Self::ParseRebase(_), ReadOperation::ParseRebase { .. })
                | (Self::MergeRecovery(_), ReadOperation::MergeRecovery {})
                | (Self::MergeConflicts(_), ReadOperation::MergeConflicts { .. })
                | (Self::StructuralMergePaths(_), ReadOperation::StructuralMergePaths { .. })
                | (Self::RebaseRecoveries(_), ReadOperation::RebaseRecoveries { .. })
                | (Self::InProgressOperations(_), ReadOperation::InProgressOperations {})
                | (Self::WaitingRebaseStep(_), ReadOperation::WaitingRebaseStep {})
                | (
                    Self::PreviewBranchIntegration(_),
                    ReadOperation::PreviewBranchIntegration { .. }
                )
                | (Self::BranchIntegrationSessions(_), ReadOperation::BranchIntegrationSessions {})
                | (
                    Self::BranchIntegrationMovedCommits(_),
                    ReadOperation::BranchIntegrationMovedCommits { .. }
                )
                | (
                    Self::BranchIntegrationConflicts(_),
                    ReadOperation::BranchIntegrationConflicts { .. }
                )
                | (Self::Worktrees(_), ReadOperation::Worktrees { .. })
                | (Self::WorktreeState(_), ReadOperation::WorktreeState { .. })
                | (Self::WorktreeStates(_), ReadOperation::WorktreeStates { .. })
                | (Self::PreviewBisect(_), ReadOperation::PreviewBisect { .. })
                | (Self::BisectStates(_), ReadOperation::BisectStates {})
                | (Self::PossibleBisectCommits(_), ReadOperation::PossibleBisectCommits { .. })
                | (Self::Submodules(_), ReadOperation::Submodules { .. })
                | (Self::SubmoduleInspection(_), ReadOperation::SubmoduleInspection { .. })
                | (Self::Subtrees(_), ReadOperation::Subtrees { .. })
                | (Self::Stashes(_), ReadOperation::Stashes { .. })
                | (Self::Discards(_), ReadOperation::Discards { .. })
                | (Self::ListUndoSteps(_), ReadOperation::ListUndoSteps { .. })
                | (Self::HistoryPurges(_), ReadOperation::HistoryPurges { .. })
                | (Self::HistorySize(_), ReadOperation::HistorySize { .. })
                | (Self::DependencyInventory(_), ReadOperation::DependencyInventory { .. })
                | (Self::DependencyOrigin(_), ReadOperation::DependencyOrigin { .. })
                | (Self::DependencyTree(_), ReadOperation::DependencyTree { .. })
                | (Self::DependencyPaths(_), ReadOperation::DependencyPaths { .. })
                | (Self::DependencyLocations(_), ReadOperation::DependencyLocations { .. })
                | (Self::DependencyUsages(_), ReadOperation::DependencyUsages { .. })
                | (Self::DependencyBumpPlan(_), ReadOperation::DependencyBumpPlan { .. })
                | (Self::StashShowConfig(_), ReadOperation::StashShowConfig { .. })
                | (Self::StashShowPatch(_), ReadOperation::StashShowPatch { .. })
                | (Self::CommitPatch(_), ReadOperation::CommitPatch { .. })
                | (Self::Changelog(_), ReadOperation::Changelog { .. })
                | (Self::ListSplitBlocks(_), ReadOperation::ListSplitBlocks {})
                | (Self::CommitIdentity(_), ReadOperation::CommitIdentity { .. })
                | (Self::CommitMessageRules(_), ReadOperation::CommitMessageRules { .. })
                | (Self::DestructivePreview(_), ReadOperation::DestructivePreview { .. })
                | (Self::ContextTarget(_), ReadOperation::ContextTarget { .. })
                | (Self::UnmergedBranches(_), ReadOperation::UnmergedBranches { .. })
                | (Self::SubmoduleRefs(_), ReadOperation::SubmoduleRefs { .. })
                | (Self::CommitGraph(_), ReadOperation::CommitGraph { .. })
                | (
                    Self::Branches(_),
                    ReadOperation::Branches { .. }
                        | ReadOperation::BranchRefs { .. }
                        | ReadOperation::BranchesContaining { .. }
                )
                | (Self::IssuePrefixSources(_), ReadOperation::IssuePrefixSources {})
                | (Self::BranchRemoteContainment(_), ReadOperation::BranchRemoteContainment { .. })
                | (Self::BranchHygiene(_), ReadOperation::BranchHygiene { .. })
                | (Self::PrepareBranchCleanup(_), ReadOperation::PrepareBranchCleanup { .. })
                | (Self::Tags(_), ReadOperation::Tags { .. })
                | (Self::TagObject(_), ReadOperation::TagObject { .. })
                | (Self::ResolveHeadState(_), ReadOperation::ResolveHeadState {})
                | (Self::ResolveHeadCommit(_), ReadOperation::ResolveHeadCommit {})
                | (Self::ResolveRevision(_), ReadOperation::ResolveRevision { .. })
                | (Self::ResolveMergeBase(_), ReadOperation::ResolveMergeBase { .. })
                | (Self::IsAncestor(_), ReadOperation::IsAncestor { .. })
                | (Self::Status(_), ReadOperation::Status { .. })
                | (Self::Status(_), ReadOperation::RefreshedStatus { .. })
                | (Self::StatusSnapshot(_), ReadOperation::StatusSnapshot { .. })
                | (Self::ChangeToken(_), ReadOperation::ChangeToken { .. })
                | (Self::Diff(_), ReadOperation::Diff { .. })
                | (Self::Diff(_), ReadOperation::WorktreeWipDiff { .. })
                | (Self::DiffFiles(_), ReadOperation::DiffFiles { .. })
                | (Self::DiffStats(_), ReadOperation::DiffStats { .. })
                | (Self::DiffFile(_), ReadOperation::DiffFile { .. })
                | (Self::LfsFilesLeft(_), ReadOperation::LfsFilesLeft { .. })
                | (Self::HistoryCut(_), ReadOperation::HistoryCut { .. })
                | (Self::LfsDownloadInfo(_), ReadOperation::LfsDownloadInfo { .. })
                | (Self::ImageBlob(_), ReadOperation::ImageBlob { .. })
                | (Self::UassetSummary(_), ReadOperation::UassetSummary { .. })
                | (Self::SoundBlob(_), ReadOperation::SoundBlob { .. })
                | (Self::TableText(_), ReadOperation::TableText { .. })
                | (Self::ReviewFileDiff(_), ReadOperation::ReviewFileDiff { .. })
                | (Self::ReviewFiles(_), ReadOperation::ReviewFiles { .. })
                | (Self::DiffPath(_), ReadOperation::DiffPath { .. })
                | (Self::DiffContext(_), ReadOperation::DiffContext { .. })
                | (Self::WorkingFile(_), ReadOperation::WorkingFile { .. })
                | (Self::FileHistory(_), ReadOperation::FileHistory { .. })
                | (Self::FileAtRevision(_), ReadOperation::FileAtRevision { .. })
                | (Self::Archive(_), ReadOperation::ArchiveTree { .. })
                | (Self::ListFiles(_), ReadOperation::ListFiles { .. })
                | (Self::ReadObject(_), ReadOperation::ReadObject { .. })
                | (Self::BundleVerify(_), ReadOperation::BundleVerify { .. })
                | (Self::ListTree(_), ReadOperation::ListTree { .. })
                | (Self::GrepTree(_), ReadOperation::GrepTree { .. })
                | (Self::Describe(_), ReadOperation::Describe { .. })
                | (Self::FormattedCommits(_), ReadOperation::FormatCommits { .. })
                | (Self::CodeSearch(_), ReadOperation::CodeSearch { .. })
                | (Self::CodeIndexBuild(_), ReadOperation::CodeIndexBuild {})
                | (Self::FileBlame(_), ReadOperation::FileBlame { .. })
                | (Self::GraphPage(_), ReadOperation::GraphPage { .. })
                | (Self::GraphRefsPage(_), ReadOperation::GraphRefsPage { .. })
                | (Self::LogPage { .. }, ReadOperation::LogPage { .. })
                | (Self::LogPage { .. }, ReadOperation::SubmoduleHistory { .. })
                | (Self::HistorySearch(_), ReadOperation::HistorySearch { .. })
                | (Self::LocalReviewSnapshot(_), ReadOperation::LocalReviewSnapshot { .. })
                | (Self::LocalReviewDiff(_), ReadOperation::LocalReviewDiff { .. })
        )
    }
}

#[derive(Clone, Default)]
pub struct ReadServices {
    pub remote_credentials: Option<Arc<dyn engine_git::CredentialSource>>,
    pub graph_cache: Option<Arc<GraphCacheService>>,
    pub graph_pages: Option<Arc<Mutex<engine_git::GraphPageStore>>>,
    pub history_index: Option<Arc<HistoryIndexService>>,
    pub review_store: Option<ReviewStoreSource>,
    pub code_index: Option<Arc<CodeIndexService>>,
    pub history_hits: Option<HistoryHits>,
    pub lore_servers: Option<LoreServers>,
}

pub type HistoryHits = tokio::sync::mpsc::UnboundedSender<HistorySearchHit>;

#[derive(Clone)]
pub struct ReviewStoreSource {
    opened: Arc<std::sync::OnceLock<Arc<store::SqlStore>>>,
    open: Arc<dyn Fn() -> Result<Arc<store::SqlStore>, Error> + Send + Sync>,
}

impl ReviewStoreSource {
    pub fn ready(store: Arc<store::SqlStore>) -> Self {
        Self::on_demand(move || Ok(Arc::clone(&store)))
    }

    pub fn on_demand(
        open: impl Fn() -> Result<Arc<store::SqlStore>, Error> + Send + Sync + 'static,
    ) -> Self {
        Self { opened: Arc::default(), open: Arc::new(open) }
    }

    fn get(&self) -> Result<Arc<store::SqlStore>, Error> {
        if let Some(store) = self.opened.get() {
            return Ok(Arc::clone(store));
        }
        let store = (self.open)()?;
        Ok(Arc::clone(self.opened.get_or_init(|| store)))
    }
}

pub struct ReadAuthority {
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    owner: HistoryOwner,
}
impl ReadAuthority {
    pub fn new(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        owner: HistoryOwner,
    ) -> Self {
        Self { scope, admission, owner }
    }
    fn canonical_path(&self) -> Result<&str, Error> {
        self.admission
            .canonical()
            .to_str()
            .ok_or_else(|| Error::Validation { reason: copy::NON_UTF8_REPOSITORY_PATH.to_string() })
    }
    fn history_admission(&self) -> HistoryAdmission {
        HistoryAdmission::already_validated(
            Arc::clone(&self.scope),
            Arc::clone(&self.admission),
            self.owner.clone(),
        )
    }
}

pub async fn execute_read(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    services: ReadServices,
    path: PathBuf,
    operation: ReadOperation,
    job: Option<JobId>,
    environment: GitEnvironmentPolicy,
) -> Result<ReadResult, Error> {
    let lane = operation.kind().lane();
    execute_read_in_lane(
        scope,
        scheduler,
        services,
        path,
        LaneReadRequest { operation, job, environment, lane },
    )
    .await
}

pub struct LaneReadRequest {
    pub operation: ReadOperation,
    pub job: Option<JobId>,
    pub environment: GitEnvironmentPolicy,
    pub lane: JobLane,
}

pub async fn execute_read_in_lane(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    services: ReadServices,
    path: PathBuf,
    request: LaneReadRequest,
) -> Result<ReadResult, Error> {
    let issued_at = Instant::now();
    let LaneReadRequest { operation, job, environment, lane } = request;
    let lane = if operation.lane() == JobLane::Background { JobLane::Background } else { lane };
    let job = Some(match job {
        Some(job) => job,
        None => named_job_for_request(operation.command_name(), &path, &operation)?,
    });
    if let Some(lore) = scope.lore_repository(&path)? {
        let kind = operation.kind();
        let read = move |context: JobContext| -> Result<ReadResult, Error> {
            context.checkpoint()?;
            let data_dir = crate::app_data::app_data_dir()?;
            let servers = services.lore_servers.as_ref();
            let result =
                lore.read_or_load(&operation, &data_dir, servers, &|| context.checkpoint())?;
            context.checkpoint()?;
            Ok(result)
        };
        return scheduler
            .run_read_in_lane_started(kind, lane, Some(path), job, issued_at, read)
            .await;
    }
    operation.validate_indexed_history()?;
    let automatic_refresh = matches!(
        &operation,
        ReadOperation::Branches {}
            | ReadOperation::BranchRefs {}
            | ReadOperation::Status {}
            | ReadOperation::RefreshedStatus {}
            | ReadOperation::Worktrees {}
            | ReadOperation::WorktreeState { .. }
            | ReadOperation::WorktreeStates { .. }
            | ReadOperation::CommitGraph { .. }
            | ReadOperation::ChangeToken {}
            | ReadOperation::DiffFiles { .. }
            | ReadOperation::DiffFile { .. }
            | ReadOperation::Diff { .. }
            | ReadOperation::DiffPath { .. }
    );
    let refresh_admission = match operation.kind() {
        GitOperationKind::Refresh => {
            Some(retry_automatic_refresh(|| scope.admit(&path), || Ok(()), || Ok(()))?)
        }
        _ => None,
    };
    let repository = match refresh_admission.as_ref() {
        Some(admission) => admission.common().to_path_buf(),
        None => path.clone(),
    };
    let revalidate_before_read = automatic_refresh || refresh_admission.is_some();
    scheduler
        .run_read_in_lane_started(
            operation.kind(),
            lane,
            Some(repository),
            job,
            issued_at,
            move |context| {
                context.checkpoint()?;
                let admission = Arc::new(match refresh_admission {
                    Some(admission) => admission,
                    None if automatic_refresh => retry_automatic_refresh(
                        || scope.admit(&path),
                        || Ok(()),
                        || context.checkpoint(),
                    )?,
                    None => scope.admit(&path)?,
                });
                let authority = ReadAuthority::new(scope, admission, HistoryOwner::in_process());
                let reported_units = Cell::new(0_u32);
                let mut read = || {
                    if revalidate_before_read {
                        authority.scope.validate_repository_admission(&authority.admission)?;
                    }
                    context.checkpoint()?;
                    let path = authority.canonical_path()?;
                    let result = authority.admission.with_binding(|| {
                        dispatch_explained_read(
                            path,
                            operation.clone(),
                            &services,
                            &authority,
                            environment,
                            &|| context.checkpoint(),
                            &|completed, total| {
                                if completed < reported_units.get() {
                                    return Ok(());
                                }
                                reported_units.set(completed);
                                context.report(completed, total)
                            },
                        )
                    })?;
                    authority.scope.validate_repository_admission(&authority.admission)?;
                    context.checkpoint()?;
                    if matches!(result, ReadResult::CommitRange(_) | ReadResult::RevealCommit(_)) {
                        context.declare_result_bound(store::MAX_RANGE_JSON_BYTES);
                    }
                    Ok(result)
                };
                let result = if automatic_refresh {
                    retry_automatic_refresh(
                        &mut read,
                        || authority.scope.validate_repository_admission(&authority.admission),
                        || context.checkpoint(),
                    )?
                } else {
                    read()?
                };
                Ok(result)
            },
        )
        .await
}

pub async fn execute_admitted_read<F>(
    authority: ReadAuthority,
    scheduler: &GitScheduler,
    services: ReadServices,
    operation: ReadOperation,
    job: Option<JobId>,
    environment: GitEnvironmentPolicy,
    checkpoint: F,
) -> Result<ReadResult, Error>
where
    F: Fn() -> Result<(), Error> + Send + Sync + 'static,
{
    let lane = operation.kind().lane();
    execute_admitted_read_in_lane(
        authority,
        scheduler,
        services,
        LaneReadRequest { operation, job, environment, lane },
        checkpoint,
    )
    .await
}

pub async fn execute_admitted_read_in_lane<F>(
    authority: ReadAuthority,
    scheduler: &GitScheduler,
    services: ReadServices,
    request: LaneReadRequest,
    checkpoint: F,
) -> Result<ReadResult, Error>
where
    F: Fn() -> Result<(), Error> + Send + Sync + 'static,
{
    let LaneReadRequest { operation, job, environment, lane } = request;
    let lane = if operation.lane() == JobLane::Background { JobLane::Background } else { lane };
    let job = Some(match job {
        Some(job) => job,
        None => named_job_for_request(
            operation.command_name(),
            authority.admission.canonical(),
            &operation,
        )?,
    });
    operation.validate_indexed_history()?;
    let common = authority.admission.common().to_path_buf();
    scheduler
        .run_read_in_lane(operation.kind(), lane, Some(common), job, move |context| {
            authority.scope.validate_repository_admission(&authority.admission)?;
            checkpoint()?;
            context.checkpoint()?;
            let path = authority.canonical_path()?;
            let result = authority.admission.with_binding(|| {
                dispatch_explained_read(
                    path,
                    operation,
                    &services,
                    &authority,
                    environment,
                    &|| {
                        checkpoint()?;
                        context.checkpoint()
                    },
                    &|completed, total| context.report(completed, total),
                )
            })?;
            checkpoint()?;
            context.checkpoint()?;
            Ok(result)
        })
        .await
}

fn submodule_workdir(
    path: &str,
    submodule_path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<String, Error> {
    crate::subproject_path::validate_subproject_path(Path::new(path), Path::new(submodule_path))?;
    let shared_types::SubmoduleCheckout::Available { workdir_path, .. } =
        engine_git::inspect_submodule(path, submodule_path, checkpoint)?.checkout
    else {
        return Err(Error::Validation { reason: copy::SUBMODULE_NOT_CHECKED_OUT.to_owned() });
    };
    Ok(workdir_path)
}

fn graph_pages(services: &ReadServices) -> Result<&Arc<Mutex<engine_git::GraphPageStore>>, Error> {
    services
        .graph_pages
        .as_ref()
        .ok_or_else(|| Error::Ipc { detail: GRAPH_PAGES_UNAVAILABLE.to_string() })
}

fn history_index(services: &ReadServices) -> Result<&Arc<HistoryIndexService>, Error> {
    services
        .history_index
        .as_ref()
        .ok_or_else(|| Error::Ipc { detail: HISTORY_INDEX_UNAVAILABLE.to_string() })
}

fn code_index(services: &ReadServices) -> Result<&CodeIndexService, Error> {
    services
        .code_index
        .as_deref()
        .ok_or_else(|| Error::Ipc { detail: CODE_INDEX_UNAVAILABLE.to_string() })
}

fn review_store(services: &ReadServices) -> Result<Arc<store::SqlStore>, Error> {
    services
        .review_store
        .as_ref()
        .ok_or_else(|| Error::Ipc { detail: REVIEW_STORE_UNAVAILABLE.to_string() })?
        .get()
}

fn validated(result: ReadResult, request: &ReadOperation) -> Result<ReadResult, Error> {
    result.validate_indexed_history(request)?;
    Ok(result)
}

fn dispatch_explained_read(
    path: &str,
    operation: ReadOperation,
    services: &ReadServices,
    authority: &ReadAuthority,
    environment: GitEnvironmentPolicy,
    checkpoint: &(impl Fn() -> Result<(), Error> + Sync),
    progress: &impl Fn(u32, Option<u32>) -> Result<(), Error>,
) -> Result<ReadResult, Error> {
    let asked = format!("{operation:?}");
    let git = |operation| {
        dispatch_read(path, operation, services, authority, environment, checkpoint, progress)
    };
    crate::jujutsu::read(Path::new(path), operation, checkpoint, git)
        .map_err(|error| engine_git::explain_missing_content(path, &asked, error))
}

fn dispatch_read(
    path: &str,
    operation: ReadOperation,
    services: &ReadServices,
    authority: &ReadAuthority,
    environment: GitEnvironmentPolicy,
    checkpoint: &(impl Fn() -> Result<(), Error> + Sync),
    progress: &impl Fn(u32, Option<u32>) -> Result<(), Error>,
) -> Result<ReadResult, Error> {
    let completed_units = Cell::new(0_u32);
    let progress_checkpoint = || {
        checkpoint()?;
        let next = completed_units.get().checked_add(1).ok_or_else(|| Error::Validation {
            reason: copy::READ_PROGRESS_TOO_LARGE.to_owned(),
        })?;
        completed_units.set(next);
        progress(next, None)
    };
    match operation {
        ReadOperation::CurrentOwnershipGaps { since, provider_kind } => {
            let result = history_index(services)?.current_ownership_gaps(
                path,
                &authority.history_admission(),
                since,
                provider_kind,
                checkpoint,
            )?;
            Ok(ReadResult::OwnershipGaps(result))
        }
        ReadOperation::MessageInsights { message } => {
            let admission = authority.history_admission();
            let history = history_index(services)?;
            let index =
                history.start_admitted_history(path.to_owned(), None, admission.clone(), false)?;
            let staged_paths = engine_git::staged_paths(path)?;
            let sample =
                history.message_insights_sample(&admission, &index.snapshot, staged_paths)?;
            Ok(ReadResult::MessageInsights(analyze_sample(&sample, message.as_deref())))
        }
        ReadOperation::MessageInsightsSample {} => {
            let admission = authority.history_admission();
            let history = history_index(services)?;
            let index =
                history.start_admitted_history(path.to_owned(), None, admission.clone(), false)?;
            let staged_paths = engine_git::staged_paths(path)?;
            let sample =
                history.message_insights_sample(&admission, &index.snapshot, staged_paths)?;
            Ok(ReadResult::MessageInsightsSample(sample))
        }
        ReadOperation::HistorySearch { request } => {
            let sent = Cell::new(0);
            let outcome = engine_git::search_history(path, &request, |completed, hits| {
                if let Some(found) = &services.history_hits {
                    let unsent = hits.iter().skip(sent.replace(hits.len()));
                    for hit in unsent {
                        found.send(hit.clone()).map_err(|_| Error::HistoryIndexCancelled)?;
                    }
                    if found.is_closed() {
                        return Err(Error::HistoryIndexCancelled);
                    }
                }
                progress(completed, None)
            })?;
            validated(ReadResult::HistorySearch(outcome), &ReadOperation::HistorySearch { request })
        }
        ReadOperation::LocalReviewSnapshot { id } => {
            let store = review_store(services)?;
            Ok(ReadResult::LocalReviewSnapshot(crate::local_review_quality::read_snapshot(
                Path::new(path),
                &store,
                &id,
            )?))
        }
        ReadOperation::LocalReviewDiff { id, expected_revision_oid } => {
            let outcome = crate::local_review_quality::diff(
                Path::new(path),
                shared_types::ReadLocalPullRequestDiffRequest {
                    repository_path: path.to_owned(),
                    id,
                    expected_revision_oid,
                },
            )?;
            Ok(ReadResult::LocalReviewDiff(Box::new(outcome)))
        }
        ReadOperation::CurrentFileHotspots { since } => {
            let result = history_index(services)?.current_file_hotspots(
                path,
                &authority.history_admission(),
                since,
                checkpoint,
            )?;
            Ok(ReadResult::FileHotspots(result))
        }
        ReadOperation::FileHotspots { snapshot, since } => {
            let result = history_index(services)?.file_hotspots(
                &authority.history_admission(),
                &snapshot,
                since,
                checkpoint,
            )?;
            Ok(ReadResult::FileHotspots(result))
        }
        ReadOperation::Coupling { paths } => {
            let cache = services.graph_cache.as_ref().map(|service| service.database());
            let request = ReadOperation::Coupling { paths };
            validated(
                ReadResult::Coupling(crate::repository_insights::coupling_sample(path, cache)?),
                &request,
            )
        }
        ReadOperation::CommitIndexStatus { seed_filter, retry_failed } => {
            let request =
                ReadOperation::CommitIndexStatus { seed_filter: seed_filter.clone(), retry_failed };
            let status = history_index(services)?.start_admitted_history(
                path.to_owned(),
                seed_filter,
                authority.history_admission(),
                retry_failed,
            )?;
            validated(ReadResult::CommitIndexStatus(status), &request)
        }
        ReadOperation::CommitIndexProgress { snapshot } => {
            let request = ReadOperation::CommitIndexProgress { snapshot: snapshot.clone() };
            let status =
                history_index(services)?.progress(&authority.history_admission(), &snapshot)?;
            validated(ReadResult::CommitIndexProgress(status), &request)
        }
        ReadOperation::FirstWindowPreview { seed_filter } => {
            let page = crate::history_reveal::first_window_preview(path, seed_filter.as_ref())?;
            validated(
                ReadResult::FirstWindowPreview(page),
                &ReadOperation::FirstWindowPreview { seed_filter },
            )
        }
        ReadOperation::CommitRange { snapshot, start, count, pinned_sha } => {
            let request = ReadOperation::CommitRange {
                snapshot: snapshot.clone(),
                start,
                count,
                pinned_sha: pinned_sha.clone(),
            };
            let timer = std::time::Instant::now();
            let range = history_index(services)?.range(
                &authority.history_admission(),
                &snapshot,
                start,
                count,
                pinned_sha.as_deref(),
            )?;
            tracing::event!(
                target: STARTUP_TARGET,
                tracing::Level::INFO,
                event = RANGE_READ_EVENT,
                rows = range.nodes.len() as u64,
                elapsed_ms = timer.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
            );
            validated(ReadResult::CommitRange(range), &request)
        }
        ReadOperation::CommitPosition { snapshot, sha } => {
            let request =
                ReadOperation::CommitPosition { snapshot: snapshot.clone(), sha: sha.clone() };
            let position = history_index(services)?.position(
                &authority.history_admission(),
                &snapshot,
                &sha,
                checkpoint,
            )?;
            validated(ReadResult::CommitPosition(position), &request)
        }
        ReadOperation::RevealCommit { snapshot, revision } => {
            let request = ReadOperation::RevealCommit {
                snapshot: snapshot.clone(),
                revision: revision.clone(),
            };
            let index = history_index(services)?;
            let history = authority.history_admission();
            let (sha, position) = if engine_git::is_canonical_oid(&revision) {
                let position = index.position(&history, &snapshot, &revision, checkpoint)?;
                let sha = if position.is_none() {
                    engine_git::resolve_revision(path, &revision)?
                } else {
                    revision.clone()
                };
                let position = if sha != revision {
                    index.position(&history, &snapshot, &sha, checkpoint)?
                } else {
                    position
                };
                (sha, position)
            } else {
                let sha = engine_git::resolve_revision(path, &revision)?;
                let position = index.position(&history, &snapshot, &sha, checkpoint)?;
                (sha, position)
            };
            let range = position
                .map(|position| {
                    index.range(
                        &history,
                        &snapshot,
                        crate::history_reveal::window_start(position),
                        crate::history_reveal::REVEAL_WINDOW_ROWS,
                        None,
                    )
                })
                .transpose()?;
            validated(ReadResult::RevealCommit(RevealRead { sha, range }), &request)
        }
        ReadOperation::RepositoryActivity { snapshot, query } => {
            let request = ReadOperation::RepositoryActivity {
                snapshot: snapshot.clone(),
                query: query.clone(),
            };
            let activity = history_index(services)?.activity(
                &authority.history_admission(),
                &snapshot,
                &query,
            )?;
            validated(ReadResult::RepositoryActivity(activity), &request)
        }
        ReadOperation::GraphDateMap { snapshot } => {
            let request = ReadOperation::GraphDateMap { snapshot: snapshot.clone() };
            let map = history_index(services)?
                .graph_date_map(&authority.history_admission(), &snapshot)?;
            validated(ReadResult::GraphDateMap(map), &request)
        }
        ReadOperation::GraphDateSelection { snapshot, from_timestamp, to_timestamp } => {
            let request = ReadOperation::GraphDateSelection {
                snapshot: snapshot.clone(),
                from_timestamp,
                to_timestamp,
            };
            let selection = history_index(services)?.graph_date_selection(
                &authority.history_admission(),
                &snapshot,
                from_timestamp,
                to_timestamp,
            )?;
            validated(ReadResult::GraphDateSelection(selection), &request)
        }
        ReadOperation::GraphHeatRange { snapshot, start, count, metric } => {
            let request =
                ReadOperation::GraphHeatRange { snapshot: snapshot.clone(), start, count, metric };
            let range = history_index(services)?.graph_heat_range(
                &authority.history_admission(),
                &snapshot,
                start,
                count,
                metric,
                checkpoint,
            )?;
            validated(ReadResult::GraphHeatRange(range), &request)
        }
        ReadOperation::Remotes {} => engine_git::list_remotes(path).map(ReadResult::Remotes),
        ReadOperation::AutomaticFetchStatus {} => {
            engine_git::automatic_fetch_status(path, environment)
                .map(ReadResult::AutomaticFetchStatus)
        }
        ReadOperation::ResolveRepositoryProviderLink {} => {
            engine_git::list_remotes(path).map(ReadResult::ResolveRepositoryProviderLink)
        }
        ReadOperation::ReleasePlan { request } => {
            engine_git::release_preview(path, &request, environment)
                .map(|preview| ReadResult::ReleasePlan(Box::new(preview)))
        }
        ReadOperation::RejectedPush { request, list_limit } => {
            let source = services.remote_credentials.as_deref().ok_or(Error::RemoteTransport {
                reason: engine_git::REMOTE_SHOW_CREDENTIALS_REQUIRED,
            })?;
            engine_git::rejected_push(path, &request, list_limit, source, environment)
                .map(ReadResult::RejectedPush)
        }
        ReadOperation::RemoteShow { name } => {
            let source = services.remote_credentials.as_deref().ok_or(Error::RemoteTransport {
                reason: engine_git::REMOTE_SHOW_CREDENTIALS_REQUIRED,
            })?;
            engine_git::show_remote(path, &name, source, environment, checkpoint)
                .map(ReadResult::RemoteShow)
        }
        ReadOperation::ConfiguredFetchRefspecs { remote_name } => {
            engine_git::configured_fetch_refspecs(path, &remote_name, environment)
                .map(ReadResult::ConfiguredFetchRefspecs)
        }
        ReadOperation::ConfiguredPullPolicy {} => {
            engine_git::configured_pull_policy(path, None, environment)
                .map(ReadResult::ConfiguredPullPolicy)
        }
        ReadOperation::ConfiguredPushTarget {} => {
            engine_git::configured_push_target(path, environment)
                .map(ReadResult::ConfiguredPushTarget)
        }
        ReadOperation::PublishPushTarget { remote_name } => {
            engine_git::publish_push_target(path, remote_name.as_deref(), environment)
                .map(ReadResult::PublishPushTarget)
        }
        ReadOperation::BranchPushTarget { branch, remembered } => engine_git::branch_push_target(
            path,
            branch.as_deref(),
            remembered.as_deref(),
            environment,
        )
        .map(ReadResult::BranchPushTarget),
        ReadOperation::PushMappedRemote { remote_name } => {
            engine_git::reject_push_mapped_remote(path, &remote_name, environment)
                .map(ReadResult::PushMappedRemote)
        }
        ReadOperation::HistoryReorderPreflight { branch_name } => {
            engine_git::history_reorder_preflight(path, &branch_name)
                .map(ReadResult::HistoryReorderPreflight)
        }
        ReadOperation::BuildRebase { upstream_oid, head_oid } => {
            engine_git::build_rebase_plan(path, &upstream_oid, &head_oid)
                .map(ReadResult::BuildRebase)
        }
        ReadOperation::RebaseAvailability { upstream_oid, head_oid } => {
            engine_git::rebase_availability(path, &upstream_oid, &head_oid)
                .map(ReadResult::RebaseAvailability)
        }
        ReadOperation::ParseRebase { plan } => {
            engine_git::parse_rebase_plan(path, plan).map(ReadResult::ParseRebase)
        }
        ReadOperation::MergeRecovery {} => {
            engine_git::merge_recovery_state(path).map(ReadResult::MergeRecovery)
        }
        ReadOperation::MergeConflicts {} => {
            engine_git::get_merge_conflicts(path).map(ReadResult::MergeConflicts)
        }
        ReadOperation::StructuralMergePaths {} => {
            engine_git::structurally_resolved_merge_paths(path)
                .map(ReadResult::StructuralMergePaths)
        }
        ReadOperation::RebaseRecoveries {} => {
            engine_git::list_rebase_recoveries(path).map(ReadResult::RebaseRecoveries)
        }
        ReadOperation::InProgressOperations {} => {
            engine_git::in_progress_operations(path).map(ReadResult::InProgressOperations)
        }
        ReadOperation::WaitingRebaseStep {} => {
            engine_git::waiting_rebase_step(path).map(ReadResult::WaitingRebaseStep)
        }
        ReadOperation::PreviewBranchIntegration { source_ref, target_ref } => {
            engine_git::preview_branch_integration_scoped(path, &source_ref, target_ref.as_deref())
                .map(ReadResult::PreviewBranchIntegration)
        }
        ReadOperation::BranchIntegrationSessions {} => {
            engine_git::list_branch_integration_sessions(path)
                .map(ReadResult::BranchIntegrationSessions)
        }
        ReadOperation::BranchIntegrationMovedCommits { source_oid, target_oid, offset, limit } => {
            engine_git::list_branch_integration_moved_commits(
                path,
                &source_oid,
                &target_oid,
                offset,
                limit,
            )
            .map(ReadResult::BranchIntegrationMovedCommits)
        }
        ReadOperation::BranchIntegrationConflicts {
            source_worktree_path,
            worktree_path,
            request,
            pause,
        } => engine_git::get_branch_integration_conflicts(
            path,
            source_worktree_path.as_deref(),
            &worktree_path,
            &request,
            pause.as_ref(),
        )
        .map(ReadResult::BranchIntegrationConflicts),

        ReadOperation::Worktrees {} => engine_git::list_worktrees(path).map(ReadResult::Worktrees),
        ReadOperation::WorktreeState { worktree_path } => {
            let state = engine_git::get_worktree_state(path, &worktree_path)?;
            if !state.worktree.prunable {
                let resolved = Path::new(&state.worktree.path);
                if resolved != authority.admission.canonical() {
                    authority
                        .scope
                        .grant_linked_worktree(authority.admission.common(), resolved)?;
                }
            }
            Ok(ReadResult::WorktreeState(state))
        }
        ReadOperation::WorktreeStates { paths } => {
            let total = u32::try_from(paths.len()).map_err(|_| Error::Validation {
                reason: copy::READ_PROGRESS_TOO_LARGE.to_owned(),
            })?;
            let rows_started = Cell::new(0_u32);
            let mut states = engine_git::get_worktree_states_with_hook(
                path,
                &paths,
                |_| {
                    checkpoint()?;
                    let rows_read = rows_started.get();
                    rows_started.set(rows_read.saturating_add(1));
                    progress(rows_read, Some(total))
                },
                &|worktree, checkpoint| {
                    crate::status_cache::read_status(
                        worktree,
                        crate::status_cache::StatusLookup::Use,
                        || {
                            crate::jujutsu::status(Path::new(worktree), checkpoint, || {
                                engine_git::get_repository_status_with_checkpoint(
                                    worktree, checkpoint,
                                )
                            })
                        },
                    )
                },
                checkpoint,
            )?;
            progress(total, Some(total))?;
            grant_read_worktree_states(
                &authority.scope,
                authority.admission.canonical(),
                authority.admission.common(),
                &mut states,
            )?;
            Ok(ReadResult::WorktreeStates(states))
        }
        ReadOperation::PreviewBisect { request } => {
            engine_git::preview_bisect(path, &request, environment).map(ReadResult::PreviewBisect)
        }
        ReadOperation::BisectStates {} => {
            engine_git::read_bisect_states(path, environment, checkpoint)
                .map(ReadResult::BisectStates)
        }
        ReadOperation::PossibleBisectCommits { bad, good, skipped, first_parent, paths } => {
            engine_git::possible_bisect_commits(
                path,
                &engine_git::BisectRangeQuery {
                    bad: &bad,
                    good: &good,
                    first_parent,
                    paths: &paths,
                },
                &skipped,
                environment,
                checkpoint,
            )
            .map(ReadResult::PossibleBisectCommits)
        }
        ReadOperation::Submodules {} => {
            engine_git::list_submodules(path, checkpoint).map(ReadResult::Submodules)
        }
        ReadOperation::SubmoduleInspection { submodule_path } => {
            engine_git::inspect_submodule(path, &submodule_path, checkpoint)
                .map(ReadResult::SubmoduleInspection)
        }
        ReadOperation::SubmoduleRefs { submodule_path } => {
            let workdir_path = submodule_workdir(path, &submodule_path, checkpoint)?;
            engine_git::with_child_repository_binding(&workdir_path, || {
                engine_git::list_branch_refs(&workdir_path)
            })
            .map(ReadResult::SubmoduleRefs)
        }
        ReadOperation::SubmoduleHistory { submodule_path, head, limit } => {
            let workdir_path = submodule_workdir(path, &submodule_path, checkpoint)?;
            let pages = graph_pages(services)?;
            let page = engine_git::with_child_repository_binding(&workdir_path, || {
                log_page(
                    &workdir_path,
                    &GraphPageRequest { seed_filter: None, pinned_sha: None, cursor: None, limit },
                    engine_git::LogPageSelection {
                        positive_refs: &[head],
                        filter: &engine_git::LogFilter::default(),
                        graph: false,
                    },
                    pages,
                    engine_git::MAX_STREAMED_LOG_CURSOR_BYTES,
                    environment,
                    checkpoint,
                )
            })?;
            Ok(ReadResult::LogPage { page, text: None })
        }
        ReadOperation::FormatCommits { commits, template, date } => engine_git::format_commits(
            path,
            &commits,
            &template,
            date.as_deref(),
            environment,
            checkpoint,
        )
        .map(ReadResult::FormattedCommits),
        ReadOperation::Subtrees {} => {
            engine_git::list_subtrees(path, checkpoint).map(ReadResult::Subtrees)
        }
        ReadOperation::Stashes {} => engine_git::list_stashes(path).map(ReadResult::Stashes),
        ReadOperation::Discards {} => engine_git::list_discards(path).map(ReadResult::Discards),
        ReadOperation::ListUndoSteps {} => {
            engine_git::list_undo_steps(path).map(ReadResult::ListUndoSteps)
        }
        ReadOperation::HistoryPurges {} => {
            engine_git::history_purge::list_history_purges(Path::new(path))
                .map(ReadResult::HistoryPurges)
        }
        ReadOperation::HistorySize { scope } => {
            let outcome = crate::history_size::audit(
                path,
                &scope,
                services.graph_cache.as_deref().and_then(GraphCacheService::cache_engine),
                checkpoint,
            )?;
            validated(ReadResult::HistorySize(outcome), &ReadOperation::HistorySize { scope })
        }
        ReadOperation::DependencyInventory { revision, ecosystems, installed } => {
            let outcome = crate::dependency_reads::read_inventory(
                path,
                &revision,
                &ecosystems,
                services.graph_cache.as_deref().and_then(GraphCacheService::cache_engine),
                &DEPENDENCY_INDEX,
                installed,
                checkpoint,
            )?;
            validated(
                ReadResult::DependencyInventory(outcome),
                &ReadOperation::DependencyInventory { revision, ecosystems, installed },
            )
        }
        ReadOperation::DependencyOrigin { revision, manifest, identity } => {
            let outcome = crate::dependency_reads::read_origin(
                path,
                &revision,
                &manifest,
                &identity,
                &DEPENDENCY_INDEX,
                checkpoint,
            )?;
            validated(
                ReadResult::DependencyOrigin(outcome),
                &ReadOperation::DependencyOrigin { revision, manifest, identity },
            )
        }
        ReadOperation::DependencyTree { revision, manifest } => {
            let view = crate::dependency_reads::read_tree(
                path,
                &revision,
                &manifest,
                services.graph_cache.as_deref().and_then(GraphCacheService::cache_engine),
                &DEPENDENCY_INDEX,
                checkpoint,
            )?;
            validated(
                ReadResult::DependencyTree(view),
                &ReadOperation::DependencyTree { revision, manifest },
            )
        }
        ReadOperation::DependencyPaths { revision, identity } => {
            let paths = crate::dependency_reads::read_paths(
                path,
                &revision,
                &identity,
                services.graph_cache.as_deref().and_then(GraphCacheService::cache_engine),
                &DEPENDENCY_INDEX,
            )?;
            validated(
                ReadResult::DependencyPaths(paths),
                &ReadOperation::DependencyPaths { revision, identity },
            )
        }
        ReadOperation::DependencyLocations { revision, identity } => {
            let locations = crate::dependency_reads::read_locations(
                path,
                &revision,
                &identity,
                services.graph_cache.as_deref().and_then(GraphCacheService::cache_engine),
                &DEPENDENCY_INDEX,
            )?;
            validated(
                ReadResult::DependencyLocations(locations),
                &ReadOperation::DependencyLocations { revision, identity },
            )
        }
        ReadOperation::DependencyUsages { query } => {
            let report = crate::dependency_reads::read_usages(
                path,
                &query,
                services.graph_cache.as_deref().and_then(GraphCacheService::cache_engine),
                &DEPENDENCY_INDEX,
                checkpoint,
            )?;
            validated(
                ReadResult::DependencyUsages(report),
                &ReadOperation::DependencyUsages { query },
            )
        }
        ReadOperation::DependencyBumpPlan { revision, identity, target } => {
            let plan = crate::dependency_reads::read_bump_plan(
                path,
                &revision,
                &identity,
                &target,
                services.graph_cache.as_deref().and_then(GraphCacheService::cache_engine),
                &DEPENDENCY_INDEX,
            )?;
            validated(
                ReadResult::DependencyBumpPlan(plan),
                &ReadOperation::DependencyBumpPlan { revision, identity, target },
            )
        }
        ReadOperation::StashShowConfig {} => {
            engine_git::stash_show_config(path).map(ReadResult::StashShowConfig)
        }
        ReadOperation::StashShowPatch { old_sha, new_sha, untracked_sha } => {
            engine_git::stash_show_patch(
                path,
                old_sha.as_deref(),
                &new_sha,
                untracked_sha.as_deref(),
            )
            .map(ReadResult::StashShowPatch)
        }

        ReadOperation::ListSplitBlocks {} => {
            engine_git::list_split_blocks(path).map(ReadResult::ListSplitBlocks)
        }
        ReadOperation::CommitIdentity {} => {
            engine_git::get_commit_identity(path, environment).map(ReadResult::CommitIdentity)
        }
        ReadOperation::CommitMessageRules {} => {
            engine_git::commit_message_rules(path, environment).map(ReadResult::CommitMessageRules)
        }
        ReadOperation::CommitPatch { commit_oid } => {
            engine_git::create_patch_from_commit(path, &commit_oid).map(ReadResult::CommitPatch)
        }
        ReadOperation::Changelog { from_ref, to_ref } => {
            let commits = engine_git::read_changelog_commits(path, &from_ref, &to_ref)?
                .into_iter()
                .map(|commit| crate::changelog::ChangelogCommit {
                    oid: commit.oid,
                    message: commit.message,
                    is_merge: commit.is_merge,
                })
                .collect();
            Ok(ReadResult::Changelog(crate::changelog::group_commits(&from_ref, &to_ref, commits)))
        }
        ReadOperation::DestructivePreview { operation } => {
            engine_git::preview_destructive_operation(path, &operation, checkpoint)
                .map(ReadResult::DestructivePreview)
        }
        ReadOperation::ContextTarget { commit_oid, branch_name } => {
            engine_git::inspect_context_target(path, &commit_oid, branch_name.as_deref())
                .map(ReadResult::ContextTarget)
        }
        ReadOperation::UnmergedBranches { names } => {
            engine_git::unmerged_branches(path, &names, checkpoint)
                .map(ReadResult::UnmergedBranches)
        }

        ReadOperation::CommitGraph { seed_filter } => {
            let cache = services
                .graph_cache
                .as_ref()
                .ok_or_else(|| Error::Ipc { detail: GRAPH_CACHE_UNAVAILABLE.to_string() })?;
            let snapshot =
                engine_git::capture_commit_graph_refs_filtered(path, seed_filter.as_ref())?;
            Ok(ReadResult::CommitGraph(cache.load(&snapshot)?))
        }
        ReadOperation::Branches {} => {
            Ok(ReadResult::Branches(engine_git::list_branches_with_checkpoint(path, checkpoint)?))
        }
        ReadOperation::IssuePrefixSources {} => {
            issue_prefix_sources(path).map(ReadResult::IssuePrefixSources)
        }
        ReadOperation::BranchRemoteContainment {} => {
            engine_git::list_branch_remote_containment(path)
                .map(ReadResult::BranchRemoteContainment)
        }
        ReadOperation::BranchesContaining { revision } => Ok(ReadResult::Branches(
            engine_git::list_branches_containing(path, &revision, checkpoint)?,
        )),
        ReadOperation::BranchRefs {} => {
            Ok(ReadResult::Branches(engine_git::list_branch_refs(path)?))
        }
        ReadOperation::PrepareBranchCleanup {
            base_ref,
            stale_after_days,
            include_ignored,
            fresh_grace,
            leased_paths,
            dry_run,
        } => crate::branch_hygiene::prepare_cleanup(
            path,
            &base_ref,
            stale_after_days,
            include_ignored,
            fresh_grace,
            &leased_paths,
            dry_run,
        )
        .map(ReadResult::PrepareBranchCleanup),
        ReadOperation::BranchHygiene { base_ref, stale_after_days } => {
            Ok(ReadResult::BranchHygiene(crate::branch_hygiene::classify_with_cache(
                path,
                &base_ref,
                stale_after_days,
                services.graph_cache.as_ref().map(|cache| cache.database()),
                || match &services.history_index {
                    Some(index) => index.complete_nodes(
                        &authority.history_admission(),
                        crate::branch_hygiene::MAX_INDEXED_HEALTH_NODES,
                    ),
                    None => Ok(None),
                },
            )?))
        }
        ReadOperation::Tags {} => Ok(ReadResult::Tags(engine_git::list_tags(path, environment)?)),
        ReadOperation::TagObject { name } => {
            engine_git::tag_object(path, &name).map(ReadResult::TagObject)
        }
        ReadOperation::ResolveHeadState {} => {
            engine_git::resolve_head_state(path).map(ReadResult::ResolveHeadState)
        }
        ReadOperation::ResolveHeadCommit {} => {
            engine_git::resolve_head_commit(path).map(ReadResult::ResolveHeadCommit)
        }
        ReadOperation::ResolveRevision { revision } => {
            engine_git::resolve_revision(path, &revision).map(ReadResult::ResolveRevision)
        }
        ReadOperation::IsAncestor { ancestor_sha, descendant_sha } => {
            engine_git::is_ancestor(path, &ancestor_sha, &descendant_sha)
                .map(ReadResult::IsAncestor)
        }
        ReadOperation::ResolveMergeBase { base_sha, head_sha } => {
            engine_git::resolve_merge_base(path, &base_sha, &head_sha)
                .map(ReadResult::ResolveMergeBase)
        }
        ReadOperation::Status {} => Ok(ReadResult::Status(crate::status_cache::read_status(
            path,
            crate::status_cache::StatusLookup::Use,
            || {
                crate::jujutsu::status(Path::new(path), checkpoint, || {
                    engine_git::get_repository_status_with_checkpoint(path, checkpoint)
                })
            },
        )?)),
        ReadOperation::RefreshedStatus {} => {
            Ok(ReadResult::Status(crate::status_cache::read_status(
                path,
                crate::status_cache::StatusLookup::Bypass,
                || {
                    crate::jujutsu::status(Path::new(path), checkpoint, || {
                        engine_git::get_refreshing_repository_status(path, checkpoint)
                    })
                },
            )?))
        }
        ReadOperation::StatusSnapshot { paths } => Ok(ReadResult::StatusSnapshot(
            engine_git::get_status_snapshot_with_checkpoint(path, &paths, checkpoint, || {
                crate::jujutsu::status(Path::new(path), checkpoint, || {
                    engine_git::get_repository_status_with_checkpoint(path, checkpoint)
                })
            })?,
        )),
        ReadOperation::ChangeToken {} => {
            Ok(ReadResult::ChangeToken(engine_git::get_repository_change_token(path)?))
        }
        ReadOperation::Diff { target } => {
            let files = engine_git::get_diff_with_progress(
                path,
                &target,
                checkpoint,
                &|completed, total| progress(completed, Some(total)),
            )?;
            Ok(ReadResult::Diff(files))
        }
        ReadOperation::WorktreeWipDiff { target_ref } => {
            Ok(ReadResult::Diff(engine_git::get_worktree_wip_diff_with_progress(
                path,
                &target_ref,
                checkpoint,
                &|completed, total| progress(completed, Some(total)),
            )?))
        }
        ReadOperation::DiffFiles { target, tracked_only } => {
            Ok(ReadResult::DiffFiles(engine_git::list_diff_files_filtered_with_progress(
                path,
                &target,
                tracked_only,
                checkpoint,
                &|completed, total| progress(completed, Some(total)),
            )?))
        }
        ReadOperation::DiffStats { target, paths, tracked_only } => Ok(ReadResult::DiffStats(
            DIFF_STATS_CACHE.get_or_compute(path, &target, &paths, || {
                engine_git::get_diff_file_stats_with_checkpoint(
                    path,
                    &target,
                    &paths,
                    tracked_only,
                    checkpoint,
                )
            })?,
        )),
        ReadOperation::DiffFile { target, path: file } => Ok(ReadResult::DiffFile(
            engine_git::get_diff_file_with_checkpoint(path, &target, &file, checkpoint)?,
        )),
        ReadOperation::HistoryCut {} => engine_git::history_cut(path).map(ReadResult::HistoryCut),
        ReadOperation::LfsFilesLeft { only_failed } => {
            crate::lfs_files::take_left_files(Path::new(path), only_failed)
                .map(ReadResult::LfsFilesLeft)
        }
        ReadOperation::LfsDownloadInfo { blob_oid, preview, remote_name } => {
            let object = engine_git::lfs_object_to_download(path, &blob_oid, preview)?;
            let remotes = engine_git::list_remotes(path)?;
            let name = match remote_name.as_deref() {
                Some(name) => name,
                None => default_remote_name(&remotes, None).ok_or(Error::LfsDownload {
                    host: None,
                    reason: shared_errors::LfsDownloadRefusal::NoRemote,
                })?,
            };
            let endpoint = engine_git::remote_workspace_lfs_endpoint(path, name)?;
            Ok(ReadResult::LfsDownloadInfo(shared_types::RemoteLfsDownloadInfo {
                oid: object.oid().to_owned(),
                size: object.size(),
                endpoint_url: endpoint.url().to_owned(),
                named_by_repository: endpoint.is_foreign(),
            }))
        }
        ReadOperation::ImageBlob { oid } => {
            Ok(ReadResult::ImageBlob(engine_git::read_image_blob(path, &oid)?))
        }
        ReadOperation::UassetSummary { source } => {
            Ok(ReadResult::UassetSummary(engine_git::read_uasset_summary(path, &source)?))
        }
        ReadOperation::SoundBlob { source } => {
            Ok(ReadResult::SoundBlob(engine_git::read_sound_blob(path, &source)?))
        }
        ReadOperation::TableText { source } => {
            Ok(ReadResult::TableText(engine_git::read_table_blob(path, &source)?))
        }
        ReadOperation::ReviewFileDiff { base_oid, head_oid, path: file, previous_path } => {
            let fork_point = engine_git::resolve_merge_base(path, &base_oid, &head_oid)?;
            Ok(ReadResult::ReviewFileDiff(engine_git::checked_review_file_diff(
                path,
                &fork_point,
                &head_oid,
                &file,
                previous_path.as_deref(),
                engine_git::ReviewDiffContent::Display,
                checkpoint,
            )?))
        }
        ReadOperation::ReviewFiles { base_oid, head_oid } => {
            let fork_point = engine_git::resolve_merge_base(path, &base_oid, &head_oid)?;
            Ok(ReadResult::ReviewFiles(crate::review_inventory::local_review_files(
                path,
                &fork_point,
                &head_oid,
            )?))
        }
        ReadOperation::DiffPath { target, path: file, ignore_whitespace } => {
            Ok(ReadResult::DiffPath(engine_git::get_diff_path_whitespace_with_checkpoint(
                path,
                &target,
                &file,
                ignore_whitespace,
                checkpoint,
            )?))
        }
        ReadOperation::DiffContext { request } => {
            Ok(ReadResult::DiffContext(engine_git::get_diff_context(path, &request)?))
        }
        ReadOperation::WorkingFile { path: file } => {
            Ok(ReadResult::WorkingFile(engine_git::read_working_file(path, &file)?))
        }
        ReadOperation::FileHistory { path: file, revision } => {
            let history_admission =
                services.history_index.as_ref().map(|_| authority.history_admission());
            Ok(ReadResult::FileHistory(crate::file_inspection::history(
                path,
                &file,
                revision.as_deref(),
                services.history_index.as_deref(),
                history_admission.as_ref(),
                checkpoint,
            )?))
        }
        ReadOperation::FileAtRevision { path: file, revision } => {
            Ok(ReadResult::FileAtRevision(engine_git::file_at_revision(path, &revision, &file)?))
        }
        ReadOperation::ListFiles { revision, pathspecs } => Ok(ReadResult::ListFiles(
            engine_git::list_files(path, revision.as_deref(), &pathspecs)?,
        )),
        ReadOperation::ReadObject { object, content } => {
            Ok(ReadResult::ReadObject(engine_git::read_object(path, &object, content)?))
        }
        ReadOperation::BundleVerify { file } => {
            Ok(ReadResult::BundleVerify(engine_git::bundle_verify(path, &file)?))
        }
        ReadOperation::ListTree { revision, path: tree_path, recursive } => {
            Ok(ReadResult::ListTree(engine_git::list_tree(
                path,
                &revision,
                tree_path.as_deref(),
                recursive,
            )?))
        }
        ReadOperation::ArchiveTree { revision, format } => {
            Ok(ReadResult::Archive(engine_git::archive_tree(path, &revision, format, checkpoint)?))
        }
        ReadOperation::Describe { spec } => {
            Ok(ReadResult::Describe(engine_git::describe(path, &spec, checkpoint)?))
        }
        ReadOperation::GrepTree { pattern, revision, pathspecs } => Ok(ReadResult::GrepTree(
            engine_git::grep_tree(path, &pattern, revision.as_deref(), &pathspecs, checkpoint)?,
        )),
        ReadOperation::CodeSearch { query, limit } => {
            let common = authority.admission.common();
            let report = code_index(services)?.search(path, common, &query, limit, checkpoint)?;
            validated(ReadResult::CodeSearch(report), &ReadOperation::CodeSearch { query, limit })
        }
        ReadOperation::CodeIndexBuild {} => {
            let common = authority.admission.common();
            let report = code_index(services)?.build(path, common, checkpoint, progress)?;
            Ok(ReadResult::CodeIndexBuild(report))
        }
        ReadOperation::FileBlame { path: file, revision } => {
            progress(0, None)?;
            let blame = crate::file_inspection::blame(
                path,
                &file,
                revision.as_deref(),
                &progress_checkpoint,
            )?;
            let completed = completed_units.get();
            progress(completed, Some(completed))?;
            Ok(ReadResult::FileBlame(blame))
        }
        ReadOperation::GraphPage { request } => {
            progress(0, None)?;
            let pages = graph_pages(services)?;
            let page = graph_page(path, &request, pages, &progress_checkpoint)?;
            let completed = completed_units.get();
            progress(completed, Some(completed))?;
            Ok(ReadResult::GraphPage(page))
        }
        ReadOperation::GraphRefsPage { request } => {
            let pages = graph_pages(services)?;
            checkpoint()?;
            let pages = pages
                .lock()
                .map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
            pages.desktop_graph_refs_page(path, &request).map(ReadResult::GraphRefsPage)
        }
        ReadOperation::LogPage {
            request,
            positive_refs,
            filter,
            graph,
            oneline,
            cursor_budget_bytes,
        } => {
            progress(0, None)?;
            progress_checkpoint()?;
            let pages = graph_pages(services)?;
            let (request, positive_refs) = if let Some(cursor) = request
                .cursor
                .as_ref()
                .filter(|_| request.seed_filter.is_none() && positive_refs.is_empty())
            {
                let (seed_filter, positive_refs) = if graph {
                    engine_git::capture_streamed_log_selection(path, cursor)?
                } else {
                    let pages = pages
                        .lock()
                        .map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
                    if pages.is_portable() {
                        engine_git::capture_streamed_log_selection(path, cursor)?
                    } else {
                        pages.retained_log_selection(cursor)?
                    }
                };
                (GraphPageRequest { seed_filter, ..request }, positive_refs)
            } else {
                (request, positive_refs)
            };
            let render_input = if graph && (filter.paths.is_empty() || positive_refs.is_empty()) {
                engine_git::capture_graph_render_state(path, request.cursor.as_ref())?
            } else {
                None
            };
            let page = log_page(
                path,
                &request,
                engine_git::LogPageSelection {
                    positive_refs: &positive_refs,
                    filter: &filter,
                    graph,
                },
                pages,
                cursor_budget_bytes,
                environment,
                &progress_checkpoint,
            )?;
            progress_checkpoint()?;
            let text = if graph {
                let hidden = request
                    .seed_filter
                    .as_ref()
                    .map_or(&[][..], |selection| selection.hidden_refs.as_slice());
                if filter.paths.is_empty() || positive_refs.is_empty() {
                    Some(engine_git::render_graph_page_with_input_state(
                        path,
                        render_input.as_ref(),
                        &page,
                        oneline,
                        hidden,
                        &filter,
                        engine_git::GraphPageLimits::default().parent_walk_options(environment),
                    )?)
                } else {
                    let row = match page.layout.first() {
                        Some(layout) => layout.row,
                        None if page.nodes.is_empty() => 0,
                        None => {
                            return Err(Error::Validation {
                                reason: "log page has no layout".to_owned(),
                            });
                        }
                    };
                    let commits =
                        page.nodes.iter().map(|node| node.sha.clone()).collect::<Vec<_>>();
                    Some(engine_git::render_stock_log(
                        path,
                        engine_git::StockLogOptions {
                            graph: true,
                            oneline,
                            skip: row,
                            commits: &commits,
                        },
                        &positive_refs,
                        hidden,
                        &filter,
                        environment,
                        &progress_checkpoint,
                    )?)
                }
            } else if oneline {
                let hidden = request
                    .seed_filter
                    .as_ref()
                    .map_or(&[][..], |filter| filter.hidden_refs.as_slice());
                if page.nodes.is_empty() {
                    Some(String::new())
                } else {
                    let row = page
                        .layout
                        .first()
                        .ok_or_else(|| Error::Validation {
                            reason: "log page has no layout".to_owned(),
                        })?
                        .row;
                    let anchored = positive_refs.len() <= 1
                        && hidden.is_empty()
                        && filter.author.is_none()
                        && filter.since.is_none()
                        && filter.until.is_none()
                        && page.opening_rails.len() <= 1;
                    let render_refs = if anchored {
                        std::slice::from_ref(&page.nodes[0].sha)
                    } else {
                        positive_refs.as_slice()
                    };
                    let commits =
                        page.nodes.iter().map(|node| node.sha.clone()).collect::<Vec<_>>();
                    Some(engine_git::render_stock_log(
                        path,
                        engine_git::StockLogOptions {
                            graph: false,
                            oneline,
                            skip: if anchored { 0 } else { row },
                            commits: &commits,
                        },
                        render_refs,
                        hidden,
                        &filter,
                        environment,
                        &progress_checkpoint,
                    )?)
                }
            } else {
                None
            };
            let completed = completed_units.get();
            progress(completed, Some(completed))?;
            Ok(ReadResult::LogPage { page, text })
        }
    }
}

pub fn grant_read_worktree_states(
    scope: &RepositoryScope,
    source: &Path,
    common: &Path,
    states: &mut [WorktreeStateRead],
) -> Result<(), Error> {
    let mut linked = states
        .iter()
        .filter_map(|read| read.state.as_ref())
        .filter(|state| !state.worktree.prunable)
        .map(|state| PathBuf::from(&state.worktree.path))
        .filter(|path| path != source)
        .collect::<Vec<_>>();
    while !linked.is_empty() {
        let paths = linked.iter().map(PathBuf::as_path).collect::<Vec<_>>();
        match scope.grant_listed_linked_worktrees(source, common, &paths) {
            Ok(()) => return Ok(()),
            Err(error) => {
                let rejected = match &error {
                    Error::RepositoryNotInSession { path: Some(path) }
                    | Error::RepositoryPathUnavailable { path }
                    | Error::RepositoryNotFound { path }
                    | Error::PreviewSourceUnavailable { path, .. }
                    | Error::Repo { path: Some(path), .. }
                        if linked.contains(path) =>
                    {
                        path.clone()
                    }
                    _ => return Err(error),
                };
                let message = error.to_string();
                let reason = shared_types::RepositoryUnavailableReason::classify(&error)
                    .map(WorktreeUnavailableReason::from);
                for read in states.iter_mut() {
                    if read
                        .state
                        .as_ref()
                        .is_some_and(|state| Path::new(&state.worktree.path) == rejected.as_path())
                    {
                        read.state = None;
                        read.error = Some(message.clone());
                        read.unavailable_reason = reason;
                    }
                }
                linked.retain(|path| path != &rejected);
            }
        }
    }
    Ok(())
}

fn graph_page(
    path: &str,
    request: &GraphPageRequest,
    pages: &Mutex<engine_git::GraphPageStore>,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<GraphPage, Error> {
    let mut worker = {
        let pages =
            pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
        pages.detached_desktop_graph_store(request)?
    };
    let page = worker.desktop_graph_page(path, request, checkpoint)?;
    let mut pages =
        pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
    pages.publish_desktop_graph_page(worker, request, &page)?;
    Ok(page)
}

fn log_page(
    path: &str,
    request: &GraphPageRequest,
    selection: engine_git::LogPageSelection<'_>,
    pages: &Mutex<engine_git::GraphPageStore>,
    cursor_budget_bytes: usize,
    environment: GitEnvironmentPolicy,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<GraphPage, Error> {
    let engine_git::LogPageSelection { positive_refs, filter, graph } = selection;
    if graph {
        let portable =
            engine_git::GraphPageStore::new_portable(engine_git::GraphPageLimits::default())?;
        return portable.streamed_log_page_with_cursor_budget(
            path,
            request,
            engine_git::LogPageSelection { positive_refs, filter, graph: true },
            cursor_budget_bytes,
            environment,
            checkpoint,
        );
    }
    {
        let pages =
            pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
        if pages.is_portable() {
            return pages.streamed_log_page_with_cursor_budget(
                path,
                request,
                engine_git::LogPageSelection { positive_refs, filter, graph },
                cursor_budget_bytes,
                environment,
                checkpoint,
            );
        }
    }
    if request.cursor.is_none() {
        let session = engine_git::GraphPageSession::capture_for_log(
            path,
            engine_git::GraphPageLimits::default(),
            request.limit,
            request.seed_filter.as_ref(),
            engine_git::LogPageSelection { positive_refs, filter, graph },
            environment,
            checkpoint,
        )?;
        let mut pages =
            pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
        pages.insert(session, request.limit)
    } else {
        let mut pages =
            pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
        pages.log_page(path, request, positive_refs, filter, graph, environment)
    }
}

#[path = "indexed_history_contract.rs"]
mod indexed_history_contract;
