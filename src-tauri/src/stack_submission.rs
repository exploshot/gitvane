use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use git_engine::StackOperationJournal;
use gitvane_core::stack_submission_sources::stale;
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{
    ChangeRequest, ChangeRequestState, StackPullRequestState, WriteOutcome,
};
use providers::contract::identity::{RemoteRepositoryId, RepositoryIdentity, RepositoryLocator};
use shared_errors::{DispatchPhase, Error, StackRejection};
use shared_types::provider::ProviderRequestState;
use shared_types::{
    ConfirmStackSubmissionRequest, JobId, ProviderRepositoryKey, Stack, StackOperation,
    StackOperationId, StackOperationKind, StackOperationState, StackOperationStep,
    StackProviderBinding, StackProviderSyncStep, StackStepAction, StackStepState,
    StackSubmissionAction, StackSubmissionOutcome, StackSubmissionPreview,
    StackSubmissionPreviewRequest, StackSubmissionReceipt, StackSubmissionRejection,
    StackSubmissionRemoteTip, StackSubmissionUncertainDelivery,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{self, CredentialSource, GitOperationKind, RepositoryCredentials};
use crate::local_command_support::repository_path_str;
use crate::provider_commands::{Connection, ProviderService};
use crate::remote_connections::routing::RemoteRoute;
use gitvane_core::stack_convert::{stack_with_import_to_dto, stored_stack_operation_to_dto};
use gitvane_core::stack_journal::{block_on, SqlStackOperationJournal};

const PREVIEW_COMMAND: &str = "preview_stack_submission";
const CONFIRM_COMMAND: &str = "confirm_stack_submission";
const STACK_NOT_FOUND: &str = "stack is not present in the local store";
const STACK_OPERATION_NOT_FOUND: &str = "stack operation is not present in the local store";
const REPOSITORY_NOT_CACHED: &str = "bound provider repository is not cached";
const PREFERRED_REMOTE: &str = "origin";
const CLOCK_OPERATION: &str = "stack_submission_clock";
const UNREPRESENTABLE_TIMESTAMP: &str = "current time does not fit in a stored timestamp";
const SUBMISSION_REJECTED: &str = "stack submission stopped on a rejected write";
const SUBMISSION_UNCERTAIN: &str = "stack submission write delivery is uncertain";
const SUBMISSION_INTERRUPTED: &str = "stack submission was interrupted while dispatching";
const STEP_MISMATCH: &str = "submission action does not match its observed provider step";
const PROVIDER_CLIENT_ERROR_MIN: u16 = 400;
const PROVIDER_CLIENT_ERROR_MAX: u16 = 499;
const PROVIDER_REQUEST_TIMEOUT: u16 = 408;

struct BoundRepository {
    connection: Arc<Connection>,
    identity: RepositoryIdentity,
    host: String,
    full_path: String,
}

type BoundRepositories = BTreeMap<(String, ProviderRepositoryKey), BoundRepository>;

fn rejected(reason: StackRejection) -> Error {
    Error::Stack { reason }
}

fn now_unix_ms() -> shared_errors::Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::Validation { reason: format!("{CLOCK_OPERATION}: {error}") })?;
    i64::try_from(elapsed.as_millis())
        .map_err(|_| Error::Validation { reason: UNREPRESENTABLE_TIMESTAMP.to_string() })
}

