use std::path::Path;

use providers::contract::dto::ChangeRequestState;
use providers::transport::pagination::PageCursor;
use shared_errors::{Error, Result};
use shared_types::{
    StackOperation, StackOperationKind, StackOperationState, StackStepAction, StackStepState,
    StackSubmissionRemoteTip,
};

use crate::stack_convert::stored_stack_operation_to_dto;
use crate::stack_journal::block_on;

const OPERATION_NOT_FOUND: &str = "stack submission operation is not present in this repository";
const INVALID_RECOVERY_OPERATION: &str = "operation is not a failed stack submission";
const INVALID_RECOVERY_STEP: &str = "operation has no single uncertain submission write";
const INVALID_REMOTE_OBSERVATION: &str = "remote observation does not match the uncertain branch";
const RECOVERY_CLOCK_FAILURE: &str = "stack submission recovery time could not be represented";
const CREATE_RECOVERY_UNRESOLVED: &str = "provider pull request creation is still uncertain";
const MAX_CREATE_RECOVERY_PAGES: usize = 100;

pub fn classify_submission_tip(
    observed: &StackSubmissionRemoteTip,
    target_oid: &str,
    lease_fence: &StackSubmissionRemoteTip,
) -> StackStepState {
    if *observed == (StackSubmissionRemoteTip::AtOid { oid: target_oid.to_string() }) {
        StackStepState::Applied
    } else if observed == lease_fence {
        StackStepState::NotApplied
    } else {
        StackStepState::Diverged
    }
}

fn now_unix_ms() -> Result<i64> {
    workspace_runtime::unix_millis::now().map_err(|_| invalid(RECOVERY_CLOCK_FAILURE))
}

fn recovery_operation(
    store: &store::SqlStore,
    repo_path: &Path,
    operation_id: &str,
) -> Result<(String, store::RecordId, StackOperation)> {
    let path = repo_path.to_str().ok_or_else(|| invalid(INVALID_RECOVERY_OPERATION))?;
    let identity_path = git_engine::repository_identity(path)?;
    let identity = identity_path.to_str().ok_or_else(|| invalid(INVALID_RECOVERY_OPERATION))?;
    let record_id = store::RecordId::parse(operation_id)?;
    let record = block_on(store.find_stack_operation(record_id.clone(), identity.to_owned()))?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_OPERATION_TABLE,
            detail: OPERATION_NOT_FOUND.to_string(),
        })?;
    let operation = stored_stack_operation_to_dto(record)?;
    Ok((identity.to_owned(), record_id, operation))
}

