use shared_types::agent_tooling::ToolApprovalScope;
use shared_types::{RepositoryCommandOptions, RepositorySettings};

use super::keyspace::{DurabilityClass, Keyspace, KeyspacePrefix};
use crate::mcp_approvals::{StoredMcpServerActivation, StoredToolApproval};
use crate::pr_inbox_filters::{StoredPrInboxLastUsedFilter, StoredSavedPrInboxFilter};
use crate::preview::{
    StoredPreviewMappingEntry, StoredPreviewSession, StoredPreviewSettings, StoredPreviewVm,
};
use crate::provider_profiles::StoredProviderProfile;
use crate::review_marks::{StoredReviewMark, StoredReviewMarkHead};
use crate::sql::flow_executions::StoredFlowExecution;
use crate::sql::flows::StoredFlow;
use crate::sql::multiplan::StoredMultiplan;
use crate::sql::stack_group::StoredDroppedChange;
use crate::sql::{StackImportRecord, StackOperationRecord, StackRecord};

pub const COMMIT_COUNTER: Keyspace<()> =
    Keyspace::new("engine.commit_counter", &[0x00, 0x01], 1, DurabilityClass::Synced);

pub const FORMAT_VERSION: Keyspace<u32> =
    Keyspace::new("engine.format_version", &[0x00, 0x02], 1, DurabilityClass::Synced);

pub const REPOSITORY_SETTINGS: Keyspace<RepositorySettings> =
    Keyspace::new("durable.repository_settings", &[0x30, 0x01], 1, DurabilityClass::Synced);

pub const REPOSITORY_COMMAND_OPTIONS: Keyspace<RepositoryCommandOptions> =
    Keyspace::new("durable.repository_command_options", &[0x30, 0x02], 1, DurabilityClass::Synced);

pub const PROVIDER_PROFILES: Keyspace<StoredProviderProfile> =
    Keyspace::new("durable.provider_profiles", &[0x30, 0x03], 1, DurabilityClass::Synced);

pub const PROVIDER_PROFILE_GENERATION: Keyspace<()> =
    Keyspace::new("durable.provider_profile_generation", &[0x30, 0x04], 1, DurabilityClass::Synced);

pub const SAVED_PR_INBOX_FILTERS: Keyspace<StoredSavedPrInboxFilter> =
    Keyspace::new("durable.saved_pr_inbox_filters", &[0x31, 0x01], 1, DurabilityClass::Synced);

pub const PR_INBOX_LAST_USED_FILTER: Keyspace<StoredPrInboxLastUsedFilter> =
    Keyspace::new("durable.pr_inbox_last_used_filter", &[0x31, 0x02], 1, DurabilityClass::Synced);

pub const SAVED_PR_INBOX_FILTER_GENERATION: Keyspace<()> = Keyspace::new(
    "durable.saved_pr_inbox_filter_generation",
    &[0x31, 0x03],
    1,
    DurabilityClass::Synced,
);

pub const REVIEW_MARK_HEADS: Keyspace<StoredReviewMarkHead> =
    Keyspace::new("durable.review_mark_heads", &[0x33, 0x01], 1, DurabilityClass::Synced);

pub const REVIEW_MARKS: Keyspace<StoredReviewMark> =
    Keyspace::new("durable.review_marks", &[0x33, 0x02], 1, DurabilityClass::Synced);

pub const STACK_RECORDED_RESOLUTIONS: Keyspace<String> =
    Keyspace::new("durable.stack_recorded_resolutions", &[0x35, 0x01], 1, DurabilityClass::Synced);

pub const PREVIEW_SETTINGS: Keyspace<StoredPreviewSettings> =
    Keyspace::new("durable.preview_settings", &[0x36, 0x01], 1, DurabilityClass::Synced);

pub const PREVIEW_SESSIONS: Keyspace<StoredPreviewSession> =
    Keyspace::new("durable.preview_sessions", &[0x36, 0x02], 1, DurabilityClass::Synced);

pub const PREVIEW_MAPPINGS: Keyspace<StoredPreviewMappingEntry> =
    Keyspace::new("durable.preview_mappings", &[0x36, 0x03], 1, DurabilityClass::Synced);

pub const PREVIEW_VM_OWNERSHIP: Keyspace<StoredPreviewVm> =
    Keyspace::new("durable.preview_vm_ownership", &[0x36, 0x04], 1, DurabilityClass::Synced);

pub const PREVIEW_CAPACITY_GUARD: Keyspace<()> =
    Keyspace::new("durable.preview_capacity_guard", &[0x36, 0x05], 1, DurabilityClass::Synced);

