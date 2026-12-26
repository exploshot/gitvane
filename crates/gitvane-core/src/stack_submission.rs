use crate::new_pull_request::offered_text;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use crate::stack_submission_sources::stale;
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{
    ChangeRequest, ChangeRequestState, StackPullRequestState, WriteOutcome,
};
use providers::contract::identity::{RemoteRepositoryId, RepositoryIdentity, RepositoryLocator};
use providers::transport::pagination::PageCursor;
use shared_errors::{DispatchPhase, Error, StackRejection};
use shared_types::provider::ProviderRequestState;
use shared_types::{
    JobId, LfsAllowance, ProviderRepositoryKey, PushWarning, Stack, StackOperation,
    StackOperationId, StackOperationKind, StackOperationState, StackOperationStep,
    StackProviderBinding, StackProviderSyncStep, StackStepAction, StackStepState,
    StackSubmissionAction, StackSubmissionOutcome, StackSubmissionPreview,
    StackSubmissionPreviewRequest, StackSubmissionReceipt, StackSubmissionRejection,
    StackSubmissionRemoteTip, StackSubmissionUncertainDelivery,
};

use crate::provider_adapter::Adapter;
use crate::provider_commands::ProviderFuture;
use crate::stack_commands::{StackJobContext, path_to_utf8_owned};
use crate::stack_convert::{stack_with_import_to_dto, stored_stack_operation_to_dto};
use crate::stack_journal::{SqlStackOperationJournal, block_on};
use shared_types::provider::{ProviderAccountListing, ProviderAccountView, ProviderKind};

pub const PREVIEW_COMMAND: &str = "preview_stack_submission";
pub const CONFIRM_COMMAND: &str = "confirm_stack_submission";
pub const STACK_NOT_FOUND: &str = "stack is not present in the local store; stacks from before the \
     storage-engine migration (S5) were not carried over";
const LOCKS_UNCHECKED: &str = "Git LFS: could not check locks";
const STACK_OPERATION_NOT_FOUND: &str = "stack operation is not present in the local store";
const REPOSITORY_NOT_CACHED: &str = "bound provider repository is not cached";
const OPEN_REQUEST_PAGE_LIMIT: &str = "the repository has too many open change requests to match";
const MAX_OPEN_REQUEST_PAGES: usize = 100;
const PREFERRED_REMOTE: &str = "origin";
const CLOCK_OPERATION: &str = "stack_submission_clock";
const UNREPRESENTABLE_TIMESTAMP: &str = "current time does not fit in a stored timestamp";
pub const SUBMISSION_REJECTED: &str = "stack submission stopped on a rejected write";
pub const SUBMISSION_UNCERTAIN: &str = "stack submission write delivery is uncertain";
const SUBMISSION_INTERRUPTED: &str = "stack submission was interrupted while dispatching";
pub const STEP_MISMATCH: &str = "submission action does not match its observed provider step";
const PROVIDER_CLIENT_ERROR_MIN: u16 = 400;
const PROVIDER_CLIENT_ERROR_MAX: u16 = 499;
pub const PROVIDER_REQUEST_TIMEOUT: u16 = 408;

pub struct BoundRepository {
    pub connection: Arc<dyn SubmissionConnection>,
    pub identity: RepositoryIdentity,
    pub host: String,
    pub full_path: String,
}

pub type BoundRepositories = BTreeMap<(String, ProviderRepositoryKey), BoundRepository>;
pub trait SubmissionConnection: Send + Sync {
    fn adapter(&self) -> &Adapter;
}

pub trait SubmissionProvider: Send + Sync {
    fn accounts(&self) -> ProviderFuture<'_, ProviderAccountListing>;
    fn connection<'a>(&'a self, id: &'a str) -> ProviderFuture<'a, Arc<dyn SubmissionConnection>>;
    fn report_credential_warning(&self, warning: String);
    fn creation_target(&self) -> Option<(String, ProviderRepositoryKey)> {
        None
    }
}

fn creation_target(
    provider: &dyn SubmissionProvider,
) -> Option<git_engine::SubmissionCreateTarget> {
    provider.creation_target().map(|(account_id, repository)| git_engine::SubmissionCreateTarget {
        account_id,
        repository,
    })
}

fn rejected(reason: StackRejection) -> Error {
    Error::Stack { reason }
}

pub(crate) fn now_unix_ms_for(operation: &'static str) -> shared_errors::Result<i64> {
    workspace_runtime::unix_millis::now().map_err(|error| match error {
        workspace_runtime::unix_millis::UnixMillisError::Clock(error) => {
            Error::Validation { reason: format!("{operation}: {error}") }
        }
        workspace_runtime::unix_millis::UnixMillisError::Overflow(_) => {
            Error::Validation { reason: UNREPRESENTABLE_TIMESTAMP.to_string() }
        }
    })
}

pub fn now_unix_ms() -> shared_errors::Result<i64> {
    now_unix_ms_for(CLOCK_OPERATION)
}

fn repository_identity(stack: &Stack, identity: &str, command: &str) -> shared_errors::Result<()> {
    if stack.repository_identity != identity {
        return Err(rejected(StackRejection::RepositoryIdentityMismatch {
            command: command.to_string(),
            expected: identity.to_string(),
            actual: stack.repository_identity.clone(),
        }));
    }
    Ok(())
}

pub(crate) async fn load_stack(
    store: &store::SqlStore,
    repository_identity: &str,
    stack_id: &str,
) -> shared_errors::Result<Stack> {
    let stored = store
        .load_stack_with_import(stack_id.to_string(), repository_identity.to_string())
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_TABLE,
            detail: format!("{STACK_NOT_FOUND}: {stack_id}"),
        })?;
    stack_with_import_to_dto(stored)
}

