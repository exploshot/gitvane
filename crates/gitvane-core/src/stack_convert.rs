// see NGG-374: shared_types::stack <-> store::stack_records conversions.
use shared_errors::{Error, Result};
use shared_types::Stack as DtoStack;
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    ForeignStackTool, StackEdge, StackForeignSnapshot, StackId,
    StackImportRecord as DtoImportRecord, StackMergeBaseCollapse, StackNativeChainOverride,
    StackNode, StackNodeMergeBaseCollapse, StackOperation, StackOperationId, StackOperationKind,
    StackOperationState, StackOperationStep, StackPause, StackPauseReason, StackProvenance,
    StackProviderBinding, StackResolutionDetail, StackResolutionProvenance, StackResolutionTier,
    StackStepAction, StackStepState, StackSyntheticAnchorVerdict,
};

const CHANGE_REQUEST_NUMBER_OUT_OF_RANGE: &str = "change request number does not fit its store";
pub(crate) const STEP_ORDINAL_OUT_OF_RANGE: &str =
    "stack operation step ordinal does not fit its target type";
const RESOLUTION_DETAIL_TIER_MISMATCH: &str =
    "stack step resolution detail must accompany only the structural tier";
const SCHEMA_VERSION_OUT_OF_RANGE: &str = "stack schema version does not fit u32";
const SCHEMA_VERSION_EXCEEDS_STORE: &str = "stack schema version exceeds its stored i32 column";
const IMPORTED_PROVENANCE_MISSING_RECORD: &str =
    "stack provenance is imported but no import record was found";

pub fn provider_kind_to_stored(kind: ProviderKind) -> store::StoredProviderKind {
    match kind {
        ProviderKind::GitHub => store::StoredProviderKind::GitHub,
        ProviderKind::GitLab => store::StoredProviderKind::GitLab,
        ProviderKind::Forgejo => store::StoredProviderKind::Forgejo,
    }
}

pub fn stored_provider_kind_to_dto(kind: store::StoredProviderKind) -> ProviderKind {
    match kind {
        store::StoredProviderKind::GitHub => ProviderKind::GitHub,
        store::StoredProviderKind::GitLab => ProviderKind::GitLab,
        store::StoredProviderKind::Forgejo => ProviderKind::Forgejo,
    }
}

fn provider_request_state_to_stored(
    state: ProviderRequestState,
) -> store::StoredProviderRequestState {
    match state {
        ProviderRequestState::Open => store::StoredProviderRequestState::Open,
        ProviderRequestState::Closed => store::StoredProviderRequestState::Closed,
        ProviderRequestState::Merged => store::StoredProviderRequestState::Merged,
        ProviderRequestState::Locked => store::StoredProviderRequestState::Locked,
    }
}

fn stored_provider_request_state_to_dto(
    state: store::StoredProviderRequestState,
) -> ProviderRequestState {
    match state {
        store::StoredProviderRequestState::Open => ProviderRequestState::Open,
        store::StoredProviderRequestState::Closed => ProviderRequestState::Closed,
        store::StoredProviderRequestState::Merged => ProviderRequestState::Merged,
        store::StoredProviderRequestState::Locked => ProviderRequestState::Locked,
    }
}

fn foreign_stack_tool_to_stored(tool: ForeignStackTool) -> store::StoredForeignStackTool {
    match tool {
        ForeignStackTool::GhStack => store::StoredForeignStackTool::GhStack,
        ForeignStackTool::Graphite => store::StoredForeignStackTool::Graphite,
        ForeignStackTool::GitButler => store::StoredForeignStackTool::GitButler,
    }
}

fn stored_foreign_stack_tool_to_dto(tool: store::StoredForeignStackTool) -> ForeignStackTool {
    match tool {
        store::StoredForeignStackTool::GhStack => ForeignStackTool::GhStack,
        store::StoredForeignStackTool::Graphite => ForeignStackTool::Graphite,
        store::StoredForeignStackTool::GitButler => ForeignStackTool::GitButler,
    }
}

