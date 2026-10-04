use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use providers::contract::dto::ChangeRequestState;
use providers::transport::pagination::PageCursor;
use shared_errors::{Error, Result};
use shared_types::StackProviderBinding;
use shared_types::provider::ProviderRequestState;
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
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: RECOVERY_CLOCK_FAILURE.to_string() })?;
    i64::try_from(elapsed.as_millis())
        .map_err(|_| Error::Validation { reason: RECOVERY_CLOCK_FAILURE.to_string() })
}

pub fn recover_uncertain_submission(
    store: &store::SqlStore,
    repo_path: &Path,
    operation_id: &str,
    credentials: &dyn git_engine::CredentialSource,
) -> Result<StackOperation> {
    let path = repo_path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_RECOVERY_OPERATION.to_string() })?;
    let identity_path = git_engine::repository_identity(path)?;
    let identity = identity_path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_RECOVERY_OPERATION.to_string() })?;
    let record_id = store::RecordId::parse(operation_id)?;
    let record = block_on(store.find_stack_operation(record_id.clone(), identity.to_string()))?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_OPERATION_TABLE,
            detail: OPERATION_NOT_FOUND.to_string(),
        })?;
    let operation = stored_stack_operation_to_dto(record)?;
    if operation.kind != StackOperationKind::Submit {
        return Err(Error::Validation { reason: INVALID_RECOVERY_OPERATION.to_string() });
    }
    let StackOperationState::Failed { detail } = &operation.state else {
        return Err(Error::Validation { reason: INVALID_RECOVERY_OPERATION.to_string() });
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
        return Err(Error::Validation { reason: INVALID_RECOVERY_STEP.to_string() });
    };
    let StackStepAction::LeasePush { remote_name, layer, lease_fence } = &step.action else {
        return Err(Error::Validation { reason: INVALID_RECOVERY_STEP.to_string() });
    };
    if step.branch_name != layer.branch_name {
        return Err(Error::Validation { reason: INVALID_RECOVERY_STEP.to_string() });
    }
    let branches = vec![layer.branch_name.clone()];
    let observations =
        git_engine::observe_remote_branch_tips(path, remote_name, &branches, credentials)?;
    let [observed] = observations.as_slice() else {
        return Err(Error::Validation { reason: INVALID_REMOTE_OBSERVATION.to_string() });
    };
    if observed.branch_name != layer.branch_name {
        return Err(Error::Validation { reason: INVALID_REMOTE_OBSERVATION.to_string() });
    }
    let state = classify_submission_tip(&observed.tip, &layer.tip_oid, lease_fence);
    let ordinal = i32::try_from(step.ordinal)
        .map_err(|_| Error::Validation { reason: INVALID_RECOVERY_STEP.to_string() })?;
    let record = block_on(store.resolve_uncertain_submission_step(
        record_id,
        identity.to_string(),
        ordinal,
        crate::stack_convert::stack_step_state_to_stored(state),
        now_unix_ms()?,
    ))?;
    stored_stack_operation_to_dto(record)
}