pub fn bound_account<'a>(
    accounts: &'a ProviderAccountListing,
    account_id: &str,
    kind: ProviderKind,
) -> Option<&'a ProviderAccountView> {
    accounts
        .accounts
        .iter()
        .find(|account| account.provider_account_id == account_id && account.kind == kind)
}

fn binding_keys(stack: &Stack) -> BTreeSet<(String, ProviderRepositoryKey)> {
    stack
        .nodes
        .iter()
        .filter_map(|node| node.provider_binding.as_ref())
        .map(|binding| {
            (
                binding.account_id.clone(),
                ProviderRepositoryKey {
                    provider: binding.provider,
                    remote_repository_id: binding.remote_repository_id.clone(),
                },
            )
        })
        .collect()
}

pub async fn bound_repositories(
    store: &store::SqlStore,
    provider: &dyn SubmissionProvider,
    stack: &Stack,
) -> shared_errors::Result<BoundRepositories> {
    let accounts = provider.accounts().await?;
    let mut repositories = BTreeMap::new();
    let mut keys = binding_keys(stack);
    if let Some(target) = provider.creation_target() {
        keys.insert(target);
    }
    for (account_id, key) in keys {
        let account = bound_account(&accounts, &account_id, key.provider).ok_or_else(|| {
            rejected(StackRejection::StackSubmissionProviderAccountUnavailable {
                account_id: account_id.clone(),
            })
        })?;
        let connection = provider.connection(&account.connection_id).await?;
        let record_id = store::RecordId::parse(&account_id)?;
        let record = store
            .find_provider_repository_by_remote_id(record_id, key.remote_repository_id.clone())
            .await?
            .ok_or_else(|| Error::RecordNotFound {
                table: store::PROVIDER_REPOSITORY_TABLE,
                detail: REPOSITORY_NOT_CACHED.to_string(),
            })?;
        let identity = RepositoryIdentity::new(
            connection.adapter().scope().clone(),
            RemoteRepositoryId::new(&key.remote_repository_id)?,
            RepositoryLocator::parse(&record.full_path)?,
        );
        let host = connection.adapter().scope().instance().web_origin().host().to_string();
        repositories.insert(
            (account_id, key),
            BoundRepository { connection, identity, host, full_path: record.full_path },
        );
    }
    Ok(repositories)
}

pub fn submission_push_remote(
    repo_path: &str,
    stack: &Stack,
    repositories: &BoundRepositories,
) -> shared_errors::Result<String> {
    if repositories.is_empty() {
        let remotes = git_engine::list_remotes(repo_path)?;
        return remotes
            .iter()
            .find(|remote| remote.name == PREFERRED_REMOTE)
            .or_else(|| remotes.iter().find(|remote| !remote.for_pull_request))
            .map(|remote| remote.name.clone())
            .ok_or_else(|| stale(stack));
    }
    let remotes = git_engine::list_remote_push_urls(repo_path)?;
    let mut matches = Vec::new();
    for remote in &remotes {
        match providers::parse_remote_repository_identity(&remote.sanitized_url) {
            Ok(identity)
                if repositories.values().all(|bound| {
                    bound.host == identity.host()
                        && crate::repository_provider_links::ports_match(
                            identity.port(),
                            bound.identity.scope().instance().web_origin().port(),
                            identity.is_ssh(),
                        )
                        && bound.full_path.eq_ignore_ascii_case(&identity.full_path())
                }) =>
            {
                matches.push(remote.name.clone())
            }
            Ok(_) => {}
            Err(error) => return Err(error),
        }
    }
    if matches.len() != 1 {
        return Err(stale(stack));
    }
    matches.pop().ok_or_else(|| stale(stack))
}

pub fn bound_for<'a>(
    repositories: &'a BoundRepositories,
    binding: &StackProviderBinding,
) -> shared_errors::Result<&'a BoundRepository> {
    let key = ProviderRepositoryKey {
        provider: binding.provider,
        remote_repository_id: binding.remote_repository_id.clone(),
    };
    repositories.get(&(binding.account_id.clone(), key)).ok_or_else(|| {
        rejected(StackRejection::StackSubmissionProviderAccountUnavailable {
            account_id: binding.account_id.clone(),
        })
        .with_dispatch_phase(DispatchPhase::PreSend)
    })
}

pub fn step_mismatch() -> Error {
    Error::Validation { reason: STEP_MISMATCH.to_string() }
        .with_dispatch_phase(DispatchPhase::PreSend)
}

fn stack_member_state(state: StackPullRequestState) -> ProviderRequestState {
    match state {
        StackPullRequestState::Open => ProviderRequestState::Open,
        StackPullRequestState::Merged => ProviderRequestState::Merged,
        StackPullRequestState::Closed => ProviderRequestState::Closed,
    }
}

pub(crate) fn created_change_request_binding(
    repository: &shared_types::ProviderRepositoryKey,
    account_id: &str,
    target_branch: &str,
    request: ChangeRequest,
) -> StackProviderBinding {
    StackProviderBinding {
        provider: repository.provider,
        account_id: account_id.to_owned(),
        remote_repository_id: repository.remote_repository_id.clone(),
        source_repository_id: None,
        change_request_number: request.number,
        last_seen_head_oid: request.head_oid,
        target_branch: target_branch.to_owned(),
        state: ProviderRequestState::Open,
    }
}

fn provider_request_state(state: ChangeRequestState) -> ProviderRequestState {
    match state {
        ChangeRequestState::Open => ProviderRequestState::Open,
        ChangeRequestState::Closed => ProviderRequestState::Closed,
        ChangeRequestState::Merged => ProviderRequestState::Merged,
        ChangeRequestState::Locked => ProviderRequestState::Locked,
    }
}

