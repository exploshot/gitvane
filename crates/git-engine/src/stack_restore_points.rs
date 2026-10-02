use std::collections::BTreeMap;

use git2::Reference;
use shared_errors::{Error, StackRejection};
use shared_types::{
    StackOperation, StackOperationId, StackRestorePointBranch, StackRestorePointRefusal,
    StackRestorePointStatus,
};

use crate::STACK_RESTACK_RESTORE_REF_PREFIX;
use crate::StackOperationsInFlight;
use crate::repository::{git_err, open_repository};
use crate::stack_graph::{ValidatedStack, validated_branch_name};
use crate::stack_restack::{
    require_consumable_restore_point, require_restore_checkouts_present, restore_plan,
    stale_checkouts_refreshable, stale_restore_checkouts, validate_operation_id,
};

const OPERATION: &str = "list_stack_restore_points";
const REF_SEGMENT_SEPARATOR: u8 = b'/';

pub struct StackRestorePointRefs {
    pub operation_id: String,
    pub branches: Vec<StackRestorePointBranch>,
    pub invalid_ref: bool,
}

enum RestoreRefName<'a> {
    Valid { operation_id: &'a str, branch_name: &'a str },
    Invalid { operation_id: String },
}

impl RestoreRefName<'_> {
    fn operation_id(&self) -> &str {
        match self {
            Self::Valid { operation_id, .. } => operation_id,
            Self::Invalid { operation_id } => operation_id,
        }
    }
}

pub fn list_stack_restore_point_refs(repo_path: &str) -> Result<Vec<StackRestorePointRefs>, Error> {
    let repository = open_repository(repo_path)?;
    let glob = format!("{STACK_RESTACK_RESTORE_REF_PREFIX}*");
    let references = repository.references_glob(&glob).map_err(|err| git_err(OPERATION, err))?;
    let mut grouped: BTreeMap<String, StackRestorePointRefs> = BTreeMap::new();
    for reference in references {
        let reference = reference.map_err(|err| git_err(OPERATION, err))?;
        let Some(parsed) = restore_ref_name(reference.name_bytes()) else {
            continue;
        };
        let operation_id = parsed.operation_id().to_string();
        let group = grouped.entry(operation_id.clone()).or_insert_with(|| StackRestorePointRefs {
            operation_id,
            branches: Vec::new(),
            invalid_ref: false,
        });
        match (parsed, reference.target()) {
            (RestoreRefName::Valid { branch_name, .. }, Some(target)) => {
                group.branches.push(StackRestorePointBranch {
                    branch_name: branch_name.to_string(),
                    target_oid: target.to_string(),
                });
            }
            (RestoreRefName::Valid { .. }, None) | (RestoreRefName::Invalid { .. }, _) => {
                group.invalid_ref = true;
            }
        }
    }
    Ok(grouped.into_values().collect())
}

pub fn list_stack_restore_point_refs_for_operations(
    repo_path: &str,
    operation_ids: &[String],
) -> Result<Vec<StackRestorePointRefs>, Error> {
    let repository = open_repository(repo_path)?;
    let mut grouped = BTreeMap::new();
    for operation_id in operation_ids {
        let glob = format!("{STACK_RESTACK_RESTORE_REF_PREFIX}{operation_id}/*");
        let references =
            repository.references_glob(&glob).map_err(|err| git_err(OPERATION, err))?;
        for reference in references {
            let reference = reference.map_err(|err| git_err(OPERATION, err))?;
            let Some(parsed) = restore_ref_name(reference.name_bytes()) else {
                continue;
            };
            let parsed_operation_id = parsed.operation_id().to_string();
            let group = grouped.entry(parsed_operation_id.clone()).or_insert_with(|| {
                StackRestorePointRefs {
                    operation_id: parsed_operation_id,
                    branches: Vec::new(),
                    invalid_ref: false,
                }
            });
            match (parsed, reference.target()) {
                (RestoreRefName::Valid { branch_name, .. }, Some(target)) => {
                    group.branches.push(StackRestorePointBranch {
                        branch_name: branch_name.to_string(),
                        target_oid: target.to_string(),
                    });
                }
                (RestoreRefName::Valid { .. }, None) | (RestoreRefName::Invalid { .. }, _) => {
                    group.invalid_ref = true;
                }
            }
        }
    }
    Ok(grouped.into_values().collect())
}