pub fn stack_operation_kind_to_stored(kind: StackOperationKind) -> store::StoredStackOperationKind {
    match kind {
        StackOperationKind::Restack => store::StoredStackOperationKind::Restack,
        StackOperationKind::Submit => store::StoredStackOperationKind::Submit,
        StackOperationKind::Import => store::StoredStackOperationKind::Import,
    }
}

pub fn stored_stack_operation_kind_to_dto(
    kind: store::StoredStackOperationKind,
) -> StackOperationKind {
    match kind {
        store::StoredStackOperationKind::Restack => StackOperationKind::Restack,
        store::StoredStackOperationKind::Submit => StackOperationKind::Submit,
        store::StoredStackOperationKind::Import => StackOperationKind::Import,
    }
}

pub fn stack_step_state_to_stored(state: StackStepState) -> store::StoredStackStepState {
    match state {
        StackStepState::Pending => store::StoredStackStepState::Pending,
        StackStepState::Dispatching => store::StoredStackStepState::Dispatching,
        StackStepState::Applied => store::StoredStackStepState::Applied,
        StackStepState::NotApplied => store::StoredStackStepState::NotApplied,
        StackStepState::Diverged => store::StoredStackStepState::Diverged,
        StackStepState::Failed => store::StoredStackStepState::Failed,
        StackStepState::Uncertain => store::StoredStackStepState::Uncertain,
        StackStepState::RolledBack => store::StoredStackStepState::RolledBack,
        StackStepState::Skipped => store::StoredStackStepState::Skipped,
    }
}

pub fn stored_stack_step_state_to_dto(state: store::StoredStackStepState) -> StackStepState {
    match state {
        store::StoredStackStepState::Pending => StackStepState::Pending,
        store::StoredStackStepState::Dispatching => StackStepState::Dispatching,
        store::StoredStackStepState::Applied => StackStepState::Applied,
        store::StoredStackStepState::NotApplied => StackStepState::NotApplied,
        store::StoredStackStepState::Diverged => StackStepState::Diverged,
        store::StoredStackStepState::Failed => StackStepState::Failed,
        store::StoredStackStepState::Uncertain => StackStepState::Uncertain,
        store::StoredStackStepState::RolledBack => StackStepState::RolledBack,
        store::StoredStackStepState::Skipped => StackStepState::Skipped,
    }
}

pub fn stack_resolution_tier_to_stored(
    tier: StackResolutionTier,
) -> store::StoredStackResolutionTier {
    match tier {
        StackResolutionTier::CherryPick => store::StoredStackResolutionTier::CherryPick,
        StackResolutionTier::SyntheticAnchor => store::StoredStackResolutionTier::SyntheticAnchor,
        StackResolutionTier::Structural => store::StoredStackResolutionTier::Structural,
    }
}

pub fn stored_stack_resolution_tier_to_dto(
    tier: store::StoredStackResolutionTier,
) -> StackResolutionTier {
    match tier {
        store::StoredStackResolutionTier::CherryPick => StackResolutionTier::CherryPick,
        store::StoredStackResolutionTier::SyntheticAnchor => StackResolutionTier::SyntheticAnchor,
        store::StoredStackResolutionTier::Structural => StackResolutionTier::Structural,
    }
}

pub fn stack_resolution_detail_to_stored(
    detail: StackResolutionDetail,
) -> store::StoredStackResolutionDetail {
    store::StoredStackResolutionDetail {
        engine_version: detail.engine_version,
        provenance: match detail.provenance {
            StackResolutionProvenance::Automatic => {
                store::StoredStackResolutionProvenance::Automatic
            }
            StackResolutionProvenance::HumanApproved => {
                store::StoredStackResolutionProvenance::HumanApproved
            }
        },
    }
}

