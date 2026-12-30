// typed IPC commands and background jobs for stack operations.
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use shared_errors::Error;
use shared_types::provider::ProviderRequestState;
use shared_types::{
    ForeignStackTool, JobId, Stack, StackBackupRestore, StackBranchPullRequest, StackBranchSummary,
    StackCheckoutRefresh, StackDiscoveryCandidate, StackDiscoveryRejection, StackDiscoveryState,
    StackEdge, StackId, StackImportOutcome, StackImportPreview, StackListing,
    StackMembershipChoice, StackMergeDetection, StackMergeProviderHint, StackNavigationView,
    StackNode, StackOperation, StackOperationId, StackOperationKind, StackOperationState,
    StackOperationStep, StackPreview, StackProviderProjection, StackReconciliation,
    StackRestorePoint, StackRestorePointRefusal, StackRestorePointStatus, StackStepAction,
    StackStepState,
};

pub async fn mark_dropped_entity_change_reviewed_impl(
    store: &store::SqlStore,
    repository_identity: String,
    stack_id: String,
    id: i64,
) -> shared_errors::Result<bool> {
    store
        .mark_dropped_entity_change_reviewed(repository_identity, stack_id, id, now_unix_ms()?)
        .await
}

use crate::stack_import_binding::{ImportProviderObservations, bind_import_hints};
use crate::stack_journal::{SqlStackOperationJournal, block_on};
use crate::stack_submission::{STACK_NOT_FOUND, SubmissionProvider};

pub type StackImportPlan = git_engine::StackImportPlan;
pub(crate) const STACK_IMPORT_MAX_PULL_REQUESTS: usize =
    git_engine::FOREIGN_STACK_MAX_PULL_REQUESTS;

pub struct StackServices {
    pub stack_import_record_for: fn(&Stack) -> Option<store::StackImportRecord>,
    pub stack_to_stored: fn(&Stack, i64, i64) -> shared_errors::Result<store::StackRecord>,
    pub stack_with_import_to_dto: fn(store::StackWithImport) -> shared_errors::Result<Stack>,
    pub stored_stack_operation_to_dto:
        fn(store::StackOperationRecord) -> shared_errors::Result<StackOperation>,
    pub new_journal: fn(Arc<store::SqlStore>, String) -> Box<dyn git_engine::StackOperationJournal>,
}

pub struct StackExecutionScope<'a> {
    pub services: &'a StackServices,
    pub store: Arc<store::SqlStore>,
    pub canonical: PathBuf,
}

pub trait StackJobContext {
    fn cancellation_requested(&self) -> shared_errors::Result<bool>;
    fn complete_safe_point_cancellation(&self) -> shared_errors::Result<()>;
}

impl StackJobContext for workspace_runtime::jobs::JobContext {
    fn cancellation_requested(&self) -> shared_errors::Result<bool> {
        workspace_runtime::jobs::JobContext::cancellation_requested(self)
    }

    fn complete_safe_point_cancellation(&self) -> shared_errors::Result<()> {
        workspace_runtime::jobs::JobContext::complete_safe_point_cancellation(self)
    }
}

fn new_journal(
    store: Arc<store::SqlStore>,
    identity: String,
) -> Box<dyn git_engine::StackOperationJournal> {
    Box::new(SqlStackOperationJournal::new(store, identity))
}

pub static STACK_SERVICES: StackServices = StackServices {
    stack_import_record_for: crate::stack_convert::stack_import_record_for,
    stack_to_stored: crate::stack_convert::stack_to_stored,
    stack_with_import_to_dto: crate::stack_convert::stack_with_import_to_dto,
    stored_stack_operation_to_dto: crate::stack_convert::stored_stack_operation_to_dto,
    new_journal,
};

pub fn read_stack_branch_summaries_impl(
    repo_path: &str,
    stack: &Stack,
) -> shared_errors::Result<Vec<StackBranchSummary>> {
    git_engine::read_stack_branch_summaries(repo_path, stack)
}

pub async fn read_stack_pull_request_facts(
    store: &store::SqlStore,
    stack: &Stack,
    summaries: &mut [StackBranchSummary],
) -> shared_errors::Result<()> {
    let mut groups: BTreeMap<(String, String), Vec<(usize, i32)>> = BTreeMap::new();
    for (index, row) in summaries.iter().enumerate() {
        let Some(binding) = stack
            .nodes
            .iter()
            .find(|node| node.branch_name == row.branch_name)
            .and_then(|node| node.provider_binding.as_ref())
        else {
            continue;
        };
        let number =
            i32::try_from(binding.change_request_number).map_err(|_| Error::Validation {
                reason: "pull request number exceeds the supported range".to_string(),
            })?;
        groups
            .entry((binding.account_id.clone(), binding.remote_repository_id.clone()))
            .or_default()
            .push((index, number));
    }
    for ((account, remote), rows) in groups {
        let account_id = store::RecordId::parse(&account)?;
        let Some(repository) =
            store.find_provider_repository_by_remote_id(account_id, remote).await?
        else {
            continue;
        };
        for (index, number) in rows {
            let Some(record) = store
                .find_pull_request_by_provider_repository_and_number(repository.id.clone(), number)
                .await?
            else {
                continue;
            };
            let row = summaries.get_mut(index).ok_or_else(|| Error::Validation {
                reason: "stack branch summary index is missing".to_string(),
            })?;
            row.pull_request = Some(StackBranchPullRequest {
                state: crate::pull_requests::map_store_pr_state_to_filter(record.state),
                ci_status: record.facts.ci_status.clone(),
                review_decision: crate::pull_requests::normalize_pull_request(record.clone())
                    .review_decision,
                stale: row.tip_oid.as_deref() != Some(record.head_oid.as_str()),
            });
        }
    }
    Ok(())
}

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
const CLOCK_OPERATION: &str = "stack_restack_clock";
pub(crate) const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
const LIST_STACKS_COMMAND: &str = "list_stacks_for_repository";
const STACK_ADOPTION_TARGET_INVALID: &str = "stack candidate overlaps another saved stack";
const STACK_DISCOVERY_TASK_FAILED: &str = "local stack discovery did not complete";
const GET_STACK_COMMAND: &str = "get_stack";
const PREVIEW_STACK_RESTACK_COMMAND: &str = "preview_stack_restack";
const APPLY_STACK_RESTACK_COMMAND: &str = "apply_stack_restack";
const GET_STACK_OPERATION_COMMAND: &str = "get_stack_operation";
const CONTINUE_STACK_RESTACK_COMMAND: &str = "continue_stack_restack";
const SKIP_STACK_RESTACK_COMMAND: &str = "skip_stack_restack_node";
const ABORT_STACK_RESTACK_COMMAND: &str = "abort_stack_restack";

const RESTORE_STACK_BACKUP_COMMAND: &str = "restore_stack_backup";
const REFRESH_STACK_RESTORE_CHECKOUTS_COMMAND: &str = "refresh_stack_restore_checkouts";
const STACK_RECORD_VANISHED: &str = "stack record vanished between list and import lookup";
const STACK_OPERATION_NOT_FOUND: &str = "stack operation is not present in the local store";
const STACK_MUTATION_CANCELLED: &str = "cancelled before the stack mutation began writing";
const CREATE_STACK_COMMAND: &str = "create_stack";
const UPDATE_STACK_COMMAND: &str = "update_stack";
const RENAME_STACK_COMMAND: &str = "rename_stack";
const STACK_TIP_MOVED_AGAIN: &str = "branch tip moved again; refresh the stack before adopting it";
const STACK_TIP_REWRITTEN: &str =
    "branch tip is not a fast-forward; review history before updating the stack";
const REPARENT_STACK_COMMAND: &str = "reparent_stack_onto_merged_upstream";
const DELETE_STACK_COMMAND: &str = "delete_stack";
const RECONCILE_STACK_COMMAND: &str = "reconcile_stack";
const GET_STACK_PROVIDER_PROJECTION_COMMAND: &str = "get_stack_provider_projection";
const GET_STACK_NAVIGATION_VIEW_COMMAND: &str = "get_stack_navigation_view";
const CONFIRM_STACK_IMPORT_COMMAND: &str = "confirm_stack_import";
const IMPORTED_PROVENANCE_EXPECTED: &str = "import plan holds a stack without imported provenance";
// Keep the N most recently updated operations' restore refs per
// stack; older ones are pruned after each restack step that can create one.
const STACK_RESTORE_POINT_RETENTION_PER_STACK: usize = 5;
const COMPLETE_STACK_RESTACK_COMMAND: &str = "complete_stack_restack";
const RESTACK_STEP_REF_TARGET_MISMATCH: &str =
    "a completed ref-update step targets a ref other than the node's own branch";
const ADOPT_BRANCH_NOT_IN_STACK: &str = "adopt-rewritten names a branch that is not in the stack";
// merge_base always returns an ancestor of both tips, so this
// only fires for unrelated histories, which validate_stack would reject too.
const RESTACK_EDGE_FORK_MERGE_BASE_MISSING: &str =
    "no merge base exists between the parent and child branch tips";

pub fn path_to_utf8_owned(path: &Path) -> shared_errors::Result<String> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })
}

fn now_unix_ms() -> shared_errors::Result<i64> {
    crate::stack_submission::now_unix_ms_for(CLOCK_OPERATION)
}

fn generate_stack_operation_id() -> shared_errors::Result<StackOperationId> {
    let record_id = store::RecordId::generate()?;
    Ok(StackOperationId::new(record_id.as_str().to_string()))
}

fn validated_stack(
    repo_path: &str,
    stack: &Stack,
) -> shared_errors::Result<git_engine::ValidatedStack> {
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    git_engine::validate_stack(stack, &repository)
}

struct RestackWorkspace {
    repo_path: String,
    repository_identity: String,
    worktree_root: PathBuf,
}

fn restack_workspace(canonical: &Path) -> shared_errors::Result<RestackWorkspace> {
    let repo_path = path_to_utf8_owned(canonical)?;
    let identity_path = git_engine::repository_identity(&repo_path)?;
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    let worktree_root = identity_path.join(git_engine::STACK_RESTACK_WORKTREE_DIR_NAME);
    Ok(RestackWorkspace { repo_path, repository_identity, worktree_root })
}

