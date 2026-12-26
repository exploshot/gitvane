use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use providers::contract::dto::{
    ChangeRequest, ChangeRequestState, MergeQueueStanding, ProviderStack, WriteOutcome,
};
use shared_errors::{Error, Result, StackRejection};
use shared_types::provider::{ProviderKind, ProviderPullRequestAction, ProviderRequestState};
use shared_types::{Stack, StackId, StackProviderBinding};

use crate::stack_convert::stack_with_import_to_dto;
use crate::stack_journal::block_on;
use crate::stack_submission::{
    BoundRepositories, SubmissionProvider, bound_for, bound_repositories, load_stack, now_unix_ms,
};

const REHEARSAL_UNAVAILABLE: &str = "the stack land rehearsal could not be read";
const PREVIEW_COMMAND: &str = "preview_stack_land";
const CONFIRM_COMMAND: &str = "confirm_stack_land";
const RECOVER_COMMAND: &str = "recover_stack_land";
const NO_QUEUE_EVENT: &str = "none recorded";
const REQUEST_CHANGED: &str = "stack land pull request changed since its binding was recorded";
const REQUEST_NOT_OPEN: &str = "stack land pull request is neither open nor merged";
const QUEUE_NOT_REQUIRED: &str =
    "the trunk no longer requires a merge queue; preview the stack land again";
const QUEUE_REMOVED: &str = "GitHub removed the pull request from the merge queue";
const NON_UTF8_PATH: &str = "stack land repository path is not UTF-8";
const CHECK_REPOSITORY_PATH: &str = "check_stack_land_repository_path";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandRequest {
    pub branch_name: String,
    pub binding: StackProviderBinding,
    pub parent_branch: String,
    pub fork_oid: String,
    pub source_repository_id: String,
    pub current_base: String,
    pub native_stack_number: Option<u64>,
    pub state: ProviderRequestState,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandPreview {
    pub stack_id: StackId,
    pub repository_identity: String,
    pub remote_name: String,
    pub trunk_branch: String,
    pub trunk_tip_oid: String,
    pub store_revision: Option<i64>,
    pub merge_queue: bool,
    pub requests_bottom_to_top: Vec<StackLandRequest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StackLandState {
    Merged,
    Closed,
    NotMerged,
    Uncertain,
    Pending,
    Queued,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandResult {
    pub branch_name: String,
    pub change_request_number: u64,
    pub state: StackLandState,
    pub unstacked: bool,
    pub retargeted: bool,
    pub queue_position: Option<i64>,
    pub settling: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandReceipt {
    pub stack_id: StackId,
    pub results_bottom_to_top: Vec<StackLandResult>,
    pub recoverable: bool,
    pub failure: Option<String>,
    #[serde(skip)]
    pub cause: Option<StackRejection>,
    pub restack_needed: bool,
    pub trunk_missing: bool,
}

pub trait StackLandProvider: Send + Sync {
    fn request(&self, binding: &StackProviderBinding) -> Result<ChangeRequest>;
    fn trunk_tip(&self, binding: &StackProviderBinding, branch: &str) -> Result<String>;
    fn unstack(
        &self,
        binding: &StackProviderBinding,
        stack_number: u64,
    ) -> Result<WriteOutcome<ProviderStack>>;
    fn close(
        &self,
        binding: &StackProviderBinding,
        head_oid: &str,
        expected_base: &str,
    ) -> Result<WriteOutcome<ChangeRequest>>;
    fn queue_standing(
        &self,
        binding: &StackProviderBinding,
        trunk_branch: &str,
    ) -> Result<MergeQueueStanding>;
    fn retarget(
        &self,
        binding: &StackProviderBinding,
        target_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>>;
    fn enqueue(&self, binding: &StackProviderBinding) -> Result<WriteOutcome<()>>;
}

pub struct ConnectedStackLandProvider {
    repositories: BoundRepositories,
}

impl ConnectedStackLandProvider {
    pub fn new(repositories: BoundRepositories) -> Self {
        Self { repositories }
    }
}

impl StackLandProvider for ConnectedStackLandProvider {
    fn request(&self, binding: &StackProviderBinding) -> Result<ChangeRequest> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().request(&bound.identity, binding.change_request_number))
    }

    fn trunk_tip(&self, binding: &StackProviderBinding, branch: &str) -> Result<String> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().github_branch_tip(&bound.identity, branch))
    }

    fn unstack(
        &self,
        binding: &StackProviderBinding,
        stack_number: u64,
    ) -> Result<WriteOutcome<ProviderStack>> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().unstack_pull_request(
            &bound.identity,
            stack_number,
            binding.change_request_number,
        ))
    }

    fn close(
        &self,
        binding: &StackProviderBinding,
        head_oid: &str,
        expected_base: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().close_github_change_request(
            &bound.identity,
            binding.change_request_number,
            head_oid,
            expected_base,
        ))
    }

    fn queue_standing(
        &self,
        binding: &StackProviderBinding,
        trunk_branch: &str,
    ) -> Result<MergeQueueStanding> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().github_merge_queue_standing(
            &bound.identity,
            binding.change_request_number,
            &binding.last_seen_head_oid,
            trunk_branch,
        ))
    }

    fn retarget(
        &self,
        binding: &StackProviderBinding,
        target_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().retarget_change_request_base(
            &bound.identity,
            binding.change_request_number,
            &binding.last_seen_head_oid,
            target_branch,
        ))
    }

    fn enqueue(&self, binding: &StackProviderBinding) -> Result<WriteOutcome<()>> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().pull_request_action(
            &bound.identity,
            binding.change_request_number,
            &binding.last_seen_head_oid,
            &ProviderPullRequestAction::Enqueue,
        ))
    }
}

fn rejection(reason: StackRejection) -> Error {
    Error::Stack { reason }
}

fn preview_stale(preview: &StackLandPreview) -> Error {
    rejection(StackRejection::LandPreviewStale { stack_id: preview.stack_id.as_str().to_owned() })
}

fn ensure_nonempty(stack: &Stack) -> Result<()> {
    if stack.nodes.is_empty() {
        return Err(rejection(StackRejection::LandEmpty {
            stack_id: stack.id.as_str().to_owned(),
        }));
    }
    Ok(())
}

fn path_string(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_PATH.to_owned() })
}

fn missing_worktree_error(repo_path: &str, error: Error) -> Error {
    let path = Path::new(repo_path);
    match path.try_exists() {
        Ok(false) => Error::RepositoryPathUnavailable { path: path.to_path_buf() },
        Ok(true) => error,
        Err(source) => Error::Repo {
            operation: CHECK_REPOSITORY_PATH,
            path: Some(path.to_path_buf()),
            detail: source.to_string(),
        },
    }
}

fn validate_repository_identity(
    stack: &Stack,
    identity: &str,
    repo_path: &str,
    command: &str,
) -> Result<()> {
    if stack.repository_identity != identity {
        return Err(rejection(StackRejection::RepositoryIdentityMismatch {
            command: command.to_owned(),
            expected: identity.to_owned(),
            actual: stack.repository_identity.clone(),
        }));
    }
    let working_identity = path_string(
        &git_engine::repository_identity(repo_path)
            .map_err(|error| missing_worktree_error(repo_path, error))?,
    )?;
    if working_identity != stack.repository_identity {
        return Err(rejection(StackRejection::RepositoryIdentityMismatch {
            command: command.to_owned(),
            expected: stack.repository_identity.clone(),
            actual: working_identity,
        }));
    }
    Ok(())
}