pub fn stored_stack_resolution_detail_to_dto(
    detail: store::StoredStackResolutionDetail,
) -> StackResolutionDetail {
    StackResolutionDetail {
        engine_version: detail.engine_version,
        provenance: match detail.provenance {
            store::StoredStackResolutionProvenance::Automatic => {
                StackResolutionProvenance::Automatic
            }
            store::StoredStackResolutionProvenance::HumanApproved => {
                StackResolutionProvenance::HumanApproved
            }
        },
    }
}

fn change_request_number_to_stored(value: u64) -> Result<i64> {
    i64::try_from(value)
        .map_err(|_| Error::Validation { reason: CHANGE_REQUEST_NUMBER_OUT_OF_RANGE.to_string() })
}

fn change_request_number_to_dto(value: i64) -> Result<u64> {
    u64::try_from(value)
        .map_err(|_| Error::Validation { reason: CHANGE_REQUEST_NUMBER_OUT_OF_RANGE.to_string() })
}

pub fn stack_step_action_to_stored(
    action: &StackStepAction,
) -> Result<store::StoredStackStepAction> {
    Ok(match action {
        StackStepAction::RefUpdate { ref_name, expected_oid, new_oid, backup_ref } => {
            store::StoredStackStepAction::RefUpdate {
                ref_name: ref_name.clone(),
                expected_oid: expected_oid.clone(),
                new_oid: new_oid.clone(),
                backup_ref: backup_ref.clone(),
            }
        }
        StackStepAction::Push { remote_name, expected_remote_oid, new_oid } => {
            store::StoredStackStepAction::Push {
                remote_name: remote_name.clone(),
                expected_remote_oid: expected_remote_oid.clone(),
                new_oid: new_oid.clone(),
            }
        }
        StackStepAction::RetargetBase { change_request_number, target_branch } => {
            store::StoredStackStepAction::RetargetBase {
                change_request_number: change_request_number_to_stored(*change_request_number)?,
                target_branch: target_branch.clone(),
            }
        }
        StackStepAction::RecordImport { imported_stack_id } => {
            store::StoredStackStepAction::RecordImport {
                imported_stack_id: imported_stack_id.as_str().to_string(),
            }
        }
        StackStepAction::LeasePush { remote_name, layer, lease_fence } => {
            store::StoredStackStepAction::LeasePush {
                remote_name: remote_name.clone(),
                layer: layer.clone(),
                lease_fence: lease_fence.clone(),
            }
        }
        StackStepAction::CreateChangeRequest {
            branch_name,
            target_branch,
            account_id,
            repository,
        } => store::StoredStackStepAction::CreateChangeRequest {
            branch_name: branch_name.clone(),
            target_branch: target_branch.clone(),
            account_id: account_id.clone(),
            repository: repository.clone(),
        },
        StackStepAction::SubmissionRetargetBase { branch_name, binding, projected_base } => {
            store::StoredStackStepAction::SubmissionRetargetBase {
                branch_name: branch_name.clone(),
                binding: binding.clone(),
                projected_base: projected_base.clone(),
            }
        }
        StackStepAction::UnstackPullRequest { branch_name, binding, projected_chain } => {
            store::StoredStackStepAction::UnstackPullRequest {
                branch_name: branch_name.clone(),
                binding: binding.clone(),
                projected_chain: projected_chain.clone(),
            }
        }
        StackStepAction::AddToNativeStack { branch_name, binding, projected_chain } => {
            store::StoredStackStepAction::AddToNativeStack {
                branch_name: branch_name.clone(),
                binding: binding.clone(),
                projected_chain: projected_chain.clone(),
            }
        }
        StackStepAction::CreateNativeStack { projected_chain, bindings } => {
            store::StoredStackStepAction::CreateNativeStack {
                projected_chain: projected_chain.clone(),
                bindings: bindings.clone(),
            }
        }
    })
}