// Ids beyond the retention window are stale; each caller
// deletes them via git_engine inside its own chokepoint closure.
fn stale_stack_restore_point_ids(
    store: &store::SqlStore,
    stack_id: &str,
    repository_identity: &str,
) -> shared_errors::Result<BTreeSet<String>> {
    let ids = block_on(store.list_stack_operation_ids_for_stack(
        stack_id.to_string(),
        repository_identity.to_string(),
    ))?;
    Ok(ids
        .into_iter()
        .skip(STACK_RESTORE_POINT_RETENTION_PER_STACK)
        .map(|id| id.as_str().to_string())
        .collect())
}

fn prune_stale_restore_points(
    store: &store::SqlStore,
    workspace: &RestackWorkspace,
    stack: &Stack,
) -> shared_errors::Result<()> {
    let stale_restore_points =
        stale_stack_restore_point_ids(store, stack.id.as_str(), &workspace.repository_identity)?;
    if !stale_restore_points.is_empty() {
        git_engine::delete_restore_points(
            &workspace.repo_path,
            &stale_restore_points,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )?;
    }
    Ok(())
}

fn restack_context<'a>(
    workspace: &'a RestackWorkspace,
    store: &store::SqlStore,
    now_unix_ms: i64,
) -> shared_errors::Result<git_engine::StackRestackContext<'a>> {
    Ok(git_engine::StackRestackContext {
        environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
        repo_path: &workspace.repo_path,
        worktree_root: &workspace.worktree_root,
        now_unix_ms,
        synthetic_anchor_max_commits: git_engine::STACK_RESTACK_MAX_REPLAY_COMMITS,
        structural_policy: workspace_runtime::repository_settings::policy(
            store,
            Path::new(&workspace.repository_identity),
        )?,
    })
}

fn load_restack_target(
    services: &StackServices,
    store: &store::SqlStore,
    workspace: &RestackWorkspace,
    operation_id: &str,
    command: &'static str,
) -> shared_errors::Result<(StackOperation, Stack, git_engine::ValidatedStack)> {
    let operation = load_stack_operation(
        services,
        store,
        &workspace.repository_identity,
        operation_id,
        command,
    )?;
    let stack =
        load_operation_stack(services, store, &workspace.repository_identity, &operation, command)?;
    let replayed = operation.steps.iter().map(|step| step.branch_name.clone()).collect();
    let moves_refs =
        command == CONTINUE_STACK_RESTACK_COMMAND || command == SKIP_STACK_RESTACK_COMMAND;
    let verify_in = moves_refs.then_some(workspace.repo_path.as_str());
    let (stack, _) = without_merged_layers(stack, &replayed, verify_in)?;
    let validated = validated_stack(&workspace.repo_path, &stack)?;
    Ok((operation, stack, validated))
}

fn load_stack_operation(
    services: &StackServices,
    store: &store::SqlStore,
    repository_identity: &str,
    operation_id: &str,
    command: &'static str,
) -> shared_errors::Result<StackOperation> {
    let record_id = store::RecordId::parse(operation_id)?;
    let record = block_on(store.find_stack_operation(record_id, repository_identity.to_string()))?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_OPERATION_TABLE,
            detail: format!("{command}: {STACK_OPERATION_NOT_FOUND}: {operation_id}"),
        })?;
    (services.stored_stack_operation_to_dto)(record)
}

fn load_operation_stack(
    services: &StackServices,
    store: &store::SqlStore,
    repository_identity: &str,
    operation: &StackOperation,
    command: &'static str,
) -> shared_errors::Result<Stack> {
    let stack_id = operation.stack_id.as_str().to_string();
    let with_import =
        block_on(store.load_stack_with_import(stack_id.clone(), repository_identity.to_string()))?
            .ok_or_else(|| Error::RecordNotFound {
                table: store::STACK_TABLE,
                detail: format!("{command}: {STACK_NOT_FOUND}: {stack_id}"),
            })?;
    (services.stack_with_import_to_dto)(with_import)
}

fn applied_branches(
    stack: &Stack,
    operation: &StackOperation,
) -> shared_errors::Result<BTreeSet<String>> {
    let mut touched = BTreeSet::new();
    for node in &stack.nodes {
        let applied = operation.steps.iter().rev().find_map(|step| {
            if step.branch_name != node.branch_name || step.state != StackStepState::Applied {
                return None;
            }
            match &step.action {
                StackStepAction::RefUpdate { ref_name, .. } => Some(ref_name),
                _ => None,
            }
        });
        let Some(ref_name) = applied else { continue };
        if ref_name.strip_prefix(LOCAL_BRANCH_REF_PREFIX) != Some(node.branch_name.as_str()) {
            return Err(Error::Validation { reason: RESTACK_STEP_REF_TARGET_MISMATCH.to_string() });
        }
        touched.insert(node.branch_name.clone());
    }
    Ok(touched)
}

// The fork is recomputed from merge_base(parent tip, child tip)
// rather than the step's recorded new_oid, so a completed operation whose
// refs are already published never fails on a stale persistence comparison.
fn recompute_edge_forks(
    stack: &mut Stack,
    touched: &BTreeSet<String>,
    repository: &git_engine::StackRepository,
) -> shared_errors::Result<()> {
    for edge in &mut stack.edges {
        if !touched.contains(&edge.child_branch) {
            continue;
        }
        let parent_tip = repository.branch_tip(&edge.parent_branch)?;
        let child_tip = repository.branch_tip(&edge.child_branch)?;
        edge.fork_oid =
            repository.merge_base(&parent_tip, &child_tip)?.ok_or_else(|| Error::Validation {
                reason: format!(
                    "{RESTACK_EDGE_FORK_MERGE_BASE_MISSING}: {} .. {}",
                    edge.parent_branch, edge.child_branch
                ),
            })?;
    }
    Ok(())
}

fn restacked_stack(
    workspace: &RestackWorkspace,
    stack: &Stack,
    operation: &StackOperation,
) -> shared_errors::Result<Stack> {
    let touched = applied_branches(stack, operation)?;
    let mut restacked = stack.clone();
    let repository = git_engine::StackRepository::open(
        &workspace.repo_path,
        git_engine::STACK_ANCESTRY_MAX_COMMITS,
    )?;
    for node in &mut restacked.nodes {
        if touched.contains(&node.branch_name) {
            node.tip_oid = repository.branch_tip(&node.branch_name)?;
        }
    }
    recompute_edge_forks(&mut restacked, &touched, &repository)?;
    git_engine::validate_stack(&restacked, &repository)?;
    Ok(restacked)
}

fn stored_created_at(
    store: &store::SqlStore,
    workspace: &RestackWorkspace,
    stack: &Stack,
    command: &'static str,
) -> shared_errors::Result<i64> {
    let existing = block_on(
        store.load_stack(stack.id.as_str().to_string(), workspace.repository_identity.clone()),
    )?
    .ok_or_else(|| Error::RecordNotFound {
        table: store::STACK_TABLE,
        detail: format!("{command}: {STACK_NOT_FOUND}: {}", stack.id.as_str()),
    })?;
    Ok(existing.created_at_unix_ms)
}

fn complete_restack(
    services: &StackServices,
    store: &store::SqlStore,
    workspace: &RestackWorkspace,
    stack: &Stack,
    operation_id: &StackOperationId,
    updated_at_unix_ms: i64,
) -> shared_errors::Result<()> {
    let operation = load_stack_operation(
        services,
        store,
        &workspace.repository_identity,
        operation_id.as_str(),
        COMPLETE_STACK_RESTACK_COMMAND,
    )?;
    let restacked = restacked_stack(workspace, stack, &operation)?;
    let created_at =
        stored_created_at(store, workspace, &restacked, COMPLETE_STACK_RESTACK_COMMAND)?;
    let record = (services.stack_to_stored)(&restacked, created_at, updated_at_unix_ms)?;
    block_on(store.complete_stack_restack(store::StackRestackCompletion {
        operation_id: store::RecordId::parse(operation_id.as_str())?,
        repository_identity: workspace.repository_identity.clone(),
        updated_at_unix_ms,
        stack: record,
        import: (services.stack_import_record_for)(&restacked),
    }))?;
    Ok(())
}

type RestackCompletion<'s> = &'s dyn Fn(&StackOperationId, i64) -> shared_errors::Result<()>;

// Completed commits together with the restacked stack, so a
// crash leaves the operation incomplete and recover_completion converges.
struct CompletingRestackJournal<'s> {
    inner: Box<dyn git_engine::StackOperationJournal>,
    complete: RestackCompletion<'s>,
}

impl<'s> CompletingRestackJournal<'s> {
    fn new(
        services: &StackServices,
        store: &Arc<store::SqlStore>,
        workspace: &RestackWorkspace,
        complete: RestackCompletion<'s>,
    ) -> Self {
        let inner =
            (services.new_journal)(Arc::clone(store), workspace.repository_identity.clone());
        Self { inner, complete }
    }
}

impl git_engine::StackOperationJournal for CompletingRestackJournal<'_> {
    fn record_dropped_entities(
        &mut self,
        stack_id: &StackId,
        operation_id: &StackOperationId,
        recorded_at_unix_ms: i64,
        entities: &[git_engine::RestackDroppedEntity],
    ) -> shared_errors::Result<()> {
        self.inner.record_dropped_entities(stack_id, operation_id, recorded_at_unix_ms, entities)
    }

    fn commit_dropped_entities(
        &mut self,
        operation_id: &StackOperationId,
    ) -> shared_errors::Result<()> {
        self.inner.commit_dropped_entities(operation_id)
    }

    fn delete_dropped_entities(
        &mut self,
        operation_id: &StackOperationId,
        branch_name: Option<&str>,
    ) -> shared_errors::Result<()> {
        self.inner.delete_dropped_entities(operation_id, branch_name)
    }

    fn load_resolution(
        &self,
        key: &git_engine::StackResolutionKey,
    ) -> shared_errors::Result<Option<String>> {
        self.inner.load_resolution(key)
    }

    fn record_resolution(
        &mut self,
        key: &git_engine::StackResolutionKey,
        tree: String,
    ) -> shared_errors::Result<()> {
        self.inner.record_resolution(key, tree)
    }

    fn begin(&mut self, operation: &StackOperation) -> shared_errors::Result<()> {
        self.inner.begin(operation)
    }

    fn append_steps(
        &mut self,
        operation_id: &StackOperationId,
        steps: &[StackOperationStep],
        updated_at_unix_ms: i64,
    ) -> shared_errors::Result<()> {
        self.inner.append_steps(operation_id, steps, updated_at_unix_ms)
    }

    fn set_step_state(
        &mut self,
        operation_id: &StackOperationId,
        ordinal: u32,
        state: StackStepState,
        updated_at_unix_ms: i64,
    ) -> shared_errors::Result<()> {
        self.inner.set_step_state(operation_id, ordinal, state, updated_at_unix_ms)
    }

    fn transition(
        &mut self,
        operation_id: &StackOperationId,
        state: &StackOperationState,
        updated_at_unix_ms: i64,
    ) -> shared_errors::Result<()> {
        match state {
            StackOperationState::Completed => (self.complete)(operation_id, updated_at_unix_ms),
            _ => self.inner.transition(operation_id, state, updated_at_unix_ms),
        }
    }
}