fn request_matches(plan: &StackLandRequest, request: &ChangeRequest) -> bool {
    request.number == plan.binding.change_request_number
        && request.source.ref_name == plan.branch_name
        && request.source.repository_id.as_ref().is_some_and(|repository| {
            repository.as_str() == plan.source_repository_id
                && repository.as_str() == plan.binding.remote_repository_id
        })
        && request.head_oid == plan.binding.last_seen_head_oid
}

fn same_binding_identity(left: &StackProviderBinding, right: &StackProviderBinding) -> bool {
    left.provider == right.provider
        && left.account_id == right.account_id
        && left.remote_repository_id == right.remote_repository_id
        && left.source_repository_id == right.source_repository_id
        && left.change_request_number == right.change_request_number
        && left.last_seen_head_oid == right.last_seen_head_oid
}

fn validate_preview_uniqueness(preview: &StackLandPreview) -> Result<()> {
    let branch_names: BTreeSet<_> =
        preview.requests_bottom_to_top.iter().map(|plan| plan.branch_name.as_str()).collect();
    let request_numbers: BTreeSet<_> = preview
        .requests_bottom_to_top
        .iter()
        .map(|plan| plan.binding.change_request_number)
        .collect();
    if branch_names.len() != preview.requests_bottom_to_top.len()
        || request_numbers.len() != preview.requests_bottom_to_top.len()
    {
        return Err(preview_stale(preview));
    }
    Ok(())
}

fn validate_preview_nodes(stack: &Stack, preview: &StackLandPreview) -> Result<()> {
    validate_preview_uniqueness(preview)?;
    let branch_names: BTreeSet<_> =
        preview.requests_bottom_to_top.iter().map(|plan| plan.branch_name.as_str()).collect();
    let node_names: BTreeSet<_> =
        stack.nodes.iter().map(|node| node.branch_name.as_str()).collect();
    let matches = stack.nodes.len() == preview.requests_bottom_to_top.len()
        && node_names.len() == stack.nodes.len()
        && branch_names == node_names
        && preview.requests_bottom_to_top.iter().all(|plan| {
            stack.nodes.iter().any(|node| {
                node.branch_name == plan.branch_name
                    && node.tip_oid == plan.binding.last_seen_head_oid
            })
        });
    if !matches {
        return Err(preview_stale(preview));
    }
    Ok(())
}

pub fn preview_with_provider(
    repo_path: &str,
    stack: &Stack,
    remote_name: &str,
    provider: &dyn StackLandProvider,
) -> Result<StackLandPreview> {
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)
            .map_err(|error| missing_worktree_error(repo_path, error))?;
    let ordered = git_engine::validate_stack(stack, &repository)?;
    let mut requests_bottom_to_top = Vec::with_capacity(stack.nodes.len());
    for node in ordered.ordered_nodes() {
        let binding = node.provider_binding.as_ref().ok_or_else(|| {
            rejection(StackRejection::LandBindingMissing { branch_name: node.branch_name.clone() })
        })?;
        if binding.provider != ProviderKind::GitHub {
            return Err(rejection(StackRejection::LandProviderUnsupported {
                provider: binding.provider.to_string(),
            }));
        }
        let request = provider.request(binding)?;
        if !request
            .source
            .repository_id
            .as_ref()
            .is_some_and(|repository| repository.as_str() == binding.remote_repository_id)
        {
            return Err(rejection(StackRejection::LandSourceRepositoryMismatch {
                branch_name: node.branch_name.clone(),
                number: binding.change_request_number,
            }));
        }
        if request.number != binding.change_request_number
            || request.source.ref_name != node.branch_name
            || request.head_oid != node.tip_oid
            || request.head_oid != binding.last_seen_head_oid
        {
            return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
        }
        let state = match request.state {
            ChangeRequestState::Open => ProviderRequestState::Open,
            ChangeRequestState::Merged => ProviderRequestState::Merged,
            ChangeRequestState::Closed => ProviderRequestState::Closed,
            ChangeRequestState::Locked => {
                return Err(Error::Validation { reason: REQUEST_NOT_OPEN.to_owned() });
            }
        };
        let edge = stack
            .edges
            .iter()
            .find(|edge| edge.primary && edge.child_branch == node.branch_name)
            .ok_or_else(|| Error::Validation { reason: REQUEST_CHANGED.to_owned() })?;
        requests_bottom_to_top.push(StackLandRequest {
            branch_name: node.branch_name.clone(),
            binding: binding.clone(),
            parent_branch: edge.parent_branch.clone(),
            fork_oid: edge.fork_oid.clone(),
            source_repository_id: binding.remote_repository_id.clone(),
            current_base: request.target.ref_name,
            native_stack_number: request.native_stack.as_ref().map(|stack| stack.number),
            state,
        });
    }
    let merge_queue =
        match requests_bottom_to_top.iter().find(|plan| plan.current_base == stack.trunk_branch) {
            Some(plan) => !matches!(
                provider.queue_standing(&plan.binding, &stack.trunk_branch)?,
                MergeQueueStanding::NotRequired | MergeQueueStanding::MergedOutsideQueue { .. }
            ),
            None => false,
        };
    if merge_queue
        && requests_bottom_to_top.iter().any(|plan| plan.state == ProviderRequestState::Closed)
    {
        return Err(Error::Validation { reason: REQUEST_NOT_OPEN.to_owned() });
    }
    let trunk_tip_oid = if merge_queue {
        repository.remote_trunk_tip(remote_name, &stack.trunk_branch)?
    } else {
        repository.land_containment(stack, remote_name)?
    };
    Ok(StackLandPreview {
        stack_id: stack.id.clone(),
        repository_identity: stack.repository_identity.clone(),
        remote_name: remote_name.to_owned(),
        trunk_branch: stack.trunk_branch.clone(),
        trunk_tip_oid,
        store_revision: None,
        merge_queue,
        requests_bottom_to_top,
    })
}

fn result(plan: &StackLandRequest, state: StackLandState) -> StackLandResult {
    StackLandResult {
        branch_name: plan.branch_name.clone(),
        change_request_number: plan.binding.change_request_number,
        state,
        unstacked: false,
        retargeted: false,
        queue_position: None,
        settling: false,
    }
}

fn provider_uncertain(detail: String) -> Error {
    Error::Provider { provider: ProviderKind::GitHub.to_string(), detail }
}

fn write_failure<T>(outcome: Result<WriteOutcome<T>>) -> Option<Error> {
    match outcome {
        Ok(WriteOutcome::Confirmed(_) | WriteOutcome::ConfirmedWithFault { .. }) => None,
        Ok(WriteOutcome::Uncertain { detail }) => Some(provider_uncertain(detail)),
        Err(error) => Some(error),
    }
}

fn ensure_live_trunk(
    repo_path: &str,
    preview: &StackLandPreview,
    binding: &StackProviderBinding,
    provider: &dyn StackLandProvider,
) -> Result<()> {
    let live_tip = provider.trunk_tip(binding, &preview.trunk_branch).map_err(|_| {
        rejection(StackRejection::LandTrunkUnavailable {
            remote: preview.remote_name.clone(),
            trunk_branch: preview.trunk_branch.clone(),
        })
    })?;
    local_containment(repo_path, preview, &live_tip)?;
    Ok(())
}

fn local_containment(
    repo_path: &str,
    preview: &StackLandPreview,
    live_trunk_tip_oid: &str,
) -> Result<String> {
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)
            .map_err(|error| missing_worktree_error(repo_path, error))?;
    let heads: Vec<_> = preview
        .requests_bottom_to_top
        .iter()
        .map(|plan| (plan.branch_name.as_str(), plan.binding.last_seen_head_oid.as_str()))
        .collect();
    let observed_tip = repository.land_head_containment(
        preview.stack_id.as_str(),
        &preview.remote_name,
        &preview.trunk_branch,
        &preview.trunk_tip_oid,
        live_trunk_tip_oid,
        &heads,
    )?;
    Ok(observed_tip)
}

