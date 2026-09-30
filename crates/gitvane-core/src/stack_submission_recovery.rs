use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::{Error, Result};
use shared_types::{
    StackOperation, StackOperationKind, StackOperationState, StackStepAction, StackStepState,
    StackSubmissionRemoteTip,
};

use crate::stack_convert::stored_stack_operation_to_dto;
use crate::stack_journal::block_on;

const OPERATION_NOT_FOUND: &str = "stack submission operation is not present in this repository";
const INVALID_RECOVERY_OPERATION: &str = "operation is not a failed stack submission";
const INVALID_RECOVERY_STEP: &str = "operation has no single uncertain lease push";
const INVALID_REMOTE_OBSERVATION: &str = "remote observation does not match the uncertain branch";
const RECOVERY_CLOCK_FAILURE: &str = "stack submission recovery time could not be represented";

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
                    StackStepState::Applied | StackStepState::NotApplied | StackStepState::Diverged
                ) && matches!(&step.action, StackStepAction::LeasePush { .. })
            })
            .collect();
        if let [resolved] = resolved.as_slice() {
            if *detail
                == format!(
                    "{}{}",
                    store::STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX,
                    crate::stack_convert::stack_step_state_to_stored(resolved.state).as_str()
                )
            {
                return Ok(operation);
            }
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