fn restored_edges(
    stack: &Stack,
    snapshot: &[store::StackEdgeRecord],
) -> shared_errors::Result<Vec<StackEdge>> {
    let mut edges = Vec::with_capacity(stack.edges.len());
    let mut changed_branches = Vec::new();
    for edge in &stack.edges {
        let recorded = snapshot.iter().find(|recorded| {
            recorded.child_branch == edge.child_branch
                && recorded.parent_branch == edge.parent_branch
                && recorded.primary == edge.primary
        });
        match recorded {
            Some(recorded) => edges.push(StackEdge {
                fork_oid: recorded.fork_oid.as_str().to_string(),
                ..edge.clone()
            }),
            None => changed_branches.push(edge.child_branch.clone()),
        }
    }
    if !changed_branches.is_empty() {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::RestackRestoreStackChanged {
                stack_id: stack.id.as_str().to_string(),
                changed_branches,
            },
        });
    }
    Ok(edges)
}

struct StoredOperationsInFlight<'s> {
    store: &'s store::SqlStore,
    repository_identity: &'s str,
}

impl git_engine::StackOperationsInFlight for StoredOperationsInFlight<'_> {
    fn in_flight_operation(
        &self,
        stack_id: &StackId,
    ) -> shared_errors::Result<Option<StackOperationId>> {
        let found = block_on(self.store.stack_operation_in_flight(
            self.repository_identity.to_string(),
            stack_id.as_str().to_string(),
        ))?;
        Ok(found.map(StackOperationId::new))
    }
}

pub trait StackRestackCancellationSource: Send + Sync {
    fn requested(&self, job_context: &dyn StackJobContext) -> shared_errors::Result<bool>;
}

struct JobCancellationFlag;

impl StackRestackCancellationSource for JobCancellationFlag {
    fn requested(&self, job_context: &dyn StackJobContext) -> shared_errors::Result<bool> {
        job_context.cancellation_requested()
    }
}

pub const NODE_BOUNDARY_CANCELLATION: &dyn StackRestackCancellationSource = &JobCancellationFlag;

struct NodeBoundaryCancellation<'a> {
    job_context: &'a dyn StackJobContext,
    source: &'static dyn StackRestackCancellationSource,
}

impl git_engine::StackRestackCancellation for NodeBoundaryCancellation<'_> {
    fn cancellation_requested(&self) -> shared_errors::Result<bool> {
        self.source.requested(self.job_context)
    }
}

fn restack_cancelled(error: &Error) -> bool {
    matches!(error, Error::Stack { reason: shared_errors::StackRejection::RestackCancelled { .. } })
}

fn check_not_cancelled(
    job_context: &dyn StackJobContext,
    job: &JobId,
) -> shared_errors::Result<()> {
    if job_context.cancellation_requested()? {
        return Err(Error::JobCancelled {
            query_key: job.query_key.clone(),
            sequence: job.sequence,
            reason: STACK_MUTATION_CANCELLED.to_string(),
            cause: shared_errors::JobCancellationCause::Other,
        });
    }
    Ok(())
}

fn verify_stack_repository_identity(
    stack: &Stack,
    repository_identity: &str,
    command: &'static str,
) -> shared_errors::Result<()> {
    if stack.repository_identity != repository_identity {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::RepositoryIdentityMismatch {
                command: command.to_string(),
                expected: repository_identity.to_string(),
                actual: stack.repository_identity.clone(),
            },
        });
    }
    Ok(())
}

fn stacks_for_membership_check(
    services: &StackServices,
    store: &store::SqlStore,
    repository_identity: &str,
    excluding_id: &str,
) -> shared_errors::Result<Vec<Stack>> {
    Ok(stacks_for_repository(services, store, repository_identity)?
        .into_iter()
        .filter(|stack| stack.id.as_str() != excluding_id)
        .collect())
}

pub(crate) fn stacks_for_repository(
    services: &StackServices,
    store: &store::SqlStore,
    repository_identity: &str,
) -> shared_errors::Result<Vec<Stack>> {
    let records = block_on(store.list_stacks_for_repository(repository_identity.to_string()))?;
    let mut stacks = Vec::with_capacity(records.len());
    for record in records {
        let with_import = if matches!(record.provenance, store::StackProvenanceRecord::Imported) {
            let stack_id = record.id.clone();
            block_on(
                store.load_stack_with_import(stack_id.clone(), repository_identity.to_string()),
            )?
            .ok_or_else(|| Error::RecordNotFound {
                table: store::STACK_TABLE,
                detail: format!("{STACK_RECORD_VANISHED}: {stack_id}"),
            })?
        } else {
            store::StackWithImport { stack: record, import: None }
        };
        stacks.push((services.stack_with_import_to_dto)(with_import)?);
    }
    Ok(stacks)
}

fn merged_bottom_layer<'a>(stack: &'a Stack, kept: &BTreeSet<String>) -> Option<&'a StackNode> {
    stack.nodes.iter().find(|node| {
        let mut edges =
            stack.edges.iter().filter(|edge| edge.child_branch == node.branch_name).peekable();
        !kept.contains(&node.branch_name)
            && node.provider_binding.as_ref().is_some_and(|binding| {
                binding.state == ProviderRequestState::Merged
                    && binding.target_branch == stack.trunk_branch
            })
            && edges.peek().is_some()
            && edges.all(|edge| edge.parent_branch == stack.trunk_branch)
    })
}

fn require_tip_at_merged_head(
    repo_path: &str,
    node: &StackNode,
    merged_head_oid: &str,
) -> shared_errors::Result<()> {
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    let detector = git_engine::StackMergeDetector::open(
        repo_path,
        git_engine::STACK_MERGE_DETECTION_MAX_COMMITS,
    )?;
    let branch_tip = match repository.branch_tip(&node.branch_name) {
        Ok(tip) => tip,
        Err(Error::GitRefNotFound { .. }) => node.tip_oid.clone(),
        Err(error) => return Err(error),
    };
    if branch_tip != merged_head_oid {
        let count =
            match detector.bounded_commits_between(&branch_tip, &[merged_head_oid.to_owned()])? {
                git_engine::BoundedCommitWalk::Complete { commits } => commits.len(),
                git_engine::BoundedCommitWalk::BoundExceeded { max_commits } => max_commits,
            };
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::RestackMergedLayerChanged {
                branch_name: node.branch_name.clone(),
                count,
            },
        });
    }
    Ok(())
}

fn require_merged_layer_may_leave(
    repo_path: &str,
    stack: &Stack,
    node: &StackNode,
    merged_head_oid: &str,
) -> shared_errors::Result<()> {
    require_tip_at_merged_head(repo_path, node, merged_head_oid)?;
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    let detector = git_engine::StackMergeDetector::open(
        repo_path,
        git_engine::STACK_MERGE_DETECTION_MAX_COMMITS,
    )?;
    let trunk_tip = repository.branch_tip(&stack.trunk_branch)?;
    let held = match stack
        .edges
        .iter()
        .find(|edge| edge.primary && edge.child_branch == node.branch_name)
    {
        Some(edge) => {
            git_engine::CommitAncestry::is_ancestor(&repository, &edge.fork_oid, merged_head_oid)?
                && matches!(
                    detector.upstream_content_containment(
                        merged_head_oid,
                        &edge.fork_oid,
                        &trunk_tip,
                    )?,
                    git_engine::UpstreamContentContainment::Contained { .. }
                        | git_engine::UpstreamContentContainment::NoContribution
                )
        }
        None => false,
    };
    if !held {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::RestackTrunkBehind {
                branch_name: node.branch_name.clone(),
                trunk_branch: stack.trunk_branch.clone(),
            },
        });
    }
    Ok(())
}

fn without_layer(stack: &mut Stack, merged: &str) {
    stack.nodes.retain(|node| node.branch_name != merged);
    stack.edges.retain(|edge| edge.child_branch != merged);
    for edge in stack.edges.iter_mut().filter(|edge| edge.parent_branch == merged) {
        edge.parent_branch.clone_from(&stack.trunk_branch);
    }
    let on_trunk: BTreeSet<String> = stack
        .edges
        .iter()
        .filter(|edge| edge.primary && edge.parent_branch == stack.trunk_branch)
        .map(|edge| edge.child_branch.clone())
        .collect();
    stack.edges.retain(|edge| {
        edge.primary
            || edge.parent_branch != stack.trunk_branch
            || !on_trunk.contains(&edge.child_branch)
    });
    stack.frozen_branches.retain(|branch| branch != merged);
    stack
        .native_chain_overrides
        .retain(|chosen| chosen.fork_branch != merged && chosen.native_child_branch != merged);
}

fn without_merged_layers(
    mut stack: Stack,
    kept: &BTreeSet<String>,
    verify_in: Option<&str>,
) -> shared_errors::Result<(Stack, Vec<String>)> {
    let mut leaving = Vec::new();
    while let Some(node) = merged_bottom_layer(&stack, kept) {
        if let (Some(repo_path), Some(binding)) = (verify_in, &node.provider_binding) {
            require_merged_layer_may_leave(repo_path, &stack, node, &binding.last_seen_head_oid)?;
        }
        let merged = node.branch_name.clone();
        without_layer(&mut stack, &merged);
        leaving.push(merged);
    }
    Ok((stack, leaving))
}