pub fn stored_stack_step_action_to_dto(
    action: store::StoredStackStepAction,
) -> Result<StackStepAction> {
    Ok(match action {
        store::StoredStackStepAction::RefUpdate { ref_name, expected_oid, new_oid, backup_ref } => {
            StackStepAction::RefUpdate { ref_name, expected_oid, new_oid, backup_ref }
        }
        store::StoredStackStepAction::Push { remote_name, expected_remote_oid, new_oid } => {
            StackStepAction::Push { remote_name, expected_remote_oid, new_oid }
        }
        store::StoredStackStepAction::RetargetBase { change_request_number, target_branch } => {
            StackStepAction::RetargetBase {
                change_request_number: change_request_number_to_dto(change_request_number)?,
                target_branch,
            }
        }
        store::StoredStackStepAction::RecordImport { imported_stack_id } => {
            StackStepAction::RecordImport { imported_stack_id: StackId::new(imported_stack_id) }
        }
        store::StoredStackStepAction::LeasePush { remote_name, layer, lease_fence } => {
            StackStepAction::LeasePush { remote_name, layer, lease_fence }
        }
        store::StoredStackStepAction::CreateChangeRequest {
            branch_name,
            target_branch,
            account_id,
            repository,
        } => StackStepAction::CreateChangeRequest {
            branch_name,
            target_branch,
            account_id,
            repository,
        },
        store::StoredStackStepAction::SubmissionRetargetBase {
            branch_name,
            binding,
            projected_base,
        } => StackStepAction::SubmissionRetargetBase { branch_name, binding, projected_base },
        store::StoredStackStepAction::UnstackPullRequest {
            branch_name,
            binding,
            projected_chain,
        } => StackStepAction::UnstackPullRequest { branch_name, binding, projected_chain },
        store::StoredStackStepAction::AddToNativeStack {
            branch_name,
            binding,
            projected_chain,
        } => StackStepAction::AddToNativeStack { branch_name, binding, projected_chain },
        store::StoredStackStepAction::CreateNativeStack { projected_chain, bindings } => {
            StackStepAction::CreateNativeStack { projected_chain, bindings }
        }
    })
}

pub fn stack_operation_step_to_stored(
    step: &StackOperationStep,
) -> Result<store::StackOperationStepRecord> {
    if !StackOperationStep::resolution_detail_matches_tier(step.resolution, step.resolution_detail)
    {
        return Err(Error::Validation { reason: RESOLUTION_DETAIL_TIER_MISMATCH.to_string() });
    }
    let ordinal = i32::try_from(step.ordinal)
        .map_err(|_| Error::Validation { reason: STEP_ORDINAL_OUT_OF_RANGE.to_string() })?;
    Ok(store::StackOperationStepRecord {
        ordinal,
        branch_name: step.branch_name.clone(),
        action: stack_step_action_to_stored(&step.action)?,
        state: stack_step_state_to_stored(step.state),
        resolution: step.resolution.map(stack_resolution_tier_to_stored),
        resolution_detail: step.resolution_detail.map(stack_resolution_detail_to_stored),
    })
}

pub fn stored_stack_operation_step_to_dto(
    step: store::StackOperationStepRecord,
) -> Result<StackOperationStep> {
    let resolution = step.resolution.map(stored_stack_resolution_tier_to_dto);
    let resolution_detail = step.resolution_detail.map(stored_stack_resolution_detail_to_dto);
    if !StackOperationStep::resolution_detail_matches_tier(resolution, resolution_detail) {
        return Err(Error::Validation { reason: RESOLUTION_DETAIL_TIER_MISMATCH.to_string() });
    }
    Ok(StackOperationStep {
        ordinal: u32::try_from(step.ordinal)
            .map_err(|_| Error::Validation { reason: STEP_ORDINAL_OUT_OF_RANGE.to_string() })?,
        branch_name: step.branch_name,
        action: stored_stack_step_action_to_dto(step.action)?,
        state: stored_stack_step_state_to_dto(step.state),
        resolution,
        resolution_detail,
    })
}