pub const FLOW_DEFINITIONS: Keyspace<StoredFlow> =
    Keyspace::new("durable.flow_definitions", &[0x37, 0x01], 1, DurabilityClass::Synced);

pub const FLOW_VERSIONS: Keyspace<(u32, String)> =
    Keyspace::new("durable.flow_versions", &[0x37, 0x02], 1, DurabilityClass::Synced);

pub const FLOW_SIMULATIONS: Keyspace<(u64, String)> =
    Keyspace::new("durable.flow_simulations", &[0x37, 0x03], 1, DurabilityClass::Synced);

pub const FLOW_EXECUTIONS: Keyspace<StoredFlowExecution> =
    Keyspace::new("durable.flow_executions", &[0x38, 0x01], 1, DurabilityClass::Synced);

pub const FLOW_EXECUTIONS_BY_FLOW: Keyspace<(i64, String)> =
    Keyspace::new("durable.flow_executions_by_flow", &[0x38, 0x02], 1, DurabilityClass::Synced);

pub const FLOW_RUNNING_EXECUTIONS: Keyspace<(i64, String)> =
    Keyspace::new("durable.flow_running_executions", &[0x38, 0x03], 1, DurabilityClass::Synced);

pub const FLOW_EXECUTION_RUNS: Keyspace<String> =
    Keyspace::new("durable.flow_execution_runs", &[0x38, 0x04], 1, DurabilityClass::Synced);

pub const FLOW_EXECUTIONS_BY_MULTIPLAN_PR: Keyspace<(i64, String)> = Keyspace::new(
    "durable.flow_executions_by_multiplan_pr",
    &[0x38, 0x05],
    1,
    DurabilityClass::Synced,
);

pub const MULTIPLANS: Keyspace<StoredMultiplan> =
    Keyspace::new("durable.multiplans", &[0x39, 0x01], 1, DurabilityClass::Synced);

pub const MULTIPLAN_REPOSITORY_PRS: Keyspace<(String, String)> =
    Keyspace::new("durable.multiplan_repository_prs", &[0x39, 0x02], 1, DurabilityClass::Synced);

pub const MULTIPLAN_ENTITY_OWNERS: Keyspace<String> =
    Keyspace::new("durable.multiplan_entity_owners", &[0x39, 0x03], 1, DurabilityClass::Synced);

pub const MCP_APPROVAL_SCOPE: Keyspace<ToolApprovalScope> =
    Keyspace::new("durable.mcp_approval_scope", &[0x3A, 0x01], 1, DurabilityClass::Synced);

pub const MCP_APPROVAL_POLICY_DIGESTS: Keyspace<String> =
    Keyspace::new("durable.mcp_approval_policy_digests", &[0x3A, 0x02], 1, DurabilityClass::Synced);

pub const MCP_APPROVAL_BOUNDARIES: Keyspace<u64> =
    Keyspace::new("durable.mcp_approval_boundaries", &[0x3A, 0x03], 1, DurabilityClass::Synced);

pub const MCP_TOOL_APPROVALS: Keyspace<StoredToolApproval> =
    Keyspace::new("durable.mcp_tool_approvals", &[0x3A, 0x04], 1, DurabilityClass::Synced);

pub const MCP_SERVER_ACTIVATIONS: Keyspace<StoredMcpServerActivation> =
    Keyspace::new("durable.mcp_server_activations", &[0x3A, 0x05], 1, DurabilityClass::Synced);

pub const AGENT_EGRESS_HOST_APPROVALS: Keyspace<()> =
    Keyspace::new("durable.agent_egress_host_approvals", &[0x3A, 0x06], 1, DurabilityClass::Synced);

pub const STACK_RECORDS: Keyspace<StackRecord> =
    Keyspace::new("durable.stack_records", &[0x3B, 0x01], 1, DurabilityClass::Synced);

pub const STACK_IDENTITIES: Keyspace<String> =
    Keyspace::new("durable.stack_identities", &[0x3B, 0x02], 1, DurabilityClass::Synced);

pub const STACK_BRANCH_OWNERS: Keyspace<String> =
    Keyspace::new("durable.stack_branch_owners", &[0x3B, 0x03], 1, DurabilityClass::Synced);

pub const STACK_REVISIONS: Keyspace<i64> =
    Keyspace::new("durable.stack_revisions", &[0x3B, 0x04], 1, DurabilityClass::Synced);

pub const STACK_GROUP_IMPORTS: Keyspace<StackImportRecord> =
    Keyspace::new("durable.stack_group_imports", &[0x3B, 0x05], 1, DurabilityClass::Synced);