pub fn mark_stack_layer_merged_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    (repo_path, identity_path): (String, PathBuf),
    (stack_id, branch_name): (String, String),
    canonical: PathBuf,
    job_context: &dyn StackJobContext,
) -> shared_errors::Result<Stack> {
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    let existing = block_on(store.load_stack_with_import(stack_id.clone(), repository_identity))?
        .ok_or_else(|| Error::RecordNotFound {
        table: store::STACK_TABLE,
        detail: format!("{UPDATE_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
    })?;
    let mut stack = (services.stack_with_import_to_dto)(existing)?;
    let node = stack.nodes.iter().find(|node| node.branch_name == branch_name).filter(|_| {
        stack
            .edges
            .iter()
            .filter(|edge| edge.child_branch == branch_name)
            .all(|edge| edge.parent_branch == stack.trunk_branch)
    });
    let merged_head = node.and_then(|node| {
        node.provider_binding
            .as_ref()
            .filter(|binding| binding.state == ProviderRequestState::Merged)
            .map(|binding| (node, binding.last_seen_head_oid.clone()))
    });
    let Some((node, merged_head)) = merged_head else {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::LayerNotMergedAtBottom { branch_name },
        });
    };
    require_tip_at_merged_head(&repo_path, node, &merged_head)?;
    crate::stack_land::require_layer_merged_impl(
        &store,
        provider,
        &repo_path,
        &stack,
        &branch_name,
    )?;
    without_layer(&mut stack, &branch_name);
    update_stack_impl(services, store, repo_path, stack, canonical, job_context)
}

fn leaving_the_restack(
    stack: Stack,
    root_branch: Option<&str>,
    repo_path: &str,
) -> shared_errors::Result<(Stack, Vec<String>)> {
    match root_branch {
        Some(_) => Ok((stack, Vec::new())),
        None => without_merged_layers(stack, &BTreeSet::new(), Some(repo_path)),
    }
}

pub fn preview_stack_restack_impl(
    repo_path: String,
    stack: Stack,
    identity_path: PathBuf,
    data_dir: &Path,
) -> shared_errors::Result<StackPreview> {
    preview_stack_subtree_restack_impl(repo_path, stack, identity_path, data_dir, None)
}

pub fn preview_stack_subtree_restack_impl(
    repo_path: String,
    stack: Stack,
    identity_path: PathBuf,
    data_dir: &Path,
    root_branch: Option<String>,
) -> shared_errors::Result<StackPreview> {
    let target = repo_path.clone();
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    verify_stack_repository_identity(&stack, &repository_identity, PREVIEW_STACK_RESTACK_COMMAND)?;
    let (stack, leaving) = leaving_the_restack(stack, root_branch.as_deref(), &target)?;
    let validated = validated_stack(&target, &stack)?;
    let mut preview = git_engine::preview_subtree_restack(
        &target,
        &validated,
        git_engine::STACK_RESTACK_MAX_REPLAY_COMMITS,
        root_branch.as_deref(),
        workspace_runtime::repository_settings::policy_at(data_dir, &target)?,
    )?;
    preview.leaving_branches = leaving;
    Ok(preview)
}

pub fn apply_stack_restack_impl(
    scope: StackExecutionScope<'_>,
    stack: Stack,
    mut preview: StackPreview,
    job: JobId,
    cancellation: &'static dyn StackRestackCancellationSource,
    job_context: &dyn StackJobContext,
) -> shared_errors::Result<StackOperation> {
    let StackExecutionScope { services, store, canonical } = scope;
    check_not_cancelled(job_context, &job)?;
    let workspace = restack_workspace(&canonical)?;
    verify_stack_repository_identity(
        &stack,
        &workspace.repository_identity,
        APPLY_STACK_RESTACK_COMMAND,
    )?;
    let recorded = stack.clone();
    let (stack, leaving) =
        leaving_the_restack(stack, preview.root_branch.as_deref(), &workspace.repo_path)?;
    if leaving != std::mem::take(&mut preview.leaving_branches) {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::RestackPreviewStale {
                stack_id: stack.id.as_str().to_owned(),
            },
        });
    }
    let validated = validated_stack(&workspace.repo_path, &stack)?;
    let mut siblings = stacks_for_membership_check(
        services,
        &store,
        &workspace.repository_identity,
        stack.id.as_str(),
    )?;
    siblings.push(stack.clone());
    git_engine::validate_stack_membership(&siblings)?;
    let operation_id = generate_stack_operation_id()?;
    let timestamp = now_unix_ms()?;
    let created_at = match block_on(
        store.load_stack(stack.id.as_str().to_string(), workspace.repository_identity.clone()),
    )? {
        Some(existing) => existing.created_at_unix_ms,
        None => timestamp,
    };
    let record = (services.stack_to_stored)(&recorded, created_at, timestamp)?;
    match (services.stack_import_record_for)(&recorded) {
        Some(import) => block_on(store.import_stack(record, import))?,
        None => block_on(store.write_stack(record))?,
    }
    check_not_cancelled(job_context, &job)?;
    let context = restack_context(&workspace, &store, timestamp)?;
    let complete = |operation_id: &StackOperationId, updated_at_unix_ms: i64| {
        complete_restack(services, &store, &workspace, &stack, operation_id, updated_at_unix_ms)
    };
    let mut journal = CompletingRestackJournal::new(services, &store, &workspace, &complete);
    let boundary = NodeBoundaryCancellation { job_context, source: cancellation };
    let result = git_engine::apply_restack_with_drops(
        context,
        &operation_id,
        &validated,
        &preview,
        &boundary,
        &mut journal,
    );
    match result.operation {
        Err(error) if restack_cancelled(&error) => {
            job_context.complete_safe_point_cancellation()?;
            Err(error)
        }
        Ok(operation) => {
            prune_stale_restore_points(&store, &workspace, &stack)?;
            Ok(operation)
        }
        Err(error) => Err(error),
    }
}

macro_rules! resume_stack_restack_commands {
    ($($name:ident => $command:ident, $resume:ident;)+) => {
        $(pub fn $name(
            scope: StackExecutionScope<'_>,
            operation_id: String,
            branch_name: String,
            job: JobId,
            job_context: &dyn StackJobContext,
        ) -> shared_errors::Result<StackOperation> {
            let StackExecutionScope { services, store, canonical } = scope;
            check_not_cancelled(job_context, &job)?;
            let workspace = restack_workspace(&canonical)?;
            let (operation, stack, validated) = load_restack_target(
                services,
                &store,
                &workspace,
                &operation_id,
                $command,
            )?;
            check_not_cancelled(job_context, &job)?;
            let context = restack_context(&workspace, &store, now_unix_ms()?)?;
            let complete = |operation_id: &StackOperationId, updated_at_unix_ms: i64| {
                complete_restack(services, &store, &workspace, &stack, operation_id, updated_at_unix_ms)
            };
            let mut journal = CompletingRestackJournal::new(services, &store, &workspace, &complete);
            let result = git_engine::$resume(
                context,
                &validated,
                &operation,
                &branch_name,
                &mut journal,
            );
            let outcome = result.operation?;
            prune_stale_restore_points(&store, &workspace, &stack)?;
            Ok(outcome)
        })+
    };
}

resume_stack_restack_commands! {
    continue_stack_restack_impl => CONTINUE_STACK_RESTACK_COMMAND, continue_restack_with_drops;
    skip_stack_restack_node_impl => SKIP_STACK_RESTACK_COMMAND, skip_restack_node_with_drops;
}

pub fn abort_stack_restack_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    _repo_path: String,
    operation_id: String,
    job: JobId,
    canonical: PathBuf,
    job_context: &dyn StackJobContext,
) -> shared_errors::Result<StackOperation> {
    check_not_cancelled(job_context, &job)?;
    let workspace = restack_workspace(&canonical)?;
    let (operation, stack, validated) = load_restack_target(
        services,
        &store,
        &workspace,
        &operation_id,
        ABORT_STACK_RESTACK_COMMAND,
    )?;
    let context = restack_context(&workspace, &store, now_unix_ms()?)?;
    let complete = |operation_id: &StackOperationId, updated_at_unix_ms: i64| {
        complete_restack(services, &store, &workspace, &stack, operation_id, updated_at_unix_ms)
    };
    let mut journal = CompletingRestackJournal::new(services, &store, &workspace, &complete);
    git_engine::abort_restack(context, &validated, &operation, &mut journal)
}

pub fn list_stack_restore_points_impl(
    services: &StackServices,
    store: &store::SqlStore,
    repo_path: &str,
) -> shared_errors::Result<Vec<StackRestorePoint>> {
    let refs = git_engine::list_stack_restore_point_refs(repo_path)?;
    classify_stack_restore_points(services, store, repo_path, refs)
}

pub fn list_stack_restore_points_for_stack_impl(
    services: &StackServices,
    store: &store::SqlStore,
    repo_path: &str,
    stack_id: &str,
) -> shared_errors::Result<Vec<StackRestorePoint>> {
    let identity = git_engine::repository_identity(repo_path)?;
    let repository_identity = path_to_utf8_owned(&identity)?;
    let operation_ids = block_on(
        store.list_stack_operation_ids_for_stack(stack_id.to_string(), repository_identity.clone()),
    )?;
    let operation_ids: Vec<_> =
        operation_ids.iter().map(|operation_id| operation_id.as_str().to_string()).collect();
    let refs = git_engine::list_stack_restore_point_refs_for_operations(repo_path, &operation_ids)?;
    classify_stack_restore_points(services, store, repo_path, refs)
}

fn classify_stack_restore_points(
    services: &StackServices,
    store: &store::SqlStore,
    repo_path: &str,
    refs: Vec<git_engine::StackRestorePointRefs>,
) -> shared_errors::Result<Vec<StackRestorePoint>> {
    let identity = git_engine::repository_identity(repo_path)?;
    let repository_identity = path_to_utf8_owned(&identity)?;
    let mut points = Vec::with_capacity(refs.len());
    for point in refs {
        let classified = if point.invalid_ref {
            ClassifiedRestorePoint::refused(StackRestorePointRefusal::InvalidRef)
        } else {
            match store::RecordId::parse(&point.operation_id) {
                Ok(record_id) => classify_stored_restore_point(
                    services,
                    store,
                    repo_path,
                    &repository_identity,
                    record_id,
                    &point,
                )?,
                Err(Error::Validation { .. }) => {
                    ClassifiedRestorePoint::refused(StackRestorePointRefusal::InvalidRef)
                }
                Err(error) => return Err(error),
            }
        };
        points.push(StackRestorePoint {
            operation_id: StackOperationId::new(point.operation_id),
            stack_id: classified.stack_id,
            branches: point.branches,
            written_at_unix_ms: classified.written_at_unix_ms,
            status: classified.status,
        });
    }
    Ok(points)
}