fn land_step(
    repo_path: &str,
    preview: &StackLandPreview,
    plan: &StackLandRequest,
    provider: &dyn StackLandProvider,
    recovering: bool,
    completed: &mut StackLandResult,
) -> Result<()> {
    let request = provider.request(&plan.binding)?;
    if !request_matches(plan, &request) {
        return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
    }
    let native_stack_number = request.native_stack.as_ref().map(|stack| stack.number);
    if !recovering
        && (request.state != ChangeRequestState::Open
            || request.target.ref_name != plan.current_base
            || native_stack_number != plan.native_stack_number)
    {
        return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
    }
    if recovering
        && (native_stack_number.is_some() && native_stack_number != plan.native_stack_number
            || request.target.ref_name != plan.current_base
                && request.target.ref_name != preview.trunk_branch)
    {
        return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
    }
    completed.unstacked = plan.native_stack_number.is_some() && native_stack_number.is_none();
    completed.retargeted = plan.current_base != preview.trunk_branch
        && request.target.ref_name == preview.trunk_branch;
    if request.state == ChangeRequestState::Merged || request.state == ChangeRequestState::Closed {
        completed.state = if request.state == ChangeRequestState::Merged {
            StackLandState::Merged
        } else {
            StackLandState::Closed
        };
        return Ok(());
    }
    if request.state != ChangeRequestState::Open {
        return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
    }
    if let Some(stack_number) = native_stack_number {
        ensure_live_trunk(repo_path, preview, &plan.binding, provider)?;
        if let Some(error) = write_failure(provider.unstack(&plan.binding, stack_number)) {
            return Err(error);
        }
        completed.unstacked = true;
    }
    let request = provider.request(&plan.binding)?;
    if !request_matches(plan, &request) {
        return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
    }
    if request.target.ref_name != plan.current_base
        && request.target.ref_name != preview.trunk_branch
    {
        return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
    }
    let request = if request.state == ChangeRequestState::Open && request.native_stack.is_none() {
        ensure_live_trunk(repo_path, preview, &plan.binding, provider)?;
        match provider.close(
            &plan.binding,
            &plan.binding.last_seen_head_oid,
            &request.target.ref_name,
        ) {
            Ok(
                WriteOutcome::Confirmed(closed)
                | WriteOutcome::ConfirmedWithFault { value: closed, .. },
            ) => closed,
            Ok(WriteOutcome::Uncertain { detail }) => return Err(provider_uncertain(detail)),
            Err(error) => return Err(error),
        }
    } else {
        request
    };
    completed.state = match request.state {
        ChangeRequestState::Merged => StackLandState::Merged,
        ChangeRequestState::Closed => StackLandState::Closed,
        _ => StackLandState::NotMerged,
    };
    Ok(())
}

fn open_request(
    plan: &StackLandRequest,
    provider: &dyn StackLandProvider,
) -> Result<ChangeRequest> {
    let request = provider.request(&plan.binding)?;
    if !request_matches(plan, &request) || request.state != ChangeRequestState::Open {
        return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
    }
    Ok(request)
}

fn contains(
    repository: &git_engine::StackRepository,
    tip_oid: &str,
    commit_oid: &str,
) -> Result<bool> {
    Ok(repository.merge_base(commit_oid, tip_oid)?.as_deref() == Some(commit_oid))
}

fn ensure_only_own_commits(
    repository: &git_engine::StackRepository,
    preview: &StackLandPreview,
    plan: &StackLandRequest,
    trunk_tip_oid: &str,
) -> Result<()> {
    let refused = |lower_branch: &str| {
        rejection(StackRejection::LandLayerCarriesLower {
            stack_id: preview.stack_id.as_str().to_owned(),
            branch_name: plan.branch_name.clone(),
            lower_branch: lower_branch.to_owned(),
        })
    };
    if !contains(repository, trunk_tip_oid, &plan.fork_oid)? {
        return Err(refused(&plan.parent_branch));
    }
    let mut child = plan;
    for lower in preview
        .requests_bottom_to_top
        .iter()
        .take_while(|lower| lower.branch_name != plan.branch_name)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if lower.branch_name != child.parent_branch {
            continue;
        }
        if !contains(
            repository,
            &child.binding.last_seen_head_oid,
            &lower.binding.last_seen_head_oid,
        )? {
            return Err(refused(&lower.branch_name));
        }
        child = lower;
    }
    Ok(())
}

fn move_onto_trunk(
    preview: &StackLandPreview,
    plan: &StackLandRequest,
    provider: &dyn StackLandProvider,
    completed: &mut StackLandResult,
) -> Result<()> {
    let request = open_request(plan, provider)?;
    if let Some(native) = &request.native_stack {
        if plan.native_stack_number != Some(native.number) {
            return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
        }
        if let Some(error) = write_failure(provider.unstack(&plan.binding, native.number)) {
            return Err(error);
        }
        completed.unstacked = true;
    }
    let request = open_request(plan, provider)?;
    if request.target.ref_name != preview.trunk_branch {
        if request.target.ref_name != plan.current_base {
            return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
        }
        if let Some(error) = write_failure(provider.retarget(&plan.binding, &preview.trunk_branch))
        {
            return Err(error);
        }
    }
    if open_request(plan, provider)?.target.ref_name != preview.trunk_branch {
        return Err(Error::Validation { reason: REQUEST_CHANGED.to_owned() });
    }
    completed.retargeted = plan.current_base != preview.trunk_branch;
    Ok(())
}

fn await_provider(completed: &mut StackLandResult) {
    completed.settling = true;
    completed.state = StackLandState::Queued;
}

