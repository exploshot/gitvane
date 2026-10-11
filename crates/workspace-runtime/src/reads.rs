use shared_types::StashListing;
use shared_types::SubtreeListing;
use shared_types::history_purge::{PurgeManifest, RefScope};
use shared_types::repository_insights::{ActivityQuery, HistorySizeOutcome, RepositoryActivity};
use shared_types::{BranchIntegrationPreview, BranchIntegrationRequest, BranchIntegrationSession};
use shared_types::{
    CommitIdentity, ContextTargetState, DestructiveOperation, OperationConsequence,
};
use shared_types::{
    CommitRange, GraphDateMap, GraphDateSelection, GraphHeatMetric, GraphHeatRange,
    HistoryIndexStatus, RemoteEntry,
};
use shared_types::{MergeConflict, RebasePause, RebasePlan, RebaseRecoveryListing};
use shared_types::{
    SubmoduleInspection, SubmoduleListing, Worktree, WorktreeState, WorktreeStateRead,
};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;
use tokio::sync::watch;

use git_engine::GitEnvironmentPolicy;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{
    BranchRef, CommitNode, DiffContextRequest, DiffFile, DiffFileStats, DiffFileSummary, DiffLine,
    DiffTarget, FileBlame, FileHistoryEntry, GraphPage, GraphPageRequest, GraphSeedFilter,
    HistorySearchOutcome, HistorySearchRequest, JobCancellationReason, JobId, RepositoryStatus,
    WorkingFileRead,
};

use crate::graph_cache::GraphCacheService;
use crate::history_index::{HistoryAdmission, HistoryIndexService, HistoryOwner};
use crate::jobs::{GitOperationKind, GitScheduler, JobLane};
use crate::message_insights::{MessageInsightsSample, analyze_sample};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use shared_types::MessageInsights;