async fn submission_observed_provider_state(
    stack: &Stack,
    repositories: &BoundRepositories,
) -> shared_errors::Result<(git_engine::ObservedProviderState, Vec<(String, ChangeRequest)>)> {
    let mut change_requests = Vec::new();
    let mut requests = Vec::new();
    for node in &stack.nodes {
        let Some(binding) = &node.provider_binding else { continue };
        let bound = bound_for(repositories, binding)?;
        let request = bound
            .connection
            .adapter()
            .request(&bound.identity, binding.change_request_number)
            .await?;
        if request.number != binding.change_request_number
            || request.head_oid != binding.last_seen_head_oid
            || request.source.ref_name != node.branch_name
            || provider_request_state(request.state) != binding.state
        {
            return Err(stale(stack));
        }
        change_requests.push(git_engine::ObservedChangeRequest {
            key: git_engine::ChangeRequestKey {
                repository: ProviderRepositoryKey {
                    provider: binding.provider,
                    remote_repository_id: binding.remote_repository_id.clone(),
                },
                number: binding.change_request_number,
            },
            target_branch: request.target.ref_name.clone(),
            from_fork: request.from_fork,
        });
        requests.push((node.branch_name.clone(), request));
    }
    let mut native_stack_repositories = Vec::new();
    let mut seen_native_repositories = BTreeSet::new();
    for ((_, key), bound) in repositories {
        if !seen_native_repositories.insert(key.clone()) {
            continue;
        }
        let support =
            match bound.connection.adapter().list_all_native_stacks(&bound.identity).await? {
                CapabilityOutcome::Available(stacks) => {
                    git_engine::ObservedNativeStackSupport::Available {
                        stacks: stacks
                            .into_iter()
                            .map(|stack| git_engine::ObservedNativeStack {
                                number: stack.number,
                                members_bottom_to_top: stack
                                    .pull_requests
                                    .into_iter()
                                    .map(|member| git_engine::ObservedNativeStackMember {
                                        number: member.number,
                                        state: stack_member_state(member.state),
                                    })
                                    .collect(),
                            })
                            .collect(),
                    }
                }
                CapabilityOutcome::Unavailable { .. } => {
                    git_engine::ObservedNativeStackSupport::Unavailable
                }
            };
        native_stack_repositories
            .push(git_engine::ObservedNativeStackRepository { repository: key.clone(), support });
    }
    Ok((git_engine::ObservedProviderState { change_requests, native_stack_repositories }, requests))
}

pub async fn submission_observed_and_enriched_stack(
    stack: &Stack,
    repositories: &BoundRepositories,
) -> shared_errors::Result<(Stack, git_engine::ObservedProviderState)> {
    let (observed, requests) = submission_observed_provider_state(stack, repositories).await?;
    let enriched = crate::stack_submission_sources::enrich_observed_sources(stack, &requests)?;
    Ok((enriched, observed))
}

pub(crate) async fn open_requests(
    bound: &BoundRepository,
) -> shared_errors::Result<Vec<ChangeRequest>> {
    let mut requests = Vec::new();
    let mut cursor = PageCursor::First;
    for _ in 0..MAX_OPEN_REQUEST_PAGES {
        let page = bound.connection.adapter().requests(&bound.identity, cursor).await?;
        let next = page.cursor();
        requests.extend(page.items);
        match next {
            Some(next) => cursor = next,
            None => return Ok(requests),
        }
    }
    Err(Error::Validation { reason: OPEN_REQUEST_PAGE_LIMIT.to_owned() })
}

pub(crate) fn is_open_request_of(
    request: &ChangeRequest,
    bound: &BoundRepository,
    branch_name: &str,
) -> bool {
    request.source.ref_name == branch_name
        && request.source.repository_id.as_ref() == Some(bound.identity.remote_id())
        && request.state == ChangeRequestState::Open
        && request.number > 0
}

async fn bind_open_requests(
    stack: &Stack,
    repositories: &BoundRepositories,
    creation: Option<&git_engine::SubmissionCreateTarget>,
) -> shared_errors::Result<Stack> {
    let mut linked = stack.clone();
    let Some(target) = creation else { return Ok(linked) };
    if linked.nodes.iter().all(|node| node.provider_binding.is_some()) {
        return Ok(linked);
    }
    let bound = repositories
        .get(&(target.account_id.clone(), target.repository.clone()))
        .ok_or_else(|| {
            rejected(StackRejection::StackSubmissionProviderAccountUnavailable {
                account_id: target.account_id.clone(),
            })
        })?;
    let requests = open_requests(bound).await?;
    for node in linked.nodes.iter_mut().filter(|node| node.provider_binding.is_none()) {
        let mut matching =
            requests.iter().filter(|request| is_open_request_of(request, bound, &node.branch_name));
        let Some(request) = matching.next() else { continue };
        if matching.next().is_some() {
            return Err(rejected(StackRejection::StackSubmissionAmbiguousChangeRequest {
                branch_name: node.branch_name.clone(),
            }));
        }
        node.provider_binding = Some(created_change_request_binding(
            &target.repository,
            &target.account_id,
            &request.target.ref_name,
            request.clone(),
        ));
    }
    Ok(linked)
}