fn queue_step(
    repo_path: &str,
    preview: &StackLandPreview,
    plan: &StackLandRequest,
    provider: &dyn StackLandProvider,
    completed: &mut StackLandResult,
) -> Result<()> {
    let changed = || Error::Validation { reason: REQUEST_CHANGED.to_owned() };
    let request = provider.request(&plan.binding)?;
    if !request_matches(plan, &request) {
        return Err(changed());
    }
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)
            .map_err(|error| missing_worktree_error(repo_path, error))?;
    let trunk_tip = provider.trunk_tip(&plan.binding, &preview.trunk_branch)?;
    git_engine::CommitAncestry::is_ancestor(&repository, &trunk_tip, &trunk_tip).map_err(|_| {
        rejection(StackRejection::LandTrunkUnavailable {
            remote: preview.remote_name.clone(),
            trunk_branch: preview.trunk_branch.clone(),
        })
    })?;
    let mut standing = provider.queue_standing(&plan.binding, &preview.trunk_branch)?;
    match request.state {
        ChangeRequestState::Merged
            if matches!(
                standing,
                MergeQueueStanding::Merging | MergeQueueStanding::MergedUnsettled { .. }
            ) =>
        {
            await_provider(completed);
            return Ok(());
        }
        ChangeRequestState::Merged => {
            let landed = contains(&repository, &trunk_tip, &plan.binding.last_seen_head_oid)?
                || match standing {
                    MergeQueueStanding::Merged { commit }
                    | MergeQueueStanding::MergedUnproven { commit, .. }
                    | MergeQueueStanding::MergedOutsideQueue { commit } => {
                        contains(&repository, &trunk_tip, &commit)?
                    }
                    _ => false,
                };
            if !landed {
                return Err(rejection(StackRejection::LandLayerNotOnTrunk {
                    branch_name: plan.branch_name.clone(),
                    number: plan.binding.change_request_number,
                    trunk_branch: preview.trunk_branch.clone(),
                }));
            }
            completed.state = StackLandState::Merged;
            return Ok(());
        }
        ChangeRequestState::Open => {}
        ChangeRequestState::Closed | ChangeRequestState::Locked => {
            return Err(Error::Validation { reason: REQUEST_NOT_OPEN.to_owned() });
        }
    }
    completed.retargeted = plan.current_base != preview.trunk_branch
        && request.target.ref_name == preview.trunk_branch;
    let movable = !matches!(
        standing,
        MergeQueueStanding::NotRequired
            | MergeQueueStanding::Removed { .. }
            | MergeQueueStanding::Queued { .. }
            | MergeQueueStanding::Merging
            | MergeQueueStanding::Merged { .. }
            | MergeQueueStanding::MergedUnsettled { .. }
    );
    if movable {
        ensure_only_own_commits(&repository, preview, plan, &trunk_tip)?;
        if request.native_stack.is_some() || request.target.ref_name != preview.trunk_branch {
            move_onto_trunk(preview, plan, provider, completed)?;
            standing = provider.queue_standing(&plan.binding, &preview.trunk_branch)?;
        }
    }
    match standing {
        MergeQueueStanding::NotRequired => {
            return Err(Error::Validation { reason: QUEUE_NOT_REQUIRED.to_owned() });
        }
        MergeQueueStanding::Removed { reason } => return Err(removed(plan, reason)),
        MergeQueueStanding::ChecksPending => {
            return Err(rejection(StackRejection::LandChecksPending {
                branch_name: plan.branch_name.clone(),
                number: plan.binding.change_request_number,
            }));
        }
        MergeQueueStanding::Conflicting => {
            return Err(rejection(StackRejection::LandLayerConflicts {
                branch_name: plan.branch_name.clone(),
                number: plan.binding.change_request_number,
                trunk_branch: preview.trunk_branch.clone(),
            }));
        }
        MergeQueueStanding::Merging
        | MergeQueueStanding::Merged { .. }
        | MergeQueueStanding::MergedUnsettled { .. } => {
            await_provider(completed);
            return Ok(());
        }
        MergeQueueStanding::MergedUnproven { .. }
        | MergeQueueStanding::MergedOutsideQueue { .. } => {
            return Err(changed());
        }
        MergeQueueStanding::Queued { position } => completed.queue_position = Some(position),
        MergeQueueStanding::Absent => {
            if let Some(error) = write_failure(provider.enqueue(&plan.binding)) {
                return Err(error);
            }
        }
    }
    completed.state = StackLandState::Queued;
    Ok(())
}

fn run_land(
    repo_path: &str,
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
    recovering: bool,
) -> Result<StackLandReceipt> {
    validate_preview_uniqueness(preview)?;
    let first = preview.requests_bottom_to_top.first().ok_or_else(|| {
        rejection(StackRejection::LandEmpty { stack_id: preview.stack_id.as_str().to_owned() })
    })?;
    if !preview.merge_queue {
        ensure_live_trunk(repo_path, preview, &first.binding, provider)?;
    }
    let mut results_bottom_to_top = Vec::with_capacity(preview.requests_bottom_to_top.len());
    let mut recoverable = false;
    let mut failure = None;
    let mut cause = None;
    let mut restack_needed = false;
    let mut trunk_missing = false;
    for plan in &preview.requests_bottom_to_top {
        let settled = match plan.state {
            ProviderRequestState::Merged => Some(StackLandState::Merged),
            ProviderRequestState::Closed => Some(StackLandState::Closed),
            _ => None,
        };
        if let Some(state) = settled.filter(|_| !preview.merge_queue && !recovering) {
            results_bottom_to_top.push(result(plan, state));
            continue;
        }
        let mut completed = result(plan, StackLandState::Uncertain);
        let step = if preview.merge_queue {
            queue_step(repo_path, preview, plan, provider, &mut completed)
        } else {
            land_step(repo_path, preview, plan, provider, recovering, &mut completed)
        };
        match step {
            Ok(()) => {
                let waiting = completed.state == StackLandState::Queued;
                recoverable |= waiting || completed.state == StackLandState::NotMerged;
                results_bottom_to_top.push(completed);
                if waiting {
                    break;
                }
            }
            Err(error) if error.is_repository_unavailable() => {
                return Err(error);
            }
            Err(error) => {
                if stopped_before_an_unknown_outcome(&error) {
                    completed.state = StackLandState::Stopped;
                }
                results_bottom_to_top.push(completed);
                restack_needed = matches!(
                    error,
                    Error::Stack { reason: StackRejection::LandLayerCarriesLower { .. } }
                );
                trunk_missing = matches!(
                    error,
                    Error::Stack { reason: StackRejection::LandTrunkUnavailable { .. } }
                );
                recoverable = true;
                failure = Some(error.to_string());
                if let Error::Stack { reason } = error {
                    cause = Some(reason);
                }
                break;
            }
        }
    }
    for plan in preview.requests_bottom_to_top.iter().skip(results_bottom_to_top.len()) {
        results_bottom_to_top.push(result(plan, StackLandState::Pending));
    }
    Ok(StackLandReceipt {
        stack_id: preview.stack_id.clone(),
        results_bottom_to_top,
        recoverable,
        failure,
        cause,
        restack_needed,
        trunk_missing,
    })
}