const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const GRAPH_CACHE_UNAVAILABLE: &str = "graph cache service is unavailable for this read";
const GRAPH_PAGES_UNAVAILABLE: &str = "graph page service is unavailable for this read";
const GRAPH_PAGES_POISONED: &str = "graph page service lock is poisoned";
const HISTORY_INDEX_UNAVAILABLE: &str = "indexed history service is unavailable for this read";
const RESULT_MISMATCH: &str = "repository read response does not match its operation";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    content = "parameters",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReadOperation {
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
    ResolveRepositoryProviderLink {},
    RemoteShow {
        name: String,
    },
    ConfiguredFetchRefspecs {
        remote_name: String,
    },
    ConfiguredPullPolicy {},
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
    ParseRebase {
        plan: RebasePlan,
    },
    MergeConflicts {},
    StructuralMergePaths {},
    RebaseRecoveries {},
    NativeRebaseInProgress {},
    PreviewBranchIntegration {
        source_ref: String,
        target_ref: Option<String>,
    },
    PreviewBranchIntegrationUndo {
        branch_ref: String,
        expected_current_oid: String,
        previous_oid: String,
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
    Submodules {},
    SubmoduleInspection {
        submodule_path: String,
    },
    Subtrees {},
    Stashes {},
    HistoryPurges {},
    HistorySize {
        scope: RefScope,
    },
    StashShowConfig {},
    StashShowPatch {
        old_sha: Option<String>,
        new_sha: String,
        untracked_sha: Option<String>,
    },

    CommitIdentity {},
    DestructivePreview {
        operation: DestructiveOperation,
    },
    ContextTarget {
        commit_oid: String,
        branch_name: Option<String>,
    },

    CommitGraph {
        seed_filter: Option<GraphSeedFilter>,
    },
    Branches {},
    BranchHygiene {
        base_ref: String,
        stale_after_days: u32,
    },
    Tags {},
    ResolveRevision {
        revision: String,
    },
    ResolveMergeBase {
        base_sha: String,
        head_sha: String,
    },
    Status {},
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
        #[serde(default)]
        tracked_only: bool,
    },
    DiffStats {
        target: DiffTarget,
        paths: Vec<String>,
        #[serde(default)]
        tracked_only: bool,
    },
    DiffFile {
        target: DiffTarget,
        path: String,
    },
    DiffPath {
        target: DiffTarget,
        path: String,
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
    FileBlame {
        path: String,
        revision: Option<String>,
    },
    GraphPage {
        request: GraphPageRequest,
    },
    LogPage {
        request: GraphPageRequest,
        positive_refs: Vec<String>,
        #[serde(default)]
        filter: git_engine::LogFilter,
        graph: bool,
        oneline: bool,
    },
    Changelog {
        from_ref: String,
        to_ref: String,
    },
    HistorySearch {
        request: HistorySearchRequest,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReadResult {
    OwnershipGaps(shared_types::repository_insights::OwnershipGaps),
    MessageInsights(MessageInsights),
    MessageInsightsSample(MessageInsightsSample),
    FileHotspots(crate::file_hotspots::FileHotspots),
    Coupling(crate::repository_insights::CouplingSample),
    CommitIndexStatus(HistoryIndexStatus),
    CommitIndexProgress(HistoryIndexStatus),
    CommitRange(CommitRange),
    CommitPosition(Option<u64>),
    RepositoryActivity(RepositoryActivity),
    GraphDateMap(GraphDateMap),
    GraphDateSelection(GraphDateSelection),
    GraphHeatRange(GraphHeatRange),
    Remotes(Vec<RemoteEntry>),
    ResolveRepositoryProviderLink(Vec<RemoteEntry>),
    RemoteShow(git_engine::RemoteShowOutcome),
    ConfiguredFetchRefspecs(Vec<String>),
    ConfiguredPullPolicy(Option<shared_types::PullPolicy>),
    BuildRebase(RebasePlan),
    RebaseAvailability(shared_types::RebaseAvailability),
    ParseRebase(RebasePlan),
    MergeConflicts(Vec<MergeConflict>),
    StructuralMergePaths(Vec<String>),
    RebaseRecoveries(RebaseRecoveryListing),
    NativeRebaseInProgress(bool),
    PreviewBranchIntegration(BranchIntegrationPreview),
    PreviewBranchIntegrationUndo(()),
    BranchIntegrationSessions(Vec<BranchIntegrationSession>),
    BranchIntegrationMovedCommits(Vec<String>),
    BranchIntegrationConflicts(Vec<MergeConflict>),

    Worktrees(Vec<Worktree>),
    WorktreeState(WorktreeState),
    WorktreeStates(Vec<WorktreeStateRead>),
    Submodules(SubmoduleListing),
    SubmoduleInspection(SubmoduleInspection),
    Subtrees(SubtreeListing),
    Stashes(StashListing),
    HistoryPurges(Vec<PurgeManifest>),
    HistorySize(HistorySizeOutcome),
    StashShowConfig(git_engine::StashShowConfig),
    StashShowPatch(String),
    CommitPatch(String),
    Changelog(crate::changelog::ChangelogReport),

    CommitIdentity(Option<CommitIdentity>),
    DestructivePreview(OperationConsequence),
    ContextTarget(ContextTargetState),

    CommitGraph(Arc<Vec<CommitNode>>),
    Branches(Vec<BranchRef>),
    BranchHygiene(shared_types::BranchHygieneReport),
    Tags(Vec<String>),
    ResolveRevision(String),
    ResolveMergeBase(String),
    Status(RepositoryStatus),
    StatusSnapshot(git_engine::StatusSnapshot),
    ChangeToken(String),
    Diff(Vec<DiffFile>),
    DiffFiles(Vec<DiffFileSummary>),
    DiffStats(Vec<DiffFileStats>),
    DiffFile(DiffFile),
    DiffPath(Vec<DiffFile>),
    DiffContext(Vec<DiffLine>),
    WorkingFile(WorkingFileRead),
    FileHistory(Vec<FileHistoryEntry>),
    FileAtRevision(Vec<u8>),
    FileBlame(FileBlame),
    GraphPage(GraphPage),
    LogPage { page: GraphPage, text: Option<String> },
    HistorySearch(HistorySearchOutcome),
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
            Self::CommitRange { .. } => "get_commit_range",
            Self::CommitPosition { .. } => "get_commit_position",
            Self::RepositoryActivity { .. } => "get_repository_activity",
            Self::GraphDateMap { .. } => "get_graph_date_map",
            Self::GraphDateSelection { .. } => "get_graph_date_selection",
            Self::GraphHeatRange { .. } => "get_graph_heat_range",
            Self::Remotes { .. } => "list_remotes",
            Self::ResolveRepositoryProviderLink { .. } => "resolve_repository_provider_link",
            Self::RemoteShow { .. } => "show_remote",
            Self::ConfiguredFetchRefspecs { .. } => "configured_fetch_refspecs",
            Self::ConfiguredPullPolicy { .. } => "configured_pull_policy",
            Self::CommitPatch { .. } => "create_patch_from_commit",
            Self::BuildRebase { .. } => "build_rebase_plan",
            Self::RebaseAvailability { .. } => "get_rebase_availability",
            Self::ParseRebase { .. } => "parse_rebase_plan",
            Self::MergeConflicts { .. } => "get_merge_conflicts",
            Self::StructuralMergePaths { .. } => "structurally_resolved_merge_paths",
            Self::RebaseRecoveries { .. } => "list_rebase_recoveries",
            Self::NativeRebaseInProgress { .. } => "native_rebase_in_progress",
            Self::PreviewBranchIntegration { .. } => "preview_branch_integration",
            Self::PreviewBranchIntegrationUndo { .. } => "preview_branch_integration_undo",
            Self::BranchIntegrationSessions { .. } => "list_branch_integration_sessions",
            Self::BranchIntegrationMovedCommits { .. } => "list_branch_integration_moved_commits",
            Self::BranchIntegrationConflicts { .. } => "get_branch_integration_conflicts",
            Self::Worktrees { .. } => "list_worktrees",
            Self::WorktreeState { .. } => "get_worktree_state",
            Self::WorktreeStates { .. } => "get_worktree_states",
            Self::Submodules { .. } => "list_submodules",
            Self::SubmoduleInspection { .. } => "inspect_submodule",
            Self::Subtrees { .. } => "list_subtrees",
            Self::Stashes { .. } => "list_stashes",
            Self::HistoryPurges { .. } => "list_history_purges",
            Self::HistorySize { .. } => "get_history_size",
            Self::StashShowConfig { .. } => "stash_show_config",
            Self::StashShowPatch { .. } => "stash_show_patch",
            Self::CommitIdentity { .. } => "get_commit_identity",
            Self::DestructivePreview { .. } => "preview_destructive_operation",
            Self::ContextTarget { .. } => "inspect_context_target",
            Self::CommitGraph { .. } => "get_commit_graph",
            Self::Branches { .. } => "list_branches",
            Self::BranchHygiene { .. } => "classify_branch_hygiene",
            Self::Tags { .. } => "list_tags",
            Self::ResolveRevision { .. } => "resolve_revision",
            Self::ResolveMergeBase { .. } => "resolve_merge_base",
            Self::Status { .. } => "get_repository_status",
            Self::StatusSnapshot { .. } => "get_status_snapshot",
            Self::ChangeToken { .. } => "get_repository_change_token",
            Self::Diff { .. } => "get_diff",
            Self::WorktreeWipDiff { .. } => "get_worktree_wip_diff",
            Self::DiffFiles { .. } => "list_diff_files",
            Self::DiffStats { .. } => "get_diff_file_stats",
            Self::DiffFile { .. } => "get_diff_file",
            Self::DiffPath { .. } => "get_diff_path",
            Self::DiffContext { .. } => "get_diff_context",
            Self::WorkingFile { .. } => "read_working_file",
            Self::FileHistory { .. } => "get_file_history",
            Self::FileAtRevision { .. } => "get_file_at_revision",
            Self::FileBlame { .. } => "get_file_blame",
            Self::GraphPage { .. } => "get_commit_graph_page",
            Self::LogPage { .. } => "get_log_page",
            Self::Changelog { .. } => "get_changelog",
            Self::HistorySearch { .. } => "search_history",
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
            Self::CommitIndexStatus { .. } | Self::CommitPosition { .. } => GitOperationKind::Read,
            Self::CommitIndexProgress { .. }
            | Self::CommitRange { .. }
            | Self::RepositoryActivity { .. }
            | Self::GraphDateMap { .. }
            | Self::GraphDateSelection { .. }
            | Self::GraphHeatRange { .. } => GitOperationKind::IndexedRead,
            Self::Remotes { .. } | Self::ResolveRepositoryProviderLink { .. } => {
                GitOperationKind::Read
            }
            Self::RemoteShow { .. } => GitOperationKind::HeavyRead,
            Self::ConfiguredFetchRefspecs { .. } | Self::ConfiguredPullPolicy {} => {
                GitOperationKind::Read
            }
            Self::BuildRebase { .. } => GitOperationKind::Read,
            Self::RebaseAvailability { .. } => GitOperationKind::Read,
            Self::ParseRebase { .. } => GitOperationKind::Read,
            Self::MergeConflicts { .. } => GitOperationKind::Read,
            Self::StructuralMergePaths { .. } => GitOperationKind::Read,
            Self::RebaseRecoveries { .. } => GitOperationKind::Read,
            Self::NativeRebaseInProgress { .. } => GitOperationKind::Read,
            Self::PreviewBranchIntegration { .. }
            | Self::PreviewBranchIntegrationUndo { .. }
            | Self::BranchIntegrationSessions { .. }
            | Self::BranchIntegrationMovedCommits { .. }
            | Self::BranchIntegrationConflicts { .. } => GitOperationKind::Read,
            Self::Worktrees { .. } => GitOperationKind::Read,
            Self::WorktreeState { .. } => GitOperationKind::Read,
            Self::WorktreeStates { .. } => GitOperationKind::Read,
            Self::Submodules { .. } => GitOperationKind::Read,
            Self::SubmoduleInspection { .. } => GitOperationKind::HeavyRead,
            Self::Subtrees { .. } => GitOperationKind::BackgroundRead,
            Self::Stashes { .. } => GitOperationKind::Read,
            Self::HistoryPurges { .. } => GitOperationKind::Read,
            Self::HistorySize { .. } => GitOperationKind::HeavyRead,
            Self::StashShowConfig { .. } => GitOperationKind::Read,
            Self::StashShowPatch { .. } => GitOperationKind::HeavyRead,
            Self::CommitPatch { .. } => GitOperationKind::HeavyRead,
            Self::CommitIdentity { .. } => GitOperationKind::Read,
            Self::DestructivePreview { .. } => GitOperationKind::Read,
            Self::ContextTarget { .. } => GitOperationKind::Read,
            Self::CommitGraph { .. } => GitOperationKind::HeavyRead,
            Self::Branches { .. } => GitOperationKind::Read,
            Self::BranchHygiene { .. } => GitOperationKind::HeavyRead,
            Self::Tags { .. } => GitOperationKind::Read,
            Self::ResolveRevision { .. } => GitOperationKind::Read,
            Self::ResolveMergeBase { .. } => GitOperationKind::Read,
            Self::Status { .. } => GitOperationKind::Read,
            Self::StatusSnapshot { .. } => GitOperationKind::Read,
            Self::ChangeToken { .. } => GitOperationKind::Refresh,
            Self::Diff { .. } => GitOperationKind::Read,
            Self::WorktreeWipDiff { .. } => GitOperationKind::HeavyRead,
            Self::DiffFiles { .. } => GitOperationKind::Read,
            Self::DiffStats { .. } => GitOperationKind::Read,
            Self::DiffFile { .. } => GitOperationKind::Read,
            Self::DiffPath { .. } => GitOperationKind::Read,
            Self::DiffContext { .. } => GitOperationKind::HeavyRead,
            Self::WorkingFile { .. } => GitOperationKind::Read,
            Self::FileHistory { .. } | Self::FileAtRevision { .. } | Self::FileBlame { .. } => {
                GitOperationKind::HeavyRead
            }
            Self::GraphPage { .. } => GitOperationKind::HeavyRead,
            Self::LogPage { .. } => GitOperationKind::HeavyRead,
            Self::Changelog { .. } => GitOperationKind::HeavyRead,
            Self::HistorySearch { .. } => GitOperationKind::BackgroundRead,
        }
    }
}

impl ReadResult {
    crate::result_accessors::result_accessors!(RESULT_MISMATCH;
        into_ownership_gaps => OwnershipGaps: shared_types::repository_insights::OwnershipGaps,
        into_message_insights => MessageInsights: MessageInsights,
        into_file_hotspots => FileHotspots: crate::file_hotspots::FileHotspots,
        into_commit_index_status => CommitIndexStatus: HistoryIndexStatus,
        into_commit_index_progress => CommitIndexProgress: HistoryIndexStatus,
        into_commit_range => CommitRange: CommitRange,
        into_commit_position => CommitPosition: Option<u64>,
        into_repository_activity => RepositoryActivity: RepositoryActivity,
        into_graph_date_map => GraphDateMap: GraphDateMap,
        into_graph_date_selection => GraphDateSelection: GraphDateSelection,
        into_graph_heat_range => GraphHeatRange: GraphHeatRange,
        into_list_remotes => Remotes: Vec<RemoteEntry>,
        into_resolve_repository_provider_link => ResolveRepositoryProviderLink: Vec<RemoteEntry>,
        into_show_remote => RemoteShow: git_engine::RemoteShowOutcome,
        into_build_rebase_plan => BuildRebase: RebasePlan,
        into_rebase_availability => RebaseAvailability: shared_types::RebaseAvailability,
        into_parse_rebase_plan => ParseRebase: RebasePlan,
        into_get_merge_conflicts => MergeConflicts: Vec<MergeConflict>,
        into_structural_merge_paths => StructuralMergePaths: Vec<String>,
        into_list_rebase_recoveries => RebaseRecoveries: RebaseRecoveryListing,
        into_native_rebase_in_progress => NativeRebaseInProgress: bool,
        into_preview_branch_integration => PreviewBranchIntegration: BranchIntegrationPreview,
        into_preview_branch_integration_undo => PreviewBranchIntegrationUndo: (),
        into_branch_integration_sessions => BranchIntegrationSessions: Vec<BranchIntegrationSession>,
        into_branch_integration_moved_commits => BranchIntegrationMovedCommits: Vec<String>,
        into_branch_integration_conflicts => BranchIntegrationConflicts: Vec<MergeConflict>,
        into_list_worktrees => Worktrees: Vec<Worktree>,
        into_history_search => HistorySearch: HistorySearchOutcome,
        into_get_worktree_state => WorktreeState: WorktreeState,
        into_get_worktree_states => WorktreeStates: Vec<WorktreeStateRead>,
        into_list_submodules => Submodules: SubmoduleListing,
        into_inspect_submodule => SubmoduleInspection: SubmoduleInspection,
        into_list_subtrees => Subtrees: SubtreeListing,
        into_list_stashes => Stashes: StashListing,
        into_list_history_purges => HistoryPurges: Vec<PurgeManifest>,
        into_history_size => HistorySize: HistorySizeOutcome,
        into_stash_show_config => StashShowConfig: git_engine::StashShowConfig,
        into_stash_show_patch => StashShowPatch: String,
        into_create_patch_from_commit => CommitPatch: String,
        into_get_commit_identity => CommitIdentity: Option<CommitIdentity>,
        into_preview_destructive_operation => DestructivePreview: OperationConsequence,
        into_context_target => ContextTarget: ContextTargetState,
        into_commit_graph => CommitGraph: Arc<Vec<CommitNode>>,
        into_branches => Branches: Vec<BranchRef>,
        into_branch_hygiene => BranchHygiene: shared_types::BranchHygieneReport,
        into_tags => Tags: Vec<String>,
        into_resolve_merge_base => ResolveMergeBase: String,
        into_status => Status: RepositoryStatus,
        into_status_snapshot => StatusSnapshot: git_engine::StatusSnapshot,
        into_change_token => ChangeToken: String,
        into_diff => Diff: Vec<DiffFile>,
        into_diff_files => DiffFiles: Vec<DiffFileSummary>,
        into_diff_stats => DiffStats: Vec<DiffFileStats>,
        into_diff_file => DiffFile: DiffFile,
        into_diff_path => DiffPath: Vec<DiffFile>,
        into_diff_context => DiffContext: Vec<DiffLine>,
        into_working_file => WorkingFile: WorkingFileRead,
        into_file_history => FileHistory: Vec<FileHistoryEntry>,
        into_file_at_revision => FileAtRevision: Vec<u8>,
        into_file_blame => FileBlame: FileBlame,
        into_graph_page => GraphPage: GraphPage,
        into_changelog => Changelog: crate::changelog::ChangelogReport,
    );

    pub fn coupling_report(
        self,
        paths: &[String],
    ) -> Result<shared_types::repository_insights::CouplingReport, Error> {
        if !matches!(&self, Self::Coupling(_)) {
            return Err(Error::Validation { reason: RESULT_MISMATCH.to_owned() });
        }
        self.validate_indexed_history(&ReadOperation::Coupling { paths: paths.to_vec() })?;
        match self {
            Self::Coupling(sample) => Ok(sample.report(paths)),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_owned() }),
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
                | (Self::CommitRange(_), ReadOperation::CommitRange { .. })
                | (Self::CommitPosition(_), ReadOperation::CommitPosition { .. })
                | (Self::RepositoryActivity(_), ReadOperation::RepositoryActivity { .. })
                | (Self::GraphDateMap(_), ReadOperation::GraphDateMap { .. })
                | (Self::GraphDateSelection(_), ReadOperation::GraphDateSelection { .. })
                | (Self::GraphHeatRange(_), ReadOperation::GraphHeatRange { .. })
                | (Self::Remotes(_), ReadOperation::Remotes {})
                | (
                    Self::ResolveRepositoryProviderLink(_),
                    ReadOperation::ResolveRepositoryProviderLink {},
                )
                | (Self::RemoteShow(_), ReadOperation::RemoteShow { .. })
                | (Self::ConfiguredFetchRefspecs(_), ReadOperation::ConfiguredFetchRefspecs { .. })
                | (Self::ConfiguredPullPolicy(_), ReadOperation::ConfiguredPullPolicy {})
                | (Self::BuildRebase(_), ReadOperation::BuildRebase { .. })
                | (Self::RebaseAvailability(_), ReadOperation::RebaseAvailability { .. })
                | (Self::ParseRebase(_), ReadOperation::ParseRebase { .. })
                | (Self::MergeConflicts(_), ReadOperation::MergeConflicts { .. })
                | (Self::StructuralMergePaths(_), ReadOperation::StructuralMergePaths { .. })
                | (Self::RebaseRecoveries(_), ReadOperation::RebaseRecoveries { .. })
                | (Self::NativeRebaseInProgress(_), ReadOperation::NativeRebaseInProgress { .. })
                | (
                    Self::PreviewBranchIntegration(_),
                    ReadOperation::PreviewBranchIntegration { .. }
                )
                | (
                    Self::PreviewBranchIntegrationUndo(_),
                    ReadOperation::PreviewBranchIntegrationUndo { .. }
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
                | (Self::Submodules(_), ReadOperation::Submodules { .. })
                | (Self::SubmoduleInspection(_), ReadOperation::SubmoduleInspection { .. })
                | (Self::Subtrees(_), ReadOperation::Subtrees { .. })
                | (Self::Stashes(_), ReadOperation::Stashes { .. })
                | (Self::HistoryPurges(_), ReadOperation::HistoryPurges { .. })
                | (Self::HistorySize(_), ReadOperation::HistorySize { .. })
                | (Self::StashShowConfig(_), ReadOperation::StashShowConfig { .. })
                | (Self::StashShowPatch(_), ReadOperation::StashShowPatch { .. })
                | (Self::CommitPatch(_), ReadOperation::CommitPatch { .. })
                | (Self::Changelog(_), ReadOperation::Changelog { .. })
                | (Self::CommitIdentity(_), ReadOperation::CommitIdentity { .. })
                | (Self::DestructivePreview(_), ReadOperation::DestructivePreview { .. })
                | (Self::ContextTarget(_), ReadOperation::ContextTarget { .. })
                | (Self::CommitGraph(_), ReadOperation::CommitGraph { .. })
                | (Self::Branches(_), ReadOperation::Branches { .. })
                | (Self::BranchHygiene(_), ReadOperation::BranchHygiene { .. })
                | (Self::Tags(_), ReadOperation::Tags { .. })
                | (Self::ResolveRevision(_), ReadOperation::ResolveRevision { .. })
                | (Self::ResolveMergeBase(_), ReadOperation::ResolveMergeBase { .. })
                | (Self::Status(_), ReadOperation::Status { .. })
                | (Self::StatusSnapshot(_), ReadOperation::StatusSnapshot { .. })
                | (Self::ChangeToken(_), ReadOperation::ChangeToken { .. })
                | (Self::Diff(_), ReadOperation::Diff { .. })
                | (Self::Diff(_), ReadOperation::WorktreeWipDiff { .. })
                | (Self::DiffFiles(_), ReadOperation::DiffFiles { .. })
                | (Self::DiffStats(_), ReadOperation::DiffStats { .. })
                | (Self::DiffFile(_), ReadOperation::DiffFile { .. })
                | (Self::DiffPath(_), ReadOperation::DiffPath { .. })
                | (Self::DiffContext(_), ReadOperation::DiffContext { .. })
                | (Self::WorkingFile(_), ReadOperation::WorkingFile { .. })
                | (Self::FileHistory(_), ReadOperation::FileHistory { .. })
                | (Self::FileAtRevision(_), ReadOperation::FileAtRevision { .. })
                | (Self::FileBlame(_), ReadOperation::FileBlame { .. })
                | (Self::GraphPage(_), ReadOperation::GraphPage { .. })
                | (Self::LogPage { .. }, ReadOperation::LogPage { .. })
                | (Self::HistorySearch(_), ReadOperation::HistorySearch { .. })
        )
    }
}