fn stack_synthetic_anchor_verdict_to_stored(
    verdict: StackSyntheticAnchorVerdict,
) -> store::StoredStackSyntheticAnchorVerdict {
    match verdict {
        StackSyntheticAnchorVerdict::Recovered => {
            store::StoredStackSyntheticAnchorVerdict::Recovered
        }
        StackSyntheticAnchorVerdict::DeclinedUpstreamPartiallyMerged => {
            store::StoredStackSyntheticAnchorVerdict::DeclinedUpstreamPartiallyMerged
        }
        StackSyntheticAnchorVerdict::DeclinedUpstreamRebaseMerged => {
            store::StoredStackSyntheticAnchorVerdict::DeclinedUpstreamRebaseMerged
        }
        StackSyntheticAnchorVerdict::DeclinedForkPatchUnpaired => {
            store::StoredStackSyntheticAnchorVerdict::DeclinedForkPatchUnpaired
        }
        StackSyntheticAnchorVerdict::Unrecorded => {
            store::StoredStackSyntheticAnchorVerdict::Unrecorded
        }
    }
}

fn stored_synthetic_anchor_verdict_to_dto(
    verdict: store::StoredStackSyntheticAnchorVerdict,
) -> StackSyntheticAnchorVerdict {
    match verdict {
        store::StoredStackSyntheticAnchorVerdict::Recovered => {
            StackSyntheticAnchorVerdict::Recovered
        }
        store::StoredStackSyntheticAnchorVerdict::DeclinedUpstreamPartiallyMerged => {
            StackSyntheticAnchorVerdict::DeclinedUpstreamPartiallyMerged
        }
        store::StoredStackSyntheticAnchorVerdict::DeclinedUpstreamRebaseMerged => {
            StackSyntheticAnchorVerdict::DeclinedUpstreamRebaseMerged
        }
        store::StoredStackSyntheticAnchorVerdict::DeclinedForkPatchUnpaired => {
            StackSyntheticAnchorVerdict::DeclinedForkPatchUnpaired
        }
        store::StoredStackSyntheticAnchorVerdict::Unrecorded => {
            StackSyntheticAnchorVerdict::Unrecorded
        }
    }
}

fn stack_node_merge_base_collapse_to_stored(
    collapse: &StackNodeMergeBaseCollapse,
) -> store::StoredStackMergeBaseCollapse {
    store::StoredStackMergeBaseCollapse {
        branch_name: collapse.branch_name.clone(),
        fork_oid: collapse.collapse.fork_oid.clone(),
        graph_merge_base_oid: collapse.collapse.graph_merge_base_oid.clone(),
        recovered_anchor_oid: collapse.collapse.recovered_anchor_oid.clone(),
        anchor_verdict: stack_synthetic_anchor_verdict_to_stored(collapse.collapse.anchor_verdict),
    }
}

fn stored_merge_base_collapse_to_dto(
    collapse: store::StoredStackMergeBaseCollapse,
) -> StackNodeMergeBaseCollapse {
    StackNodeMergeBaseCollapse {
        branch_name: collapse.branch_name,
        collapse: StackMergeBaseCollapse {
            fork_oid: collapse.fork_oid,
            graph_merge_base_oid: collapse.graph_merge_base_oid,
            recovered_anchor_oid: collapse.recovered_anchor_oid,
            anchor_verdict: stored_synthetic_anchor_verdict_to_dto(collapse.anchor_verdict),
        },
    }
}

fn stack_pause_to_stored(pause: &StackPause) -> store::StoredStackPause {
    store::StoredStackPause {
        branch_name: pause.branch_name.clone(),
        worktree_path: pause.worktree_path.clone(),
        conflicted_paths: pause.conflicted_paths.clone(),
        diverged_paths: pause.diverged_paths.clone(),
        blocked_descendants: pause.blocked_descendants.clone(),
        reason: match pause.reason {
            StackPauseReason::Conflict => store::StoredStackPauseReason::Conflict,
            StackPauseReason::JoinTreeDiverged => store::StoredStackPauseReason::JoinTreeDiverged,
            StackPauseReason::Cancelled => store::StoredStackPauseReason::Cancelled,
        },
    }
}