fn path_to_string(path: &std::path::Path) -> shared_errors::Result<String> {
    repository_path_str(path).map(str::to_string)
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

async fn load_stack(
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

async fn bound_repositories(
    store: &store::SqlStore,
    provider: &ProviderService,
    stack: &Stack,
) -> shared_errors::Result<BoundRepositories> {
    let accounts = provider.accounts().await?;
    let mut repositories = BTreeMap::new();
    for (account_id, key) in binding_keys(stack) {
        let account = accounts
            .accounts
            .iter()
            .find(|account| {
                account.provider_account_id == account_id && account.kind == key.provider
            })
            .ok_or_else(|| {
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
            connection.adapter.scope().clone(),
            RemoteRepositoryId::new(&key.remote_repository_id)?,
            RepositoryLocator::parse(&record.full_path)?,
        );
        let host = connection.adapter.scope().instance().web_origin().host().to_string();
        repositories.insert(
            (account_id, key),
            BoundRepository { connection, identity, host, full_path: record.full_path },
        );
    }
    Ok(repositories)
}

fn submission_push_remote(
    repo_path: &str,
    stack: &Stack,
    repositories: &BoundRepositories,
) -> shared_errors::Result<String> {
    if repositories.is_empty() {
        let remotes = git_engine::list_remotes(repo_path)?;
        return remotes
            .iter()
            .find(|remote| remote.name == PREFERRED_REMOTE)
            .or_else(|| remotes.first())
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
                        && bound.full_path.eq_ignore_ascii_case(&identity.full_path())
                }) =>
            {
                matches.push(remote.name.clone())
            }
            Ok(_) => {}
            Err(Error::Validation { .. }) => {}
            Err(error) => return Err(error),
        }
    }
    if matches.len() != 1 {
        return Err(stale(stack));
    }
    matches.pop().ok_or_else(|| stale(stack))
}

fn bound_for<'a>(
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