#[derive(Clone, Default)]
pub struct ReadServices {
    pub graph_cache: Option<Arc<GraphCacheService>>,
    pub graph_pages: Option<Arc<Mutex<git_engine::GraphPageStore>>>,
    pub history_index: Option<Arc<HistoryIndexService>>,
}

#[derive(Serialize)]
struct AdmittedRepository {
    canonical: PathBuf,
    #[serde(skip)]
    admission: Arc<RepositoryAdmission>,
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
            .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_string() })
    }
    fn history_admission(&self) -> Result<HistoryAdmission, Error> {
        HistoryAdmission::new(
            Arc::clone(&self.scope),
            Arc::clone(&self.admission),
            self.owner.clone(),
        )
    }
}

fn admission_kind(kind: GitOperationKind) -> GitOperationKind {
    match kind {
        GitOperationKind::IndexedRead => GitOperationKind::IndexedRead,
        GitOperationKind::Refresh => GitOperationKind::Refresh,
        GitOperationKind::HeavyRead => GitOperationKind::HeavyRead,
        GitOperationKind::BackgroundRead => GitOperationKind::BackgroundRead,
        GitOperationKind::Read
        | GitOperationKind::Mutation
        | GitOperationKind::TransportMutation
        | GitOperationKind::BackgroundTransportMutation => GitOperationKind::Read,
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

const READ_CACHE_CAPACITY: usize = 8;
const SUPERSEDED_INFLIGHT_SEQUENCE: u32 = 0;

#[derive(Clone, Copy)]
struct WatchEpoch {
    subscriptions: usize,
    revision: u64,
    healthy: bool,
    latest_subscription: u32,
}

#[derive(Clone, PartialEq, Eq)]
struct MetadataStamp {
    bytes: u64,
    modified: SystemTime,
}

#[derive(Clone, PartialEq, Eq)]
struct ReadCacheKey {
    repository: PathBuf,
    operation: String,
    revision: u64,
    index: Option<MetadataStamp>,
    head: Option<MetadataStamp>,
}

static WATCH_EPOCHS: OnceLock<Mutex<HashMap<PathBuf, WatchEpoch>>> = OnceLock::new();
static READ_CACHE: OnceLock<Mutex<VecDeque<(ReadCacheKey, ReadResult)>>> = OnceLock::new();

fn watch_epochs() -> &'static Mutex<HashMap<PathBuf, WatchEpoch>> {
    WATCH_EPOCHS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn read_cache() -> &'static Mutex<VecDeque<(ReadCacheKey, ReadResult)>> {
    READ_CACHE.get_or_init(|| Mutex::new(VecDeque::new()))
}

pub(crate) fn watch_started(path: &str, subscription: u32) -> Result<(), Error> {
    let mut epochs = watch_epochs().lock().map_err(|_| Error::Ipc {
        detail: "read watch revision registry is unavailable".to_owned(),
    })?;
    let entry = epochs.entry(PathBuf::from(path)).or_insert(WatchEpoch {
        subscriptions: 0,
        revision: 0,
        healthy: true,
        latest_subscription: subscription,
    });
    entry.healthy = true;
    entry.latest_subscription = subscription;
    entry.subscriptions = entry.subscriptions.checked_add(1).ok_or_else(|| Error::Ipc {
        detail: "read watch subscription count is exhausted".to_owned(),
    })?;
    entry.revision = entry
        .revision
        .checked_add(1)
        .ok_or_else(|| Error::Ipc { detail: "read watch revision is exhausted".to_owned() })?;
    Ok(())
}

pub(crate) fn watch_stopped(path: &str) -> Result<(), Error> {
    let mut epochs = watch_epochs().lock().map_err(|_| Error::Ipc {
        detail: "read watch revision registry is unavailable".to_owned(),
    })?;
    let entry = epochs
        .get_mut(&PathBuf::from(path))
        .ok_or_else(|| Error::Ipc { detail: "read watch subscription is missing".to_owned() })?;
    entry.subscriptions = entry.subscriptions.checked_sub(1).ok_or_else(|| Error::Ipc {
        detail: "read watch subscription count is inconsistent".to_owned(),
    })?;
    if entry.subscriptions == 0 {
        epochs.remove(&PathBuf::from(path));
        let mut cached = read_cache()
            .lock()
            .map_err(|_| Error::Ipc { detail: "read result cache is unavailable".to_owned() })?;
        cached.retain(|(key, _)| key.repository != Path::new(path));
    }
    Ok(())
}

pub(crate) fn watch_finished(path: &str, subscription: u32) -> Result<(), Error> {
    let mut epochs = watch_epochs().lock().map_err(|_| Error::Ipc {
        detail: "read watch revision registry is unavailable".to_owned(),
    })?;
    if let Some(epoch) = epochs.get_mut(&PathBuf::from(path)) {
        if epoch.latest_subscription != subscription {
            return Ok(());
        }
        epoch.healthy = false;
    }
    let mut cached = read_cache()
        .lock()
        .map_err(|_| Error::Ipc { detail: "read result cache is unavailable".to_owned() })?;
    cached.retain(|(key, _)| key.repository != Path::new(path));
    Ok(())
}

pub(crate) fn watch_changed(path: &str) -> Result<(), Error> {
    let mut epochs = watch_epochs().lock().map_err(|_| Error::Ipc {
        detail: "read watch revision registry is unavailable".to_owned(),
    })?;
    let entry = epochs
        .get_mut(&PathBuf::from(path))
        .ok_or_else(|| Error::Ipc { detail: "read watch subscription is missing".to_owned() })?;
    entry.revision = entry
        .revision
        .checked_add(1)
        .ok_or_else(|| Error::Ipc { detail: "read watch revision is exhausted".to_owned() })?;
    Ok(())
}

fn metadata_stamp(path: &Path) -> Result<Option<MetadataStamp>, Error> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(MetadataStamp {
            bytes: metadata.len(),
            modified: metadata.modified().map_err(|error| Error::Repo {
                operation: "read_cache_stamp",
                path: Some(path.to_path_buf()),
                detail: error.to_string(),
            })?,
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Repo {
            operation: "read_cache_stamp",
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        }),
    }
}