pub const STACK_OPERATIONS: Keyspace<StackOperationRecord> =
    Keyspace::new("durable.stack_operations", &[0x3B, 0x06], 1, DurabilityClass::Synced);

pub const STACK_OPERATION_GATES: Keyspace<i64> =
    Keyspace::new("durable.stack_operation_gates", &[0x3B, 0x07], 1, DurabilityClass::Synced);

pub const STACK_OPERATION_RESTORE_EDGES: Keyspace<Vec<crate::sql::StackEdgeRecord>> = Keyspace::new(
    "durable.stack_operation_restore_edges",
    &[0x3B, 0x08],
    1,
    DurabilityClass::Synced,
);

pub const STACK_DROPPED_CHANGES: Keyspace<StoredDroppedChange> =
    Keyspace::new("durable.stack_dropped_changes", &[0x3B, 0x09], 1, DurabilityClass::Synced);

pub const STACK_DROPPED_CHANGE_SEQUENCE: Keyspace<i64> = Keyspace::new(
    "durable.stack_dropped_change_sequence",
    &[0x3B, 0x0A],
    1,
    DurabilityClass::Synced,
);

#[cfg(feature = "test-support")]
pub const PROBE_SYNCED: Keyspace<String> =
    Keyspace::new("engine.probe_synced", &[0x7F, 0x01], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_RELAXED: Keyspace<String> =
    Keyspace::new("engine.probe_relaxed", &[0x7F, 0x02], 1, DurabilityClass::Relaxed);

pub(super) const ENGINE_RESERVED: &[KeyspacePrefix] =
    &[COMMIT_COUNTER.prefix(), FORMAT_VERSION.prefix()];

pub const REGISTERED_PREFIXES: &[KeyspacePrefix] = &[
    COMMIT_COUNTER.prefix(),
    FORMAT_VERSION.prefix(),
    REPOSITORY_SETTINGS.prefix(),
    REPOSITORY_COMMAND_OPTIONS.prefix(),
    PROVIDER_PROFILES.prefix(),
    PROVIDER_PROFILE_GENERATION.prefix(),
    SAVED_PR_INBOX_FILTERS.prefix(),
    PR_INBOX_LAST_USED_FILTER.prefix(),
    SAVED_PR_INBOX_FILTER_GENERATION.prefix(),
    REVIEW_MARK_HEADS.prefix(),
    REVIEW_MARKS.prefix(),
    STACK_RECORDED_RESOLUTIONS.prefix(),
    PREVIEW_SETTINGS.prefix(),
    PREVIEW_SESSIONS.prefix(),
    PREVIEW_MAPPINGS.prefix(),
    PREVIEW_VM_OWNERSHIP.prefix(),
    PREVIEW_CAPACITY_GUARD.prefix(),
    FLOW_DEFINITIONS.prefix(),
    FLOW_VERSIONS.prefix(),
    FLOW_SIMULATIONS.prefix(),
    FLOW_EXECUTIONS.prefix(),
    FLOW_EXECUTIONS_BY_FLOW.prefix(),
    FLOW_RUNNING_EXECUTIONS.prefix(),
    FLOW_EXECUTION_RUNS.prefix(),
    FLOW_EXECUTIONS_BY_MULTIPLAN_PR.prefix(),
    MULTIPLANS.prefix(),
    MULTIPLAN_REPOSITORY_PRS.prefix(),
    MULTIPLAN_ENTITY_OWNERS.prefix(),
    MCP_APPROVAL_SCOPE.prefix(),
    MCP_APPROVAL_POLICY_DIGESTS.prefix(),
    MCP_APPROVAL_BOUNDARIES.prefix(),
    MCP_TOOL_APPROVALS.prefix(),
    MCP_SERVER_ACTIVATIONS.prefix(),
    AGENT_EGRESS_HOST_APPROVALS.prefix(),
    STACK_RECORDS.prefix(),
    STACK_IDENTITIES.prefix(),
    STACK_BRANCH_OWNERS.prefix(),
    STACK_REVISIONS.prefix(),
    STACK_GROUP_IMPORTS.prefix(),
    STACK_OPERATIONS.prefix(),
    STACK_OPERATION_GATES.prefix(),
    STACK_OPERATION_RESTORE_EDGES.prefix(),
    STACK_DROPPED_CHANGES.prefix(),
    STACK_DROPPED_CHANGE_SEQUENCE.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_SYNCED.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_RELAXED.prefix(),
];