struct ClassifiedRestorePoint {
    stack_id: Option<StackId>,
    written_at_unix_ms: Option<i64>,
    status: StackRestorePointStatus,
}

impl ClassifiedRestorePoint {
    fn refused(reason: StackRestorePointRefusal) -> Self {
        Self {
            stack_id: None,
            written_at_unix_ms: None,
            status: StackRestorePointStatus::Refused { reason },
        }
    }
}

fn classify_stored_restore_point(
    services: &StackServices,
    store: &store::SqlStore,
    repo_path: &str,
    repository_identity: &str,
    record_id: store::RecordId,
    point: &git_engine::StackRestorePointRefs,
) -> shared_errors::Result<ClassifiedRestorePoint> {
    let Some(record) =
        block_on(store.find_stack_operation(record_id.clone(), repository_identity.to_string()))?
    else {
        return Ok(ClassifiedRestorePoint::refused(StackRestorePointRefusal::OperationUnavailable));
    };
    let written_at_unix_ms = Some(record.updated_at_unix_ms);
    let operation = (services.stored_stack_operation_to_dto)(record)?;
    let stored_stack = block_on(store.load_stack_with_import(
        operation.stack_id.as_str().to_string(),
        repository_identity.to_string(),
    ))?;
    let status = match stored_stack {
        Some(stored_stack) => {
            let stack = (services.stack_with_import_to_dto)(stored_stack)?;
            match validated_stack(repo_path, &stack) {
                Ok(validated) => {
                    let inspected = git_engine::inspect_stack_restore_point(
                        repo_path,
                        point,
                        &operation,
                        &validated,
                        &StoredOperationsInFlight { store, repository_identity },
                    )?;
                    match inspected {
                        StackRestorePointStatus::Restorable => restore_point_edge_snapshot_status(
                            store,
                            repository_identity,
                            record_id,
                            &stack,
                        )?,
                        refused => refused,
                    }
                }
                Err(error) => stack_restore_validation_refusal(error)?,
            }
        }
        None => {
            StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::StackUnavailable }
        }
    };
    Ok(ClassifiedRestorePoint { stack_id: Some(operation.stack_id), written_at_unix_ms, status })
}

// Listing must refuse exactly what restore refuses, so a
// point the git-side inspection calls Restorable still checks the edge
// snapshot restore itself consults before it is shown as restorable.
fn restore_point_edge_snapshot_status(
    store: &store::SqlStore,
    repository_identity: &str,
    record_id: store::RecordId,
    stack: &Stack,
) -> shared_errors::Result<StackRestorePointStatus> {
    let snapshot = block_on(
        store.load_stack_operation_restore_edges(record_id, repository_identity.to_string()),
    )?;
    match restored_edges(stack, &snapshot) {
        Ok(_) => Ok(StackRestorePointStatus::Restorable),
        Err(error) => stack_restore_validation_refusal(error),
    }
}

pub fn stack_restore_validation_refusal(
    error: Error,
) -> shared_errors::Result<StackRestorePointStatus> {
    match error {
        Error::Stack { .. } => {
            Ok(StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::StackChanged })
        }
        other => Err(other),
    }
}

pub fn restore_stack_backup_impl(
    scope: StackExecutionScope<'_>,
    operation_id: String,
    job: JobId,
    job_context: &dyn StackJobContext,
    expected_revision: Option<i64>,
) -> shared_errors::Result<StackBackupRestore> {
    let StackExecutionScope { services, store, canonical } = scope;
    check_not_cancelled(job_context, &job)?;
    let workspace = restack_workspace(&canonical)?;
    let operation = load_stack_operation(
        services,
        &store,
        &workspace.repository_identity,
        &operation_id,
        RESTORE_STACK_BACKUP_COMMAND,
    )?;
    let stack = load_operation_stack(
        services,
        &store,
        &workspace.repository_identity,
        &operation,
        RESTORE_STACK_BACKUP_COMMAND,
    )?;
    if let Some(expected_revision) = expected_revision {
        require_recovery_revision(
            &store,
            &workspace.repository_identity,
            stack.id.as_str(),
            expected_revision,
        )?;
    }
    let validated = validated_stack(&workspace.repo_path, &stack)?;
    let in_flight = StoredOperationsInFlight {
        store: store.as_ref(),
        repository_identity: &workspace.repository_identity,
    };
    git_engine::require_consumable_restore_point(&validated, &operation, &in_flight)?;
    let snapshot = block_on(store.load_stack_operation_restore_edges(
        store::RecordId::parse(operation.id.as_str())?,
        workspace.repository_identity.clone(),
    ))?;
    let mut restored = stack.clone();
    restored.edges = restored_edges(&stack, &snapshot)?;
    let restore = git_engine::restore_stack_backup(
        &workspace.repo_path,
        &validated,
        &operation,
        &in_flight,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )?;
    for entry in &restore.restored_refs {
        let node = restored
            .nodes
            .iter_mut()
            .find(|node| node.branch_name == entry.branch_name)
            .ok_or_else(|| Error::Stack {
                reason: shared_errors::StackRejection::RestackRestoreStackChanged {
                    stack_id: stack.id.as_str().to_string(),
                    changed_branches: vec![entry.branch_name.clone()],
                },
            })?;
        node.tip_oid = entry.restored_oid.clone();
    }
    validated_stack(&workspace.repo_path, &restored)?;
    let created_at =
        stored_created_at(&store, &workspace, &restored, RESTORE_STACK_BACKUP_COMMAND)?;
    let record = (services.stack_to_stored)(&restored, created_at, now_unix_ms()?)?;
    let import = (services.stack_import_record_for)(&restored);
    match expected_revision {
        Some(revision) => block_on(store.write_stack_at_revision(record, import, revision))?,
        None => match import {
            Some(import) => block_on(store.import_stack(record, import))?,
            None => block_on(store.write_stack(record))?,
        },
    }
    Ok(restore)
}

// The confirmed way out of a partly applied restore; it moves no
// ref and only discards a linked worktree's stale tree.
pub fn refresh_stack_restore_checkouts_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    _repo_path: String,
    operation_id: String,
    job: JobId,
    canonical: PathBuf,
    job_context: &dyn StackJobContext,
) -> shared_errors::Result<StackCheckoutRefresh> {
    check_not_cancelled(job_context, &job)?;
    let workspace = restack_workspace(&canonical)?;
    let (operation, _stack, validated) = load_restack_target(
        services,
        &store,
        &workspace,
        &operation_id,
        REFRESH_STACK_RESTORE_CHECKOUTS_COMMAND,
    )?;
    let in_flight = StoredOperationsInFlight {
        store: store.as_ref(),
        repository_identity: &workspace.repository_identity,
    };
    git_engine::refresh_stack_restore_checkouts(
        &workspace.repo_path,
        &validated,
        &operation,
        &in_flight,
    )
}

pub fn create_stack_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    stack: Stack,
    canonical: PathBuf,
) -> shared_errors::Result<Stack> {
    let workspace = restack_workspace(&canonical)?;
    let repository_identity = workspace.repository_identity;
    verify_stack_repository_identity(&stack, &repository_identity, CREATE_STACK_COMMAND)?;
    validated_stack(&workspace.repo_path, &stack)?;
    let stack_id = stack.id.as_str().to_string();
    let existing = block_on(store.load_stack(stack_id.clone(), repository_identity.clone()))?;
    if existing.is_some() {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::StackAlreadyExists {
                command: CREATE_STACK_COMMAND.to_string(),
                stack_id,
            },
        });
    }
    let mut siblings =
        stacks_for_membership_check(services, &store, &repository_identity, &stack_id)?;
    siblings.push(stack.clone());
    git_engine::validate_stack_membership(&siblings)?;
    let timestamp = now_unix_ms()?;
    let record = (services.stack_to_stored)(&stack, timestamp, timestamp)?;
    if !block_on(store.create_stack(record, (services.stack_import_record_for)(&stack)))? {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::StackAlreadyExists {
                command: CREATE_STACK_COMMAND.to_string(),
                stack_id,
            },
        });
    }
    Ok(stack)
}

pub fn preview_stack_import_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    repo_path: String,
    tool: ForeignStackTool,
    identity_path: PathBuf,
) -> shared_errors::Result<Option<StackImportPreview>> {
    let target = repo_path.clone();
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    if git_engine::detect_foreign_stack(&target, tool)?.is_none() {
        return Ok(None);
    }
    let existing_stacks = stacks_for_repository(services, &store, &repository_identity)?;
    let request = git_engine::ForeignStackImportRequest {
        repo_path: &target,
        tool,
        repository_identity: &repository_identity,
    };
    git_engine::preview_foreign_stack_import(&request, &existing_stacks, now_unix_ms()?).map(Some)
}

pub fn confirm_stack_import_impl(
    scope: StackExecutionScope<'_>,
    tool: ForeignStackTool,
    preview: StackImportPreview,
    choices: Vec<StackMembershipChoice>,
    provider_observations: ImportProviderObservations,
    previewed_revision: Option<i64>,
) -> shared_errors::Result<StackImportOutcome> {
    let StackExecutionScope { services, store, canonical } = scope;
    let workspace = restack_workspace(&canonical)?;
    let expected_revision = match previewed_revision {
        Some(revision) => revision,
        None => block_on(store.stack_revision(workspace.repository_identity.clone()))?,
    };
    let existing_stacks = stacks_for_repository(services, &store, &workspace.repository_identity)?;
    let request = git_engine::ForeignStackImportRequest {
        repo_path: &workspace.repo_path,
        tool,
        repository_identity: &workspace.repository_identity,
    };
    let imported_at = now_unix_ms()?;
    let mut plan = git_engine::confirm_foreign_stack_import(
        &request,
        &existing_stacks,
        &preview,
        &choices,
        imported_at,
    )?;
    let binding_issues =
        bind_import_hints(&mut plan, &preview.binding_hints, &provider_observations.observations);
    let verification_issues = binding_issues
        .into_iter()
        .map(|issue| {
            if issue.reason == shared_types::StackImportVerificationReason::NoMatchingRequest {
                match provider_observations
                    .issues
                    .iter()
                    .find(|provider_issue| provider_issue.hint == issue.hint)
                {
                    Some(provider_issue) => provider_issue.clone(),
                    None => issue,
                }
            } else {
                issue
            }
        })
        .collect::<Vec<_>>();
    for stack in &plan.imported_stacks {
        validated_stack(&workspace.repo_path, stack)?;
    }
    let application = stack_import_application(
        services,
        &store,
        &workspace.repository_identity,
        &plan,
        imported_at,
        expected_revision,
    )?;
    block_on(store.apply_stack_import(application))?;
    Ok(StackImportOutcome {
        record: plan.record,
        imported_stacks: plan.imported_stacks,
        rewritten_stacks: plan.rewritten_existing_stacks,
        removed_stack_ids: plan.emptied_existing_stack_ids,
        verification_issues,
    })
}