fn stopped_before_an_unknown_outcome(error: &Error) -> bool {
    matches!(
        error,
        Error::Stack {
            reason: StackRejection::LandChecksPending { .. }
                | StackRejection::LandLayerConflicts { .. }
                | StackRejection::LandLayerCarriesLower { .. }
                | StackRejection::LandLayerNotOnTrunk { .. }
                | StackRejection::LandWriteNotListed { .. }
                | StackRejection::LandStopped { .. }
                | StackRejection::LandMergedPastQueue { .. }
        }
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StackLandAction {
    Unstack,
    Retarget,
    Enqueue,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandWrite {
    pub branch_name: String,
    pub change_request_number: u64,
    pub action: StackLandAction,
    pub later: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandApproval {
    pub preview: StackLandPreview,
    pub writes: Vec<StackLandWrite>,
    pub queued: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct StackLandStop(Arc<AtomicBool>);

impl StackLandStop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl PartialEq for StackLandStop {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for StackLandStop {}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StackLandRun {
    pub receipt: StackLandReceipt,
    pub approval: StackLandApproval,
    pub remembered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackLandRehearsal {
    pub queued: Option<u64>,
    pub writes: Vec<StackLandWrite>,
    pub stop: Option<String>,
    pub cause: Option<StackRejection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackLandOffer {
    pub preview: StackLandPreview,
    pub rehearsal: StackLandRehearsal,
}

#[derive(Default, Clone)]
struct Rehearsed {
    unstacked: bool,
    target: Option<String>,
    closed: bool,
}

#[derive(Default)]
struct Rehearsal {
    requests: BTreeMap<u64, Rehearsed>,
    writes: Vec<(u64, StackLandAction)>,
}

struct RehearsingProvider<'a> {
    inner: &'a dyn StackLandProvider,
    rehearsal: Mutex<Rehearsal>,
}

impl RehearsingProvider<'_> {
    fn rehearsal(&self) -> Result<MutexGuard<'_, Rehearsal>> {
        self.rehearsal
            .lock()
            .map_err(|_| Error::Validation { reason: REHEARSAL_UNAVAILABLE.to_owned() })
    }

    fn record(&self, binding: &StackProviderBinding, action: StackLandAction) -> Result<()> {
        let number = binding.change_request_number;
        let mut rehearsal = self.rehearsal()?;
        rehearsal.writes.push((number, action));
        let request = rehearsal.requests.entry(number).or_default();
        match action {
            StackLandAction::Unstack => request.unstacked = true,
            StackLandAction::Close => request.closed = true,
            StackLandAction::Retarget | StackLandAction::Enqueue => {}
        }
        Ok(())
    }
}

impl StackLandProvider for RehearsingProvider<'_> {
    fn request(&self, binding: &StackProviderBinding) -> Result<ChangeRequest> {
        let mut request = self.inner.request(binding)?;
        if let Some(rehearsed) = self.rehearsal()?.requests.get(&binding.change_request_number) {
            if rehearsed.unstacked {
                request.native_stack = None;
            }
            if let Some(target) = &rehearsed.target {
                request.target.ref_name.clone_from(target);
            }
            if rehearsed.closed {
                request.state = ChangeRequestState::Closed;
            }
        }
        Ok(request)
    }

    fn trunk_tip(&self, binding: &StackProviderBinding, branch: &str) -> Result<String> {
        self.inner.trunk_tip(binding, branch)
    }

    fn unstack(
        &self,
        binding: &StackProviderBinding,
        stack_number: u64,
    ) -> Result<WriteOutcome<ProviderStack>> {
        self.record(binding, StackLandAction::Unstack)?;
        Ok(WriteOutcome::Confirmed(ProviderStack {
            number: stack_number,
            base_ref: binding.target_branch.clone(),
            open: false,
            pull_requests: Vec::new(),
        }))
    }

    fn close(
        &self,
        binding: &StackProviderBinding,
        _head_oid: &str,
        _expected_base: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        self.record(binding, StackLandAction::Close)?;
        Ok(WriteOutcome::Confirmed(self.request(binding)?))
    }

    fn queue_standing(
        &self,
        binding: &StackProviderBinding,
        trunk_branch: &str,
    ) -> Result<MergeQueueStanding> {
        self.inner.queue_standing(binding, trunk_branch)
    }

    fn retarget(
        &self,
        binding: &StackProviderBinding,
        target_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        self.record(binding, StackLandAction::Retarget)?;
        self.rehearsal()?.requests.entry(binding.change_request_number).or_default().target =
            Some(target_branch.to_owned());
        Ok(WriteOutcome::Confirmed(self.request(binding)?))
    }

    fn enqueue(&self, binding: &StackProviderBinding) -> Result<WriteOutcome<()>> {
        self.record(binding, StackLandAction::Enqueue)?;
        Ok(WriteOutcome::Confirmed(()))
    }
}

struct ListedProvider<'a> {
    inner: &'a dyn StackLandProvider,
    store: &'a store::SqlStore,
    started: &'a StackLandApproval,
    remaining: Mutex<Vec<StackLandWrite>>,
    stop: &'a StackLandStop,
    queued: Option<u64>,
}

impl ListedProvider<'_> {
    fn take(&self, binding: &StackProviderBinding, action: StackLandAction) -> Result<()> {
        let number = binding.change_request_number;
        let write = || format!("{action:?}").to_lowercase();
        if self.stop.is_stopped() {
            return Err(rejection(StackRejection::LandStopped { number, write: write() }));
        }
        let mut remaining = self
            .remaining
            .lock()
            .map_err(|_| Error::Validation { reason: REHEARSAL_UNAVAILABLE.to_owned() })?;
        let listed = remaining
            .iter()
            .position(|write| write.change_request_number == number && write.action == action)
            .ok_or_else(|| {
                rejection(StackRejection::LandWriteNotListed { number, write: write() })
            })?;
        remember_landing(self.store, self.started)?;
        remaining.remove(listed);
        Ok(())
    }
}

impl StackLandProvider for ListedProvider<'_> {
    fn request(&self, binding: &StackProviderBinding) -> Result<ChangeRequest> {
        self.inner.request(binding)
    }

    fn trunk_tip(&self, binding: &StackProviderBinding, branch: &str) -> Result<String> {
        self.inner.trunk_tip(binding, branch)
    }

    fn unstack(
        &self,
        binding: &StackProviderBinding,
        stack_number: u64,
    ) -> Result<WriteOutcome<ProviderStack>> {
        self.take(binding, StackLandAction::Unstack)?;
        self.inner.unstack(binding, stack_number)
    }

    fn close(
        &self,
        binding: &StackProviderBinding,
        head_oid: &str,
        expected_base: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        self.take(binding, StackLandAction::Close)?;
        self.inner.close(binding, head_oid, expected_base)
    }

    fn queue_standing(
        &self,
        binding: &StackProviderBinding,
        trunk_branch: &str,
    ) -> Result<MergeQueueStanding> {
        let standing = self.inner.queue_standing(binding, trunk_branch)?;
        let number = binding.change_request_number;
        if self.queued != Some(number) {
            return Ok(match standing {
                MergeQueueStanding::MergedUnsettled { commit } => {
                    MergeQueueStanding::Merged { commit }
                }
                standing => standing,
            });
        }
        let event = match &standing {
            MergeQueueStanding::MergedUnproven { removal: Some(reason), .. } => {
                format!("removed, {reason}")
            }
            MergeQueueStanding::MergedUnproven { removal: None, .. }
            | MergeQueueStanding::MergedOutsideQueue { .. } => NO_QUEUE_EVENT.to_owned(),
            _ => return Ok(standing),
        };
        Err(rejection(StackRejection::LandMergedPastQueue { number, event }))
    }

    fn retarget(
        &self,
        binding: &StackProviderBinding,
        target_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        self.take(binding, StackLandAction::Retarget)?;
        self.inner.retarget(binding, target_branch)
    }

    fn enqueue(&self, binding: &StackProviderBinding) -> Result<WriteOutcome<()>> {
        self.take(binding, StackLandAction::Enqueue)?;
        self.inner.enqueue(binding)
    }
}

fn run_listed(
    store: &store::SqlStore,
    approval: StackLandApproval,
    provider: &dyn StackLandProvider,
    stop: &StackLandStop,
    run: impl FnOnce(&StackLandPreview, &dyn StackLandProvider) -> Result<StackLandReceipt>,
) -> Result<StackLandRun> {
    let started = approval.clone();
    let StackLandApproval { preview, writes, queued } = approval;
    let listed = writes.len();
    let held = ListedProvider {
        inner: provider,
        store,
        started: &started,
        remaining: Mutex::new(writes),
        stop,
        queued,
    };
    let receipt = run(&preview, &held)?;
    let writes = held
        .remaining
        .into_inner()
        .map_err(|_| Error::Validation { reason: REHEARSAL_UNAVAILABLE.to_owned() })?;
    let waiting = receipt
        .results_bottom_to_top
        .iter()
        .find(|result| result.state == StackLandState::Queued)
        .map(|result| result.change_request_number);
    let under_way = waiting.is_some() || writes.len() < listed;
    let queued = waiting.or(queued);
    let approval = StackLandApproval { preview, writes, queued };
    let landed = receipt.failure.is_none()
        && receipt
            .results_bottom_to_top
            .iter()
            .all(|result| matches!(result.state, StackLandState::Merged | StackLandState::Closed));
    if landed {
        forget_landing(store, &approval.preview)?;
    } else if under_way && !stop.is_stopped() {
        remember_landing(store, &approval)?;
    }
    let preview = &approval.preview;
    let remembered = store::stack_landing_remembered(
        store,
        &preview.repository_identity,
        preview.stack_id.as_str(),
    )?;
    Ok(StackLandRun { receipt, approval, remembered })
}

fn remember_landing(store: &store::SqlStore, approval: &StackLandApproval) -> Result<()> {
    let landing = serde_json::to_string(approval)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let preview = &approval.preview;
    store::remember_stack_landing(
        store,
        &preview.repository_identity,
        preview.stack_id.as_str(),
        &landing,
    )
}

fn forget_landing(store: &store::SqlStore, preview: &StackLandPreview) -> Result<()> {
    store::forget_stack_landing(store, &preview.repository_identity, preview.stack_id.as_str())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RememberedLanding {
    pub stack_id: StackId,
    pub state: std::result::Result<StackLandReceipt, String>,
}

pub type StoredLanding = (StackId, std::result::Result<StackLandApproval, String>);

pub fn remembered_stack_landings(
    store: &store::SqlStore,
    canonical: &Path,
) -> Result<Vec<StoredLanding>> {
    let identity = path_string(canonical)?;
    let mut landings = Vec::new();
    for (stack_id, landing) in store::remembered_stack_landings(store, &identity)? {
        let stack = block_on(store.load_stack(stack_id.clone(), identity.clone()))?;
        if stack.is_none_or(|stack| stack.nodes.is_empty()) {
            store::forget_stack_landing(store, &identity, &stack_id)?;
            continue;
        }
        let approval = landing
            .map_err(|error| error.to_string())
            .and_then(|landing| serde_json::from_str(&landing).map_err(|error| error.to_string()));
        landings.push((StackId::new(stack_id), approval));
    }
    Ok(landings)
}

pub fn stack_landing_remembered_impl(
    store: &store::SqlStore,
    canonical: &Path,
    stack_id: &str,
) -> Result<bool> {
    store::stack_landing_remembered(store, &path_string(canonical)?, stack_id)
}

pub fn forget_stack_landing_impl(
    store: &store::SqlStore,
    canonical: &Path,
    stack_id: &str,
) -> Result<()> {
    store::forget_stack_landing(store, &path_string(canonical)?, stack_id)
}

pub fn recall_with_provider(
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    let mut failure = None;
    let mut results_bottom_to_top = Vec::with_capacity(preview.requests_bottom_to_top.len());
    for plan in &preview.requests_bottom_to_top {
        let mut current = result(plan, StackLandState::NotMerged);
        match provider.request(&plan.binding)?.state {
            ChangeRequestState::Merged => current.state = StackLandState::Merged,
            ChangeRequestState::Closed | ChangeRequestState::Locked => {
                current.state = StackLandState::Closed;
            }
            ChangeRequestState::Open if preview.merge_queue => {
                match provider.queue_standing(&plan.binding, &preview.trunk_branch)? {
                    MergeQueueStanding::Queued { position } => {
                        current.state = StackLandState::Queued;
                        current.queue_position = Some(position);
                    }
                    MergeQueueStanding::Merging | MergeQueueStanding::MergedUnsettled { .. } => {
                        current.state = StackLandState::Queued;
                        current.settling = true;
                    }
                    MergeQueueStanding::Removed { reason } => {
                        failure = Some(removed(plan, reason).to_string());
                    }
                    _ => {}
                }
            }
            ChangeRequestState::Open => {}
        }
        results_bottom_to_top.push(current);
    }
    Ok(StackLandReceipt {
        stack_id: preview.stack_id.clone(),
        results_bottom_to_top,
        recoverable: true,
        failure,
        cause: None,
        restack_needed: false,
        trunk_missing: false,
    })
}

pub fn recall_stack_landing_impl(
    store: &store::SqlStore,
    provider: &dyn SubmissionProvider,
    approval: &StackLandApproval,
) -> Result<StackLandReceipt> {
    let preview = &approval.preview;
    let identity = &preview.repository_identity;
    let stack = block_on(load_stack(store, identity, preview.stack_id.as_str()))?;
    let repositories = block_on(bound_repositories(store, provider, &stack))?;
    recall_with_provider(preview, &ConnectedStackLandProvider::new(repositories))
}

fn removed(plan: &StackLandRequest, reason: Option<String>) -> Error {
    let number = plan.binding.change_request_number;
    let detail = match reason {
        Some(reason) => format!("{QUEUE_REMOVED}: {reason}"),
        None => QUEUE_REMOVED.to_owned(),
    };
    rejection(StackRejection::LandQueueRemoved { detail, number })
}

pub fn confirm_listed_with_provider(
    repo_path: &str,
    store: &store::SqlStore,
    approval: StackLandApproval,
    provider: &dyn StackLandProvider,
    stop: &StackLandStop,
) -> Result<StackLandRun> {
    run_listed(store, approval, provider, stop, |preview, held| {
        confirm_with_provider(repo_path, store, preview, held)
    })
}

pub fn recover_listed_with_provider(
    repo_path: &str,
    store: &store::SqlStore,
    approval: StackLandApproval,
    provider: &dyn StackLandProvider,
    stop: &StackLandStop,
) -> Result<StackLandRun> {
    run_listed(store, approval, provider, stop, |preview, held| {
        recover_with_store(repo_path, store, preview, held)
    })
}

pub fn require_layer_merged_into_trunk(
    repo_path: &str,
    stack: &Stack,
    branch_name: &str,
    provider: &dyn StackLandProvider,
) -> Result<()> {
    let not_merged = || {
        rejection(StackRejection::LayerNotMergedAtBottom { branch_name: branch_name.to_owned() })
    };
    let binding = stack
        .nodes
        .iter()
        .find(|node| node.branch_name == branch_name)
        .and_then(|node| node.provider_binding.as_ref())
        .ok_or_else(not_merged)?;
    let request = provider.request(binding)?;
    if request.state != ChangeRequestState::Merged {
        return Err(not_merged());
    }
    let not_on_trunk = || {
        rejection(StackRejection::LandLayerNotOnTrunk {
            branch_name: branch_name.to_owned(),
            number: binding.change_request_number,
            trunk_branch: stack.trunk_branch.clone(),
        })
    };
    if request.target.ref_name != stack.trunk_branch {
        return Err(not_on_trunk());
    }
    let commit = match provider.queue_standing(binding, &stack.trunk_branch)? {
        MergeQueueStanding::Merged { commit }
        | MergeQueueStanding::MergedUnsettled { commit }
        | MergeQueueStanding::MergedUnproven { commit, .. }
        | MergeQueueStanding::MergedOutsideQueue { commit } => commit,
        _ => return Err(not_on_trunk()),
    };
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)
            .map_err(|error| missing_worktree_error(repo_path, error))?;
    let trunk_tip = repository.branch_tip(&stack.trunk_branch)?;
    if !contains(&repository, &trunk_tip, &commit)? {
        return Err(not_on_trunk());
    }
    Ok(())
}

pub fn require_layer_merged_impl(
    store: &store::SqlStore,
    provider: &dyn SubmissionProvider,
    repo_path: &str,
    stack: &Stack,
    branch_name: &str,
) -> Result<()> {
    let repositories = block_on(bound_repositories(store, provider, stack))?;
    let connected = ConnectedStackLandProvider::new(repositories);
    require_layer_merged_into_trunk(repo_path, stack, branch_name, &connected)
}

fn listed_write(plan: &StackLandRequest, action: StackLandAction, later: bool) -> StackLandWrite {
    StackLandWrite {
        branch_name: plan.branch_name.clone(),
        change_request_number: plan.binding.change_request_number,
        action,
        later,
    }
}

pub fn rehearse_with_provider(
    repo_path: &str,
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandRehearsal> {
    let rehearsing =
        RehearsingProvider { inner: provider, rehearsal: Mutex::new(Rehearsal::default()) };
    let receipt = run_land(repo_path, preview, &rehearsing, false)?;
    let mut writes = Vec::new();
    for (number, action) in &rehearsing.rehearsal()?.writes {
        let plan = preview
            .requests_bottom_to_top
            .iter()
            .find(|plan| plan.binding.change_request_number == *number)
            .ok_or_else(|| preview_stale(preview))?;
        writes.push(listed_write(plan, *action, false));
    }
    if preview.merge_queue && receipt.failure.is_none() {
        for (plan, result) in
            preview.requests_bottom_to_top.iter().zip(&receipt.results_bottom_to_top)
        {
            if result.state != StackLandState::Pending {
                continue;
            }
            if plan.native_stack_number.is_some() {
                writes.push(listed_write(plan, StackLandAction::Unstack, true));
            }
            if plan.current_base != preview.trunk_branch {
                writes.push(listed_write(plan, StackLandAction::Retarget, true));
            }
            writes.push(listed_write(plan, StackLandAction::Enqueue, true));
        }
    }
    let queued = receipt
        .results_bottom_to_top
        .iter()
        .filter(|result| result.state == StackLandState::Queued)
        .map(|result| result.change_request_number)
        .find(|number| {
            writes.iter().all(|write| write.change_request_number != *number || write.later)
        });
    Ok(StackLandRehearsal { queued, writes, stop: receipt.failure, cause: receipt.cause })
}

pub fn rehearse_stack_land_impl(
    store: &store::SqlStore,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    working_path: &Path,
    preview: &StackLandPreview,
) -> Result<StackLandRehearsal> {
    let identity = path_string(canonical)?;
    let repo_path = path_string(working_path)?;
    let stack = block_on(load_stack(store, &identity, preview.stack_id.as_str()))?;
    validate_repository_identity(&stack, &identity, &repo_path, PREVIEW_COMMAND)?;
    let repositories = block_on(bound_repositories(store, provider, &stack))?;
    rehearse_with_provider(&repo_path, preview, &ConnectedStackLandProvider::new(repositories))
}

pub fn read_land_layer_impl(
    store: &store::SqlStore,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    working_path: &Path,
    preview: &StackLandPreview,
    number: u64,
) -> Result<ChangeRequest> {
    let identity = path_string(canonical)?;
    let repo_path = path_string(working_path)?;
    let stack = block_on(load_stack(store, &identity, preview.stack_id.as_str()))?;
    validate_repository_identity(&stack, &identity, &repo_path, PREVIEW_COMMAND)?;
    let plan = preview
        .requests_bottom_to_top
        .iter()
        .find(|plan| plan.binding.change_request_number == number)
        .ok_or_else(|| preview_stale(preview))?;
    let repositories = block_on(bound_repositories(store, provider, &stack))?;
    ConnectedStackLandProvider::new(repositories).request(&plan.binding)
}

pub fn confirm_rehearsed_stack_land_impl(
    store: Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    working_path: &Path,
    offer: StackLandOffer,
    stop: &StackLandStop,
) -> Result<StackLandRun> {
    let now = rehearse_stack_land_impl(&store, provider, canonical, working_path, &offer.preview)?;
    if now != offer.rehearsal {
        return Err(preview_stale(&offer.preview));
    }
    let approval = StackLandApproval {
        preview: offer.preview,
        writes: offer.rehearsal.writes,
        queued: offer.rehearsal.queued,
    };
    confirm_stack_land_impl(store, provider, canonical, working_path, approval, stop)
}

pub fn land_with_provider(
    repo_path: &str,
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    run_land(repo_path, preview, provider, false)
}

pub fn recover_with_provider(
    repo_path: &str,
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    run_land(repo_path, preview, provider, true)
}

fn persist_landed(
    store: &store::SqlStore,
    preview: &StackLandPreview,
    receipt: &StackLandReceipt,
    expected: store::StackWithImport,
) -> Result<()> {
    validate_preview_nodes(&stack_with_import_to_dto(expected.clone())?, preview)?;
    let mut replacement = expected.stack.clone();
    let all_merged = receipt.results_bottom_to_top.len() == preview.requests_bottom_to_top.len()
        && receipt
            .results_bottom_to_top
            .iter()
            .all(|result| matches!(result.state, StackLandState::Merged | StackLandState::Closed));
    if all_merged {
        replacement.nodes.clear();
        replacement.edges.clear();
        replacement.native_chain_overrides.clear();
        replacement.frozen_branches.clear();
    } else {
        for result in &receipt.results_bottom_to_top {
            if matches!(result.state, StackLandState::Merged | StackLandState::Closed)
                || result.retargeted
            {
                let binding = replacement
                    .nodes
                    .iter_mut()
                    .find(|node| node.branch_name == result.branch_name)
                    .and_then(|node| node.provider_binding.as_mut())
                    .ok_or_else(|| preview_stale(preview))?;
                if matches!(result.state, StackLandState::Merged | StackLandState::Closed) {
                    binding.state = store::StoredProviderRequestState::Merged;
                }
                let merged_by_queue = preview.merge_queue && result.state == StackLandState::Merged;
                if result.retargeted || merged_by_queue {
                    binding.target_branch = preview.trunk_branch.clone();
                }
            }
        }
    }
    replacement.updated_at_unix_ms = now_unix_ms()?;
    block_on(store.replace_stack_if_unchanged(expected, replacement))
}

fn landing_store_snapshot(
    store: &store::SqlStore,
    preview: &StackLandPreview,
    check_revision: bool,
) -> Result<store::StackWithImport> {
    if block_on(store.stack_operation_in_flight(
        preview.repository_identity.clone(),
        preview.stack_id.as_str().to_owned(),
    ))?
    .is_some()
    {
        return Err(rejection(StackRejection::IncompleteOperationsBlockWrite {
            stack_id: preview.stack_id.as_str().to_owned(),
        }));
    }
    if check_revision
        && Some(block_on(store.stack_revision(preview.repository_identity.clone()))?)
            != preview.store_revision
    {
        return Err(preview_stale(preview));
    }
    let expected = block_on(store.load_stack_with_import(
        preview.stack_id.as_str().to_owned(),
        preview.repository_identity.clone(),
    ))?
    .ok_or_else(|| preview_stale(preview))?;
    let stack = stack_with_import_to_dto(expected.clone())?;
    validate_recovery_preview(&stack, preview)?;
    if check_revision
        && preview.requests_bottom_to_top.iter().any(|plan| {
            !stack.nodes.iter().any(|node| {
                node.branch_name == plan.branch_name
                    && node.provider_binding.as_ref() == Some(&plan.binding)
            })
        })
    {
        return Err(preview_stale(preview));
    }
    Ok(expected)
}

fn persist_or_receipt(
    store: &store::SqlStore,
    preview: &StackLandPreview,
    mut receipt: StackLandReceipt,
    expected: store::StackWithImport,
) -> StackLandReceipt {
    if let Err(error) = persist_landed(store, preview, &receipt, expected) {
        receipt.recoverable = true;
        receipt.failure = Some(error.to_string());
        receipt.cause = None;
    }
    receipt
}

pub fn confirm_with_provider(
    repo_path: &str,
    store: &store::SqlStore,
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    let expected = landing_store_snapshot(store, preview, true)?;
    let receipt = land_with_provider(repo_path, preview, provider)?;
    Ok(persist_or_receipt(store, preview, receipt, expected))
}

pub fn recover_with_store(
    repo_path: &str,
    store: &store::SqlStore,
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    let observed = block_on(store.load_stack_with_import(
        preview.stack_id.as_str().to_owned(),
        preview.repository_identity.clone(),
    ))?
    .ok_or_else(|| preview_stale(preview))?;
    let observed_stack = stack_with_import_to_dto(observed.clone())?;
    validate_preview_uniqueness(preview)?;
    let identity_matches = observed_stack.id == preview.stack_id
        && observed_stack.repository_identity == preview.repository_identity
        && observed_stack.trunk_branch == preview.trunk_branch;
    if identity_matches && observed_stack.nodes.is_empty() {
        return Ok(landed_receipt(preview));
    }
    validate_recovery_preview(&observed_stack, preview)?;
    if identity_matches
        && observed_stack.nodes.iter().all(|node| {
            node.provider_binding
                .as_ref()
                .is_some_and(|binding| binding.state == ProviderRequestState::Merged)
        })
    {
        return Ok(landed_receipt(preview));
    }
    let expected = landing_store_snapshot(store, preview, false)?;
    if preview.merge_queue {
        let stack = stack_with_import_to_dto(expected.clone())?;
        let current = preview_with_provider(repo_path, &stack, &preview.remote_name, provider)?;
        if !same_queue_plan(preview, &current) {
            return Err(preview_stale(preview));
        }
    }
    let receipt = recover_with_provider(repo_path, preview, provider)?;
    Ok(persist_or_receipt(store, preview, receipt, expected))
}

fn same_queue_plan(preview: &StackLandPreview, current: &StackLandPreview) -> bool {
    current.merge_queue
        && current.trunk_branch == preview.trunk_branch
        && current.requests_bottom_to_top.len() == preview.requests_bottom_to_top.len()
        && preview.requests_bottom_to_top.iter().zip(&current.requests_bottom_to_top).all(
            |(seen, fresh)| {
                seen.branch_name == fresh.branch_name
                    && seen.parent_branch == fresh.parent_branch
                    && seen.fork_oid == fresh.fork_oid
                    && seen.source_repository_id == fresh.source_repository_id
                    && same_binding_identity(&seen.binding, &fresh.binding)
                    && (fresh.current_base == seen.current_base
                        || fresh.current_base == preview.trunk_branch)
                    && (fresh.native_stack_number.is_none()
                        || fresh.native_stack_number == seen.native_stack_number)
            },
        )
}

fn landed_receipt(preview: &StackLandPreview) -> StackLandReceipt {
    StackLandReceipt {
        stack_id: preview.stack_id.clone(),
        results_bottom_to_top: preview
            .requests_bottom_to_top
            .iter()
            .map(|plan| StackLandResult {
                branch_name: plan.branch_name.clone(),
                change_request_number: plan.binding.change_request_number,
                state: StackLandState::Merged,
                unstacked: plan.native_stack_number.is_some(),
                retargeted: false,
                queue_position: None,
                settling: false,
            })
            .collect(),
        recoverable: false,
        failure: None,
        cause: None,
        restack_needed: false,
        trunk_missing: false,
    }
}

fn validate_recovery_preview(stack: &Stack, preview: &StackLandPreview) -> Result<()> {
    let matches = stack.id == preview.stack_id
        && stack.repository_identity == preview.repository_identity
        && stack.trunk_branch == preview.trunk_branch;
    if !matches {
        return Err(preview_stale(preview));
    }
    validate_preview_nodes(stack, preview)?;
    let mut below = BTreeSet::from([preview.trunk_branch.as_str()]);
    for plan in &preview.requests_bottom_to_top {
        let parent_is_below = stack.edges.iter().any(|edge| {
            edge.primary
                && edge.child_branch == plan.branch_name
                && edge.parent_branch == plan.parent_branch
                && edge.fork_oid == plan.fork_oid
                && below.contains(edge.parent_branch.as_str())
        });
        if !parent_is_below {
            return Err(preview_stale(preview));
        }
        below.insert(plan.branch_name.as_str());
    }
    if preview.requests_bottom_to_top.iter().any(|plan| {
        !stack.nodes.iter().any(|node| {
            node.branch_name == plan.branch_name
                && node
                    .provider_binding
                    .as_ref()
                    .is_some_and(|binding| same_binding_identity(binding, &plan.binding))
        })
    }) {
        return Err(preview_stale(preview));
    }
    Ok(())
}

pub fn preview_stack_land_impl(
    store: &store::SqlStore,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    working_path: &Path,
    stack_id: &str,
) -> Result<StackLandPreview> {
    let identity = path_string(canonical)?;
    let repo_path = path_string(working_path)?;
    let stack = block_on(load_stack(store, &identity, stack_id))?;
    validate_repository_identity(&stack, &identity, &repo_path, PREVIEW_COMMAND)?;
    ensure_nonempty(&stack)?;
    let repositories = block_on(bound_repositories(store, provider, &stack))?;
    let remote =
        crate::stack_submission::submission_push_remote(&repo_path, &stack, &repositories)?;
    let mut preview = preview_with_provider(
        &repo_path,
        &stack,
        &remote,
        &ConnectedStackLandProvider::new(repositories),
    )?;
    preview.store_revision = Some(block_on(store.stack_revision(identity))?);
    Ok(preview)
}

pub fn confirm_stack_land_impl(
    store: Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    working_path: &Path,
    approval: StackLandApproval,
    stop: &StackLandStop,
) -> Result<StackLandRun> {
    let preview = &approval.preview;
    let identity = path_string(canonical)?;
    let repo_path = path_string(working_path)?;
    let stack = block_on(load_stack(&store, &identity, preview.stack_id.as_str()))?;
    validate_repository_identity(&stack, &identity, &repo_path, CONFIRM_COMMAND)?;
    ensure_nonempty(&stack)?;
    if stack.repository_identity != preview.repository_identity {
        return Err(rejection(StackRejection::RepositoryIdentityMismatch {
            command: CONFIRM_COMMAND.to_owned(),
            expected: identity,
            actual: preview.repository_identity.clone(),
        }));
    }
    let repositories = block_on(bound_repositories(&store, provider, &stack))?;
    let remote =
        crate::stack_submission::submission_push_remote(&repo_path, &stack, &repositories)?;
    let connected = ConnectedStackLandProvider::new(repositories);
    let mut current = preview_with_provider(&repo_path, &stack, &remote, &connected)?;
    current.store_revision = Some(block_on(store.stack_revision(identity))?);
    if current != *preview {
        return Err(preview_stale(preview));
    }
    confirm_listed_with_provider(&repo_path, &store, approval, &connected, stop)
}

pub fn recover_stack_land_impl(
    store: Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    working_path: &Path,
    approval: StackLandApproval,
    stop: &StackLandStop,
) -> Result<StackLandRun> {
    let preview = &approval.preview;
    let identity = path_string(canonical)?;
    let repo_path = path_string(working_path)?;
    let stack = block_on(load_stack(&store, &identity, preview.stack_id.as_str()))?;
    validate_repository_identity(&stack, &identity, &repo_path, RECOVER_COMMAND)?;
    if stack.repository_identity != preview.repository_identity {
        return Err(rejection(StackRejection::RepositoryIdentityMismatch {
            command: RECOVER_COMMAND.to_owned(),
            expected: identity,
            actual: preview.repository_identity.clone(),
        }));
    }
    let already_landed = stack.nodes.is_empty()
        || stack.nodes.iter().all(|node| {
            node.provider_binding
                .as_ref()
                .is_some_and(|binding| binding.state == ProviderRequestState::Merged)
        });
    if already_landed {
        return recover_listed_with_provider(
            &repo_path,
            &store,
            approval,
            &ConnectedStackLandProvider::new(BoundRepositories::default()),
            stop,
        );
    }
    validate_recovery_preview(&stack, preview)?;
    let repositories = block_on(bound_repositories(&store, provider, &stack))?;
    let connected = ConnectedStackLandProvider::new(repositories);
    recover_listed_with_provider(&repo_path, &store, approval, &connected, stop)
}
