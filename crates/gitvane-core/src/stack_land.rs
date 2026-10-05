use std::path::Path;
use std::sync::Arc;

use providers::contract::dto::{ChangeRequest, ChangeRequestState, ProviderStack, WriteOutcome};
use shared_errors::{Error, Result, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{Stack, StackId, StackProviderBinding};

use crate::stack_convert::stack_with_import_to_dto;
use crate::stack_journal::block_on;
use crate::stack_submission::{
    BoundRepositories, SubmissionProvider, bound_for, bound_repositories, load_stack, now_unix_ms,
};

const PREVIEW_COMMAND: &str = "preview_stack_land";
const CONFIRM_COMMAND: &str = "confirm_stack_land";
const RECOVER_COMMAND: &str = "recover_stack_land";
const REQUEST_CHANGED: &str = "stack land pull request changed since its binding was recorded";
const REQUEST_NOT_OPEN: &str = "stack land pull request is neither open nor merged";
const NON_UTF8_PATH: &str = "stack land repository path is not UTF-8";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandRequest {
    pub branch_name: String,
    pub binding: StackProviderBinding,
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandResult {
    pub branch_name: String,
    pub change_request_number: u64,
    pub state: StackLandState,
    pub unstacked: bool,
    pub retargeted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackLandReceipt {
    pub stack_id: StackId,
    pub results_bottom_to_top: Vec<StackLandResult>,
    pub recoverable: bool,
    pub failure: Option<String>,
}

pub trait StackLandProvider: Send + Sync {
    fn request(&self, binding: &StackProviderBinding) -> Result<ChangeRequest>;
    fn trunk_tip(&self, binding: &StackProviderBinding, branch: &str) -> Result<String>;
    fn unstack(
        &self,
        binding: &StackProviderBinding,
        stack_number: u64,
    ) -> Result<WriteOutcome<ProviderStack>>;
    fn retarget(
        &self,
        binding: &StackProviderBinding,
        head_oid: &str,
        trunk_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>>;
    fn close(
        &self,
        binding: &StackProviderBinding,
        head_oid: &str,
        trunk_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>>;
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

    fn retarget(
        &self,
        binding: &StackProviderBinding,
        head_oid: &str,
        trunk_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().retarget_change_request_base(
            &bound.identity,
            binding.change_request_number,
            head_oid,
            trunk_branch,
        ))
    }

    fn close(
        &self,
        binding: &StackProviderBinding,
        head_oid: &str,
        trunk_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let bound = bound_for(&self.repositories, binding)?;
        block_on(bound.connection.adapter().close_github_change_request(
            &bound.identity,
            binding.change_request_number,
            head_oid,
            trunk_branch,
        ))
    }
}

fn rejection(reason: StackRejection) -> Error {
    Error::Stack { reason }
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

pub fn preview_with_provider(
    repo_path: &str,
    stack: &Stack,
    remote_name: &str,
    provider: &dyn StackLandProvider,
) -> Result<StackLandPreview> {
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    let trunk_tip_oid = repository.land_containment(stack, remote_name)?;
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
            ChangeRequestState::Closed | ChangeRequestState::Locked => {
                return Err(Error::Validation { reason: REQUEST_NOT_OPEN.to_owned() });
            }
        };
        requests_bottom_to_top.push(StackLandRequest {
            branch_name: node.branch_name.clone(),
            binding: binding.clone(),
            source_repository_id: binding.remote_repository_id.clone(),
            current_base: request.target.ref_name,
            native_stack_number: request.native_stack.as_ref().map(|stack| stack.number),
            state,
        });
    }
    Ok(StackLandPreview {
        stack_id: stack.id.clone(),
        repository_identity: stack.repository_identity.clone(),
        remote_name: remote_name.to_owned(),
        trunk_branch: stack.trunk_branch.clone(),
        trunk_tip_oid,
        store_revision: None,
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
    }
}

fn write_failure<T>(outcome: Result<WriteOutcome<T>>) -> Option<String> {
    match outcome {
        Ok(WriteOutcome::Confirmed(_) | WriteOutcome::ConfirmedWithFault { .. }) => None,
        Ok(WriteOutcome::Uncertain { detail }) => Some(detail),
        Err(error) => Some(error.to_string()),
    }
}

fn ensure_live_trunk(preview: &StackLandPreview, provider: &dyn StackLandProvider) -> Result<()> {
    let binding = preview
        .requests_bottom_to_top
        .first()
        .map(|request| &request.binding)
        .ok_or_else(|| {
            rejection(StackRejection::LandEmpty { stack_id: preview.stack_id.as_str().to_owned() })
        })?;
    let live_tip = provider.trunk_tip(binding, &preview.trunk_branch).map_err(|_| {
        rejection(StackRejection::LandTrunkUnavailable {
            remote: preview.remote_name.clone(),
            trunk_branch: preview.trunk_branch.clone(),
        })
    })?;
    if live_tip != preview.trunk_tip_oid {
        return Err(rejection(StackRejection::LandPreviewStale {
            stack_id: preview.stack_id.as_str().to_owned(),
        }));
    }
    Ok(())
}

pub fn land_with_provider(
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    ensure_live_trunk(preview, provider)?;
    let mut results_bottom_to_top = Vec::with_capacity(preview.requests_bottom_to_top.len());
    let mut recoverable = false;
    let mut failure = None;
    for plan in &preview.requests_bottom_to_top {
        let mut completed = result(plan, StackLandState::Uncertain);
        if plan.state == ProviderRequestState::Merged {
            results_bottom_to_top.push(result(plan, StackLandState::Merged));
            continue;
        }
        match provider.request(&plan.binding) {
            Ok(request)
                if request_matches(plan, &request)
                    && request.state == ChangeRequestState::Open
                    && request.target.ref_name == plan.current_base
                    && request.native_stack.as_ref().map(|stack| stack.number)
                        == plan.native_stack_number => {}
            Ok(_) => {
                results_bottom_to_top.push(completed);
                recoverable = true;
                failure = Some(REQUEST_CHANGED.to_owned());
                break;
            }
            Err(error) => {
                results_bottom_to_top.push(completed);
                recoverable = true;
                failure = Some(error.to_string());
                break;
            }
        }
        if let Some(stack_number) = plan.native_stack_number {
            if let Some(detail) = write_failure(provider.unstack(&plan.binding, stack_number)) {
                results_bottom_to_top.push(completed);
                recoverable = true;
                failure = Some(detail);
                break;
            }
            completed.unstacked = true;
        }
        if plan.current_base != preview.trunk_branch {
            if let Some(detail) = write_failure(provider.retarget(
                &plan.binding,
                &plan.binding.last_seen_head_oid,
                &preview.trunk_branch,
            )) {
                results_bottom_to_top.push(completed);
                recoverable = true;
                failure = Some(detail);
                break;
            }
            completed.retargeted = true;
        }
        match provider.request(&plan.binding) {
            Ok(request) if request_matches(plan, &request) => {
                let request = if request.state == ChangeRequestState::Open
                    && request.target.ref_name == preview.trunk_branch
                    && request.head_oid == plan.binding.last_seen_head_oid
                {
                    match provider.close(
                        &plan.binding,
                        &plan.binding.last_seen_head_oid,
                        &preview.trunk_branch,
                    ) {
                        Ok(
                            WriteOutcome::Confirmed(closed)
                            | WriteOutcome::ConfirmedWithFault { value: closed, .. },
                        ) => closed,
                        Ok(WriteOutcome::Uncertain { detail }) => {
                            results_bottom_to_top.push(completed);
                            recoverable = true;
                            failure = Some(detail);
                            break;
                        }
                        Err(error) => {
                            results_bottom_to_top.push(completed);
                            recoverable = true;
                            failure = Some(error.to_string());
                            break;
                        }
                    }
                } else {
                    request
                };
                let state = match request.state {
                    ChangeRequestState::Merged => StackLandState::Merged,
                    ChangeRequestState::Closed => StackLandState::Closed,
                    _ => StackLandState::NotMerged,
                };
                if state == StackLandState::NotMerged {
                    recoverable = true;
                }
                completed.state = state;
                results_bottom_to_top.push(completed);
            }
            Ok(_) => {
                results_bottom_to_top.push(completed);
                recoverable = true;
                failure = Some(REQUEST_CHANGED.to_owned());
                break;
            }
            Err(error) => {
                results_bottom_to_top.push(completed);
                recoverable = true;
                failure = Some(error.to_string());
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
    })
}

pub fn recover_with_provider(
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    ensure_live_trunk(preview, provider)?;
    let mut results_bottom_to_top = Vec::with_capacity(preview.requests_bottom_to_top.len());
    let mut recoverable = false;
    let mut failure = None;
    for plan in &preview.requests_bottom_to_top {
        match provider.request(&plan.binding) {
            Ok(request) if request_matches(plan, &request) => {
                let request = if request.state == ChangeRequestState::Open
                    && request.target.ref_name == preview.trunk_branch
                    && request.head_oid == plan.binding.last_seen_head_oid
                {
                    match provider.close(
                        &plan.binding,
                        &plan.binding.last_seen_head_oid,
                        &preview.trunk_branch,
                    ) {
                        Ok(
                            WriteOutcome::Confirmed(closed)
                            | WriteOutcome::ConfirmedWithFault { value: closed, .. },
                        ) => closed,
                        Ok(WriteOutcome::Uncertain { detail }) => {
                            results_bottom_to_top.push(result(plan, StackLandState::Uncertain));
                            recoverable = true;
                            failure = Some(detail);
                            continue;
                        }
                        Err(error) => {
                            results_bottom_to_top.push(result(plan, StackLandState::Uncertain));
                            recoverable = true;
                            failure = Some(error.to_string());
                            continue;
                        }
                    }
                } else {
                    request
                };
                let state = match request.state {
                    ChangeRequestState::Merged => StackLandState::Merged,
                    ChangeRequestState::Closed => StackLandState::Closed,
                    _ => StackLandState::NotMerged,
                };
                if state == StackLandState::NotMerged {
                    recoverable = true;
                }
                let mut observed = result(plan, state);
                observed.unstacked =
                    plan.native_stack_number.is_some() && request.native_stack.is_none();
                observed.retargeted = plan.current_base != preview.trunk_branch
                    && request.target.ref_name == preview.trunk_branch;
                results_bottom_to_top.push(observed);
            }
            Ok(_) => {
                results_bottom_to_top.push(result(plan, StackLandState::Uncertain));
                recoverable = true;
                failure = Some(REQUEST_CHANGED.to_owned());
            }
            Err(error) => {
                results_bottom_to_top.push(result(plan, StackLandState::Uncertain));
                recoverable = true;
                failure = Some(error.to_string());
            }
        }
    }
    Ok(StackLandReceipt {
        stack_id: preview.stack_id.clone(),
        results_bottom_to_top,
        recoverable,
        failure,
    })
}

fn persist_landed(
    store: &store::SqlStore,
    preview: &StackLandPreview,
    receipt: &StackLandReceipt,
    expected: store::StackWithImport,
) -> Result<()> {
    let mut replacement = expected.stack.clone();
    if replacement.nodes.len() != preview.requests_bottom_to_top.len()
        || preview.requests_bottom_to_top.iter().any(|plan| {
            !replacement.nodes.iter().any(|node| {
                node.branch_name == plan.branch_name
                    && node.tip_oid.as_str() == plan.binding.last_seen_head_oid.as_str()
            })
        })
    {
        return Err(rejection(StackRejection::LandPreviewStale {
            stack_id: preview.stack_id.as_str().to_owned(),
        }));
    }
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
                    .ok_or_else(|| {
                        rejection(StackRejection::LandPreviewStale {
                            stack_id: preview.stack_id.as_str().to_owned(),
                        })
                    })?;
                if matches!(result.state, StackLandState::Merged | StackLandState::Closed) {
                    binding.state = store::StoredProviderRequestState::Merged;
                }
                if result.retargeted {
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
        return Err(rejection(StackRejection::LandPreviewStale {
            stack_id: preview.stack_id.as_str().to_owned(),
        }));
    }
    let expected = block_on(store.load_stack_with_import(
        preview.stack_id.as_str().to_owned(),
        preview.repository_identity.clone(),
    ))?
    .ok_or_else(|| {
        rejection(StackRejection::LandPreviewStale {
            stack_id: preview.stack_id.as_str().to_owned(),
        })
    })?;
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
        return Err(rejection(StackRejection::LandPreviewStale {
            stack_id: preview.stack_id.as_str().to_owned(),
        }));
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
    }
    receipt
}

pub fn confirm_with_provider(
    store: &store::SqlStore,
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    let expected = landing_store_snapshot(store, preview, true)?;
    let receipt = land_with_provider(preview, provider)?;
    Ok(persist_or_receipt(store, preview, receipt, expected))
}

pub fn recover_with_store(
    store: &store::SqlStore,
    preview: &StackLandPreview,
    provider: &dyn StackLandProvider,
) -> Result<StackLandReceipt> {
    let observed = block_on(store.load_stack_with_import(
        preview.stack_id.as_str().to_owned(),
        preview.repository_identity.clone(),
    ))?
    .ok_or_else(|| {
        rejection(StackRejection::LandPreviewStale {
            stack_id: preview.stack_id.as_str().to_owned(),
        })
    })?;
    let observed_stack = stack_with_import_to_dto(observed.clone())?;
    if observed_stack.id == preview.stack_id
        && observed_stack.repository_identity == preview.repository_identity
        && observed_stack.trunk_branch == preview.trunk_branch
        && (observed_stack.nodes.is_empty()
            || observed_stack.nodes.iter().all(|node| {
                node.provider_binding
                    .as_ref()
                    .is_some_and(|binding| binding.state == ProviderRequestState::Merged)
            }))
    {
        return Ok(landed_receipt(preview));
    }
    let expected = landing_store_snapshot(store, preview, false)?;
    let receipt = recover_with_provider(preview, provider)?;
    Ok(persist_or_receipt(store, preview, receipt, expected))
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
                retargeted: plan.current_base != preview.trunk_branch,
            })
            .collect(),
        recoverable: false,
        failure: None,
    }
}

fn validate_recovery_preview(stack: &Stack, preview: &StackLandPreview) -> Result<()> {
    let matches = stack.id == preview.stack_id
        && stack.repository_identity == preview.repository_identity
        && stack.trunk_branch == preview.trunk_branch
        && stack.nodes.len() == preview.requests_bottom_to_top.len()
        && preview.requests_bottom_to_top.iter().all(|plan| {
            stack.nodes.iter().any(|node| {
                node.branch_name == plan.branch_name
                    && node
                        .provider_binding
                        .as_ref()
                        .is_some_and(|binding| same_binding_identity(binding, &plan.binding))
            })
        });
    if !matches {
        return Err(rejection(StackRejection::LandPreviewStale {
            stack_id: preview.stack_id.as_str().to_owned(),
        }));
    }
    Ok(())
}

pub fn preview_stack_land_impl(
    store: &store::SqlStore,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    stack_id: &str,
) -> Result<StackLandPreview> {
    let repo_path = path_string(canonical)?;
    let stack = block_on(load_stack(store, &repo_path, stack_id))?;
    ensure_nonempty(&stack)?;
    if stack.repository_identity != repo_path {
        return Err(rejection(StackRejection::RepositoryIdentityMismatch {
            command: PREVIEW_COMMAND.to_owned(),
            expected: repo_path,
            actual: stack.repository_identity,
        }));
    }
    let repositories = block_on(bound_repositories(store, provider, &stack))?;
    let remote =
        crate::stack_submission::submission_push_remote(&repo_path, &stack, &repositories)?;
    let mut preview = preview_with_provider(
        &repo_path,
        &stack,
        &remote,
        &ConnectedStackLandProvider::new(repositories),
    )?;
    preview.store_revision = Some(block_on(store.stack_revision(repo_path))?);
    Ok(preview)
}

pub fn confirm_stack_land_impl(
    store: Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    preview: StackLandPreview,
) -> Result<StackLandReceipt> {
    let repo_path = path_string(canonical)?;
    let stack = block_on(load_stack(&store, &repo_path, preview.stack_id.as_str()))?;
    ensure_nonempty(&stack)?;
    if stack.repository_identity != preview.repository_identity {
        return Err(rejection(StackRejection::RepositoryIdentityMismatch {
            command: CONFIRM_COMMAND.to_owned(),
            expected: repo_path,
            actual: stack.repository_identity,
        }));
    }
    let repositories = block_on(bound_repositories(&store, provider, &stack))?;
    let remote =
        crate::stack_submission::submission_push_remote(&repo_path, &stack, &repositories)?;
    let connected = ConnectedStackLandProvider::new(repositories);
    let mut current = preview_with_provider(&repo_path, &stack, &remote, &connected)?;
    current.store_revision = Some(block_on(store.stack_revision(repo_path))?);
    if current != preview {
        return Err(rejection(StackRejection::LandPreviewStale {
            stack_id: preview.stack_id.as_str().to_owned(),
        }));
    }
    confirm_with_provider(&store, &preview, &connected)
}

pub fn recover_stack_land_impl(
    store: Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    canonical: &Path,
    preview: StackLandPreview,
) -> Result<StackLandReceipt> {
    let repo_path = path_string(canonical)?;
    let stack = block_on(load_stack(&store, &repo_path, preview.stack_id.as_str()))?;
    if stack.repository_identity != preview.repository_identity
        || repo_path != preview.repository_identity
    {
        return Err(rejection(StackRejection::RepositoryIdentityMismatch {
            command: RECOVER_COMMAND.to_owned(),
            expected: repo_path,
            actual: stack.repository_identity,
        }));
    }
    let already_landed = stack.nodes.is_empty()
        || stack.nodes.iter().all(|node| {
            node.provider_binding
                .as_ref()
                .is_some_and(|binding| binding.state == ProviderRequestState::Merged)
        });
    if already_landed {
        return recover_with_store(
            &store,
            &preview,
            &ConnectedStackLandProvider::new(BoundRepositories::default()),
        );
    }
    validate_recovery_preview(&stack, &preview)?;
    let repositories = block_on(bound_repositories(&store, provider, &stack))?;
    recover_with_store(&store, &preview, &ConnectedStackLandProvider::new(repositories))
}