pub fn preview_stack_submission_impl(
    store: &Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    credentials: &dyn git_engine::RepositoryCredentials,
    canonical: &Path,
    request: StackSubmissionPreviewRequest,
) -> shared_errors::Result<StackSubmissionPreview> {
    let identity = path_to_utf8_owned(canonical)?;
    let stack = block_on(load_stack(store, &identity, request.stack_id.as_str()))?;
    repository_identity(&stack, &identity, PREVIEW_COMMAND)?;
    let repositories = block_on(bound_repositories(store, provider, &stack))?;
    let requested_identity =
        path_to_utf8_owned(&git_engine::repository_identity(&request.repo_path)?)?;
    repository_identity(&stack, &requested_identity, PREVIEW_COMMAND)?;
    let repo_path = request.repo_path;
    let remote = submission_push_remote(&repo_path, &stack, &repositories)?;
    let creation = creation_target(provider);
    let stack = block_on(bind_open_requests(&stack, &repositories, creation.as_ref()))?;
    let (stack, observed) =
        block_on(submission_observed_and_enriched_stack(&stack, &repositories))?;
    let repository =
        git_engine::StackRepository::open(&repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    let validated = git_engine::validate_stack(&stack, &repository)?;
    let projection = git_engine::project_for_providers(&validated);
    let sync = git_engine::diff_against_observed(&validated, &projection, &observed)?;
    let branches =
        validated.ordered_nodes().iter().map(|node| node.branch_name.clone()).collect::<Vec<_>>();
    let source = credentials.for_repository(Path::new(&repo_path), Arc::default());
    let settlement = workspace_runtime::credential_settlement::settle_credentials(
        source.as_ref(),
        git_engine::observe_remote_branch_tips(&repo_path, &remote, &branches, source.as_ref()),
    );
    if let Some(warning) = settlement.warning {
        provider.report_credential_warning(warning);
    }
    let tips = settlement.result?;
    let preview = git_engine::plan_stack_subtree_submission_for_creation(
        &validated,
        &projection,
        &sync,
        &remote,
        &tips,
        request.root_branch.as_deref(),
        creation.as_ref(),
    )?;
    git_engine::refuse_pushes_over_unseen_commits(&repo_path, &preview.planned_actions)?;
    Ok(preview)
}

fn action_step(action: &StackSubmissionAction, remote_name: &str) -> StackStepAction {
    match action {
        StackSubmissionAction::LeasePush { layer, lease_fence } => StackStepAction::LeasePush {
            remote_name: remote_name.to_string(),
            layer: layer.clone(),
            lease_fence: lease_fence.clone(),
        },
        StackSubmissionAction::CreateChangeRequest {
            branch_name,
            target_branch,
            account_id,
            repository,
        } => StackStepAction::CreateChangeRequest {
            branch_name: branch_name.clone(),
            target_branch: target_branch.clone(),
            account_id: account_id.clone(),
            repository: repository.clone(),
        },
        StackSubmissionAction::RetargetBase { branch_name, binding, projected_base } => {
            StackStepAction::SubmissionRetargetBase {
                branch_name: branch_name.clone(),
                binding: binding.clone(),
                projected_base: projected_base.clone(),
            }
        }
        StackSubmissionAction::UnstackPullRequest { branch_name, binding, projected_chain } => {
            StackStepAction::UnstackPullRequest {
                branch_name: branch_name.clone(),
                binding: binding.clone(),
                projected_chain: projected_chain.clone(),
            }
        }
        StackSubmissionAction::AddToNativeStack { branch_name, binding, projected_chain } => {
            StackStepAction::AddToNativeStack {
                branch_name: branch_name.clone(),
                binding: binding.clone(),
                projected_chain: projected_chain.clone(),
            }
        }
        StackSubmissionAction::CreateNativeStack { projected_chain, bindings } => {
            StackStepAction::CreateNativeStack {
                projected_chain: projected_chain.clone(),
                bindings: bindings.clone(),
            }
        }
    }
}

fn action_branch(action: &StackSubmissionAction) -> shared_errors::Result<String> {
    Ok(match action {
        StackSubmissionAction::LeasePush { layer, .. } => layer.branch_name.clone(),
        StackSubmissionAction::RetargetBase { branch_name, .. }
        | StackSubmissionAction::CreateChangeRequest { branch_name, .. }
        | StackSubmissionAction::UnstackPullRequest { branch_name, .. }
        | StackSubmissionAction::AddToNativeStack { branch_name, .. } => branch_name.clone(),
        StackSubmissionAction::CreateNativeStack { projected_chain, .. } => {
            projected_chain.bottom_to_top_branches.first().cloned().ok_or_else(step_mismatch)?
        }
    })
}

fn planned_steps(
    preview: &StackSubmissionPreview,
) -> shared_errors::Result<Vec<StackOperationStep>> {
    preview
        .planned_actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            Ok(StackOperationStep {
                ordinal: u32::try_from(index).map_err(|_| step_mismatch())?,
                branch_name: action_branch(action)?,
                action: action_step(action, &preview.remote_name),
                state: StackStepState::Pending,
                resolution: None,
                resolution_detail: None,
            })
        })
        .collect()
}

pub fn operation_for(
    preview: &StackSubmissionPreview,
    id: StackOperationId,
) -> shared_errors::Result<StackOperation> {
    let timestamp = now_unix_ms()?;
    Ok(StackOperation {
        id,
        stack_id: preview.stack_id.clone(),
        kind: StackOperationKind::Submit,
        state: StackOperationState::Running,
        steps: planned_steps(preview)?,
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: timestamp,
        updated_at_unix_ms: timestamp,
    })
}