fn read_cache_key(
    authority: &ReadAuthority,
    path: &str,
    operation: &ReadOperation,
) -> Result<Option<ReadCacheKey>, Error> {
    if !matches!(
        operation,
        ReadOperation::Status {}
            | ReadOperation::Diff { .. }
            | ReadOperation::DiffFiles { .. }
            | ReadOperation::DiffFile { .. }
            | ReadOperation::DiffPath { .. }
    ) {
        return Ok(None);
    }
    let epochs = watch_epochs().lock().map_err(|_| Error::Ipc {
        detail: "read watch revision registry is unavailable".to_owned(),
    })?;
    let Some(epoch) = epochs.get(&PathBuf::from(path)).copied() else {
        return Ok(None);
    };
    if epoch.subscriptions == 0 || !epoch.healthy {
        return Ok(None);
    }
    drop(epochs);
    Ok(Some(ReadCacheKey {
        repository: PathBuf::from(path),
        operation: serde_json::to_string(operation).map_err(|error| Error::Ipc {
            detail: format!("read cache key serialization failed: {error}"),
        })?,
        revision: epoch.revision,
        index: metadata_stamp(&authority.admission.gitdir().join("index"))?,
        head: metadata_stamp(&authority.admission.gitdir().join("HEAD"))?,
    }))
}