fn step_mismatch() -> Error {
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
            .adapter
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
        let support = match bound.connection.adapter.list_all_native_stacks(&bound.identity).await?
        {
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

async fn submission_observed_and_enriched_stack(
    stack: &Stack,
    repositories: &BoundRepositories,
) -> shared_errors::Result<(Stack, git_engine::ObservedProviderState)> {
    let (observed, requests) = submission_observed_provider_state(stack, repositories).await?;
    let enriched =
        gitvane_core::stack_submission_sources::enrich_observed_sources(stack, &requests)?;
    Ok((enriched, observed))
}

pub async fn preview_stack_submission_impl(
    store: &Arc<store::SqlStore>,
    provider: &Arc<ProviderService>,
    credentials: &Arc<dyn RepositoryCredentials>,
    request: StackSubmissionPreviewRequest,
) -> Result<StackSubmissionPreview, IpcError> {
    let identity = dispatch::run_repository_identity_operation(
        request.repo_path.clone(),
        GitOperationKind::Read,
        |identity| path_to_string(&identity),
    )
    .await?;
    let stack =
        load_stack(store, &identity, request.stack_id.as_str()).await.map_err(IpcError::from)?;
    repository_identity(&stack, &identity, PREVIEW_COMMAND).map_err(IpcError::from)?;
    let repositories = bound_repositories(store, provider, &stack).await.map_err(IpcError::from)?;
    let repo_path = request.repo_path;
    let credentials = Arc::clone(credentials);
    dispatch::run_repository_identity_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        move |identity_path| {
            let identity = path_to_string(&identity_path)?;
            repository_identity(&stack, &identity, PREVIEW_COMMAND)?;
            let remote = submission_push_remote(&repo_path, &stack, &repositories)?;
            let (stack, observed) =
                block_on(submission_observed_and_enriched_stack(&stack, &repositories))?;
            let repository = git_engine::StackRepository::open(
                &repo_path,
                git_engine::STACK_ANCESTRY_MAX_COMMITS,
            )?;
            let validated = git_engine::validate_stack(&stack, &repository)?;
            let projection = git_engine::project_for_providers(&validated);
            let sync = git_engine::diff_against_observed(&validated, &projection, &observed)?;
            let branches = validated
                .ordered_nodes()
                .iter()
                .map(|node| node.branch_name.clone())
                .collect::<Vec<_>>();
            let tips = dispatch::with_repository_credentials(
                credentials.as_ref(),
                Path::new(&repo_path),
                |source| {
                    git_engine::observe_remote_branch_tips(&repo_path, &remote, &branches, source)
                },
            )?;
            git_engine::plan_stack_subtree_submission(
                &validated,
                &projection,
                &sync,
                &remote,
                &tips,
                request.root_branch.as_deref(),
            )
        },
    )
    .await
}

fn action_step(action: &StackSubmissionAction, remote_name: &str) -> StackStepAction {
    match action {
        StackSubmissionAction::LeasePush { layer, lease_fence } => StackStepAction::LeasePush {
            remote_name: remote_name.to_string(),
            layer: layer.clone(),
            lease_fence: lease_fence.clone(),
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

fn operation_for(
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

fn terminalize_orphan(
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
            journal.set_step_state(
                &operation.id,
                step.ordinal,
                StackStepState::Uncertain,
                now_unix_ms()?,
            )?;
        }
    }
    journal.transition(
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

enum ActionResult {
    Applied,
    Rejected(Box<StackSubmissionRejection>),
    Uncertain,
}

fn provider_outcome<T>(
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

fn classify_action_error(error: Error, action: &StackSubmissionAction) -> ActionResult {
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

fn definite_post_send_refusal(error: &Error) -> bool {
    match error {
        Error::PushRejected { .. }
        | Error::PushNonFastForward { .. }
        | Error::RateLimited { .. } => true,
        Error::ProviderResponse { status_code, .. } => {
            (PROVIDER_CLIENT_ERROR_MIN..=PROVIDER_CLIENT_ERROR_MAX).contains(status_code)
                && *status_code != PROVIDER_REQUEST_TIMEOUT
        }
        _ => false,
    }
}

fn record_pushed_binding(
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

struct ActionExecutionContext<'a> {
    repo_path: &'a str,
    remote_name: &'a str,
    preview: &'a StackSubmissionPreview,
    repositories: &'a BoundRepositories,
    credentials: &'a dyn CredentialSource,
}

fn submission_run_action(
    repo_path: &str,
    remote_name: &str,
    action: &StackSubmissionAction,
    sync_step: Option<&StackProviderSyncStep>,
    preview: &StackSubmissionPreview,
    repositories: &BoundRepositories,
    credentials: &dyn CredentialSource,
) -> shared_errors::Result<ActionResult> {
    match action {
        StackSubmissionAction::LeasePush { layer, lease_fence } => Ok(
            match dispatch::settle_repository_credentials(
                credentials,
                git_engine::lease_push_submission_layer(
                    repo_path,
                    remote_name,
                    layer,
                    lease_fence,
                    credentials,
                ),
            )? {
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
            },
        ),
        StackSubmissionAction::RetargetBase { branch_name, binding, projected_base } => {
            let bound = bound_for(repositories, binding)?;
            let expected_head = preview
                .layers_bottom_to_top
                .iter()
                .find(|layer| layer.branch_name == *branch_name)
                .ok_or_else(step_mismatch)?;
            let result = block_on(bound.connection.adapter.retarget_change_request_base(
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
            let bound = bound_for(repositories, binding)?;
            Ok(provider_outcome(
                block_on(bound.connection.adapter.unstack_pull_request(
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
            let bound = bound_for(repositories, binding)?;
            Ok(provider_outcome(
                block_on(bound.connection.adapter.add_to_native_stack(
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
            let bound = bound_for(repositories, binding)?;
            if binding.provider != repository.provider
                || binding.remote_repository_id != repository.remote_repository_id
            {
                return Err(step_mismatch());
            }
            Ok(provider_outcome(
                block_on(
                    bound
                        .connection
                        .adapter
                        .create_native_stack(&bound.identity, pull_requests_bottom_to_top),
                ),
                action,
            ))
        }
    }
}

fn execute_submission_action(
    journal: &mut SqlStackOperationJournal,
    operation_id: &StackOperationId,
    ordinal: u32,
    action: &StackSubmissionAction,
    sync_step: Option<&StackProviderSyncStep>,
    context: &ActionExecutionContext<'_>,
) -> shared_errors::Result<ActionResult> {
    journal.set_step_state(operation_id, ordinal, StackStepState::Dispatching, now_unix_ms()?)?;
    let result = match submission_run_action(
        context.repo_path,
        context.remote_name,
        action,
        sync_step,
        context.preview,
        context.repositories,
        context.credentials,
    ) {
        Ok(result) => result,
        Err(error) => classify_action_error(error, action),
    };
    let state = match &result {
        ActionResult::Applied => StackStepState::Applied,
        ActionResult::Rejected(_) => StackStepState::Failed,
        ActionResult::Uncertain => StackStepState::Uncertain,
    };
    journal.set_step_state(operation_id, ordinal, state, now_unix_ms()?)?;
    Ok(result)
}

pub async fn confirm_stack_submission_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    provider: Arc<ProviderService>,
    credentials: Arc<dyn RepositoryCredentials>,
    request: ConfirmStackSubmissionRequest,
    job: JobId,
) -> Result<StackSubmissionReceipt, IpcError> {
    let preview = request.preview;
    dispatch::run_resumable_repository_stack_mutation(
        route,
        request.repo_path,
        Some(job.clone()),
        move |canonical, context| {
            let repo_path = path_to_string(&canonical)?;
            let repository_credentials = credentials.for_repository(&canonical);
            let identity = path_to_string(&git_engine::repository_identity(&repo_path)?)?;
            let stack = block_on(load_stack(&store, &identity, preview.stack_id.as_str()))?;
            repository_identity(&stack, &identity, CONFIRM_COMMAND)?;
            terminalize_orphan(&store, &identity, &stack)?;
            let repositories = block_on(bound_repositories(&store, &provider, &stack))?;
            let expected_remote = submission_push_remote(&repo_path, &stack, &repositories)?;
            let repository = git_engine::StackRepository::open(
                &repo_path,
                git_engine::STACK_ANCESTRY_MAX_COMMITS,
            )?;
            let (enriched, observed) =
                block_on(submission_observed_and_enriched_stack(&stack, &repositories))?;
            let validated = git_engine::validate_stack(&enriched, &repository)?;
            let projection = git_engine::project_for_providers(&validated);
            let sync = git_engine::diff_against_observed(&validated, &projection, &observed)?;
            git_engine::verify_submission_preview_is_current(
                &repo_path,
                &validated,
                &projection,
                &sync,
                &preview,
                &expected_remote,
            )?;
            block_on(gitvane_core::stack_submission_sources::persist_observed_sources(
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
            journal.begin(&operation)?;
            let mut confirmed = Vec::new();
            let mut pushed_layers = Vec::new();
            let mut provider_index = 0usize;
            for (index, action) in preview.planned_actions.iter().enumerate() {
                if context.cancellation_requested()? {
                    journal.transition(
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
                    });
                }
                let ordinal = u32::try_from(index).map_err(|_| step_mismatch())?;
                let sync_step = if matches!(action, StackSubmissionAction::LeasePush { .. }) {
                    None
                } else {
                    let step = preview.provider_sync_steps.get(provider_index);
                    provider_index += 1;
                    step
                };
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
                        journal.transition(
                            &id,
                            &StackOperationState::Failed {
                                detail: SUBMISSION_REJECTED.to_string(),
                            },
                            now_unix_ms()?,
                        )?;
                        record_pushed_bindings(&store, &identity, &stack, &pushed_layers)?;
                        return Ok(StackSubmissionReceipt {
                            operation_id: id,
                            outcome: StackSubmissionOutcome::Rejected {
                                first_rejection: *first_rejection,
                                inconsistent_provider_bindings: inconsistent_bindings(
                                    &confirmed, action,
                                ),
                                unattempted_actions: preview.planned_actions[index + 1..].to_vec(),
                            },
                        });
                    }
                    ActionResult::Uncertain => {
                        journal.transition(
                            &id,
                            &StackOperationState::Failed {
                                detail: SUBMISSION_UNCERTAIN.to_string(),
                            },
                            now_unix_ms()?,
                        )?;
                        record_pushed_bindings(&store, &identity, &stack, &pushed_layers)?;
                        return Ok(StackSubmissionReceipt {
                            operation_id: id,
                            outcome: StackSubmissionOutcome::Uncertain {
                                delivery: StackSubmissionUncertainDelivery {
                                    confirmed_actions: confirmed,
                                    uncertain_action: action.clone(),
                                    unattempted_actions: preview.planned_actions[index + 1..]
                                        .to_vec(),
                                },
                            },
                        });
                    }
                }
            }
            journal.transition(&id, &StackOperationState::Completed, now_unix_ms()?)?;
            record_pushed_bindings(&store, &identity, &stack, &pushed_layers)?;
            Ok(StackSubmissionReceipt {
                operation_id: id,
                outcome: StackSubmissionOutcome::Completed,
            })
        },
    )
    .await
}

#[cfg(test)]
#[path = "../tests/unit/stack_submission.rs"]
mod tests;