pub fn terminalize_orphan(
    store: &Arc<store::SqlStore>,
    identity: &str,
    stack: &Stack,
) -> shared_errors::Result<()> {
    let Some(id) = block_on(
        store.stack_operation_in_flight(identity.to_string(), stack.id.as_str().to_string()),
    )?
    else {
        return Ok(());
    };
    let record_id = store::RecordId::parse(&id)?;
    let record = block_on(store.find_stack_operation(record_id, identity.to_string()))?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_OPERATION_TABLE,
            detail: format!("{STACK_OPERATION_NOT_FOUND}: {id}"),
        })?;
    let operation = stored_stack_operation_to_dto(record)?;
    if operation.kind != StackOperationKind::Submit
        || operation.state != StackOperationState::Running
    {
        return Err(rejected(StackRejection::IncompleteOperationsBlockWrite {
            stack_id: stack.id.as_str().to_string(),
        }));
    }
    let mut journal = SqlStackOperationJournal::new(Arc::clone(store), identity.to_string());
    let has_dispatching_step =
        operation.steps.iter().any(|step| step.state == StackStepState::Dispatching);
    for step in &operation.steps {
        if step.state == StackStepState::Dispatching {
            git_engine::StackOperationJournal::set_step_state(
                &mut journal,
                &operation.id,
                step.ordinal,
                StackStepState::Uncertain,
                now_unix_ms()?,
            )?;
        }
    }
    git_engine::StackOperationJournal::transition(
        &mut journal,
        &operation.id,
        &StackOperationState::Failed { detail: SUBMISSION_INTERRUPTED.to_string() },
        now_unix_ms()?,
    )?;
    if has_dispatching_step {
        Err(rejected(StackRejection::StackSubmissionInterrupted { operation_id: id }))
    } else {
        Ok(())
    }
}

fn action_bindings(action: &StackSubmissionAction) -> Vec<StackProviderBinding> {
    match action {
        StackSubmissionAction::LeasePush { layer, .. } => {
            layer.provider_binding.iter().cloned().collect()
        }
        StackSubmissionAction::CreateChangeRequest { .. } => Vec::new(),
        StackSubmissionAction::RetargetBase { binding, .. }
        | StackSubmissionAction::UnstackPullRequest { binding, .. }
        | StackSubmissionAction::AddToNativeStack { binding, .. } => vec![binding.clone()],
        StackSubmissionAction::CreateNativeStack { bindings, .. } => bindings.clone(),
    }
}

fn inconsistent_bindings(
    confirmed: &[StackSubmissionAction],
    rejected_action: &StackSubmissionAction,
) -> Vec<StackProviderBinding> {
    let mut bindings = Vec::new();
    for action in confirmed.iter().chain(std::iter::once(rejected_action)) {
        for binding in action_bindings(action) {
            if !bindings.iter().any(|existing: &StackProviderBinding| {
                existing.account_id == binding.account_id
                    && existing.remote_repository_id == binding.remote_repository_id
                    && existing.change_request_number == binding.change_request_number
            }) {
                bindings.push(binding);
            }
        }
    }
    bindings
}

pub enum ActionResult {
    Applied,
    Rejected(Box<StackSubmissionRejection>),
    Uncertain,
    ConfirmedBindingFailed(Error),
}

pub fn provider_outcome<T>(
    result: shared_errors::Result<WriteOutcome<T>>,
    action: &StackSubmissionAction,
) -> ActionResult {
    match result {
        Ok(WriteOutcome::Confirmed(_) | WriteOutcome::ConfirmedWithFault { .. }) => {
            ActionResult::Applied
        }
        Ok(WriteOutcome::Uncertain { .. }) => ActionResult::Uncertain,
        Err(error) => classify_action_error(error, action),
    }
}

pub fn classify_action_error(error: Error, action: &StackSubmissionAction) -> ActionResult {
    match error {
        Error::Dispatch { phase: DispatchPhase::PreSend, .. } => {
            ActionResult::Rejected(Box::new(StackSubmissionRejection::Provider {
                action: action.clone(),
            }))
        }
        Error::Dispatch { phase: DispatchPhase::PostSend, source }
            if definite_post_send_refusal(&source) =>
        {
            ActionResult::Rejected(Box::new(StackSubmissionRejection::Provider {
                action: action.clone(),
            }))
        }
        _ => ActionResult::Uncertain,
    }
}

pub(crate) fn definite_post_send_refusal(error: &Error) -> bool {
    match error {
        Error::PushRejected { .. }
        | Error::PushNonFastForward { .. }
        | Error::RateLimited { .. } => true,
        Error::ProviderRefused { .. }
        | Error::ProviderPermissionDenied { .. }
        | Error::ProviderAppBlocked { .. }
        | Error::ProviderSignOnRequired { .. } => true,
        Error::ProviderResponse { status_code, .. } => {
            (PROVIDER_CLIENT_ERROR_MIN..=PROVIDER_CLIENT_ERROR_MAX).contains(status_code)
                && *status_code != PROVIDER_REQUEST_TIMEOUT
        }
        _ => false,
    }
}

pub fn record_pushed_binding(
    store: &store::SqlStore,
    repository_identity: &str,
    stack: &Stack,
    layer: &shared_types::StackSubmissionLayer,
) -> shared_errors::Result<()> {
    let Some(binding) = &layer.provider_binding else { return Ok(()) };
    let mut stored = block_on(
        store
            .load_stack_with_import(stack.id.as_str().to_string(), repository_identity.to_string()),
    )?
    .ok_or_else(|| Error::RecordNotFound {
        table: store::STACK_TABLE,
        detail: format!("{STACK_NOT_FOUND}: {}", stack.id.as_str()),
    })?;
    let node = stored
        .stack
        .nodes
        .iter_mut()
        .find(|node| node.branch_name == layer.branch_name)
        .ok_or_else(|| stale(stack))?;
    let current = node.provider_binding.as_mut().ok_or_else(|| stale(stack))?;
    if current.account_id != binding.account_id
        || current.remote_repository_id != binding.remote_repository_id
        || current.change_request_number
            != i64::try_from(binding.change_request_number).map_err(|_| stale(stack))?
    {
        return Err(stale(stack));
    }
    current.last_seen_head_oid = store::CommitOid::parse(&layer.tip_oid)?;
    stored.stack.updated_at_unix_ms = now_unix_ms()?;
    match stored.import {
        Some(import) => block_on(store.import_stack(stored.stack, import)),
        None => block_on(store.write_stack(stored.stack)),
    }
}