fn stored_stack_pause_to_dto(pause: store::StoredStackPause) -> StackPause {
    StackPause {
        branch_name: pause.branch_name,
        worktree_path: pause.worktree_path,
        conflicted_paths: pause.conflicted_paths,
        diverged_paths: pause.diverged_paths,
        blocked_descendants: pause.blocked_descendants,
        reason: match pause.reason {
            store::StoredStackPauseReason::Conflict => StackPauseReason::Conflict,
            store::StoredStackPauseReason::JoinTreeDiverged => StackPauseReason::JoinTreeDiverged,
            store::StoredStackPauseReason::Cancelled => StackPauseReason::Cancelled,
        },
    }
}

pub fn stack_operation_state_to_stored(
    state: &StackOperationState,
) -> store::StackOperationStateRecord {
    match state {
        StackOperationState::Planned => store::StackOperationStateRecord::Planned,
        StackOperationState::Running => store::StackOperationStateRecord::Running,
        StackOperationState::Paused { pauses } => store::StackOperationStateRecord::Paused {
            pauses: pauses.iter().map(stack_pause_to_stored).collect(),
        },
        StackOperationState::Completed => store::StackOperationStateRecord::Completed,
        StackOperationState::Aborted => store::StackOperationStateRecord::Aborted,
        StackOperationState::Failed { detail } => {
            store::StackOperationStateRecord::Failed { detail: detail.clone() }
        }
    }
}

pub fn stored_stack_operation_state_to_dto(
    state: store::StackOperationStateRecord,
) -> StackOperationState {
    match state {
        store::StackOperationStateRecord::Planned => StackOperationState::Planned,
        store::StackOperationStateRecord::Running => StackOperationState::Running,
        store::StackOperationStateRecord::Paused { pauses } => StackOperationState::Paused {
            pauses: pauses.into_iter().map(stored_stack_pause_to_dto).collect(),
        },
        store::StackOperationStateRecord::Completed => StackOperationState::Completed,
        store::StackOperationStateRecord::Aborted => StackOperationState::Aborted,
        store::StackOperationStateRecord::Failed { detail } => {
            StackOperationState::Failed { detail }
        }
    }
}

pub fn stack_operation_to_stored(
    operation: &StackOperation,
    repository_identity: String,
) -> Result<store::StackOperationRecord> {
    let id = store::RecordId::parse(operation.id.as_str())?;
    Ok(store::StackOperationRecord {
        id,
        stack_id: operation.stack_id.as_str().to_string(),
        repository_identity,
        kind: stack_operation_kind_to_stored(operation.kind),
        state: stack_operation_state_to_stored(&operation.state),
        steps: operation
            .steps
            .iter()
            .map(stack_operation_step_to_stored)
            .collect::<Result<Vec<_>>>()?,
        merge_base_collapses: operation
            .merge_base_collapses
            .iter()
            .map(stack_node_merge_base_collapse_to_stored)
            .collect(),
        created_at_unix_ms: operation.created_at_unix_ms,
        updated_at_unix_ms: operation.updated_at_unix_ms,
    })
}

pub fn stored_stack_operation_to_dto(
    record: store::StackOperationRecord,
) -> Result<StackOperation> {
    let mut steps = Vec::with_capacity(record.steps.len());
    for step in record.steps {
        steps.push(stored_stack_operation_step_to_dto(step)?);
    }
    Ok(StackOperation {
        id: StackOperationId::new(record.id.as_str().to_string()),
        stack_id: StackId::new(record.stack_id),
        kind: stored_stack_operation_kind_to_dto(record.kind),
        state: stored_stack_operation_state_to_dto(record.state),
        steps,
        merge_base_collapses: record
            .merge_base_collapses
            .into_iter()
            .map(stored_merge_base_collapse_to_dto)
            .collect(),
        created_at_unix_ms: record.created_at_unix_ms,
        updated_at_unix_ms: record.updated_at_unix_ms,
    })
}

