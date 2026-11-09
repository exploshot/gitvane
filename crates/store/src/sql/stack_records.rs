use shared_errors::{Error, Result, StackRejection};
use shared_types::{
    StackProjectedBase, StackProjectedChain, StackProviderBinding, StackSubmissionLayer,
    StackSubmissionRemoteTip,
};

use crate::sql::limits::{
    STACK_COLLAPSES_MAX_JSON_BYTES, STACK_FAILURE_DETAIL_MAX_BYTES, STACK_MAX_BINDINGS,
    STACK_MAX_EDGES, STACK_MAX_NATIVE_CHAIN_OVERRIDES, STACK_MAX_NODES,
    STACK_MAX_STEPS_PER_OPERATION, STACK_PAUSES_MAX_JSON_BYTES, STACK_STEP_ACTION_MAX_JSON_BYTES,
};
use crate::sql::records::{MAX_TEXT_FIELD_BYTES, validate_text_field};
use crate::sql::types::{
    CommitOid, RecordId, StoredForeignStackTool, StoredProviderKind, StoredProviderRequestState,
    StoredStackOperationKind, StoredStackOperationStateTag, StoredStackResolutionProvenance,
    StoredStackResolutionTier, StoredStackStepState,
};

const EMPTY_FIELD: &str = "field must not be empty";
const OVERSIZED_FIELD: &str = "field exceeds its stored budget";
const TOO_MANY_NODES: &str = "stack node count exceeds limit";
const TOO_MANY_EDGES: &str = "stack edge count exceeds limit";
const TOO_MANY_BINDINGS: &str = "stack provider binding count exceeds limit";
const TOO_MANY_STEPS: &str = "stack operation step count exceeds limit";
const TOO_MANY_NATIVE_CHAIN_OVERRIDES: &str = "stack native chain override count exceeds limit";
const DUPLICATE_BRANCH: &str = "stack node branch name is duplicated";
const UNKNOWN_FROZEN_BRANCH: &str = "stack frozen branch is not a known node";
const DUPLICATE_FROZEN_BRANCH: &str = "stack frozen branch is duplicated";
const UNKNOWN_EDGE_CHILD: &str = "stack edge child branch is not a known node";
const MULTIPLE_PRIMARY_PARENTS: &str = "stack edge child has more than one primary parent";
const NO_PRIMARY_PARENT: &str = "stack edge child has no primary parent";
const SELF_REFERENTIAL_EDGE: &str = "stack edge child and parent must differ";
const UNKNOWN_NATIVE_CHAIN_OVERRIDE_BRANCH: &str =
    "stack native chain override branch is not a known node";
const DUPLICATE_NATIVE_CHAIN_OVERRIDE_FORK: &str =
    "stack native chain override fork branch is duplicated";
const SELF_REFERENTIAL_NATIVE_CHAIN_OVERRIDE: &str =
    "stack native chain override fork and child must differ";
const NEGATIVE_TIMESTAMP: &str = "stack timestamp must not be negative";
const NON_POSITIVE_SCHEMA_VERSION: &str = "stack schema version must be positive";
const NON_POSITIVE_CHANGE_REQUEST: &str = "change request number must be positive";
const NON_SEQUENTIAL_ORDINALS: &str =
    "stack operation step ordinals must continue the journal sequentially";
const MALFORMED_STEP_ACTION_JSON: &str = "serialized stack step action json is invalid";
const OVERSIZED_STEP_ACTION_JSON: &str = "serialized stack step action json exceeds byte limit";
const UNKNOWN_STEP_ACTION_VERSION: &str = "serialized stack step action version is unsupported";
const STEP_ACTION_VERSION_MISMATCH: &str =
    "serialized stack step action does not match its recorded version";
const STEP_ACTION_KIND_MISMATCH: &str = "stack operation kind does not support the step action";
const STEP_ACTION_BRANCH_MISMATCH: &str =
    "stack operation step branch does not match the action payload";