fn restore_ref_name(name: &[u8]) -> Option<RestoreRefName<'_>> {
    let remainder = name.strip_prefix(STACK_RESTACK_RESTORE_REF_PREFIX.as_bytes())?;
    let invalid = || RestoreRefName::Invalid { operation_id: operation_segment_label(remainder) };
    let Ok(full_name) = std::str::from_utf8(name) else {
        return Some(invalid());
    };
    let Some((operation_id, branch_name)) = full_name
        .strip_prefix(STACK_RESTACK_RESTORE_REF_PREFIX)
        .and_then(|remainder| remainder.split_once(char::from(REF_SEGMENT_SEPARATOR)))
    else {
        return Some(invalid());
    };
    if !valid_restore_ref(full_name, operation_id, branch_name) {
        return Some(invalid());
    }
    Some(RestoreRefName::Valid { operation_id, branch_name })
}

fn operation_segment_label(remainder: &[u8]) -> String {
    let segment: Vec<u8> =
        remainder.iter().copied().take_while(|byte| *byte != REF_SEGMENT_SEPARATOR).collect();
    segment.escape_ascii().to_string()
}

fn valid_restore_ref(name: &str, operation_id: &str, branch_name: &str) -> bool {
    Reference::is_valid_name(name)
        && validate_operation_id(&StackOperationId::new(operation_id.to_string())).is_ok()
        && !branch_name.split('/').any(|segment| segment.is_empty() || segment.contains(".."))
        && validated_branch_name(branch_name).is_ok()
}

pub fn inspect_stack_restore_point(
    repo_path: &str,
    point: &StackRestorePointRefs,
    operation: &StackOperation,
    validated: &ValidatedStack,
    in_flight: &dyn StackOperationsInFlight,
) -> Result<StackRestorePointStatus, Error> {
    use StackRestorePointRefusal as Refusal;
    let refused = |reason| StackRestorePointStatus::Refused { reason };
    if point.invalid_ref {
        return Ok(refused(Refusal::InvalidRef));
    }
    if operation.id.as_str() != point.operation_id {
        return Ok(refused(Refusal::OperationMismatch));
    }
    if let Err(error) = require_consumable_restore_point(validated, operation, in_flight) {
        return map_restore_refusal(error);
    }
    let repository = open_repository(repo_path)?;
    let plan = match restore_plan(&repository, validated, operation) {
        Ok(plan) => plan,
        Err(error) => return map_restore_refusal(error),
    };
    if plan.is_empty() {
        return Ok(refused(Refusal::PointMissing));
    }
    if let Err(error) = require_restore_checkouts_present(repo_path, &plan) {
        return map_restore_refusal(error);
    }
    let stale = stale_restore_checkouts(repo_path, &plan)?;
    if !stale.is_empty() {
        if stale_checkouts_refreshable(&repository, &stale)? {
            return Ok(refused(Refusal::CheckoutStale));
        }
        return Ok(refused(Refusal::CheckoutStaleUnrefreshable));
    }
    if plan.iter().all(|entry| entry.reverted == entry.restored) {
        return Ok(refused(Refusal::AlreadyApplied));
    }
    Ok(StackRestorePointStatus::Restorable)
}

fn map_restore_refusal(error: Error) -> Result<StackRestorePointStatus, Error> {
    use StackRejection as Rejection;
    use StackRestorePointRefusal as Refusal;
    let reason = match &error {
        Error::Stack { reason: Rejection::RestackRestoreOperationMismatch { .. } } => {
            Refusal::OperationMismatch
        }
        Error::Stack { reason: Rejection::RestackRestoreOperationUnfinished { .. } } => {
            Refusal::OperationUnfinished
        }
        Error::Stack { reason: Rejection::RestackRestoreOperationInFlight { .. } } => {
            Refusal::OperationInFlight
        }
        Error::Stack { reason: Rejection::RestackRestoreStackChanged { .. } } => {
            Refusal::StackChanged
        }
        Error::Stack { reason: Rejection::RestackRestorePointMissing { .. } } => {
            Refusal::PointMissing
        }
        Error::Stack { reason: Rejection::RestackRestoreBranchMissing { .. } } => {
            Refusal::BranchMissing
        }
        Error::Stack { reason: Rejection::RestackRestoreTipDiverged { .. } } => {
            Refusal::TipDiverged
        }
        Error::Stack { reason: Rejection::CheckedOutBranchMissing { .. } } => {
            Refusal::CheckoutMissing
        }
        _ => return Err(error),
    };
    Ok(StackRestorePointStatus::Refused { reason })
}