pub(crate) fn record_created_binding(
    store: &store::SqlStore,
    operation_id: &str,
    repository_identity: &str,
    branch_name: &str,
    binding: &StackProviderBinding,
) -> shared_errors::Result<()> {
    block_on(store.record_submission_binding(
        store::RecordId::parse(operation_id)?,
        repository_identity.to_owned(),
        branch_name.to_owned(),
        crate::stack_convert::provider_binding_to_stored(binding)?,
        now_unix_ms()?,
    ))
}

fn record_pushed_bindings(
    store: &store::SqlStore,
    repository_identity: &str,
    stack: &Stack,
    layers: &[shared_types::StackSubmissionLayer],
) -> shared_errors::Result<()> {
    for layer in layers {
        record_pushed_binding(store, repository_identity, stack, layer)?;
    }
    Ok(())
}

fn layer_title_or_branch(
    store: &store::SqlStore,
    repository_identity: &str,
    branch_name: &str,
) -> shared_errors::Result<String> {
    if let Some(title) = store::load_stack_plan_title(store, repository_identity, branch_name)? {
        return Ok(title);
    }
    Ok(branch_name.to_string())
}

pub struct ActionExecutionContext<'a> {
    pub repo_path: &'a str,
    pub remote_name: &'a str,
    pub preview: &'a StackSubmissionPreview,
    pub repositories: &'a BoundRepositories,
    pub credentials: &'a dyn git_engine::CredentialSource,
    pub report_warning: &'a dyn Fn(String),
    pub lfs_allowed: &'a [LfsAllowance],
    pub record_created_binding:
        &'a dyn Fn(&str, &StackProviderBinding) -> shared_errors::Result<()>,
    pub layer_title: &'a dyn Fn(&str) -> shared_errors::Result<String>,
    pub draft: bool,
}

pub fn submission_run_action(
    action: &StackSubmissionAction,
    sync_step: Option<&StackProviderSyncStep>,
    context: &ActionExecutionContext<'_>,
) -> shared_errors::Result<ActionResult> {
    match action {
        StackSubmissionAction::LeasePush { layer, lease_fence } => {
            let settlement = workspace_runtime::credential_settlement::settle_credentials(
                context.credentials,
                git_engine::lease_push_submission_layer(
                    context.repo_path,
                    context.remote_name,
                    layer,
                    lease_fence,
                    context.credentials,
                    context.lfs_allowed,
                ),
            );
            if let Some(warning) = settlement.warning {
                (context.report_warning)(warning);
            }
            let outcome = settlement.result?;
            Ok(match outcome {
                git_engine::SubmissionLeasePushOutcome::Pushed
                | git_engine::SubmissionLeasePushOutcome::AlreadyApplied => ActionResult::Applied,
                git_engine::SubmissionLeasePushOutcome::Rejected {
                    expected_remote_oid,
                    observed_remote_oid,
                } => {
                    let expected_remote_tip = match expected_remote_oid {
                        Some(oid) => StackSubmissionRemoteTip::AtOid { oid: oid.to_string() },
                        None => StackSubmissionRemoteTip::Absent,
                    };
                    let observed_remote_tip = match observed_remote_oid {
                        Some(oid) => StackSubmissionRemoteTip::AtOid { oid: oid.to_string() },
                        None => StackSubmissionRemoteTip::Absent,
                    };
                    ActionResult::Rejected(Box::new(StackSubmissionRejection::LeasePush {
                        layer: layer.clone(),
                        lease_fence: expected_remote_tip,
                        observed_remote_tip,
                    }))
                }
            })
        }
        StackSubmissionAction::CreateChangeRequest {
            branch_name,
            target_branch,
            account_id,
            repository,
        } => {
            let bound = context
                .repositories
                .get(&(account_id.clone(), repository.clone()))
                .ok_or_else(step_mismatch)?;
            let layer = context
                .preview
                .layers_bottom_to_top
                .iter()
                .find(|layer| layer.branch_name == *branch_name)
                .ok_or_else(step_mismatch)?;
            let title = (context.layer_title)(branch_name)?;
            let body = offered_text(
                Path::new(context.repo_path),
                (context.remote_name, context.remote_name),
                branch_name,
                Some(target_branch),
                bound.connection.adapter().scope().instance().kind(),
            )?
            .description()?;
            let outcome = block_on(bound.connection.adapter().create_change_request(
                &bound.identity,
                branch_name,
                target_branch,
                &title,
                &body,
                context.draft,
            ));
            match outcome {
                Ok(
                    WriteOutcome::Confirmed(request)
                    | WriteOutcome::ConfirmedWithFault { value: request, .. },
                ) => {
                    if request.number == 0
                        || request.source.ref_name != *branch_name
                        || request.source.repository_id.as_ref() != Some(bound.identity.remote_id())
                        || request.target.ref_name != *target_branch
                        || request.head_oid != layer.tip_oid
                        || request.state != ChangeRequestState::Open
                    {
                        return Ok(ActionResult::Uncertain);
                    }
                    let binding = created_change_request_binding(
                        repository,
                        account_id,
                        target_branch,
                        request,
                    );
                    if let Err(error) = (context.record_created_binding)(branch_name, &binding) {
                        return Ok(ActionResult::ConfirmedBindingFailed(error));
                    }
                    Ok(ActionResult::Applied)
                }
                Ok(WriteOutcome::Uncertain { .. }) => Ok(ActionResult::Uncertain),
                Err(error) => Ok(classify_action_error(error, action)),
            }
        }
        StackSubmissionAction::RetargetBase { branch_name, binding, projected_base } => {
            let bound = bound_for(context.repositories, binding)?;
            let expected_head = context
                .preview
                .layers_bottom_to_top
                .iter()
                .find(|layer| layer.branch_name == *branch_name)
                .ok_or_else(step_mismatch)?;
            let result = block_on(bound.connection.adapter().retarget_change_request_base(
                &bound.identity,
                binding.change_request_number,
                &expected_head.tip_oid,
                &projected_base.target_branch,
            ));
            Ok(provider_outcome(result, action))
        }
        StackSubmissionAction::UnstackPullRequest { binding, .. } => {
            let Some(StackProviderSyncStep::UnstackPullRequest { stack_number, .. }) = sync_step
            else {
                return Err(step_mismatch());
            };
            let bound = bound_for(context.repositories, binding)?;
            Ok(provider_outcome(
                block_on(bound.connection.adapter().unstack_pull_request(
                    &bound.identity,
                    *stack_number,
                    binding.change_request_number,
                )),
                action,
            ))
        }
        StackSubmissionAction::AddToNativeStack { binding, .. } => {
            let Some(StackProviderSyncStep::AddToNativeStack { stack_number, .. }) = sync_step
            else {
                return Err(step_mismatch());
            };
            let bound = bound_for(context.repositories, binding)?;
            Ok(provider_outcome(
                block_on(bound.connection.adapter().add_to_native_stack(
                    &bound.identity,
                    *stack_number,
                    binding.change_request_number,
                )),
                action,
            ))
        }
        StackSubmissionAction::CreateNativeStack { bindings, .. } => {
            let Some(StackProviderSyncStep::CreateNativeStack {
                repository,
                pull_requests_bottom_to_top,
            }) = sync_step
            else {
                return Err(step_mismatch());
            };
            let binding = bindings.first().ok_or_else(step_mismatch)?;
            let bound = bound_for(context.repositories, binding)?;
            if binding.provider != repository.provider
                || binding.remote_repository_id != repository.remote_repository_id
            {
                return Err(step_mismatch());
            }
            Ok(provider_outcome(
                block_on(
                    bound
                        .connection
                        .adapter()
                        .create_native_stack(&bound.identity, pull_requests_bottom_to_top),
                ),
                action,
            ))
        }
    }
}

