use std::collections::{BTreeMap, BTreeSet};

use git2::{ErrorCode, Oid};
use shared_errors::Error;
use shared_types::{
    StackOperation, StackOperationKind, StackOperationState, StackRestorePointBranch,
    StackRestorePointRefusal, StackRestorePointStatus, StackStepAction,
};

use crate::repository::{git_err, open_repository};
use crate::stack_graph::ValidatedStack;
use crate::{STACK_OPERATION_ID_MAX_BYTES, STACK_RESTACK_RESTORE_REF_PREFIX};

const OPERATION: &str = "list_stack_restore_points";
const MALFORMED_REF: &str = "stack restore ref has an invalid operation or branch path";
const SYMBOLIC_REF: &str = "stack restore ref does not resolve to a commit";
const INVALID_TIMESTAMP: &str = "stack restore reflog timestamp is outside the supported range";
const FOREIGN_STEP: &str = "restack operation carries a step that is not a ref update";
const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
const MILLIS_PER_SECOND: i64 = 1_000;

pub struct StackRestorePointRefs {
    pub operation_id: String,
    pub branches: Vec<StackRestorePointBranch>,
    pub written_at_unix_ms: Option<i64>,
}

pub fn list_stack_restore_point_refs(repo_path: &str) -> Result<Vec<StackRestorePointRefs>, Error> {
    let repository = open_repository(repo_path)?;
    let glob = format!("{STACK_RESTACK_RESTORE_REF_PREFIX}*");
    let references = repository.references_glob(&glob).map_err(|err| git_err(OPERATION, err))?;
    let mut grouped: BTreeMap<String, StackRestorePointRefs> = BTreeMap::new();
    for reference in references {
        let reference = reference.map_err(|err| git_err(OPERATION, err))?;
        let name = reference.name().map_err(|err| git_err(OPERATION, err))?;
        let remainder = name
            .strip_prefix(STACK_RESTACK_RESTORE_REF_PREFIX)
            .ok_or_else(|| Error::Validation { reason: MALFORMED_REF.to_string() })?;
        let (operation_id, branch_name) = remainder
            .split_once('/')
            .ok_or_else(|| Error::Validation { reason: MALFORMED_REF.to_string() })?;
        let valid_id = !operation_id.is_empty()
            && operation_id.len() <= STACK_OPERATION_ID_MAX_BYTES
            && operation_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        if !valid_id || branch_name.is_empty() {
            return Err(Error::Validation { reason: MALFORMED_REF.to_string() });
        }
        let target = reference
            .target()
            .ok_or_else(|| Error::Validation { reason: SYMBOLIC_REF.to_string() })?;
        let written = match repository.reflog(name) {
            Ok(log) => log
                .get(0)
                .map(|entry| entry.committer().when().seconds())
                .map(|seconds| {
                    seconds
                        .checked_mul(MILLIS_PER_SECOND)
                        .ok_or_else(|| Error::Validation { reason: INVALID_TIMESTAMP.to_string() })
                })
                .transpose()?,
            Err(err) if err.code() == ErrorCode::NotFound => None,
            Err(err) => return Err(git_err(OPERATION, err)),
        };
        let group =
            grouped.entry(operation_id.to_string()).or_insert_with(|| StackRestorePointRefs {
                operation_id: operation_id.to_string(),
                branches: Vec::new(),
                written_at_unix_ms: None,
            });
        group.branches.push(StackRestorePointBranch {
            branch_name: branch_name.to_string(),
            target_oid: target.to_string(),
        });
        group.written_at_unix_ms = match (group.written_at_unix_ms, written) {
            (Some(previous), Some(current)) => Some(previous.max(current)),
            (None, current) => current,
            (previous, None) => previous,
        };
    }
    Ok(grouped.into_values().collect())
}

pub fn inspect_stack_restore_point(
    repo_path: &str,
    point: &StackRestorePointRefs,
    operation: &StackOperation,
    validated: &ValidatedStack,
) -> Result<StackRestorePointStatus, Error> {
    use StackRestorePointRefusal as Refusal;
    let refused = |reason| StackRestorePointStatus::Refused { reason };
    if operation.id.as_str() != point.operation_id.as_str()
        || operation.stack_id != validated.stack().id
        || operation.kind != StackOperationKind::Restack
    {
        return Ok(refused(Refusal::OperationMismatch));
    }
    if !matches!(
        operation.state,
        StackOperationState::Completed | StackOperationState::Failed { .. }
    ) {
        return Ok(refused(Refusal::OperationUnfinished));
    }
    let members: BTreeSet<&str> =
        validated.ordered_nodes().iter().map(|node| node.branch_name.as_str()).collect();
    if point.branches.iter().any(|branch| !members.contains(branch.branch_name.as_str())) {
        return Ok(refused(Refusal::StackChanged));
    }
    let mut latest: BTreeMap<&str, (u32, Oid)> = BTreeMap::new();
    for step in &operation.steps {
        let new_oid = match &step.action {
            StackStepAction::RefUpdate { new_oid, .. } => {
                Oid::from_str(new_oid).map_err(|err| git_err(OPERATION, err))?
            }
            _ => return Err(Error::Validation { reason: FOREIGN_STEP.to_string() }),
        };
        let slot = latest.entry(step.branch_name.as_str()).or_insert((step.ordinal, new_oid));
        if slot.0 <= step.ordinal {
            *slot = (step.ordinal, new_oid);
        }
    }
    let recorded: BTreeMap<&str, &str> = point
        .branches
        .iter()
        .map(|branch| (branch.branch_name.as_str(), branch.target_oid.as_str()))
        .collect();
    let repository = open_repository(repo_path)?;
    for node in validated.ordered_nodes() {
        let Some(restored) = recorded.get(node.branch_name.as_str()) else {
            return Ok(refused(Refusal::PointMissing));
        };
        let restored = Oid::from_str(restored).map_err(|err| git_err(OPERATION, err))?;
        let expected = match latest.get(node.branch_name.as_str()) {
            Some((_, oid)) => *oid,
            None => restored,
        };
        let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{}", node.branch_name);
        let observed = match repository.refname_to_id(&branch_ref) {
            Ok(oid) => oid,
            Err(err) if err.code() == ErrorCode::NotFound => {
                return Ok(refused(Refusal::BranchMissing))
            }
            Err(err) => return Err(git_err(OPERATION, err)),
        };
        if observed != expected && observed != restored {
            return Ok(refused(Refusal::TipDiverged));
        }
    }
    Ok(StackRestorePointStatus::Restorable)
}
