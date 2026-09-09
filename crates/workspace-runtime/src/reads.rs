use shared_types::RemoteEntry;
use shared_types::{CommitIdentity, DestructiveOperation, OperationConsequence};
use shared_types::{MergeConflict, RebasePlan, RebaseRecoveryListing};
use shared_types::{SubmoduleInspection, SubmoduleListing, Worktree, WorktreeState};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{
    BranchRef, CommitNode, DiffContextRequest, DiffFile, DiffFileStats, DiffFileSummary, DiffLine,
    DiffTarget, GraphPage, GraphPageRequest, GraphSeedFilter, JobId, RepositoryStatus,
    WorkingFileRead,
};

use crate::graph_cache::GraphCacheService;
use crate::jobs::{GitOperationKind, GitScheduler};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};

const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const GRAPH_CACHE_UNAVAILABLE: &str = "graph cache service is unavailable for this read";
const GRAPH_PAGES_UNAVAILABLE: &str = "graph page service is unavailable for this read";
const GRAPH_PAGES_POISONED: &str = "graph page service lock is poisoned";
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
    Remotes {},
    BuildRebase { upstream_oid: String, head_oid: String },
    ParseRebase { plan: RebasePlan },
    MergeConflicts {},
    RebaseRecoveries {},

    Worktrees {},
    WorktreeState { worktree_path: String },
    Submodules {},
    SubmoduleInspection { submodule_path: String },

    CommitIdentity {},
    DestructivePreview { operation: DestructiveOperation },

    CommitGraph { seed_filter: Option<GraphSeedFilter> },
    Branches {},
    Status {},
    ChangeToken {},
    Diff { target: DiffTarget },
    DiffFiles { target: DiffTarget },
    DiffStats { target: DiffTarget, paths: Vec<String> },
    DiffFile { target: DiffTarget, path: String },
    DiffContext { request: DiffContextRequest },
    WorkingFile { path: String },
    GraphPage { request: GraphPageRequest },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReadResult {
    Remotes(Vec<RemoteEntry>),
    BuildRebase(RebasePlan),
    ParseRebase(RebasePlan),
    MergeConflicts(Vec<MergeConflict>),
    RebaseRecoveries(RebaseRecoveryListing),

    Worktrees(Vec<Worktree>),
    WorktreeState(WorktreeState),
    Submodules(SubmoduleListing),
    SubmoduleInspection(SubmoduleInspection),

    CommitIdentity(Option<CommitIdentity>),
    DestructivePreview(OperationConsequence),

    CommitGraph(Vec<CommitNode>),
    Branches(Vec<BranchRef>),
    Status(RepositoryStatus),
    ChangeToken(String),
    Diff(Vec<DiffFile>),
    DiffFiles(Vec<DiffFileSummary>),
    DiffStats(Vec<DiffFileStats>),
    DiffFile(DiffFile),
    DiffContext(Vec<DiffLine>),
    WorkingFile(WorkingFileRead),
    GraphPage(GraphPage),
}

impl shared_types::remote_protocol::RpcOperation for ReadOperation {
    fn method(&self) -> shared_types::remote_protocol::RpcMethod {
        shared_types::remote_protocol::RpcMethod::RepositoryRead
    }
}