pub fn update_stack_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    repo_path: String,
    stack: Stack,
    canonical: PathBuf,
    _job_context: &dyn StackJobContext,
) -> shared_errors::Result<Stack> {
    let target = repo_path.clone();
    let repository_identity = restack_workspace(&canonical)?.repository_identity;
    verify_stack_repository_identity(&stack, &repository_identity, UPDATE_STACK_COMMAND)?;
    validated_stack(&target, &stack)?;
    let stack_id = stack.id.as_str().to_string();
    let existing =
        block_on(store.load_stack_with_import(stack_id.clone(), repository_identity.clone()))?
            .ok_or_else(|| Error::RecordNotFound {
                table: store::STACK_TABLE,
                detail: format!("{UPDATE_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
            })?;
    let created_at = existing.stack.created_at_unix_ms;
    let recorded = (services.stack_with_import_to_dto)(existing)?;
    let repository =
        git_engine::StackRepository::open(&target, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    for node in &stack.nodes {
        let Some(previous) = recorded.nodes.iter().find(|old| old.branch_name == node.branch_name)
        else {
            continue;
        };
        if previous.tip_oid == node.tip_oid {
            continue;
        }
        if repository.branch_tip(&node.branch_name)? != node.tip_oid {
            return Err(Error::Validation { reason: STACK_TIP_MOVED_AGAIN.to_string() });
        }
        if !git_engine::CommitAncestry::is_ancestor(&repository, &previous.tip_oid, &node.tip_oid)?
        {
            return Err(Error::Validation { reason: STACK_TIP_REWRITTEN.to_string() });
        }
    }
    let mut siblings =
        stacks_for_membership_check(services, &store, &repository_identity, &stack_id)?;
    siblings.push(stack.clone());
    git_engine::validate_stack_membership(&siblings)?;
    let updated_at = now_unix_ms()?;
    let record = (services.stack_to_stored)(&stack, created_at, updated_at)?;
    match (services.stack_import_record_for)(&stack) {
        Some(import) => block_on(store.import_stack(record, import))?,
        None => block_on(store.write_stack(record))?,
    }
    let stored = block_on(store.load_stack_with_import(stack_id.clone(), repository_identity))?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_TABLE,
            detail: format!("{UPDATE_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
        })?;
    (services.stack_with_import_to_dto)(stored)
}

pub fn rename_stack_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    stack: Stack,
    display_name: String,
    canonical: PathBuf,
) -> shared_errors::Result<Stack> {
    let repository_identity = restack_workspace(&canonical)?.repository_identity;
    verify_stack_repository_identity(&stack, &repository_identity, RENAME_STACK_COMMAND)?;
    let stored = block_on(store.rename_stack(
        stack.id.as_str().to_owned(),
        repository_identity,
        stack.display_name,
        display_name,
        now_unix_ms()?,
    ))?;
    (services.stack_with_import_to_dto)(stored)
}

pub fn delete_stack_impl(
    store: Arc<store::SqlStore>,
    stack_id: String,
    canonical: PathBuf,
) -> shared_errors::Result<()> {
    let workspace = restack_workspace(&canonical)?;
    if block_on(
        store.stack_operation_in_flight(workspace.repository_identity.clone(), stack_id.clone()),
    )?
    .is_some()
    {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::IncompleteOperationsBlockDelete { stack_id },
        });
    }
    // stack_operation rows are never FK'd to stack (they
    // survive deletion for audit/history), so git refs under this
    // stack's restore scopes need explicit, separate cleanup here.
    let operation_ids: BTreeSet<String> = block_on(store.list_stack_operation_ids_for_stack(
        stack_id.clone(),
        workspace.repository_identity.clone(),
    ))?
    .into_iter()
    .map(|id| id.as_str().to_string())
    .collect();
    if !operation_ids.is_empty() {
        git_engine::delete_restore_points(
            &workspace.repo_path,
            &operation_ids,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )?;
    }
    let deleted = block_on(store.delete_stack(stack_id.clone(), workspace.repository_identity))?;
    if !deleted {
        return Err(Error::RecordNotFound {
            table: store::STACK_TABLE,
            detail: format!("{DELETE_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
        });
    }
    Ok(())
}