fn stored_stack_import_record_to_dto(record: store::StackImportRecord) -> DtoImportRecord {
    DtoImportRecord {
        snapshot: StackForeignSnapshot {
            tool: stored_foreign_stack_tool_to_dto(record.tool),
            location: record.location,
            detected_format: record.detected_format,
            detected_version: record.detected_version,
            digest: record.digest,
        },
        imported_at_unix_ms: record.imported_at_unix_ms,
    }
}

fn stored_provider_binding_to_dto(
    details: store::StackProviderBindingDetails,
) -> Result<StackProviderBinding> {
    Ok(StackProviderBinding {
        provider: stored_provider_kind_to_dto(details.provider),
        account_id: details.account_id,
        remote_repository_id: details.remote_repository_id,
        source_repository_id: details.source_repository_id,
        change_request_number: change_request_number_to_dto(details.change_request_number)?,
        last_seen_head_oid: details.last_seen_head_oid.as_str().to_string(),
        target_branch: details.target_branch,
        state: stored_provider_request_state_to_dto(details.state),
    })
}

fn stored_stack_node_to_dto(node: store::StackNodeRecord) -> Result<StackNode> {
    let provider_binding = match node.provider_binding {
        Some(details) => Some(stored_provider_binding_to_dto(details)?),
        None => None,
    };
    Ok(StackNode {
        branch_name: node.branch_name,
        tip_oid: node.tip_oid.as_str().to_string(),
        provider_binding,
    })
}

fn stored_stack_edge_to_dto(edge: store::StackEdgeRecord) -> StackEdge {
    StackEdge {
        child_branch: edge.child_branch,
        parent_branch: edge.parent_branch,
        fork_oid: edge.fork_oid.as_str().to_string(),
        primary: edge.primary,
    }
}

fn stored_native_chain_override_to_dto(
    override_record: store::StackNativeChainOverrideRecord,
) -> StackNativeChainOverride {
    StackNativeChainOverride {
        fork_branch: override_record.fork_branch,
        native_child_branch: override_record.native_child_branch,
    }
}

pub fn stack_with_import_to_dto(with_import: store::StackWithImport) -> Result<DtoStack> {
    let store::StackWithImport { stack, import } = with_import;
    let provenance = match stack.provenance {
        store::StackProvenanceRecord::Native => StackProvenance::Native {},
        store::StackProvenanceRecord::Discovered { provider } => {
            StackProvenance::DiscoveredFromProvider {
                provider: stored_provider_kind_to_dto(provider),
            }
        }
        store::StackProvenanceRecord::Imported => {
            let import = import.ok_or_else(|| Error::Validation {
                reason: IMPORTED_PROVENANCE_MISSING_RECORD.to_string(),
            })?;
            StackProvenance::Imported { record: stored_stack_import_record_to_dto(import) }
        }
    };
    let mut nodes = Vec::with_capacity(stack.nodes.len());
    for node in stack.nodes {
        nodes.push(stored_stack_node_to_dto(node)?);
    }
    let schema_version = u32::try_from(stack.schema_version)
        .map_err(|_| Error::Validation { reason: SCHEMA_VERSION_OUT_OF_RANGE.to_string() })?;
    Ok(DtoStack {
        id: StackId::new(stack.id),
        repository_identity: stack.repository_identity,
        trunk_branch: stack.trunk_branch,
        display_name: stack.display_name,
        schema_version,
        provenance,
        nodes,
        edges: stack.edges.into_iter().map(stored_stack_edge_to_dto).collect(),
        native_chain_overrides: stack
            .native_chain_overrides
            .into_iter()
            .map(stored_native_chain_override_to_dto)
            .collect(),
        frozen_branches: stack.frozen_branches,
    })
}

