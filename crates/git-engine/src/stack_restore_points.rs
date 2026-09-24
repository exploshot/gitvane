use std::collections::BTreeMap;
use std::io::ErrorKind;

use git2::Reference;
use shared_errors::{Error, StackRejection};
use shared_types::{
    StackOperation, StackOperationId, StackRestorePointBranch, StackRestorePointRefusal,
    StackRestorePointStatus,
};

use crate::repository::{git_err, open_repository};
use crate::stack_graph::{validated_branch_name, ValidatedStack};
use crate::stack_restack::{require_consumable_restore_point, restore_plan, validate_operation_id};
use crate::StackOperationsInFlight;
use crate::STACK_RESTACK_RESTORE_REF_PREFIX;

const OPERATION: &str = "list_stack_restore_points";
const INVALID_REF: &str = "stack restore ref has an invalid name";
const PACKED_REFS_FILE: &str = "packed-refs";

pub struct StackRestorePointRefs {
    pub operation_id: String,
    pub branches: Vec<StackRestorePointBranch>,
    pub invalid_ref: bool,
}

pub fn list_stack_restore_point_refs(repo_path: &str) -> Result<Vec<StackRestorePointRefs>, Error> {
    let repository = open_repository(repo_path)?;
    let glob = format!("{STACK_RESTACK_RESTORE_REF_PREFIX}*");
    let references = repository.references_glob(&glob).map_err(|err| git_err(OPERATION, err))?;
    let mut grouped: BTreeMap<String, StackRestorePointRefs> = BTreeMap::new();
    let packed_path = repository.commondir().join(PACKED_REFS_FILE);
    let packed = match std::fs::read_to_string(&packed_path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            return Err(Error::Repo {
                operation: OPERATION,
                path: Some(packed_path),
                detail: error.to_string(),
            })
        }
    };
    if let Some(contents) = packed {
        for line in contents.lines() {
            let Some((_, name)) = line.split_once(' ') else {
                continue;
            };
            let Some(remainder) = name.strip_prefix(STACK_RESTACK_RESTORE_REF_PREFIX) else {
                continue;
            };
            let (operation_id, branch_name) = split_restore_ref(remainder);
            if !valid_restore_ref(name, operation_id, branch_name) {
                let group = grouped.entry(operation_id.to_string()).or_insert_with(|| {
                    StackRestorePointRefs {
                        operation_id: operation_id.to_string(),
                        branches: Vec::new(),
                        invalid_ref: false,
                    }
                });
                group.invalid_ref = true;
            }
        }
    }
    for reference in references {
        let reference =
            reference.map_err(|_| Error::Validation { reason: INVALID_REF.to_string() })?;
        let name =
            reference.name().map_err(|_| Error::Validation { reason: INVALID_REF.to_string() })?;
        let Some(remainder) = name.strip_prefix(STACK_RESTACK_RESTORE_REF_PREFIX) else {
            continue;
        };
        let (operation_id, branch_name) = split_restore_ref(remainder);
        let group =
            grouped.entry(operation_id.to_string()).or_insert_with(|| StackRestorePointRefs {
                operation_id: operation_id.to_string(),
                branches: Vec::new(),
                invalid_ref: false,
            });
        if !valid_restore_ref(name, operation_id, branch_name) {
            group.invalid_ref = true;
            continue;
        }
        let Some(target) = reference.target() else {
            group.invalid_ref = true;
            continue;
        };
        group.branches.push(StackRestorePointBranch {
            branch_name: branch_name.to_string(),
            target_oid: target.to_string(),
        });
    }
    Ok(grouped.into_values().collect())
}

fn split_restore_ref(remainder: &str) -> (&str, &str) {
    match remainder.split_once('/') {
        Some(parts) => parts,
        None => (remainder, ""),
    }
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
        _ => return Err(error),
    };
    Ok(StackRestorePointStatus::Refused { reason })
}