pub fn execute_submission_action(
    journal: &mut SqlStackOperationJournal,
    operation_id: &StackOperationId,
    ordinal: u32,
    action: &StackSubmissionAction,
    sync_step: Option<&StackProviderSyncStep>,
    context: &ActionExecutionContext<'_>,
) -> shared_errors::Result<ActionResult> {
    git_engine::StackOperationJournal::set_step_state(
        journal,
        operation_id,
        ordinal,
        StackStepState::Dispatching,
        now_unix_ms()?,
    )?;
    let result = match submission_run_action(action, sync_step, context) {
        Ok(result) => result,
        Err(error) => classify_action_error(error, action),
    };
    let state = match &result {
        ActionResult::Applied => StackStepState::Applied,
        ActionResult::Rejected(_) => StackStepState::Failed,
        ActionResult::Uncertain | ActionResult::ConfirmedBindingFailed(_) => {
            StackStepState::Uncertain
        }
    };
    git_engine::StackOperationJournal::set_step_state(
        journal,
        operation_id,
        ordinal,
        state,
        now_unix_ms()?,
    )?;
    match result {
        ActionResult::ConfirmedBindingFailed(error) => {
            git_engine::StackOperationJournal::transition(
                journal,
                operation_id,
                &StackOperationState::Failed { detail: SUBMISSION_UNCERTAIN.to_owned() },
                now_unix_ms()?,
            )?;
            Err(error)
        }
        result => Ok(result),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmedSubmission {
    pub preview: StackSubmissionPreview,
    pub lfs_allowed: Vec<LfsAllowance>,
    pub draft: bool,
}

fn locks_unchecked_line(warning: &PushWarning) -> Option<String> {
    match warning {
        PushWarning::LocksUnchecked { host: Some(host), reason } => {
            Some(format!("{LOCKS_UNCHECKED} on {host}: {reason}"))
        }
        PushWarning::LocksUnchecked { host: None, reason } => {
            Some(format!("{LOCKS_UNCHECKED}: {reason}"))
        }
        PushWarning::IgnoredHook { .. } | PushWarning::TrackingRefStale => None,
    }
}

pub fn confirm_stack_submission_impl(
    canonical: &Path,
    store: Arc<store::SqlStore>,
    provider: Arc<dyn SubmissionProvider>,
    credentials: Arc<dyn git_engine::RepositoryCredentials>,
    submission: ConfirmedSubmission,
    job: JobId,
    context: &dyn StackJobContext,
) -> shared_errors::Result<StackSubmissionReceipt> {
    let ConfirmedSubmission { preview, lfs_allowed, draft } = submission;
    let repo_path = path_to_utf8_owned(canonical)?;
    let repository_credentials = credentials.for_repository(canonical, Arc::default());
    let identity = path_to_utf8_owned(&git_engine::repository_identity(&repo_path)?)?;
    let stack = block_on(load_stack(&store, &identity, preview.stack_id.as_str()))?;
    repository_identity(&stack, &identity, CONFIRM_COMMAND)?;
    terminalize_orphan(&store, &identity, &stack)?;
    let repositories = block_on(bound_repositories(&store, provider.as_ref(), &stack))?;
    let expected_remote = submission_push_remote(&repo_path, &stack, &repositories)?;
    let repository =
        git_engine::StackRepository::open(&repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    let creation = creation_target(provider.as_ref());
    let bound = block_on(bind_open_requests(&stack, &repositories, creation.as_ref()))?;
    let (enriched, observed) =
        block_on(submission_observed_and_enriched_stack(&bound, &repositories))?;
    let validated = git_engine::validate_stack(&enriched, &repository)?;
    let projection = git_engine::project_for_providers(&validated);
    let sync = git_engine::diff_against_observed(&validated, &projection, &observed)?;
    git_engine::verify_submission_preview_is_current_for_creation(
        &repo_path,
        &validated,
        &projection,
        &sync,
        &preview,
        &expected_remote,
        creation.as_ref(),
    )?;
    git_engine::refuse_pushes_over_unseen_commits(&repo_path, &preview.planned_actions)?;
    let unchecked = git_engine::upload_submission_content(
        &repo_path,
        &expected_remote,
        &preview.planned_actions,
        &lfs_allowed,
    )?;
    for warning in unchecked.iter().filter_map(locks_unchecked_line) {
        provider.report_credential_warning(warning);
    }
    block_on(crate::stack_submission_sources::persist_observed_sources(
        &store,
        &stack,
        &enriched,
        stack_with_import_to_dto,
        now_unix_ms()?,
    ))?;
    let stack = enriched;
    let id = StackOperationId::new(store::RecordId::generate()?.as_str().to_string());
    let operation = operation_for(&preview, id.clone())?;
    let mut journal = SqlStackOperationJournal::new(Arc::clone(&store), identity.clone());
    git_engine::StackOperationJournal::begin(&mut journal, &operation)?;
    let mut confirmed = Vec::new();
    let mut pushed_layers = Vec::new();
    let mut provider_index = 0usize;
    for (index, action) in preview.planned_actions.iter().enumerate() {
        if context.cancellation_requested()? {
            git_engine::StackOperationJournal::transition(
                &mut journal,
                &id,
                &StackOperationState::Failed { detail: SUBMISSION_INTERRUPTED.to_string() },
                now_unix_ms()?,
            )?;
            record_pushed_bindings(&store, &identity, &stack, &pushed_layers)?;
            context.complete_safe_point_cancellation()?;
            return Err(Error::JobCancelled {
                query_key: job.query_key.clone(),
                sequence: job.sequence,
                reason: SUBMISSION_INTERRUPTED.to_string(),
                cause: shared_errors::JobCancellationCause::Other,
            });
        }
        let ordinal = u32::try_from(index).map_err(|_| step_mismatch())?;
        let sync_step = if matches!(
            action,
            StackSubmissionAction::LeasePush { .. }
                | StackSubmissionAction::CreateChangeRequest { .. }
        ) {
            None
        } else {
            let step = preview.provider_sync_steps.get(provider_index);
            provider_index += 1;
            step
        };
        let report_warning = |warning| provider.report_credential_warning(warning);
        let record_creation =
            |branch_name: &str, binding: &StackProviderBinding| -> shared_errors::Result<()> {
                record_created_binding(&store, id.as_str(), &identity, branch_name, binding)?;
                store::discard_stack_plan_title(&store, &identity, branch_name)?;
                Ok(())
            };
        let layer_title = |branch_name: &str| layer_title_or_branch(&store, &identity, branch_name);
        let result = execute_submission_action(
            &mut journal,
            &id,
            ordinal,
            action,
            sync_step,
            &ActionExecutionContext {
                repo_path: &repo_path,
                remote_name: &expected_remote,
                preview: &preview,
                repositories: &repositories,
                credentials: repository_credentials.as_ref(),
                lfs_allowed: &lfs_allowed,
                report_warning: &report_warning,
                record_created_binding: &record_creation,
                layer_title: &layer_title,
                draft,
            },
        )?;
        match result {
            ActionResult::Applied => {
                if let StackSubmissionAction::LeasePush { layer, .. } = action {
                    pushed_layers.push(layer.clone());
                }
                confirmed.push(action.clone());
            }
            ActionResult::Rejected(first_rejection) => {
                git_engine::StackOperationJournal::transition(
                    &mut journal,
                    &id,
                    &StackOperationState::Failed { detail: SUBMISSION_REJECTED.to_string() },
                    now_unix_ms()?,
                )?;
                record_pushed_bindings(&store, &identity, &stack, &pushed_layers)?;
                return Ok(StackSubmissionReceipt {
                    operation_id: id,
                    outcome: StackSubmissionOutcome::Rejected {
                        first_rejection: *first_rejection,
                        inconsistent_provider_bindings: inconsistent_bindings(&confirmed, action),
                        unattempted_actions: preview.planned_actions[index + 1..].to_vec(),
                    },
                });
            }
            ActionResult::Uncertain => {
                git_engine::StackOperationJournal::transition(
                    &mut journal,
                    &id,
                    &StackOperationState::Failed { detail: SUBMISSION_UNCERTAIN.to_string() },
                    now_unix_ms()?,
                )?;
                record_pushed_bindings(&store, &identity, &stack, &pushed_layers)?;
                return Ok(StackSubmissionReceipt {
                    operation_id: id,
                    outcome: StackSubmissionOutcome::Uncertain {
                        delivery: StackSubmissionUncertainDelivery {
                            confirmed_actions: confirmed,
                            uncertain_action: action.clone(),
                            unattempted_actions: preview.planned_actions[index + 1..].to_vec(),
                        },
                    },
                });
            }
            ActionResult::ConfirmedBindingFailed(error) => return Err(error),
        }
    }
    git_engine::StackOperationJournal::transition(
        &mut journal,
        &id,
        &StackOperationState::Completed,
        now_unix_ms()?,
    )?;
    record_pushed_bindings(&store, &identity, &stack, &pushed_layers)?;
    Ok(StackSubmissionReceipt { operation_id: id, outcome: StackSubmissionOutcome::Completed })
}