impl ReadOperation {
    pub fn command_name(&self) -> &'static str {
        match self {
            Self::Remotes { .. } => "list_remotes",
            Self::BuildRebase { .. } => "build_rebase_plan",
            Self::ParseRebase { .. } => "parse_rebase_plan",
            Self::MergeConflicts { .. } => "get_merge_conflicts",
            Self::RebaseRecoveries { .. } => "list_rebase_recoveries",
            Self::Worktrees { .. } => "list_worktrees",
            Self::WorktreeState { .. } => "get_worktree_state",
            Self::Submodules { .. } => "list_submodules",
            Self::SubmoduleInspection { .. } => "inspect_submodule",
            Self::CommitIdentity { .. } => "get_commit_identity",
            Self::DestructivePreview { .. } => "preview_destructive_operation",
            Self::CommitGraph { .. } => "get_commit_graph",
            Self::Branches { .. } => "list_branches",
            Self::Status { .. } => "get_repository_status",
            Self::ChangeToken { .. } => "get_repository_change_token",
            Self::Diff { .. } => "get_diff",
            Self::DiffFiles { .. } => "list_diff_files",
            Self::DiffStats { .. } => "get_diff_file_stats",
            Self::DiffFile { .. } => "get_diff_file",
            Self::DiffContext { .. } => "get_diff_context",
            Self::WorkingFile { .. } => "read_working_file",
            Self::GraphPage { .. } => "get_commit_graph_page",
        }
    }

    fn kind(&self) -> GitOperationKind {
        match self {
            Self::Remotes { .. } => GitOperationKind::Read,
            Self::BuildRebase { .. } => GitOperationKind::Read,
            Self::ParseRebase { .. } => GitOperationKind::Read,
            Self::MergeConflicts { .. } => GitOperationKind::Read,
            Self::RebaseRecoveries { .. } => GitOperationKind::Read,
            Self::Worktrees { .. } => GitOperationKind::Read,
            Self::WorktreeState { .. } => GitOperationKind::Read,
            Self::Submodules { .. } => GitOperationKind::Read,
            Self::SubmoduleInspection { .. } => GitOperationKind::HeavyRead,
            Self::CommitIdentity { .. } => GitOperationKind::Read,
            Self::DestructivePreview { .. } => GitOperationKind::Read,
            Self::CommitGraph { .. } => GitOperationKind::HeavyRead,
            Self::Branches { .. } => GitOperationKind::Read,
            Self::Status { .. } => GitOperationKind::Read,
            Self::ChangeToken { .. } => GitOperationKind::Refresh,
            Self::Diff { .. } => GitOperationKind::HeavyRead,
            Self::DiffFiles { .. } => GitOperationKind::HeavyRead,
            Self::DiffStats { .. } => GitOperationKind::Read,
            Self::DiffFile { .. } => GitOperationKind::HeavyRead,
            Self::DiffContext { .. } => GitOperationKind::HeavyRead,
            Self::WorkingFile { .. } => GitOperationKind::Read,
            Self::GraphPage { .. } => GitOperationKind::HeavyRead,
        }
    }
}