pub(crate) fn provider_binding_to_stored(
    binding: &StackProviderBinding,
) -> Result<store::StackProviderBindingDetails> {
    Ok(store::StackProviderBindingDetails {
        provider: provider_kind_to_stored(binding.provider),
        account_id: binding.account_id.clone(),
        remote_repository_id: binding.remote_repository_id.clone(),
        source_repository_id: binding.source_repository_id.clone(),
        change_request_number: change_request_number_to_stored(binding.change_request_number)?,
        last_seen_head_oid: store::CommitOid::parse(&binding.last_seen_head_oid)?,
        target_branch: binding.target_branch.clone(),
        state: provider_request_state_to_stored(binding.state),
    })
}

fn stack_node_to_stored(node: &StackNode) -> Result<store::StackNodeRecord> {
    let provider_binding = match &node.provider_binding {
        Some(binding) => Some(provider_binding_to_stored(binding)?),
        None => None,
    };
    Ok(store::StackNodeRecord {
        branch_name: node.branch_name.clone(),
        tip_oid: store::CommitOid::parse(&node.tip_oid)?,
        provider_binding,
    })
}

fn stack_edge_to_stored(edge: &StackEdge) -> Result<store::StackEdgeRecord> {
    Ok(store::StackEdgeRecord {
        child_branch: edge.child_branch.clone(),
        parent_branch: edge.parent_branch.clone(),
        fork_oid: store::CommitOid::parse(&edge.fork_oid)?,
        primary: edge.primary,
    })
}

fn stack_native_chain_override_to_stored(
    override_dto: &StackNativeChainOverride,
) -> store::StackNativeChainOverrideRecord {
    store::StackNativeChainOverrideRecord {
        fork_branch: override_dto.fork_branch.clone(),
        native_child_branch: override_dto.native_child_branch.clone(),
    }
}

fn stack_import_record_to_stored(record: &DtoImportRecord) -> store::StackImportRecord {
    store::StackImportRecord {
        tool: foreign_stack_tool_to_stored(record.snapshot.tool),
        location: record.snapshot.location.clone(),
        detected_format: record.snapshot.detected_format.clone(),
        detected_version: record.snapshot.detected_version.clone(),
        digest: record.snapshot.digest.clone(),
        imported_at_unix_ms: record.imported_at_unix_ms,
    }
}

pub fn stack_import_record_for(stack: &DtoStack) -> Option<store::StackImportRecord> {
    match &stack.provenance {
        StackProvenance::Imported { record } => Some(stack_import_record_to_stored(record)),
        StackProvenance::Native {} | StackProvenance::DiscoveredFromProvider { .. } => None,
    }
}

pub fn stack_to_stored(
    stack: &DtoStack,
    created_at_unix_ms: i64,
    updated_at_unix_ms: i64,
) -> Result<store::StackRecord> {
    let schema_version = i32::try_from(stack.schema_version)
        .map_err(|_| Error::Validation { reason: SCHEMA_VERSION_EXCEEDS_STORE.to_string() })?;
    let provenance = match &stack.provenance {
        StackProvenance::Native {} => store::StackProvenanceRecord::Native,
        StackProvenance::DiscoveredFromProvider { provider } => {
            store::StackProvenanceRecord::Discovered {
                provider: provider_kind_to_stored(*provider),
            }
        }
        StackProvenance::Imported { .. } => store::StackProvenanceRecord::Imported,
    };
    let mut nodes = Vec::with_capacity(stack.nodes.len());
    for node in &stack.nodes {
        nodes.push(stack_node_to_stored(node)?);
    }
    let mut edges = Vec::with_capacity(stack.edges.len());
    for edge in &stack.edges {
        edges.push(stack_edge_to_stored(edge)?);
    }
    let native_chain_overrides =
        stack.native_chain_overrides.iter().map(stack_native_chain_override_to_stored).collect();
    Ok(store::StackRecord {
        id: stack.id.as_str().to_string(),
        repository_identity: stack.repository_identity.clone(),
        trunk_branch: stack.trunk_branch.clone(),
        display_name: stack.display_name.clone(),
        schema_version,
        provenance,
        nodes,
        edges,
        native_chain_overrides,
        frozen_branches: stack.frozen_branches.clone(),
        created_at_unix_ms,
        updated_at_unix_ms,
    })
}