fn dispatch_cached_read(
    path: &str,
    operation: ReadOperation,
    services: &ReadServices,
    authority: &ReadAuthority,
    environment: GitEnvironmentPolicy,
    checkpoint: &impl Fn() -> Result<(), Error>,
    progress: &impl Fn(u32) -> Result<(), Error>,
) -> Result<ReadResult, Error> {
    let key = read_cache_key(authority, path, &operation)?;
    if let Some(key) = &key {
        let cached = read_cache()
            .lock()
            .map_err(|_| Error::Ipc { detail: "read result cache is unavailable".to_owned() })?;
        let hit =
            cached.iter().find(|(candidate, _)| candidate == key).map(|(_, result)| result.clone());
        drop(cached);
        if let Some(result) = hit {
            checkpoint()?;
            return Ok(result);
        }
    }
    let result =
        dispatch_read(path, operation, services, authority, environment, checkpoint, progress)?;
    if let Some(key) = key {
        let mut cached = read_cache()
            .lock()
            .map_err(|_| Error::Ipc { detail: "read result cache is unavailable".to_owned() })?;
        cached.retain(|(candidate, _)| candidate != &key);
        if cached.len() >= READ_CACHE_CAPACITY {
            cached.pop_front().ok_or_else(|| Error::Ipc {
                detail: "read result cache is inconsistent".to_owned(),
            })?;
        }
        cached.push_back((key, result.clone()));
    }
    Ok(result)
}

type InflightRead = watch::Receiver<Option<Result<ReadResult, Error>>>;
type InflightKey = (usize, PathBuf, String, JobLane, String, Option<u64>);

struct InflightEntry {
    receiver: InflightRead,
    cancel: watch::Sender<bool>,
}

static INFLIGHT_READS: OnceLock<Mutex<HashMap<InflightKey, InflightEntry>>> = OnceLock::new();

struct InflightLeader(InflightKey);

impl Drop for InflightLeader {
    fn drop(&mut self) {
        if let Some(inflight) = INFLIGHT_READS.get() {
            match inflight.lock() {
                Ok(mut flights) => {
                    flights.remove(&self.0);
                }
                Err(_) => eprintln!("in-flight read registry is unavailable"),
            }
        }
    }
}

fn current_watch_revision(path: &Path) -> Result<Option<u64>, Error> {
    let epochs = watch_epochs().lock().map_err(|_| Error::Ipc {
        detail: "read watch revision registry is unavailable".to_owned(),
    })?;
    Ok(epochs.get(path).filter(|epoch| epoch.healthy).map(|epoch| epoch.revision))
}

pub async fn execute_read_in_lane(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    services: ReadServices,
    path: PathBuf,
    request: LaneReadRequest,
) -> Result<ReadResult, Error> {
    if request.job.is_some()
        || request.lane != JobLane::Interactive
        || !matches!(
            &request.operation,
            ReadOperation::Status {}
                | ReadOperation::Diff { .. }
                | ReadOperation::DiffFiles { .. }
                | ReadOperation::DiffFile { .. }
                | ReadOperation::DiffPath { .. }
                | ReadOperation::ChangeToken {}
        )
    {
        return execute_read_in_lane_inner(scope, scheduler, services, path, request).await;
    }
    let operation = serde_json::to_string(&request.operation).map_err(|error| Error::Ipc {
        detail: format!("read query serialization failed: {error}"),
    })?;
    let revision = current_watch_revision(&path)?;
    let key = (
        Arc::as_ptr(&scope) as usize,
        path.clone(),
        operation,
        request.lane,
        format!("{:?}", request.environment),
        revision,
    );
    let flights = INFLIGHT_READS.get_or_init(|| Mutex::new(HashMap::new()));
    let follower = {
        let mut flights = flights.lock().map_err(|_| Error::Ipc {
            detail: "in-flight read registry is unavailable".to_owned(),
        })?;
        if let Some(entry) = flights.get(&key) {
            Some(entry.receiver.clone())
        } else {
            if revision.is_some() {
                for (candidate, entry) in flights.iter() {
                    if candidate.0 == key.0
                        && candidate.1 == key.1
                        && candidate.2 == key.2
                        && candidate.3 == key.3
                        && candidate.4 == key.4
                        && candidate.5 != key.5
                    {
                        entry.cancel.send_replace(true);
                    }
                }
            }
            let (sender, receiver) = watch::channel(None);
            let (cancel, mut cancelled) = watch::channel(false);
            flights.insert(key.clone(), InflightEntry { receiver, cancel });
            drop(flights);
            let leader = InflightLeader(key.clone());
            let result = tokio::select! {
                changed = cancelled.changed() => {
                    changed.map_err(|_| Error::Ipc {
                        detail: "read supersession channel ended".to_owned(),
                    })?;
                    Err(Error::JobCancelled {
                        query_key: key.2.clone(),
                        sequence: SUPERSEDED_INFLIGHT_SEQUENCE,
                        reason: format!("{:?}", JobCancellationReason::SupersededByNewerRequest),
                    })
                }
                result = execute_read_in_lane_inner(scope, scheduler, services, path, request) => result,
            };
            sender.send_replace(Some(result.clone()));
            drop(leader);
            return result;
        }
    };
    let mut receiver = follower
        .ok_or_else(|| Error::Ipc { detail: "in-flight read receiver is missing".to_owned() })?;
    loop {
        if let Some(result) = receiver.borrow_and_update().clone() {
            return result;
        }
        receiver.changed().await.map_err(|_| Error::Ipc {
            detail: "in-flight read ended before completion".to_owned(),
        })?;
    }
}