const MALFORMED_PAUSES_JSON: &str = "serialized stack pause json is invalid";
const OVERSIZED_PAUSES_JSON: &str = "serialized stack pause json exceeds byte limit";
const MALFORMED_COLLAPSE_JSON: &str = "serialized stack merge base collapse json is invalid";
const OVERSIZED_COLLAPSE_JSON: &str =
    "serialized stack merge base collapse json exceeds byte limit";
const TOO_MANY_COLLAPSES: &str = "stack merge base collapse count exceeds limit";
const DUPLICATE_COLLAPSE_BRANCH: &str = "stack merge base collapse branch name is duplicated";
const RESOLUTION_DETAIL_TIER_MISMATCH: &str =
    "stack step resolution detail must be recorded exactly for the structural tier";
const PARTIAL_RESOLUTION_DETAIL: &str =
    "stored stack step resolution detail is missing its engine version or provenance";
const OUT_OF_RANGE_RESOLUTION_ENGINE_VERSION: &str =
    "stored stack step resolution engine version is out of range";

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum StackProvenanceRecord {
    Native,
    Discovered { provider: StoredProviderKind },
    Imported,
}

impl StackProvenanceRecord {
    pub fn discovered_provider(&self) -> Option<StoredProviderKind> {
        match self {
            Self::Discovered { provider } => Some(*provider),
            Self::Native | Self::Imported => None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StackProviderBindingDetails {
    pub provider: StoredProviderKind,
    pub account_id: String,
    pub remote_repository_id: String,
    pub source_repository_id: Option<String>,
    pub change_request_number: i64,
    pub last_seen_head_oid: CommitOid,
    pub target_branch: String,
    pub state: StoredProviderRequestState,
}

impl StackProviderBindingDetails {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.account_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.remote_repository_id, MAX_TEXT_FIELD_BYTES)?;
        if let Some(source_repository_id) = &self.source_repository_id {
            validate_text_field(source_repository_id, MAX_TEXT_FIELD_BYTES)?;
        }
        validate_text_field(&self.target_branch, MAX_TEXT_FIELD_BYTES)?;
        if self.change_request_number <= 0 {
            return Err(Error::Validation {
                reason: format!("{NON_POSITIVE_CHANGE_REQUEST}: {}", self.change_request_number),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StackNodeRecord {
    pub branch_name: String,
    pub tip_oid: CommitOid,
    pub provider_binding: Option<StackProviderBindingDetails>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StackEdgeRecord {
    pub child_branch: String,
    pub parent_branch: String,
    pub fork_oid: CommitOid,
    pub primary: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StackNativeChainOverrideRecord {
    pub fork_branch: String,
    pub native_child_branch: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StackImportRecord {
    pub tool: StoredForeignStackTool,
    pub location: String,
    pub detected_format: String,
    pub detected_version: String,
    pub digest: String,
    pub imported_at_unix_ms: i64,
}

impl StackImportRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.location, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.detected_format, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.detected_version, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.digest, MAX_TEXT_FIELD_BYTES)?;
        validate_non_negative_timestamp(self.imported_at_unix_ms)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StackRecord {
    pub id: String,
    pub repository_identity: String,
    pub trunk_branch: String,
    pub display_name: Option<String>,
    pub schema_version: i32,
    pub provenance: StackProvenanceRecord,
    pub nodes: Vec<StackNodeRecord>,
    pub edges: Vec<StackEdgeRecord>,
    pub native_chain_overrides: Vec<StackNativeChainOverrideRecord>,
    pub frozen_branches: Vec<String>,
    pub created_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackWithImport {
    pub stack: StackRecord,
    pub import: Option<StackImportRecord>,
}

fn validate_non_negative_timestamp(value: i64) -> Result<()> {
    if value < 0 {
        return Err(Error::Validation { reason: format!("{NEGATIVE_TIMESTAMP}: {value}") });
    }
    Ok(())
}

impl StackRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.repository_identity, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.trunk_branch, MAX_TEXT_FIELD_BYTES)?;
        if let Some(display_name) = &self.display_name {
            if display_name.trim().is_empty() {
                return Err(Error::Validation { reason: EMPTY_FIELD.to_string() });
            }
            validate_text_field(display_name, MAX_TEXT_FIELD_BYTES)?;
        }
        if self.schema_version <= 0 {
            return Err(Error::Validation {
                reason: format!("{NON_POSITIVE_SCHEMA_VERSION}: {}", self.schema_version),
            });
        }
        validate_non_negative_timestamp(self.created_at_unix_ms)?;
        validate_non_negative_timestamp(self.updated_at_unix_ms)?;
        if self.nodes.len() > STACK_MAX_NODES {
            return Err(Error::Validation {
                reason: format!("{TOO_MANY_NODES}: {} exceeds {STACK_MAX_NODES}", self.nodes.len()),
            });
        }
        if self.edges.len() > STACK_MAX_EDGES {
            return Err(Error::Validation {
                reason: format!("{TOO_MANY_EDGES}: {} exceeds {STACK_MAX_EDGES}", self.edges.len()),
            });
        }

        let mut seen_branches = std::collections::HashSet::with_capacity(self.nodes.len());
        let mut binding_count = 0usize;
        for node in &self.nodes {
            validate_text_field(&node.branch_name, MAX_TEXT_FIELD_BYTES)?;
            if !seen_branches.insert(node.branch_name.as_str()) {
                return Err(Error::Validation {
                    reason: format!("{DUPLICATE_BRANCH}: {}", node.branch_name),
                });
            }
            if let Some(binding) = &node.provider_binding {
                binding.validated()?;
                binding_count += 1;
            }
        }
        if binding_count > STACK_MAX_BINDINGS {
            return Err(Error::Validation {
                reason: format!(
                    "{TOO_MANY_BINDINGS}: {binding_count} exceeds {STACK_MAX_BINDINGS}"
                ),
            });
        }

        let mut frozen_branches = std::collections::HashSet::new();
        for branch_name in &self.frozen_branches {
            validate_text_field(branch_name, MAX_TEXT_FIELD_BYTES)?;
            if !seen_branches.contains(branch_name.as_str()) {
                return Err(Error::Validation {
                    reason: format!("{UNKNOWN_FROZEN_BRANCH}: {branch_name}"),
                });
            }
            if !frozen_branches.insert(branch_name.as_str()) {
                return Err(Error::Validation {
                    reason: format!("{DUPLICATE_FROZEN_BRANCH}: {branch_name}"),
                });
            }
        }

        let mut primary_parent_seen = std::collections::HashSet::with_capacity(self.edges.len());
        let mut children_with_edges = std::collections::HashSet::with_capacity(self.edges.len());
        for edge in &self.edges {
            validate_text_field(&edge.parent_branch, MAX_TEXT_FIELD_BYTES)?;
            if edge.child_branch == edge.parent_branch {
                return Err(Error::Validation { reason: SELF_REFERENTIAL_EDGE.to_string() });
            }
            if !seen_branches.contains(edge.child_branch.as_str()) {
                return Err(Error::Validation {
                    reason: format!("{UNKNOWN_EDGE_CHILD}: {}", edge.child_branch),
                });
            }
            if edge.parent_branch != self.trunk_branch
                && !seen_branches.contains(edge.parent_branch.as_str())
            {
                return Err(Error::Stack {
                    reason: StackRejection::DanglingParent {
                        branch_name: edge.child_branch.clone(),
                        parent_branch: edge.parent_branch.clone(),
                    },
                });
            }
            children_with_edges.insert(edge.child_branch.as_str());
            if edge.primary && !primary_parent_seen.insert(edge.child_branch.as_str()) {
                return Err(Error::Validation {
                    reason: format!("{MULTIPLE_PRIMARY_PARENTS}: {}", edge.child_branch),
                });
            }
        }
        for child in &children_with_edges {
            if !primary_parent_seen.contains(child) {
                return Err(Error::Validation { reason: format!("{NO_PRIMARY_PARENT}: {child}") });
            }
        }

        if self.native_chain_overrides.len() > STACK_MAX_NATIVE_CHAIN_OVERRIDES {
            return Err(Error::Validation {
                reason: format!(
                    "{TOO_MANY_NATIVE_CHAIN_OVERRIDES}: {} exceeds {STACK_MAX_NATIVE_CHAIN_OVERRIDES}",
                    self.native_chain_overrides.len()
                ),
            });
        }
        let mut seen_forks =
            std::collections::HashSet::with_capacity(self.native_chain_overrides.len());
        for override_record in &self.native_chain_overrides {
            validate_text_field(&override_record.fork_branch, MAX_TEXT_FIELD_BYTES)?;
            validate_text_field(&override_record.native_child_branch, MAX_TEXT_FIELD_BYTES)?;
            if override_record.fork_branch == override_record.native_child_branch {
                return Err(Error::Validation {
                    reason: SELF_REFERENTIAL_NATIVE_CHAIN_OVERRIDE.to_string(),
                });
            }
            if !seen_branches.contains(override_record.fork_branch.as_str())
                || !seen_branches.contains(override_record.native_child_branch.as_str())
            {
                return Err(Error::Validation {
                    reason: format!(
                        "{UNKNOWN_NATIVE_CHAIN_OVERRIDE_BRANCH}: {}",
                        override_record.fork_branch
                    ),
                });
            }
            if !seen_forks.insert(override_record.fork_branch.as_str()) {
                return Err(Error::Validation {
                    reason: format!(
                        "{DUPLICATE_NATIVE_CHAIN_OVERRIDE_FORK}: {}",
                        override_record.fork_branch
                    ),
                });
            }
        }
        Ok(())
    }
}

pub const LEGACY_STACK_STEP_ACTION_VERSION: i32 = 1;
pub const SUBMISSION_STACK_STEP_ACTION_VERSION: i32 = 2;
pub const CHANGE_REQUEST_STACK_STEP_ACTION_VERSION: i32 = 3;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StoredStackStepAction {
    RefUpdate {
        ref_name: String,
        expected_oid: String,
        new_oid: String,
        backup_ref: String,
    },
    Push {
        remote_name: String,
        expected_remote_oid: Option<String>,
        new_oid: String,
    },
    RetargetBase {
        change_request_number: i64,
        target_branch: String,
    },
    RecordImport {
        imported_stack_id: String,
    },
    LeasePush {
        remote_name: String,
        layer: StackSubmissionLayer,
        lease_fence: StackSubmissionRemoteTip,
    },
    CreateChangeRequest {
        branch_name: String,
        target_branch: String,
        account_id: String,
        repository: shared_types::ProviderRepositoryKey,
    },
    SubmissionRetargetBase {
        branch_name: String,
        binding: StackProviderBinding,
        projected_base: StackProjectedBase,
    },
    UnstackPullRequest {
        branch_name: String,
        binding: StackProviderBinding,
        projected_chain: StackProjectedChain,
    },
    AddToNativeStack {
        branch_name: String,
        binding: StackProviderBinding,
        projected_chain: StackProjectedChain,
    },
    CreateNativeStack {
        projected_chain: StackProjectedChain,
        bindings: Vec<StackProviderBinding>,
    },
}

impl StoredStackStepAction {
    fn version(&self) -> i32 {
        match self {
            Self::RefUpdate { .. }
            | Self::Push { .. }
            | Self::RetargetBase { .. }
            | Self::RecordImport { .. } => LEGACY_STACK_STEP_ACTION_VERSION,
            Self::LeasePush { .. }
            | Self::SubmissionRetargetBase { .. }
            | Self::UnstackPullRequest { .. }
            | Self::AddToNativeStack { .. }
            | Self::CreateNativeStack { .. } => SUBMISSION_STACK_STEP_ACTION_VERSION,
            Self::CreateChangeRequest { .. } => CHANGE_REQUEST_STACK_STEP_ACTION_VERSION,
        }
    }

    fn validated_for(
        &self,
        operation_kind: StoredStackOperationKind,
        step_branch: &str,
    ) -> Result<()> {
        let kind_matches = matches!(
            (operation_kind, self),
            (StoredStackOperationKind::Restack, Self::RefUpdate { .. })
                | (StoredStackOperationKind::Submit, Self::Push { .. } | Self::RetargetBase { .. })
                | (StoredStackOperationKind::Import, Self::RecordImport { .. })
                | (
                    StoredStackOperationKind::Submit,
                    Self::LeasePush { .. }
                        | Self::SubmissionRetargetBase { .. }
                        | Self::UnstackPullRequest { .. }
                        | Self::AddToNativeStack { .. }
                        | Self::CreateNativeStack { .. }
                        | Self::CreateChangeRequest { .. }
                )
        );
        if !kind_matches {
            return Err(Error::Validation { reason: STEP_ACTION_KIND_MISMATCH.to_string() });
        }
        let branch_matches = match self {
            Self::LeasePush { layer, .. } => step_branch == layer.branch_name.as_str(),
            Self::CreateChangeRequest { branch_name, .. } => step_branch == branch_name.as_str(),
            Self::SubmissionRetargetBase { branch_name, projected_base, .. } => {
                step_branch == branch_name.as_str() && branch_name == &projected_base.branch_name
            }
            Self::UnstackPullRequest { branch_name, .. }
            | Self::AddToNativeStack { branch_name, .. } => step_branch == branch_name.as_str(),
            Self::CreateNativeStack { projected_chain, .. } => projected_chain
                .bottom_to_top_branches
                .first()
                .is_some_and(|bottom_branch| step_branch == bottom_branch.as_str()),
            Self::RefUpdate { .. }
            | Self::Push { .. }
            | Self::RetargetBase { .. }
            | Self::RecordImport { .. } => true,
        };
        if !branch_matches {
            return Err(Error::Validation { reason: STEP_ACTION_BRANCH_MISMATCH.to_string() });
        }
        Ok(())
    }
}

pub(crate) fn serialize_step_action(action: &StoredStackStepAction) -> Result<(i32, String)> {
    let serialized = serde_json::to_string(action).map_err(|error| Error::Validation {
        reason: format!("{MALFORMED_STEP_ACTION_JSON}: {error}"),
    })?;
    if serialized.len() > STACK_STEP_ACTION_MAX_JSON_BYTES {
        return Err(Error::Validation {
            reason: format!(
                "{OVERSIZED_STEP_ACTION_JSON}: {} exceeds {STACK_STEP_ACTION_MAX_JSON_BYTES}",
                serialized.len()
            ),
        });
    }
    Ok((action.version(), serialized))
}

pub(crate) fn deserialize_step_action(
    action_version: i32,
    raw: &str,
) -> Result<StoredStackStepAction> {
    if raw.len() > STACK_STEP_ACTION_MAX_JSON_BYTES {
        return Err(Error::Validation {
            reason: format!(
                "{OVERSIZED_STEP_ACTION_JSON}: {} exceeds {STACK_STEP_ACTION_MAX_JSON_BYTES}",
                raw.len()
            ),
        });
    }
    if action_version != LEGACY_STACK_STEP_ACTION_VERSION
        && action_version != SUBMISSION_STACK_STEP_ACTION_VERSION
        && action_version != CHANGE_REQUEST_STACK_STEP_ACTION_VERSION
    {
        return Err(Error::Validation {
            reason: format!("{UNKNOWN_STEP_ACTION_VERSION}: {action_version}"),
        });
    }
    let action: StoredStackStepAction = serde_json::from_str(raw).map_err(|error| {
        Error::Validation { reason: format!("{MALFORMED_STEP_ACTION_JSON}: {error}") }
    })?;
    if action.version() != action_version {
        return Err(Error::Validation { reason: STEP_ACTION_VERSION_MISMATCH.to_string() });
    }
    Ok(action)
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum StoredStackPauseReason {
    #[default]
    Conflict,
    JoinTreeDiverged,
    Cancelled,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StoredStackPause {
    pub branch_name: String,
    pub worktree_path: String,
    pub conflicted_paths: Vec<String>,
    #[serde(default)]
    pub diverged_paths: Vec<String>,
    pub blocked_descendants: Vec<String>,
    #[serde(default)]
    pub reason: StoredStackPauseReason,
}

pub(crate) fn serialize_pauses(pauses: &[StoredStackPause]) -> Result<String> {
    let serialized = serde_json::to_string(pauses).map_err(|error| Error::Validation {
        reason: format!("{MALFORMED_PAUSES_JSON}: {error}"),
    })?;
    if serialized.len() > STACK_PAUSES_MAX_JSON_BYTES {
        return Err(Error::Validation {
            reason: format!(
                "{OVERSIZED_PAUSES_JSON}: {} exceeds {STACK_PAUSES_MAX_JSON_BYTES}",
                serialized.len()
            ),
        });
    }
    Ok(serialized)
}

pub(crate) fn deserialize_pauses(raw: &str) -> Result<Vec<StoredStackPause>> {
    if raw.len() > STACK_PAUSES_MAX_JSON_BYTES {
        return Err(Error::Validation {
            reason: format!(
                "{OVERSIZED_PAUSES_JSON}: {} exceeds {STACK_PAUSES_MAX_JSON_BYTES}",
                raw.len()
            ),
        });
    }
    serde_json::from_str(raw)
        .map_err(|error| Error::Validation { reason: format!("{MALFORMED_PAUSES_JSON}: {error}") })
}

// see NGG-427: rows journalled before the anchor verdict existed carry no
// verdict, so they read back as Unrecorded rather than as a fabricated one.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum StoredStackSyntheticAnchorVerdict {
    Recovered,
    DeclinedUpstreamPartiallyMerged,
    DeclinedUpstreamRebaseMerged,
    DeclinedForkPatchUnpaired,
    #[default]
    Unrecorded,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StoredStackMergeBaseCollapse {
    pub branch_name: String,
    pub fork_oid: String,
    pub graph_merge_base_oid: String,
    pub recovered_anchor_oid: Option<String>,
    #[serde(default)]
    pub anchor_verdict: StoredStackSyntheticAnchorVerdict,
}

pub(crate) fn serialize_merge_base_collapses(
    collapses: &[StoredStackMergeBaseCollapse],
) -> Result<Option<String>> {
    if collapses.is_empty() {
        return Ok(None);
    }
    let serialized = serde_json::to_string(collapses).map_err(|error| Error::Validation {
        reason: format!("{MALFORMED_COLLAPSE_JSON}: {error}"),
    })?;
    if serialized.len() > STACK_COLLAPSES_MAX_JSON_BYTES {
        return Err(oversized_collapse_json(serialized.len()));
    }
    Ok(Some(serialized))
}

pub(crate) fn deserialize_merge_base_collapses(
    raw: Option<&str>,
) -> Result<Vec<StoredStackMergeBaseCollapse>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    if raw.len() > STACK_COLLAPSES_MAX_JSON_BYTES {
        return Err(oversized_collapse_json(raw.len()));
    }
    serde_json::from_str(raw).map_err(|error| Error::Validation {
        reason: format!("{MALFORMED_COLLAPSE_JSON}: {error}"),
    })
}

fn oversized_collapse_json(len: usize) -> Error {
    Error::Validation {
        reason: format!(
            "{OVERSIZED_COLLAPSE_JSON}: {len} exceeds {STACK_COLLAPSES_MAX_JSON_BYTES}"
        ),
    }
}

fn validate_merge_base_collapses(collapses: &[StoredStackMergeBaseCollapse]) -> Result<()> {
    if collapses.len() > STACK_MAX_NODES {
        return Err(Error::Validation {
            reason: format!("{TOO_MANY_COLLAPSES}: {} exceeds {STACK_MAX_NODES}", collapses.len()),
        });
    }
    let mut seen = std::collections::HashSet::with_capacity(collapses.len());
    for collapse in collapses {
        validate_text_field(&collapse.branch_name, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&collapse.fork_oid, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&collapse.graph_merge_base_oid, MAX_TEXT_FIELD_BYTES)?;
        if let Some(anchor) = &collapse.recovered_anchor_oid {
            validate_text_field(anchor, MAX_TEXT_FIELD_BYTES)?;
        }
        if !seen.insert(collapse.branch_name.as_str()) {
            return Err(Error::Validation {
                reason: format!("{DUPLICATE_COLLAPSE_BRANCH}: {}", collapse.branch_name),
            });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum StackOperationStateRecord {
    Planned,
    Running,
    Paused { pauses: Vec<StoredStackPause> },
    Completed,
    Aborted,
    Failed { detail: String },
}

impl StackOperationStateRecord {
    pub fn tag(&self) -> StoredStackOperationStateTag {
        match self {
            Self::Planned => StoredStackOperationStateTag::Planned,
            Self::Running => StoredStackOperationStateTag::Running,
            Self::Paused { .. } => StoredStackOperationStateTag::Paused,
            Self::Completed => StoredStackOperationStateTag::Completed,
            Self::Aborted => StoredStackOperationStateTag::Aborted,
            Self::Failed { .. } => StoredStackOperationStateTag::Failed,
        }
    }

    pub fn validated(&self) -> Result<()> {
        if let Self::Failed { detail } = self {
            if detail.is_empty() {
                return Err(Error::Validation { reason: EMPTY_FIELD.to_string() });
            }
            if detail.len() > STACK_FAILURE_DETAIL_MAX_BYTES {
                return Err(Error::Validation {
                    reason: format!(
                        "{OVERSIZED_FIELD}: {} exceeds {STACK_FAILURE_DETAIL_MAX_BYTES}",
                        detail.len()
                    ),
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StackOperationStepRecord {
    pub ordinal: i32,
    pub branch_name: String,
    #[serde(with = "step_action_codec")]
    pub action: StoredStackStepAction,
    pub state: StoredStackStepState,
    pub resolution: Option<StoredStackResolutionTier>,
    pub resolution_detail: Option<StoredStackResolutionDetail>,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StoredStackResolutionDetail {
    pub engine_version: u32,
    pub provenance: StoredStackResolutionProvenance,
}

pub(crate) fn validate_resolution_detail(
    resolution: Option<StoredStackResolutionTier>,
    detail: Option<StoredStackResolutionDetail>,
) -> Result<()> {
    let structural = resolution == Some(StoredStackResolutionTier::Structural);
    if structural != detail.is_some() {
        return Err(Error::Validation { reason: RESOLUTION_DETAIL_TIER_MISMATCH.to_string() });
    }
    Ok(())
}

pub(crate) fn resolution_detail_from_columns(
    engine_version: Option<i64>,
    provenance: Option<StoredStackResolutionProvenance>,
) -> Result<Option<StoredStackResolutionDetail>> {
    match (engine_version, provenance) {
        (None, None) => Ok(None),
        (Some(engine_version), Some(provenance)) => {
            let engine_version = u32::try_from(engine_version).map_err(|_| Error::Validation {
                reason: format!("{OUT_OF_RANGE_RESOLUTION_ENGINE_VERSION}: {engine_version}"),
            })?;
            Ok(Some(StoredStackResolutionDetail { engine_version, provenance }))
        }
        (Some(_), None) | (None, Some(_)) => {
            Err(Error::Validation { reason: PARTIAL_RESOLUTION_DETAIL.to_string() })
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StackOperationRecord {
    pub id: RecordId,
    pub stack_id: String,
    pub repository_identity: String,
    pub kind: StoredStackOperationKind,
    pub state: StackOperationStateRecord,
    pub steps: Vec<StackOperationStepRecord>,
    pub merge_base_collapses: Vec<StoredStackMergeBaseCollapse>,
    pub created_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
}

impl StackOperationRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.stack_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.repository_identity, MAX_TEXT_FIELD_BYTES)?;
        validate_non_negative_timestamp(self.created_at_unix_ms)?;
        validate_non_negative_timestamp(self.updated_at_unix_ms)?;
        self.state.validated()?;
        validate_merge_base_collapses(&self.merge_base_collapses)?;
        validate_steps_from(self.kind, 0, &self.steps)
    }
}

pub(crate) fn validate_steps_from(
    operation_kind: StoredStackOperationKind,
    existing_steps: usize,
    steps: &[StackOperationStepRecord],
) -> Result<()> {
    let total = existing_steps
        .checked_add(steps.len())
        .ok_or_else(|| Error::Validation { reason: TOO_MANY_STEPS.to_string() })?;
    if total > STACK_MAX_STEPS_PER_OPERATION {
        return Err(Error::Validation {
            reason: format!("{TOO_MANY_STEPS}: {total} exceeds {STACK_MAX_STEPS_PER_OPERATION}"),
        });
    }
    for (offset, step) in steps.iter().enumerate() {
        validate_text_field(&step.branch_name, MAX_TEXT_FIELD_BYTES)?;
        step.action.validated_for(operation_kind, &step.branch_name)?;
        validate_resolution_detail(step.resolution, step.resolution_detail)?;
        let expected = existing_steps
            .checked_add(offset)
            .and_then(|index| i32::try_from(index).ok())
            .ok_or_else(|| Error::Validation { reason: NON_SEQUENTIAL_ORDINALS.to_string() })?;
        if step.ordinal != expected {
            return Err(Error::Validation { reason: NON_SEQUENTIAL_ORDINALS.to_string() });
        }
    }
    Ok(())
}

pub(crate) fn validate_step_timestamp(value: i64) -> Result<()> {
    validate_non_negative_timestamp(value)
}

mod step_action_codec {
    use serde::de::Error as _;
    use serde::ser::Error as _;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{StoredStackStepAction, deserialize_step_action, serialize_step_action};

    pub fn serialize<S: Serializer>(
        action: &StoredStackStepAction,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serialize_step_action(action).map_err(S::Error::custom)?.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<StoredStackStepAction, D::Error> {
        let (version, raw) = <(i32, String)>::deserialize(deserializer)?;
        deserialize_step_action(version, &raw).map_err(D::Error::custom)
    }
}

pub const STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX: &str = "stack submission recovery observed ";

#[derive(Debug)]
pub struct StackRestackCompletion {
    pub operation_id: RecordId,
    pub repository_identity: String,
    pub updated_at_unix_ms: i64,
    pub stack: StackRecord,
    pub import: Option<StackImportRecord>,
}

#[derive(Debug)]
pub struct StackImportWrite {
    pub stack: StackRecord,
    pub import: StackImportRecord,
}

#[derive(Debug)]
pub struct StackImportApplication {
    pub repository_identity: String,
    pub expected_revision: i64,
    pub imported: Vec<StackImportWrite>,
    pub rewritten: Vec<StackRecord>,
    pub removed_stack_ids: Vec<String>,
}