impl ReadResult {
    pub fn into_list_remotes(self) -> Result<Vec<RemoteEntry>, Error> {
        match self {
            Self::Remotes(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_build_rebase_plan(self) -> Result<RebasePlan, Error> {
        match self {
            Self::BuildRebase(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_parse_rebase_plan(self) -> Result<RebasePlan, Error> {
        match self {
            Self::ParseRebase(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_get_merge_conflicts(self) -> Result<Vec<MergeConflict>, Error> {
        match self {
            Self::MergeConflicts(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_list_rebase_recoveries(self) -> Result<RebaseRecoveryListing, Error> {
        match self {
            Self::RebaseRecoveries(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_list_worktrees(self) -> Result<Vec<Worktree>, Error> {
        match self {
            Self::Worktrees(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_get_worktree_state(self) -> Result<WorktreeState, Error> {
        match self {
            Self::WorktreeState(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_list_submodules(self) -> Result<SubmoduleListing, Error> {
        match self {
            Self::Submodules(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_inspect_submodule(self) -> Result<SubmoduleInspection, Error> {
        match self {
            Self::SubmoduleInspection(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_get_commit_identity(self) -> Result<Option<CommitIdentity>, Error> {
        match self {
            Self::CommitIdentity(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_preview_destructive_operation(self) -> Result<OperationConsequence, Error> {
        match self {
            Self::DestructivePreview(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn matches(&self, operation: &ReadOperation) -> bool {
        matches!(
            (self, operation),
            (Self::Remotes(_), ReadOperation::Remotes {})
                | (Self::BuildRebase(_), ReadOperation::BuildRebase { .. })
                | (Self::ParseRebase(_), ReadOperation::ParseRebase { .. })
                | (Self::MergeConflicts(_), ReadOperation::MergeConflicts { .. })
                | (Self::RebaseRecoveries(_), ReadOperation::RebaseRecoveries { .. })
                | (Self::Worktrees(_), ReadOperation::Worktrees { .. })
                | (Self::WorktreeState(_), ReadOperation::WorktreeState { .. })
                | (Self::Submodules(_), ReadOperation::Submodules { .. })
                | (Self::SubmoduleInspection(_), ReadOperation::SubmoduleInspection { .. })
                | (Self::CommitIdentity(_), ReadOperation::CommitIdentity { .. })
                | (Self::DestructivePreview(_), ReadOperation::DestructivePreview { .. })
                | (Self::CommitGraph(_), ReadOperation::CommitGraph { .. })
                | (Self::Branches(_), ReadOperation::Branches { .. })
                | (Self::Status(_), ReadOperation::Status { .. })
                | (Self::ChangeToken(_), ReadOperation::ChangeToken { .. })
                | (Self::Diff(_), ReadOperation::Diff { .. })
                | (Self::DiffFiles(_), ReadOperation::DiffFiles { .. })
                | (Self::DiffStats(_), ReadOperation::DiffStats { .. })
                | (Self::DiffFile(_), ReadOperation::DiffFile { .. })
                | (Self::DiffContext(_), ReadOperation::DiffContext { .. })
                | (Self::WorkingFile(_), ReadOperation::WorkingFile { .. })
                | (Self::GraphPage(_), ReadOperation::GraphPage { .. })
        )
    }

    pub fn into_commit_graph(self) -> Result<Vec<CommitNode>, Error> {
        match self {
            Self::CommitGraph(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_branches(self) -> Result<Vec<BranchRef>, Error> {
        match self {
            Self::Branches(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_status(self) -> Result<RepositoryStatus, Error> {
        match self {
            Self::Status(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_change_token(self) -> Result<String, Error> {
        match self {
            Self::ChangeToken(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_diff(self) -> Result<Vec<DiffFile>, Error> {
        match self {
            Self::Diff(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_diff_files(self) -> Result<Vec<DiffFileSummary>, Error> {
        match self {
            Self::DiffFiles(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_diff_stats(self) -> Result<Vec<DiffFileStats>, Error> {
        match self {
            Self::DiffStats(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_diff_file(self) -> Result<DiffFile, Error> {
        match self {
            Self::DiffFile(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_diff_context(self) -> Result<Vec<DiffLine>, Error> {
        match self {
            Self::DiffContext(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_working_file(self) -> Result<WorkingFileRead, Error> {
        match self {
            Self::WorkingFile(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_graph_page(self) -> Result<GraphPage, Error> {
        match self {
            Self::GraphPage(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
}

#[derive(Clone, Default)]
pub struct ReadServices {
    pub graph_cache: Option<Arc<GraphCacheService>>,
    pub graph_pages: Option<Arc<Mutex<git_engine::GraphPageStore>>>,
}

#[derive(Serialize)]
struct AdmittedRepository {
    canonical: PathBuf,
    #[serde(skip)]
    admission: RepositoryAdmission,
}

pub async fn execute_read(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    services: ReadServices,
    path: PathBuf,
    operation: ReadOperation,
    job: Option<JobId>,
) -> Result<ReadResult, Error> {
    let admission_scope = Arc::clone(&scope);
    let admitted = scheduler
        .run(GitOperationKind::Read, None, None, move |_| {
            let admission = admission_scope.admit(&path)?;
            Ok(AdmittedRepository { canonical: admission.canonical().to_path_buf(), admission })
        })
        .await?;
    let common = admitted.admission.common().to_path_buf();
    scheduler
        .run(operation.kind(), Some(common), job, move |context| {
            scope.validate_repository_admission(&admitted.admission)?;
            context.checkpoint()?;
            let path = admitted
                .canonical
                .to_str()
                .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_string() })?;
            dispatch_read(path, operation, &services, &|| context.checkpoint())
        })
        .await
}

/// Execute only the original backend admission; never refresh a revoked grant by path.
pub async fn execute_admitted_read<F>(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    services: ReadServices,
    admission: Arc<RepositoryAdmission>,
    operation: ReadOperation,
    job: Option<JobId>,
    checkpoint: F,
) -> Result<ReadResult, Error>
where
    F: Fn() -> Result<(), Error> + Send + Sync + 'static,
{
    let common = admission.common().to_path_buf();
    scheduler
        .run(operation.kind(), Some(common), job, move |context| {
            scope.validate_repository_admission(&admission)?;
            checkpoint()?;
            context.checkpoint()?;
            let path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_string() })?;
            let result = dispatch_read(path, operation, &services, &|| {
                checkpoint()?;
                context.checkpoint()
            })?;
            checkpoint()?;
            context.checkpoint()?;
            Ok(result)
        })
        .await
}

fn dispatch_read(
    path: &str,
    operation: ReadOperation,
    services: &ReadServices,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<ReadResult, Error> {
    match operation {
        ReadOperation::Remotes {} => git_engine::list_remotes(path).map(ReadResult::Remotes),
        ReadOperation::BuildRebase { upstream_oid, head_oid } => {
            git_engine::build_rebase_plan(path, &upstream_oid, &head_oid)
                .map(ReadResult::BuildRebase)
        }
        ReadOperation::ParseRebase { plan } => {
            git_engine::parse_rebase_plan(path, plan).map(ReadResult::ParseRebase)
        }
        ReadOperation::MergeConflicts {} => {
            git_engine::get_merge_conflicts(path).map(ReadResult::MergeConflicts)
        }
        ReadOperation::RebaseRecoveries {} => {
            git_engine::list_rebase_recoveries(path).map(ReadResult::RebaseRecoveries)
        }

        ReadOperation::Worktrees {} => git_engine::list_worktrees(path).map(ReadResult::Worktrees),
        ReadOperation::WorktreeState { worktree_path } => {
            git_engine::get_worktree_state(path, &worktree_path).map(ReadResult::WorktreeState)
        }
        ReadOperation::Submodules {} => {
            git_engine::list_submodules(path, checkpoint).map(ReadResult::Submodules)
        }
        ReadOperation::SubmoduleInspection { submodule_path } => {
            git_engine::inspect_submodule(path, &submodule_path, checkpoint)
                .map(ReadResult::SubmoduleInspection)
        }

        ReadOperation::CommitIdentity {} => {
            git_engine::get_commit_identity(path).map(ReadResult::CommitIdentity)
        }
        ReadOperation::DestructivePreview { operation } => {
            git_engine::preview_destructive_operation(path, &operation)
                .map(ReadResult::DestructivePreview)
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
        ReadOperation::Status {} => {
            Ok(ReadResult::Status(git_engine::get_repository_status(path)?))
        }
        ReadOperation::ChangeToken {} => {
            Ok(ReadResult::ChangeToken(git_engine::get_repository_change_token(path)?))
        }
        ReadOperation::Diff { target } => {
            Ok(ReadResult::Diff(git_engine::get_diff_with_checkpoint(path, &target, checkpoint)?))
        }
        ReadOperation::DiffFiles { target } => {
            Ok(ReadResult::DiffFiles(git_engine::list_diff_files(path, &target)?))
        }
        ReadOperation::DiffStats { target, paths } => {
            Ok(ReadResult::DiffStats(git_engine::get_diff_file_stats(path, &target, &paths)?))
        }
        ReadOperation::DiffFile { target, path: file } => Ok(ReadResult::DiffFile(
            git_engine::get_diff_file_with_checkpoint(path, &target, &file, checkpoint)?,
        )),
        ReadOperation::DiffContext { request } => {
            Ok(ReadResult::DiffContext(git_engine::get_diff_context(path, &request)?))
        }
        ReadOperation::WorkingFile { path: file } => {
            Ok(ReadResult::WorkingFile(git_engine::read_working_file(path, &file)?))
        }
        ReadOperation::GraphPage { request } => {
            let pages = services
                .graph_pages
                .as_ref()
                .ok_or_else(|| Error::Ipc { detail: GRAPH_PAGES_UNAVAILABLE.to_string() })?;
            graph_page(path, &request, pages, checkpoint).map(ReadResult::GraphPage)
        }
    }
}

fn graph_page(
    path: &str,
    request: &GraphPageRequest,
    pages: &Mutex<git_engine::GraphPageStore>,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<GraphPage, Error> {
    if request.cursor.is_none() {
        let session = git_engine::GraphPageSession::capture_for_page(
            path,
            git_engine::GraphPageLimits::default(),
            request.limit,
            request.seed_filter.as_ref(),
            checkpoint,
        )?;
        let mut pages =
            pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
        pages.insert(session, request.limit)
    } else {
        let mut pages =
            pages.lock().map_err(|_| Error::Ipc { detail: GRAPH_PAGES_POISONED.to_string() })?;
        pages.page(path, request)
    }
}