pub fn reconcile_stack_impl(
    repo_path: String,
    stack: Stack,
    identity_path: PathBuf,
) -> shared_errors::Result<Vec<StackReconciliation>> {
    let target = repo_path.clone();
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    verify_stack_repository_identity(&stack, &repository_identity, RECONCILE_STACK_COMMAND)?;
    let repository =
        git_engine::StackRepository::open(&target, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    let validated = git_engine::validate_stack(&stack, &repository)?;
    repository.reconcile(&validated)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptedRewrite {
    pub branch_name: String,
    pub confirmed_tip: Option<String>,
}

fn keep_recorded_forks(
    stack: &mut Stack,
    recorded: &[StackEdge],
    repository: &git_engine::StackRepository,
) -> shared_errors::Result<()> {
    for (edge, previous) in stack.edges.iter_mut().zip(recorded) {
        if edge.fork_oid == previous.fork_oid {
            continue;
        }
        let child_tip = repository.branch_tip(&edge.child_branch)?;
        if git_engine::CommitAncestry::is_ancestor(repository, &previous.fork_oid, &child_tip)?
            && git_engine::CommitAncestry::is_ancestor(
                repository,
                &edge.fork_oid,
                &previous.fork_oid,
            )?
        {
            edge.fork_oid.clone_from(&previous.fork_oid);
        }
    }
    Ok(())
}

pub fn sync_stack_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    repo_path: String,
    mut stack: Stack,
    adopted_rewrites: &[AdoptedRewrite],
    canonical: PathBuf,
) -> shared_errors::Result<Stack> {
    let repository_identity = restack_workspace(&canonical)?.repository_identity;
    verify_stack_repository_identity(&stack, &repository_identity, UPDATE_STACK_COMMAND)?;
    if let Some(unknown) = adopted_rewrites
        .iter()
        .map(|rewrite| &rewrite.branch_name)
        .find(|branch| !stack.nodes.iter().any(|node| &node.branch_name == *branch))
    {
        return Err(Error::Validation {
            reason: format!("{ADOPT_BRANCH_NOT_IN_STACK}: {unknown}"),
        });
    }
    let stack_id = stack.id.as_str().to_string();
    let expected =
        block_on(store.load_stack_with_import(stack_id.clone(), repository_identity.clone()))?
            .ok_or_else(|| Error::RecordNotFound {
                table: store::STACK_TABLE,
                detail: format!("{UPDATE_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
            })?;
    if (services.stack_with_import_to_dto)(expected.clone())? != stack {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::StackSyncStale { stack_id },
        });
    }
    let repository =
        git_engine::StackRepository::open(&repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    git_engine::validate_stack(&stack, &repository)?;
    for node in &mut stack.nodes {
        let current_tip_oid = match repository.branch_tip(&node.branch_name) {
            Ok(tip) => tip,
            Err(Error::GitRefNotFound { .. }) => {
                return Err(Error::Stack {
                    reason: shared_errors::StackRejection::BranchTipMissing {
                        branch_name: node.branch_name.clone(),
                    },
                });
            }
            Err(error) => return Err(error),
        };
        let rewrite =
            adopted_rewrites.iter().find(|rewrite| rewrite.branch_name == node.branch_name);
        if rewrite
            .and_then(|rewrite| rewrite.confirmed_tip.as_ref())
            .is_some_and(|confirmed| confirmed != &current_tip_oid)
        {
            return Err(Error::Validation { reason: STACK_TIP_MOVED_AGAIN.to_string() });
        }
        if rewrite.is_none()
            && !git_engine::CommitAncestry::is_ancestor(
                &repository,
                &node.tip_oid,
                &current_tip_oid,
            )?
        {
            return Err(Error::Stack {
                reason: shared_errors::StackRejection::ExpectedTipMismatch {
                    branch_name: node.branch_name.clone(),
                    expected_oid: node.tip_oid.clone(),
                    observed_oid: current_tip_oid,
                },
            });
        }
        node.tip_oid = current_tip_oid;
    }
    let adopted: BTreeSet<String> =
        adopted_rewrites.iter().map(|rewrite| rewrite.branch_name.clone()).collect();
    let recorded_edges = stack.edges.clone();
    recompute_edge_forks(&mut stack, &adopted, &repository)?;
    keep_recorded_forks(&mut stack, &recorded_edges, &repository)?;
    git_engine::validate_stack(&stack, &repository)?;
    validated_stack(&repo_path, &stack)?;
    let mut siblings =
        stacks_for_membership_check(services, &store, &repository_identity, &stack_id)?;
    siblings.push(stack.clone());
    git_engine::validate_stack_membership(&siblings)?;
    let record =
        (services.stack_to_stored)(&stack, expected.stack.created_at_unix_ms, now_unix_ms()?)?;
    match block_on(store.replace_stack_if_unchanged(expected, record)) {
        Err(Error::Stack {
            reason: shared_errors::StackRejection::StackSubmissionPreviewStale { .. },
        }) => {
            Err(Error::Stack { reason: shared_errors::StackRejection::StackSyncStale { stack_id } })
        }
        Err(error) => Err(error),
        Ok(()) => Ok(stack),
    }
}

pub fn get_stack_provider_projection_impl(
    repo_path: String,
    stack: Stack,
    identity_path: PathBuf,
) -> shared_errors::Result<StackProviderProjection> {
    let target = repo_path.clone();
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    verify_stack_repository_identity(
        &stack,
        &repository_identity,
        GET_STACK_PROVIDER_PROJECTION_COMMAND,
    )?;
    let validated = validated_stack(&target, &stack)?;
    Ok(git_engine::project_for_providers(&validated))
}

pub fn get_stack_navigation_view_impl(
    repo_path: String,
    stack: Stack,
    branch_name: String,
    identity_path: PathBuf,
) -> shared_errors::Result<StackNavigationView> {
    let target = repo_path.clone();
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    verify_stack_repository_identity(
        &stack,
        &repository_identity,
        GET_STACK_NAVIGATION_VIEW_COMMAND,
    )?;
    let repository =
        git_engine::StackRepository::open(&target, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    let validated = git_engine::validate_stack(&stack, &repository)?;
    repository.navigation_view(&validated, &branch_name)
}

pub fn detect_stack_merge_impl(
    repo_path: String,
    parent_tip_oid: String,
    fork_oid: String,
    upstream_tip_oid: String,
    provider_hint: StackMergeProviderHint,
) -> shared_errors::Result<StackMergeDetection> {
    let target = repo_path.clone();
    let detector = git_engine::StackMergeDetector::open(
        &target,
        git_engine::STACK_MERGE_DETECTION_MAX_COMMITS,
    )?;
    detector.detect(&parent_tip_oid, &fork_oid, &upstream_tip_oid, provider_hint)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackUpstreamMergeProbe {
    pub edge: StackEdge,
    pub upstream_branch: String,
    pub parent_tip_oid: String,
    pub fork_oid: String,
    pub upstream_tip_oid: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackUpstreamMergeScan {
    pub probes: Vec<StackUpstreamMergeProbe>,
    pub unresolved_edges: usize,
}

pub const STACK_UPSTREAM_MERGE_SCAN_LIMIT: usize = 24;

pub fn scan_stack_upstream_merges(
    stack: &Stack,
    branch_tips: &BTreeMap<String, String>,
) -> StackUpstreamMergeScan {
    let recorded: BTreeMap<&str, &str> =
        stack.nodes.iter().map(|node| (node.branch_name.as_str(), node.tip_oid.as_str())).collect();
    let tip = |branch: &str| {
        branch_tips.get(branch).map(String::as_str).or_else(|| recorded.get(branch).copied())
    };
    let mut scan = StackUpstreamMergeScan::default();
    for edge in stack.edges.iter().filter(|edge| edge.primary) {
        let Some(parent_edge) = stack
            .edges
            .iter()
            .find(|candidate| candidate.primary && candidate.child_branch == edge.parent_branch)
        else {
            continue;
        };
        let upstream_branch = &parent_edge.parent_branch;
        match (tip(&edge.parent_branch), tip(upstream_branch)) {
            (Some(parent_tip), Some(upstream_tip)) => scan.probes.push(StackUpstreamMergeProbe {
                edge: edge.clone(),
                upstream_branch: upstream_branch.clone(),
                parent_tip_oid: parent_tip.to_owned(),
                fork_oid: parent_edge.fork_oid.clone(),
                upstream_tip_oid: upstream_tip.to_owned(),
            }),
            _ => scan.unresolved_edges += 1,
        }
    }
    scan
}

fn require_recovery_revision(
    store: &store::SqlStore,
    repository_identity: &str,
    stack_id: &str,
    expected_revision: i64,
) -> shared_errors::Result<()> {
    if block_on(store.stack_revision(repository_identity.to_owned()))? != expected_revision {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::StackRecoveryPreviewStale {
                stack_id: stack_id.to_owned(),
            },
        });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReparentStackPlan {
    pub stack_id: String,
    pub edge: StackEdge,
    pub upstream_branch: String,
    pub recorded_parent_tip_oid: String,
    pub detection: StackMergeDetection,
}

fn planned_reparent_stack(
    services: &StackServices,
    store: &store::SqlStore,
    repository_identity: &str,
    repo_path: &str,
    plan: &ReparentStackPlan,
) -> shared_errors::Result<(Stack, i64)> {
    let ReparentStackPlan { stack_id, edge, upstream_branch, recorded_parent_tip_oid, detection } =
        plan;
    let existing = block_on(
        store.load_stack_with_import(stack_id.to_owned(), repository_identity.to_owned()),
    )?
    .ok_or_else(|| Error::RecordNotFound {
        table: store::STACK_TABLE,
        detail: format!("{REPARENT_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
    })?;
    let created_at = existing.stack.created_at_unix_ms;
    let mut stack = (services.stack_with_import_to_dto)(existing)?;
    if stack.edges.iter().filter(|candidate| **candidate == *edge).count() != 1 {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::ReparentEdgeMismatch {
                stack_id: stack_id.to_owned(),
                child_branch: edge.child_branch.clone(),
            },
        });
    }
    let detector = git_engine::StackMergeDetector::open(
        repo_path,
        git_engine::STACK_MERGE_DETECTION_MAX_COMMITS,
    )?;
    detector.validate_reparent_target(&edge.child_branch, upstream_branch)?;
    let observed = detector.verified_reparent_detection(
        edge,
        upstream_branch,
        recorded_parent_tip_oid,
        detection,
    )?;
    let reparented = git_engine::reparent_onto_merged_upstream(edge, upstream_branch, &observed)?;
    if edge.parent_branch == stack.trunk_branch {
        let merged_trunk = std::mem::replace(&mut stack.trunk_branch, upstream_branch.clone());
        for sibling in
            stack.edges.iter_mut().filter(|sibling| sibling.parent_branch == merged_trunk)
        {
            sibling.parent_branch.clone_from(upstream_branch);
        }
    } else {
        for stored_edge in stack.edges.iter_mut().filter(|candidate| **candidate == *edge) {
            stored_edge.clone_from(&reparented);
        }
    }
    validated_stack(repo_path, &stack)?;
    let mut siblings = stacks_for_membership_check(services, store, repository_identity, stack_id)?;
    siblings.push(stack.clone());
    git_engine::validate_stack_membership(&siblings)?;
    Ok((stack, created_at))
}

pub fn preview_reparent_stack_onto_merged_upstream_impl(
    scope: StackExecutionScope<'_>,
    repo_path: String,
    plan: ReparentStackPlan,
) -> shared_errors::Result<()> {
    let StackExecutionScope { services, store, canonical } = scope;
    let repository_identity = restack_workspace(&canonical)?.repository_identity;
    planned_reparent_stack(services, &store, &repository_identity, &repo_path, &plan)?;
    Ok(())
}

pub fn reparent_stack_onto_merged_upstream_impl(
    scope: StackExecutionScope<'_>,
    repo_path: String,
    plan: ReparentStackPlan,
    expected_revision: Option<i64>,
) -> shared_errors::Result<Stack> {
    let StackExecutionScope { services, store, canonical } = scope;
    let repository_identity = restack_workspace(&canonical)?.repository_identity;
    let (stack, created_at) =
        planned_reparent_stack(services, &store, &repository_identity, &repo_path, &plan)?;
    let record = (services.stack_to_stored)(&stack, created_at, now_unix_ms()?)?;
    let import = (services.stack_import_record_for)(&stack);
    match expected_revision {
        Some(revision) => block_on(store.write_stack_at_revision(record, import, revision))?,
        None => match import {
            Some(import) => block_on(store.import_stack(record, import))?,
            None => block_on(store.write_stack(record))?,
        },
    }
    Ok(stack)
}
fn stack_import_application(
    services: &StackServices,
    store: &store::SqlStore,
    repository_identity: &str,
    plan: &git_engine::StackImportPlan,
    timestamp: i64,
    expected_revision: i64,
) -> shared_errors::Result<store::StackImportApplication> {
    let mut imported = Vec::with_capacity(plan.imported_stacks.len());
    for stack in &plan.imported_stacks {
        let created_at =
            stack_created_at(store, stack.id.as_str(), repository_identity, timestamp)?;
        let record = (services.stack_to_stored)(stack, created_at, timestamp)?;
        let import =
            (services.stack_import_record_for)(stack).ok_or_else(|| Error::Validation {
                reason: format!(
                    "{CONFIRM_STACK_IMPORT_COMMAND}: {IMPORTED_PROVENANCE_EXPECTED}: {}",
                    stack.id.as_str()
                ),
            })?;
        imported.push(store::StackImportWrite { stack: record, import });
    }
    let mut rewritten = Vec::with_capacity(plan.rewritten_existing_stacks.len());
    for stack in &plan.rewritten_existing_stacks {
        let created_at =
            stack_created_at(store, stack.id.as_str(), repository_identity, timestamp)?;
        rewritten.push((services.stack_to_stored)(stack, created_at, timestamp)?);
    }
    Ok(store::StackImportApplication {
        repository_identity: repository_identity.to_string(),
        expected_revision,
        imported,
        rewritten,
        removed_stack_ids: plan
            .emptied_existing_stack_ids
            .iter()
            .map(|id| id.as_str().to_string())
            .collect(),
    })
}

fn stack_created_at(
    store: &store::SqlStore,
    stack_id: &str,
    repository_identity: &str,
    fallback_unix_ms: i64,
) -> shared_errors::Result<i64> {
    let existing =
        block_on(store.load_stack(stack_id.to_string(), repository_identity.to_string()))?;
    match existing {
        Some(record) => Ok(record.created_at_unix_ms),
        None => Ok(fallback_unix_ms),
    }
}

pub async fn list_stacks_for_repository_impl(
    services: &StackServices,
    store: &store::SqlStore,
    identity_path: PathBuf,
    discovery_path: String,
) -> shared_errors::Result<StackListing> {
    let identity = path_to_utf8_owned(&identity_path)?;
    let discovery =
        tokio::task::spawn_blocking(move || discover_stack_listing(&discovery_path, &identity))
            .await
            .map_err(|error| Error::Ipc {
                detail: format!("{STACK_DISCOVERY_TASK_FAILED}: {error}"),
            })??;
    list_stacks_from_discovery_impl(services, store, identity_path, discovery).await
}

pub fn unavailable_stack_discovery() -> StackListing {
    StackListing {
        stacks: Vec::new(),
        candidates: Vec::new(),
        rejected: Vec::new(),
        discovery_state: StackDiscoveryState::RepositoryUnavailable,
    }
}

pub fn discover_stack_listing(
    discovery_path: &str,
    repository_identity: &str,
) -> shared_errors::Result<StackListing> {
    let repository =
        git_engine::StackRepository::open(discovery_path, git_engine::STACK_ANCESTRY_MAX_COMMITS);
    let (discovery, discovery_state) = match repository {
        Ok(repository) => (
            repository.discover_local_stacks_auto(repository_identity)?,
            StackDiscoveryState::Available,
        ),
        Err(error) if error.is_repository_unavailable() => (
            git_engine::StackDiscovery { stacks: Vec::new(), rejected: Vec::new() },
            StackDiscoveryState::RepositoryUnavailable,
        ),
        Err(error) => return Err(error),
    };
    let rejected = discovery
        .rejected
        .into_iter()
        .map(|candidate| StackDiscoveryRejection {
            branch_names: candidate.branch_names,
            reason: candidate.reason.to_string(),
        })
        .collect();
    let candidates = discovery
        .stacks
        .into_iter()
        .map(|validated| StackDiscoveryCandidate {
            stack: validated.stack().clone(),
            overlapping_stack_ids: Vec::new(),
        })
        .collect();
    Ok(StackListing { stacks: Vec::new(), candidates, rejected, discovery_state })
}

pub async fn list_stacks_from_discovery_impl(
    services: &StackServices,
    store: &store::SqlStore,
    identity_path: PathBuf,
    discovery: StackListing,
) -> shared_errors::Result<StackListing> {
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    let records = store.list_stacks_for_repository(repository_identity.clone()).await?;
    let mut stacks = Vec::with_capacity(records.len());
    for record in records {
        let with_import = if matches!(record.provenance, store::StackProvenanceRecord::Imported) {
            let stack_id = record.id.clone();
            store
                .load_stack_with_import(stack_id.clone(), repository_identity.clone())
                .await?
                .ok_or_else(|| Error::RecordNotFound {
                    table: store::STACK_TABLE,
                    detail: format!("{LIST_STACKS_COMMAND}: {STACK_RECORD_VANISHED}: {stack_id}"),
                })?
        } else {
            store::StackWithImport { stack: record, import: None }
        };
        stacks.push((services.stack_with_import_to_dto)(with_import)?);
    }
    let candidates = discovery
        .candidates
        .into_iter()
        .filter_map(|candidate| discovery_candidate(candidate.stack, &stacks))
        .collect();
    Ok(StackListing {
        stacks,
        candidates,
        rejected: discovery.rejected,
        discovery_state: discovery.discovery_state,
    })
}

fn discovery_candidate(stack: Stack, saved: &[Stack]) -> Option<StackDiscoveryCandidate> {
    let branch_names: BTreeSet<&str> =
        stack.nodes.iter().map(|node| node.branch_name.as_str()).collect();
    if saved.iter().any(|existing| {
        existing.trunk_branch == stack.trunk_branch
            && branch_names
                .iter()
                .all(|branch| existing.nodes.iter().any(|node| node.branch_name == *branch))
    }) {
        return None;
    }
    let overlapping_stack_ids = saved
        .iter()
        .filter(|existing| {
            existing.nodes.iter().any(|node| branch_names.contains(node.branch_name.as_str()))
        })
        .map(|existing| existing.id.clone())
        .collect();
    Some(StackDiscoveryCandidate { stack, overlapping_stack_ids })
}

pub struct StackAdoptionRequest {
    pub candidate_id: String,
    pub into_stack_id: Option<String>,
    pub trunk_branch: Option<String>,
}

pub fn adopt_stack_candidate_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    repo_path: String,
    request: StackAdoptionRequest,
    canonical: PathBuf,
    job_context: &dyn StackJobContext,
) -> shared_errors::Result<Stack> {
    let StackAdoptionRequest { candidate_id, into_stack_id, trunk_branch } = request;
    let workspace = restack_workspace(&canonical)?;
    let repository = git_engine::StackRepository::open(
        &workspace.repo_path,
        git_engine::STACK_ANCESTRY_MAX_COMMITS,
    )?;
    let discovery = match trunk_branch {
        Some(trunk_branch) => {
            repository.discover_local_stacks(&workspace.repository_identity, &trunk_branch)?
        }
        None => repository.discover_local_stacks_auto(&workspace.repository_identity)?,
    };
    let saved = stacks_for_repository(services, &store, &workspace.repository_identity)?;
    let candidate = discovery
        .stacks
        .into_iter()
        .find(|validated| validated.stack().id.as_str() == candidate_id)
        .and_then(|validated| discovery_candidate(validated.stack().clone(), &saved))
        .ok_or(Error::StackCandidateStale)?;
    let into_stack_id =
        into_stack_id.or_else(|| match candidate.overlapping_stack_ids.as_slice() {
            [only] => Some(only.as_str().to_owned()),
            _ => None,
        });
    match into_stack_id {
        None if candidate.overlapping_stack_ids.is_empty() => {
            create_stack_impl(services, store, candidate.stack, canonical)
        }
        Some(target_id)
            if candidate.overlapping_stack_ids.len() == 1
                && candidate.overlapping_stack_ids[0].as_str() == target_id =>
        {
            let existing =
                saved.into_iter().find(|stack| stack.id.as_str() == target_id).ok_or_else(
                    || Error::Validation { reason: STACK_ADOPTION_TARGET_INVALID.to_string() },
                )?;
            if existing.trunk_branch != candidate.stack.trunk_branch {
                return Err(Error::Validation {
                    reason: STACK_ADOPTION_TARGET_INVALID.to_string(),
                });
            }
            let mut updated = existing;
            let mut discovered_nodes = candidate.stack.nodes;
            for node in &mut discovered_nodes {
                if let Some(saved) =
                    updated.nodes.iter().find(|saved| saved.branch_name == node.branch_name)
                {
                    node.provider_binding = saved.provider_binding.clone();
                }
            }
            let discovered_names: BTreeSet<String> =
                discovered_nodes.iter().map(|node| node.branch_name.clone()).collect();
            updated.nodes.retain(|node| !discovered_names.contains(node.branch_name.as_str()));
            updated.nodes.extend(discovered_nodes);
            updated.edges.retain(|edge| !discovered_names.contains(edge.child_branch.as_str()));
            updated.edges.extend(candidate.stack.edges);
            update_stack_impl(services, store, repo_path, updated, canonical, job_context)
        }
        _ => Err(Error::Validation { reason: STACK_ADOPTION_TARGET_INVALID.to_string() }),
    }
}

pub enum LiveRefState {
    Moved,
    Missing,
}

pub struct StaleTip {
    pub branch_name: String,
    pub stored_tip_oid: String,
    pub live_ref: LiveRefState,
}

pub struct ShownStack {
    pub stack: Stack,
    pub stale_tips: Vec<StaleTip>,
}

pub fn resolve_live_tips(repo_path: &str, mut stack: Stack) -> shared_errors::Result<ShownStack> {
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    let mut stale_tips = Vec::new();
    for node in &mut stack.nodes {
        let (live_ref, live_tip) = match repository.branch_tip(&node.branch_name) {
            Ok(live) if live == node.tip_oid => continue,
            Ok(live) => (LiveRefState::Moved, live),
            Err(Error::GitRefNotFound { .. }) => (LiveRefState::Missing, node.tip_oid.clone()),
            Err(error) => return Err(error),
        };
        stale_tips.push(StaleTip {
            branch_name: node.branch_name.clone(),
            stored_tip_oid: std::mem::replace(&mut node.tip_oid, live_tip),
            live_ref,
        });
    }
    Ok(ShownStack { stack, stale_tips })
}

pub async fn get_stack_impl(
    services: &StackServices,
    store: &store::SqlStore,
    identity_path: PathBuf,
    stack_id: String,
) -> shared_errors::Result<Stack> {
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    let with_import = store
        .load_stack_with_import(stack_id.clone(), repository_identity)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_TABLE,
            detail: format!("{GET_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
        })?;
    (services.stack_with_import_to_dto)(with_import)
}

pub async fn get_stack_operation_impl(
    services: &StackServices,
    store: &store::SqlStore,
    identity_path: PathBuf,
    operation_id: String,
) -> shared_errors::Result<StackOperation> {
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    let record_id = store::RecordId::parse(&operation_id)?;
    let record =
        store.find_stack_operation(record_id, repository_identity).await?.ok_or_else(|| {
            Error::RecordNotFound {
                table: store::STACK_OPERATION_TABLE,
                detail: format!(
                    "{GET_STACK_OPERATION_COMMAND}: {STACK_OPERATION_NOT_FOUND}: {operation_id}"
                ),
            }
        })?;
    (services.stored_stack_operation_to_dto)(record)
}

pub async fn list_incomplete_stack_operations_impl(
    services: &StackServices,
    store: &store::SqlStore,
    identity_path: PathBuf,
) -> shared_errors::Result<Vec<StackOperation>> {
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    let records = store.list_incomplete_stack_operations(repository_identity).await?;
    let mut operations = Vec::with_capacity(records.len());
    for record in records {
        operations.push((services.stored_stack_operation_to_dto)(record)?);
    }
    Ok(operations)
}

pub struct StackRecoveryCandidate {
    pub operation: StackOperation,
    pub branch_names: Vec<String>,
}

pub async fn list_recoverable_stack_operation_candidates_impl(
    services: &StackServices,
    store: &store::SqlStore,
    identity_path: PathBuf,
) -> shared_errors::Result<Vec<StackRecoveryCandidate>> {
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    let records = store.list_recoverable_stack_operations(repository_identity).await?;
    let mut candidates = Vec::with_capacity(records.len());
    for record in records {
        let operation = (services.stored_stack_operation_to_dto)(record)?;
        let branch_names = if matches!(&operation.state, StackOperationState::Aborted)
            && operation.kind == StackOperationKind::Restack
        {
            let stack = get_stack_impl(
                services,
                store,
                identity_path.clone(),
                operation.stack_id.as_str().to_string(),
            )
            .await?;
            stack
                .nodes
                .iter()
                .map(|node| node.branch_name.clone())
                .chain(operation.steps.iter().map(|step| step.branch_name.clone()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        candidates.push(StackRecoveryCandidate { operation, branch_names });
    }
    Ok(candidates)
}

pub fn filter_recoverable_stack_operations_impl(
    working_directory: &Path,
    candidates: Vec<StackRecoveryCandidate>,
) -> shared_errors::Result<Vec<StackOperation>> {
    let workspace = restack_workspace(working_directory)?;
    let mut operations = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let operation = candidate.operation;
        if matches!(&operation.state, StackOperationState::Aborted)
            && (operation.kind != StackOperationKind::Restack
                || !git_engine::has_abort_residue(
                    &workspace.repo_path,
                    &workspace.worktree_root,
                    &operation.id,
                    &candidate.branch_names,
                )?)
        {
            continue;
        }
        operations.push(operation);
    }
    Ok(operations)
}