pub fn recover_uncertain_submission_with_provider(
    store: &store::SqlStore,
    repo_path: &Path,
    operation_id: &str,
    credentials: &dyn git_engine::CredentialSource,
    provider: &dyn crate::stack_submission::SubmissionProvider,
) -> Result<StackOperation> {
    let path = repo_path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_RECOVERY_OPERATION.to_owned() })?;
    let identity_path = git_engine::repository_identity(path)?;
    let identity = identity_path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_RECOVERY_OPERATION.to_owned() })?;
    let record_id = store::RecordId::parse(operation_id)?;
    let record = block_on(store.find_stack_operation(record_id.clone(), identity.to_owned()))?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_OPERATION_TABLE,
            detail: OPERATION_NOT_FOUND.to_owned(),
        })?;
    let operation = stored_stack_operation_to_dto(record)?;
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
            return Err(Error::Validation { reason: INVALID_RECOVERY_OPERATION.to_owned() });
        }
        let stack = block_on(crate::stack_submission::load_stack(
            store,
            identity,
            operation.stack_id.as_str(),
        ))?;
        let node = stack
            .nodes
            .iter()
            .find(|node| node.branch_name == *branch_name)
            .ok_or_else(|| Error::Validation { reason: INVALID_RECOVERY_STEP.to_owned() })?;
        if node.provider_binding.as_ref() != Some(binding) {
            return Err(Error::Validation { reason: INVALID_RECOVERY_STEP.to_owned() });
        }
        let repositories =
            block_on(crate::stack_submission::bound_repositories(store, provider, &stack))?;
        let bound = crate::stack_submission::bound_for(&repositories, binding)?;
        let request = block_on(
            bound.connection.adapter().request(&bound.identity, binding.change_request_number),
        )?;
        let expected_source = binding
            .source_repository_id
            .as_deref()
            .unwrap_or(binding.remote_repository_id.as_str());
        if request.number != binding.change_request_number
            || request.source.ref_name != *branch_name
            || request.source.repository_id.as_ref().map(|id| id.as_str()) != Some(expected_source)
            || request.target.repository_id.as_ref() != Some(bound.identity.remote_id())
            || request.from_fork != binding.source_repository_id.is_some()
            || request.head_oid != binding.last_seen_head_oid
            || request.state != ChangeRequestState::Open
        {
            return Err(Error::Validation { reason: INVALID_REMOTE_OBSERVATION.to_owned() });
        }
        let state = if request.target.ref_name == projected_base.target_branch {
            StackStepState::Applied
        } else {
            StackStepState::Failed
        };
        let ordinal = i32::try_from(step.ordinal)
            .map_err(|_| Error::Validation { reason: INVALID_RECOVERY_STEP.to_owned() })?;
        let record = block_on(store.resolve_uncertain_submission_step(
            record_id,
            identity.to_owned(),
            ordinal,
            crate::stack_convert::stack_step_state_to_stored(state),
            now_unix_ms()?,
        ))?;
        return stored_stack_operation_to_dto(record);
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
        return Err(Error::Validation { reason: INVALID_RECOVERY_OPERATION.to_owned() });
    }
    let stack = block_on(crate::stack_submission::load_stack(
        store,
        identity,
        operation.stack_id.as_str(),
    ))?;
    let node = stack
        .nodes
        .iter()
        .find(|node| node.branch_name == *branch_name)
        .ok_or_else(|| Error::Validation { reason: INVALID_RECOVERY_STEP.to_owned() })?;
    let repositories =
        block_on(crate::stack_submission::bound_repositories(store, provider, &stack))?;
    let bound = repositories
        .get(&(account_id.clone(), repository.clone()))
        .ok_or_else(|| Error::Validation { reason: INVALID_RECOVERY_STEP.to_owned() })?;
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
                        return Err(Error::Validation {
                            reason: CREATE_RECOVERY_UNRESOLVED.to_owned(),
                        });
                    }
                    match_found = Some(candidate);
                }
            }
            match next {
                Some(next) => cursor = next,
                None => return Ok(match_found),
            }
        }
        Err(Error::Validation { reason: CREATE_RECOVERY_UNRESOLVED.to_owned() })
    })?;
    let request = request
        .ok_or_else(|| Error::Validation { reason: CREATE_RECOVERY_UNRESOLVED.to_owned() })?;
    let binding = StackProviderBinding {
        provider: repository.provider,
        account_id: account_id.clone(),
        remote_repository_id: repository.remote_repository_id.clone(),
        source_repository_id: None,
        change_request_number: request.number,
        last_seen_head_oid: request.head_oid,
        target_branch: target_branch.clone(),
        state: ProviderRequestState::Open,
    };
    if node.provider_binding.is_none() {
        crate::stack_submission::record_created_binding(
            store,
            operation_id,
            identity,
            branch_name,
            &binding,
        )?;
    } else if node.provider_binding.as_ref() != Some(&binding) {
        return Err(Error::Validation { reason: CREATE_RECOVERY_UNRESOLVED.to_owned() });
    }
    let ordinal = i32::try_from(step.ordinal)
        .map_err(|_| Error::Validation { reason: INVALID_RECOVERY_STEP.to_owned() })?;
    let record = block_on(store.resolve_uncertain_submission_step(
        record_id,
        identity.to_owned(),
        ordinal,
        crate::stack_convert::stack_step_state_to_stored(StackStepState::Applied),
        now_unix_ms()?,
    ))?;
    stored_stack_operation_to_dto(record)
}