async fn execute_read_in_lane_inner(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    services: ReadServices,
    path: PathBuf,
    request: LaneReadRequest,
) -> Result<ReadResult, Error> {
    let LaneReadRequest { operation, job, environment, lane } = request;
    operation.validate_indexed_history()?;
    let admission_scope = Arc::clone(&scope);
    let admitted = scheduler
        .run_read_in_lane(admission_kind(operation.kind()), lane, None, None, move |_| {
            let admission = admission_scope.admit(&path)?;
            Ok(AdmittedRepository {
                canonical: admission.canonical().to_path_buf(),
                admission: Arc::new(admission),
            })
        })
        .await?;
    let common = admitted.admission.common().to_path_buf();
    let authority =
        ReadAuthority::new(scope, Arc::clone(&admitted.admission), HistoryOwner::in_process());
    scheduler
        .run_read_in_lane(operation.kind(), lane, Some(common), job, move |context| {
            authority.scope.validate_repository_admission(&authority.admission)?;
            context.checkpoint()?;
            let path = authority.canonical_path()?;
            let result = authority.admission.with_binding(|| {
                dispatch_cached_read(
                    path,
                    operation,
                    &services,
                    &authority,
                    environment,
                    &|| context.checkpoint(),
                    &|completed| context.report(completed, None),
                )
            })?;
            authority.scope.validate_repository_admission(&authority.admission)?;
            context.checkpoint()?;
            Ok(result)
        })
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
    operation.validate_indexed_history()?;
    let common = authority.admission.common().to_path_buf();
    scheduler
        .run_read_in_lane(operation.kind(), lane, Some(common), job, move |context| {
            authority.scope.validate_repository_admission(&authority.admission)?;
            checkpoint()?;
            context.checkpoint()?;
            let path = authority.canonical_path()?;
            let result = authority.admission.with_binding(|| {
                dispatch_cached_read(
                    path,
                    operation,
                    &services,
                    &authority,
                    environment,
                    &|| {
                        checkpoint()?;
                        context.checkpoint()
                    },
                    &|completed| context.report(completed, None),
                )
            })?;
            checkpoint()?;
            context.checkpoint()?;
            Ok(result)
        })
        .await
}

fn history_index(services: &ReadServices) -> Result<&Arc<HistoryIndexService>, Error> {
    services
        .history_index
        .as_ref()
        .ok_or_else(|| Error::Ipc { detail: HISTORY_INDEX_UNAVAILABLE.to_string() })
}

fn validated(result: ReadResult, request: &ReadOperation) -> Result<ReadResult, Error> {
    result.validate_indexed_history(request)?;
    Ok(result)
}