fn resolve_submission_step(
    store: &store::SqlStore,
    record_id: store::RecordId,
    identity: &str,
    ordinal: u32,
    state: StackStepState,
) -> Result<StackOperation> {
    let ordinal = i32::try_from(ordinal).map_err(|_| invalid(INVALID_RECOVERY_STEP))?;
    let record = block_on(store.resolve_uncertain_submission_step(
        record_id,
        identity.to_owned(),
        ordinal,
        crate::stack_convert::stack_step_state_to_stored(state),
        now_unix_ms()?,
    ))?;
    stored_stack_operation_to_dto(record)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

pub fn recover_uncertain_submission(
    store: &store::SqlStore,
    repo_path: &Path,
    operation_id: &str,
    credentials: &dyn git_engine::CredentialSource,
) -> Result<StackOperation> {
    let path = repo_path.to_str().ok_or_else(|| invalid(INVALID_RECOVERY_OPERATION))?;
    let (identity, record_id, operation) = recovery_operation(store, repo_path, operation_id)?;
    if operation.kind != StackOperationKind::Submit {
        return Err(invalid(INVALID_RECOVERY_OPERATION));
    }
    let StackOperationState::Failed { detail } = &operation.state else {
        return Err(invalid(INVALID_RECOVERY_OPERATION));
    };
    let uncertain: Vec<_> =
        operation.steps.iter().filter(|step| step.state == StackStepState::Uncertain).collect();
    if uncertain.is_empty() {
        let resolved: Vec<_> = operation
            .steps
            .iter()
            .filter(|step| {
                matches!(
                    step.state,
                    StackStepState::Applied
                        | StackStepState::NotApplied
                        | StackStepState::Diverged
                        | StackStepState::Failed
                ) && matches!(
                    &step.action,
                    StackStepAction::LeasePush { .. }
                        | StackStepAction::CreateChangeRequest { .. }
                        | StackStepAction::SubmissionRetargetBase { .. }
                )
            })
            .collect();
        if let Some(recovered_state) =
            detail.strip_prefix(store::STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX)
            && resolved.iter().any(|step| {
                crate::stack_convert::stack_step_state_to_stored(step.state).as_str()
                    == recovered_state
            })
        {
            return Ok(operation);
        }
    }
    let [step] = uncertain.as_slice() else {
        return Err(invalid(INVALID_RECOVERY_STEP));
    };
    let StackStepAction::LeasePush { remote_name, layer, lease_fence } = &step.action else {
        return Err(invalid(INVALID_RECOVERY_STEP));
    };
    if step.branch_name != layer.branch_name {
        return Err(invalid(INVALID_RECOVERY_STEP));
    }
    let branches = vec![layer.branch_name.clone()];
    let observations =
        git_engine::observe_remote_branch_tips(path, remote_name, &branches, credentials)?;
    let [observed] = observations.as_slice() else {
        return Err(invalid(INVALID_REMOTE_OBSERVATION));
    };
    if observed.branch_name != layer.branch_name {
        return Err(invalid(INVALID_REMOTE_OBSERVATION));
    }
    let state = classify_submission_tip(&observed.tip, &layer.tip_oid, lease_fence);
    resolve_submission_step(store, record_id, &identity, step.ordinal, state)
}

pub fn recover_uncertain_submission_with_provider(
    store: &store::SqlStore,
    repo_path: &Path,
    operation_id: &str,
    credentials: &dyn git_engine::CredentialSource,
    provider: &dyn crate::stack_submission::SubmissionProvider,
) -> Result<StackOperation> {
    let (identity, record_id, operation) = recovery_operation(store, repo_path, operation_id)?;
    let uncertain: Vec<_> =
        operation.steps.iter().filter(|step| step.state == StackStepState::Uncertain).collect();
    let [step] = uncertain.as_slice() else {
        return recover_uncertain_submission(store, repo_path, operation_id, credentials);
    };
    if let StackStepAction::SubmissionRetargetBase { branch_name, binding, projected_base } =
        &step.action
    {
        if operation.kind != StackOperationKind::Submit
            || !matches!(operation.state, StackOperationState::Failed { .. })
            || step.branch_name != *branch_name
            || projected_base.branch_name != *branch_name
        {
            return Err(invalid(INVALID_RECOVERY_OPERATION));
        }
        let stack = block_on(crate::stack_submission::load_stack(
            store,
            &identity,
            operation.stack_id.as_str(),
        ))?;
        let node = stack
            .nodes
            .iter()
            .find(|node| node.branch_name == *branch_name)
            .ok_or_else(|| invalid(INVALID_RECOVERY_STEP))?;
        if node.provider_binding.as_ref() != Some(binding) {
            return Err(invalid(INVALID_RECOVERY_STEP));
        }
        let repositories =
            block_on(crate::stack_submission::bound_repositories(store, provider, &stack))?;
        let bound = crate::stack_submission::bound_for(&repositories, binding)?;
        let request = block_on(
            bound.connection.adapter().request(&bound.identity, binding.change_request_number),
        )?;
        let expected_source =
            binding.source_repository_id.as_deref().or(Some(binding.remote_repository_id.as_str()));
        if request.number != binding.change_request_number
            || request.source.ref_name != *branch_name
            || request.source.repository_id.as_ref().map(|id| id.as_str()) != expected_source
            || request.target.repository_id.as_ref() != Some(bound.identity.remote_id())
            || request.from_fork != binding.source_repository_id.is_some()
            || request.head_oid != binding.last_seen_head_oid
            || request.state != ChangeRequestState::Open
        {
            return Err(invalid(INVALID_REMOTE_OBSERVATION));
        }
        let state = if request.target.ref_name == projected_base.target_branch {
            StackStepState::Applied
        } else {
            StackStepState::Failed
        };
        return resolve_submission_step(store, record_id, &identity, step.ordinal, state);
    }
    let StackStepAction::CreateChangeRequest { branch_name, target_branch, account_id, repository } =
        &step.action
    else {
        return recover_uncertain_submission(store, repo_path, operation_id, credentials);
    };
    if operation.kind != StackOperationKind::Submit
        || !matches!(operation.state, StackOperationState::Failed { .. })
        || step.branch_name != *branch_name
        || provider.creation_target() != Some((account_id.clone(), repository.clone()))
    {
        return Err(invalid(INVALID_RECOVERY_OPERATION));
    }
    let stack = block_on(crate::stack_submission::load_stack(
        store,
        &identity,
        operation.stack_id.as_str(),
    ))?;
    let node = stack
        .nodes
        .iter()
        .find(|node| node.branch_name == *branch_name)
        .ok_or_else(|| invalid(INVALID_RECOVERY_STEP))?;
    let repositories =
        block_on(crate::stack_submission::bound_repositories(store, provider, &stack))?;
    let bound = repositories
        .get(&(account_id.clone(), repository.clone()))
        .ok_or_else(|| invalid(INVALID_RECOVERY_STEP))?;
    let request = block_on(async {
        let mut cursor = PageCursor::First;
        let mut match_found = None;
        for _ in 0..MAX_CREATE_RECOVERY_PAGES {
            let page = bound.connection.adapter().requests(&bound.identity, cursor).await?;
            let next = page.cursor();
            for candidate in page.items {
                if candidate.source.ref_name == *branch_name
                    && candidate.source.repository_id.as_ref() == Some(bound.identity.remote_id())
                    && candidate.target.ref_name == *target_branch
                    && candidate.head_oid == node.tip_oid
                    && candidate.state == ChangeRequestState::Open
                    && candidate.number > 0
                {
                    if match_found.is_some() {
                        return Err(invalid(CREATE_RECOVERY_UNRESOLVED));
                    }
                    match_found = Some(candidate);
                }
            }
            match next {
                Some(next) => cursor = next,
                None => return Ok(match_found),
            }
        }
        Err(invalid(CREATE_RECOVERY_UNRESOLVED))
    })?;
    let request = request.ok_or_else(|| invalid(CREATE_RECOVERY_UNRESOLVED))?;
    let binding = crate::stack_submission::created_change_request_binding(
        repository,
        account_id,
        target_branch,
        request,
    );
    if node.provider_binding.is_none() {
        crate::stack_submission::record_created_binding(
            store,
            operation_id,
            &identity,
            branch_name,
            &binding,
        )?;
    } else if node.provider_binding.as_ref() != Some(&binding) {
        return Err(invalid(CREATE_RECOVERY_UNRESOLVED));
    }
    resolve_submission_step(store, record_id, &identity, step.ordinal, StackStepState::Applied)
}