fn dispatch_read(
    path: &str,
    operation: ReadOperation,
    services: &ReadServices,
    authority: &ReadAuthority,
    environment: GitEnvironmentPolicy,
    checkpoint: &impl Fn() -> Result<(), Error>,
    progress: &impl Fn(u32) -> Result<(), Error>,
) -> Result<ReadResult, Error> {
    match operation {
        ReadOperation::CurrentOwnershipGaps { since, provider_kind } => {
            let result = history_index(services)?.current_ownership_gaps(
                path,
                &authority.history_admission()?,
                since,
                provider_kind,
                checkpoint,
            )?;
            Ok(ReadResult::OwnershipGaps(result))
        }
        ReadOperation::MessageInsights { message } => {
            let admission = authority.history_admission()?;
            let history = history_index(services)?;
            let index =
                history.start_admitted_history(path.to_owned(), None, admission.clone(), false)?;
            let status = git_engine::get_repository_status(path)?;
            let sample = history.message_insights_sample(&admission, &index.snapshot, &status)?;
            Ok(ReadResult::MessageInsights(analyze_sample(&sample, message.as_deref())))
        }
        ReadOperation::MessageInsightsSample {} => {
            let admission = authority.history_admission()?;
            let history = history_index(services)?;
            let index =
                history.start_admitted_history(path.to_owned(), None, admission.clone(), false)?;
            let status = git_engine::get_repository_status(path)?;
            let sample = history.message_insights_sample(&admission, &index.snapshot, &status)?;
            Ok(ReadResult::MessageInsightsSample(sample))
        }
        ReadOperation::HistorySearch { request } => {
            let outcome = git_engine::search_history(path, &request, progress)?;
            validated(ReadResult::HistorySearch(outcome), &ReadOperation::HistorySearch { request })
        }
        ReadOperation::CurrentFileHotspots { since } => {
            let result = history_index(services)?.current_file_hotspots(
                path,
                &authority.history_admission()?,
                since,
                checkpoint,
            )?;
            Ok(ReadResult::FileHotspots(result))
        }
        ReadOperation::FileHotspots { snapshot, since } => {
            let result = history_index(services)?.file_hotspots(
                &authority.history_admission()?,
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
                authority.history_admission()?,
                retry_failed,
            )?;
            validated(ReadResult::CommitIndexStatus(status), &request)
        }
        ReadOperation::CommitIndexProgress { snapshot } => {
            let request = ReadOperation::CommitIndexProgress { snapshot: snapshot.clone() };
            let status =
                history_index(services)?.progress(&authority.history_admission()?, &snapshot)?;
            validated(ReadResult::CommitIndexProgress(status), &request)
        }
        ReadOperation::CommitRange { snapshot, start, count, pinned_sha } => {
            let request = ReadOperation::CommitRange {
                snapshot: snapshot.clone(),
                start,
                count,
                pinned_sha: pinned_sha.clone(),
            };
            let range = history_index(services)?.range(
                &authority.history_admission()?,
                &snapshot,
                start,
                count,
                pinned_sha.as_deref(),
            )?;
            validated(ReadResult::CommitRange(range), &request)
        }
        ReadOperation::CommitPosition { snapshot, sha } => {
            let request =
                ReadOperation::CommitPosition { snapshot: snapshot.clone(), sha: sha.clone() };
            let position = history_index(services)?.position(
                &authority.history_admission()?,
                &snapshot,
                &sha,
                checkpoint,
            )?;
            validated(ReadResult::CommitPosition(position), &request)
        }
        ReadOperation::RepositoryActivity { snapshot, query } => {
            let request = ReadOperation::RepositoryActivity {
                snapshot: snapshot.clone(),
                query: query.clone(),
            };
            let activity = history_index(services)?.activity(
                &authority.history_admission()?,
                &snapshot,
                &query,
            )?;
            validated(ReadResult::RepositoryActivity(activity), &request)
        }
        ReadOperation::GraphDateMap { snapshot } => {
            let request = ReadOperation::GraphDateMap { snapshot: snapshot.clone() };
            let map = history_index(services)?
                .graph_date_map(&authority.history_admission()?, &snapshot)?;
            validated(ReadResult::GraphDateMap(map), &request)
        }
        ReadOperation::GraphDateSelection { snapshot, from_timestamp, to_timestamp } => {
            let request = ReadOperation::GraphDateSelection {
                snapshot: snapshot.clone(),
                from_timestamp,
                to_timestamp,
            };
            let selection = history_index(services)?.graph_date_selection(
                &authority.history_admission()?,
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
                &authority.history_admission()?,
                &snapshot,
                start,
                count,
                metric,
                checkpoint,
            )?;
            validated(ReadResult::GraphHeatRange(range), &request)
        }
        ReadOperation::Remotes {} => git_engine::list_remotes(path).map(ReadResult::Remotes),
        ReadOperation::ResolveRepositoryProviderLink {} => {
            git_engine::list_remotes(path).map(ReadResult::ResolveRepositoryProviderLink)
        }
        ReadOperation::RemoteShow { name } => {
            git_engine::show_remote(path, &name, environment).map(ReadResult::RemoteShow)
        }
        ReadOperation::ConfiguredFetchRefspecs { remote_name } => {
            git_engine::configured_fetch_refspecs(path, &remote_name, environment)
                .map(ReadResult::ConfiguredFetchRefspecs)
        }
        ReadOperation::ConfiguredPullPolicy {} => {
            git_engine::configured_pull_policy(path, environment)
                .map(ReadResult::ConfiguredPullPolicy)
        }
        ReadOperation::BuildRebase { upstream_oid, head_oid } => {
            git_engine::build_rebase_plan(path, &upstream_oid, &head_oid)
                .map(ReadResult::BuildRebase)
        }
        ReadOperation::RebaseAvailability { upstream_oid, head_oid } => {
            git_engine::rebase_availability(path, &upstream_oid, &head_oid)
                .map(ReadResult::RebaseAvailability)
        }
        ReadOperation::ParseRebase { plan } => {
            git_engine::parse_rebase_plan(path, plan).map(ReadResult::ParseRebase)
        }
        ReadOperation::MergeConflicts {} => {
            git_engine::get_merge_conflicts(path).map(ReadResult::MergeConflicts)
        }
        ReadOperation::StructuralMergePaths {} => {
            git_engine::structurally_resolved_merge_paths(path)
                .map(ReadResult::StructuralMergePaths)
        }
        ReadOperation::RebaseRecoveries {} => {
            git_engine::list_rebase_recoveries(path).map(ReadResult::RebaseRecoveries)
        }
        ReadOperation::NativeRebaseInProgress {} => {
            git_engine::native_rebase_in_progress(path).map(ReadResult::NativeRebaseInProgress)
        }
        ReadOperation::PreviewBranchIntegration { source_ref, target_ref } => {
            crate::branch_integration::preview_branch_integration_scoped_impl(
                path,
                &source_ref,
                target_ref.as_deref(),
            )
            .map(ReadResult::PreviewBranchIntegration)
        }
        ReadOperation::PreviewBranchIntegrationUndo {
            branch_ref,
            expected_current_oid,
            previous_oid,
        } => crate::branch_integration::preview_branch_integration_undo_impl(
            path,
            &branch_ref,
            &expected_current_oid,
            &previous_oid,
        )
        .map(ReadResult::PreviewBranchIntegrationUndo),
        ReadOperation::BranchIntegrationSessions {} => {
            crate::branch_integration::list_branch_integration_sessions_impl(path)
                .map(ReadResult::BranchIntegrationSessions)
        }
        ReadOperation::BranchIntegrationMovedCommits { source_oid, target_oid, offset, limit } => {
            crate::branch_integration::list_branch_integration_moved_commits_impl(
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
        } => crate::branch_integration::get_branch_integration_conflicts_impl(
            path,
            source_worktree_path.as_deref(),
            &worktree_path,
            &request,
            pause.as_ref(),
        )
        .map(ReadResult::BranchIntegrationConflicts),

        ReadOperation::Worktrees {} => git_engine::list_worktrees(path).map(ReadResult::Worktrees),
        ReadOperation::WorktreeState { worktree_path } => {
            let state = git_engine::get_worktree_state(path, &worktree_path)?;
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
            let mut states = git_engine::get_worktree_states(path, &paths)?;
            grant_read_worktree_states(
                &authority.scope,
                authority.admission.canonical(),
                authority.admission.common(),
                &mut states,
            )?;
            Ok(ReadResult::WorktreeStates(states))
        }
        ReadOperation::Submodules {} => {
            git_engine::list_submodules(path, checkpoint).map(ReadResult::Submodules)
        }
        ReadOperation::SubmoduleInspection { submodule_path } => {
            git_engine::inspect_submodule(path, &submodule_path, checkpoint)
                .map(ReadResult::SubmoduleInspection)
        }
        ReadOperation::Subtrees {} => {
            git_engine::list_subtrees(path, checkpoint).map(ReadResult::Subtrees)
        }
        ReadOperation::Stashes {} => git_engine::list_stashes(path).map(ReadResult::Stashes),
        ReadOperation::HistoryPurges {} => {
            git_engine::history_purge::list_history_purges(Path::new(path))
                .map(ReadResult::HistoryPurges)
        }
        ReadOperation::HistorySize { scope } => {
            let outcome = crate::history_size::audit(
                path,
                &scope,
                services.graph_cache.as_deref().map(GraphCacheService::database),
                checkpoint,
            )?;
            validated(ReadResult::HistorySize(outcome), &ReadOperation::HistorySize { scope })
        }
        ReadOperation::StashShowConfig {} => {
            git_engine::stash_show_config(path).map(ReadResult::StashShowConfig)
        }
        ReadOperation::StashShowPatch { old_sha, new_sha, untracked_sha } => {
            git_engine::stash_show_patch(
                path,
                old_sha.as_deref(),
                &new_sha,
                untracked_sha.as_deref(),
            )
            .map(ReadResult::StashShowPatch)
        }

        ReadOperation::CommitIdentity {} => {
            git_engine::get_commit_identity(path, environment).map(ReadResult::CommitIdentity)
        }
        ReadOperation::CommitPatch { commit_oid } => {
            git_engine::create_patch_from_commit(path, &commit_oid).map(ReadResult::CommitPatch)
        }
        ReadOperation::Changelog { from_ref, to_ref } => {
            let commits = git_engine::read_changelog_commits(path, &from_ref, &to_ref)?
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
            git_engine::preview_destructive_operation(path, &operation)
                .map(ReadResult::DestructivePreview)
        }
        ReadOperation::ContextTarget { commit_oid, branch_name } => {
            git_engine::inspect_context_target(path, &commit_oid, branch_name.as_deref())
                .map(ReadResult::ContextTarget)
        }

        ReadOperation::CommitGraph { seed_filter } => {
            let cache = services
                .graph_cache
                .as_ref()
                .ok_or_else(|| Error::Ipc { detail: GRAPH_CACHE_UNAVAILABLE.to_string() })?;
            let snapshot =
                git_engine::capture_commit_graph_refs_filtered(path, seed_filter.as_ref())?;
            Ok(ReadResult::CommitGraph(cache.load(&snapshot)?))
        }
        ReadOperation::Branches {} => Ok(ReadResult::Branches(git_engine::list_branches(path)?)),
        ReadOperation::BranchHygiene { base_ref, stale_after_days } => {
            let indexed_nodes = match &services.history_index {
                Some(index) => index.complete_nodes(
                    &authority.history_admission()?,
                    crate::branch_hygiene::MAX_INDEXED_HEALTH_NODES,
                )?,
                None => None,
            };
            Ok(ReadResult::BranchHygiene(crate::branch_hygiene::classify_with_cache(
                path,
                &base_ref,
                stale_after_days,
                services.graph_cache.as_ref().map(|cache| cache.database()),
                indexed_nodes.as_deref(),
            )?))
        }
        ReadOperation::Tags {} => Ok(ReadResult::Tags(git_engine::list_tags(path, environment)?)),
        ReadOperation::ResolveRevision { revision } => {
            git_engine::resolve_revision(path, &revision).map(ReadResult::ResolveRevision)
        }
        ReadOperation::ResolveMergeBase { base_sha, head_sha } => {
            git_engine::resolve_merge_base(path, &base_sha, &head_sha)
                .map(ReadResult::ResolveMergeBase)
        }
        ReadOperation::Status {} => {
            Ok(ReadResult::Status(git_engine::get_repository_status(path)?))
        }
        ReadOperation::StatusSnapshot { paths } => Ok(ReadResult::StatusSnapshot(
            git_engine::get_status_snapshot_with_checkpoint(path, &paths, checkpoint)?,
        )),
        ReadOperation::ChangeToken {} => {
            Ok(ReadResult::ChangeToken(git_engine::get_repository_change_token(path)?))
        }
        ReadOperation::Diff { target } => {
            Ok(ReadResult::Diff(git_engine::get_diff_with_checkpoint(path, &target, checkpoint)?))
        }
        ReadOperation::WorktreeWipDiff { target_ref } => Ok(ReadResult::Diff(
            git_engine::get_worktree_wip_diff_with_checkpoint(path, &target_ref, checkpoint)?,
        )),
        ReadOperation::DiffFiles { target, tracked_only } => Ok(ReadResult::DiffFiles(
            git_engine::list_diff_files_filtered(path, &target, tracked_only)?,
        )),
        ReadOperation::DiffStats { target, paths, tracked_only } => {
            Ok(ReadResult::DiffStats(git_engine::get_diff_file_stats_with_checkpoint(
                path,
                &target,
                &paths,
                tracked_only,
                checkpoint,
            )?))
        }
        ReadOperation::DiffFile { target, path: file } => Ok(ReadResult::DiffFile(
            git_engine::get_diff_file_with_checkpoint(path, &target, &file, checkpoint)?,
        )),
        ReadOperation::DiffPath { target, path: file } => Ok(ReadResult::DiffPath(
            git_engine::get_diff_path_with_checkpoint(path, &target, &file, checkpoint)?,
        )),
        ReadOperation::DiffContext { request } => {
            Ok(ReadResult::DiffContext(git_engine::get_diff_context(path, &request)?))
        }
        ReadOperation::WorkingFile { path: file } => {
            Ok(ReadResult::WorkingFile(git_engine::read_working_file(path, &file)?))
        }
        ReadOperation::FileHistory { path: file, revision } => {
            let history_admission = services
                .history_index
                .as_ref()
                .map(|_| authority.history_admission())
                .transpose()?;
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
            Ok(ReadResult::FileAtRevision(git_engine::file_at_revision(path, &revision, &file)?))
        }
        ReadOperation::FileBlame { path: file, revision } => Ok(ReadResult::FileBlame(
            crate::file_inspection::blame(path, &file, revision.as_deref(), checkpoint)?,
        )),
        ReadOperation::GraphPage { request } => {
            let pages = services
                .graph_pages
                .as_ref()
                .ok_or_else(|| Error::Ipc { detail: GRAPH_PAGES_UNAVAILABLE.to_string() })?;
            graph_page(path, &request, pages, environment, checkpoint).map(ReadResult::GraphPage)
        }
        ReadOperation::LogPage { request, positive_refs, filter, graph, oneline } => {
            let pages = services
                .graph_pages
                .as_ref()
                .ok_or_else(|| Error::Ipc { detail: GRAPH_PAGES_UNAVAILABLE.to_string() })?;
            let page = log_page(
                path,
                &request,
                git_engine::LogPageSelection {
                    positive_refs: &positive_refs,
                    filter: &filter,
                    graph,
                },
                pages,
                environment,
                checkpoint,
            )?;
            let text = if graph {
                let hidden = request
                    .seed_filter
                    .as_ref()
                    .map_or(&[][..], |selection| selection.hidden_refs.as_slice());
                if filter.paths.is_empty() || positive_refs.is_empty() {
                    Some(git_engine::render_graph_page(
                        path,
                        request.cursor.as_ref(),
                        &page,
                        oneline,
                        hidden,
                        &filter,
                        git_engine::GraphPageLimits::default().parent_walk_options(environment),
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
                    Some(git_engine::render_stock_log(
                        path,
                        git_engine::StockLogOptions {
                            graph: true,
                            oneline,
                            skip: row,
                            commits: &commits,
                        },
                        &positive_refs,
                        hidden,
                        &filter,
                        environment,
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
                    Some(git_engine::render_stock_log(
                        path,
                        git_engine::StockLogOptions {
                            graph: false,
                            oneline,
                            skip: if anchored { 0 } else { row },
                            commits: &commits,
                        },
                        render_refs,
                        hidden,
                        &filter,
                        environment,
                    )?)
                }
            } else {
                None
            };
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
        match scope.grant_linked_worktrees(source, common, &paths) {
            Ok(()) => return Ok(()),
            Err(error) => {
                let rejected = match &error {
                    Error::RepositoryNotInSession { path: Some(path) }
                    | Error::RepositoryPathUnavailable { path }
                    | Error::RepositoryNotFound { path }
                    | Error::Repo { path: Some(path), .. }
                        if linked.contains(path) =>
                    {
                        path.clone()
                    }
                    _ => return Err(error),
                };
                let message = error.to_string();
                for read in states.iter_mut() {
                    if read
                        .state
                        .as_ref()
                        .is_some_and(|state| Path::new(&state.worktree.path) == rejected.as_path())
                    {
                        read.state = None;
                        read.error = Some(message.clone());
                        read.unavailable_reason = None;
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
    pages: &Mutex<git_engine::GraphPageStore>,
    environment: GitEnvironmentPolicy,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<GraphPage, Error> {
    let mut worker = {
        let pages =
            pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
        pages.detached_desktop_graph_store(request)?
    };
    let page = worker.desktop_graph_page(path, request, environment, checkpoint)?;
    let mut pages =
        pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
    pages.publish_desktop_graph_page(worker, request, &page)?;
    Ok(page)
}

fn log_page(
    path: &str,
    request: &GraphPageRequest,
    selection: git_engine::LogPageSelection<'_>,
    pages: &Mutex<git_engine::GraphPageStore>,
    environment: GitEnvironmentPolicy,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<GraphPage, Error> {
    let git_engine::LogPageSelection { positive_refs, filter, graph } = selection;
    if graph {
        let portable =
            git_engine::GraphPageStore::new_portable(git_engine::GraphPageLimits::default())?;
        return portable.streamed_log_page(
            path,
            request,
            git_engine::LogPageSelection { positive_refs, filter, graph: true },
            environment,
            checkpoint,
        );
    }
    {
        let pages =
            pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
        if pages.is_portable() {
            return pages.streamed_log_page(
                path,
                request,
                git_engine::LogPageSelection { positive_refs, filter, graph },
                environment,
                checkpoint,
            );
        }
    }
    if request.cursor.is_none() {
        let session = git_engine::GraphPageSession::capture_for_log(
            path,
            git_engine::GraphPageLimits::default(),
            request.limit,
            request.seed_filter.as_ref(),
            git_engine::LogPageSelection { positive_refs, filter, graph },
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
