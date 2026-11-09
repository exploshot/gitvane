use shared_types::{
    RepositoryCommandOptions, RepositorySettings, agent_tooling::ToolApprovalScope,
    repository_insights::HistorySizeReport,
};

use super::keyspace::{DurabilityClass, Keyspace, KeyspaceDescriptor, KeyspacePrefix};
use crate::{
    advisory::records::{AdvisoryPointerRecord, AdvisoryProvenanceRecord, StoredAdvisoryPackage},
    conflict_agent_drafts::StoredDraftRow,
    durable_blob::DurableBlob,
    job_sequence_ledger::LedgerHighWater,
    lease_ledger::LeaseLedger,
    local_pull_request_projection::StoredLocalPullRequestProjection,
    local_task_launch_profile::LocalTaskLaunchOverride,
    mcp_approvals::{StoredMcpServerActivation, StoredToolApproval},
    pr_inbox_filters::{StoredPrInboxLastUsedFilter, StoredSavedPrInboxFilter},
    preview::{
        StoredPreviewMappingEntry, StoredPreviewSession, StoredPreviewSettings, StoredPreviewVm,
    },
    provider_profiles::StoredProviderProfile,
    review_marks::{StoredReviewMark, StoredReviewMarkHead},
    sql::{
        StackImportRecord, StackOperationRecord, StackRecord, flow_executions::StoredFlowExecution,
        flows::StoredFlow, local_agent_reviews::StoredLocalAgentReport, multiplan::StoredMultiplan,
        stack_group::StoredDroppedChange,
    },
};

pub const COMMIT_COUNTER: Keyspace<()> =
    Keyspace::new("engine.commit_counter", &[0x00, 0x01], 1, DurabilityClass::Synced);

pub const FORMAT_VERSION: Keyspace<u32> =
    Keyspace::new("engine.format_version", &[0x00, 0x02], 1, DurabilityClass::Synced);

pub const AGENT_LOG: Keyspace<String> =
    Keyspace::new("durable.agent_log", &[0x3D, 0x01], 1, DurabilityClass::Synced);

pub const LEASE_LEDGER: Keyspace<LeaseLedger> =
    Keyspace::new("durable.lease_ledger", &[0x10, 0x01], 1, DurabilityClass::Synced);

pub const HISTORY_SIZE_REPORT: Keyspace<HistorySizeReport> =
    Keyspace::new("cache.history_size_report", &[0x20, 0x01], 1, DurabilityClass::Relaxed);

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

pub const LOCAL_PULL_REQUEST_PROJECTIONS: Keyspace<StoredLocalPullRequestProjection> =
    Keyspace::new(
        "durable.local_pull_request_projections",
        &[0x50, 0x01],
        1,
        DurabilityClass::Synced,
    );

pub const LOCAL_PULL_REQUEST_PROJECTION_GENERATION: Keyspace<i64> = Keyspace::new(
    "durable.local_pull_request_projection_generation",
    &[0x50, 0x02],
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

pub const APP_SETTINGS: Keyspace<DurableBlob> =
    Keyspace::new("durable.app_settings", &[0x3C, 0x01], 1, DurabilityClass::Synced);

pub const AUTHORIZED_REPOSITORIES: Keyspace<DurableBlob> =
    Keyspace::new("durable.authorized_repositories", &[0x3C, 0x02], 1, DurabilityClass::Synced);

pub const REMOTE_DEPLOYMENT_CONSENT: Keyspace<DurableBlob> =
    Keyspace::new("durable.remote_deployment_consent", &[0x3C, 0x03], 1, DurabilityClass::Synced);

pub const REPOSITORY_CONFIGURATION: Keyspace<DurableBlob> =
    Keyspace::new("durable.repository_configuration", &[0x3C, 0x04], 1, DurabilityClass::Synced);

pub const TRACKER_BINDINGS: Keyspace<DurableBlob> =
    Keyspace::new("durable.tracker_bindings", &[0x3C, 0x05], 1, DurabilityClass::Synced);

pub const TRACKER_CONNECTIONS: Keyspace<DurableBlob> =
    Keyspace::new("durable.tracker_connections", &[0x3C, 0x06], 1, DurabilityClass::Synced);

pub const WORKSPACE_SESSION: Keyspace<DurableBlob> =
    Keyspace::new("durable.workspace_session", &[0x3C, 0x07], 1, DurabilityClass::Synced);

pub const WORKTREE_VIEW_STATE: Keyspace<DurableBlob> =
    Keyspace::new("durable.worktree_view_state", &[0x3C, 0x08], 1, DurabilityClass::Synced);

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

pub const LOCAL_TASK_LAUNCH_PROFILE: Keyspace<LocalTaskLaunchOverride> =
    Keyspace::new("durable.local_task_launch_profile", &[0x4A, 0x01], 1, DurabilityClass::Synced);

pub const CONFLICT_AGENT_DRAFTS: Keyspace<StoredDraftRow> =
    Keyspace::new("durable.conflict_agent_drafts", &[0x4A, 0x02], 1, DurabilityClass::Synced);

pub const CONFLICT_AGENT_DRAFT_BY_OPERATION: Keyspace<String> = Keyspace::new(
    "durable.conflict_agent_draft_by_operation",
    &[0x4A, 0x03],
    1,
    DurabilityClass::Synced,
);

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

pub const LOCAL_AGENT_REVIEW_REPORTS: Keyspace<StoredLocalAgentReport> =
    Keyspace::new("durable.local_agent_review_reports", &[0x53, 0x01], 1, DurabilityClass::Synced);

pub const LOCAL_AGENT_REPORTS_BY_SCOPE: Keyspace<String> = Keyspace::new(
    "durable.local_agent_reports_by_scope",
    &[0x53, 0x02],
    1,
    DurabilityClass::Synced,
);

pub const LOCAL_AGENT_SUGGESTION_RUNS: Keyspace<String> =
    Keyspace::new("durable.local_agent_suggestion_runs", &[0x53, 0x03], 1, DurabilityClass::Synced);

pub const LEDGER_HIGH_WATER: Keyspace<LedgerHighWater> =
    Keyspace::new("durable.ledger_high_water", &[0x41, 0x01], 1, DurabilityClass::Synced);

pub const LEDGER_MARKS: Keyspace<u32> =
    Keyspace::new("durable.ledger_marks", &[0x41, 0x02], 1, DurabilityClass::Synced);

pub const LEDGER_ARCHIVED_MARKS: Keyspace<u32> =
    Keyspace::new("durable.ledger_archived_marks", &[0x41, 0x03], 1, DurabilityClass::Synced);

pub const ADVISORY_PROVENANCE: Keyspace<AdvisoryProvenanceRecord> =
    Keyspace::new("cache.advisory_provenance", &[0x42, 0x01], 1, DurabilityClass::Synced);

pub const ADVISORY_PACKAGES: Keyspace<StoredAdvisoryPackage> =
    Keyspace::new("cache.advisory_packages", &[0x42, 0x02], 1, DurabilityClass::Relaxed);

pub const ADVISORY_REJECTED: Keyspace<(String, String)> =
    Keyspace::new("cache.advisory_rejected", &[0x42, 0x03], 1, DurabilityClass::Relaxed);

pub const ADVISORY_POINTER: Keyspace<AdvisoryPointerRecord> =
    Keyspace::new("cache.advisory_pointer", &[0x42, 0x04], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_SYNCED: Keyspace<String> =
    Keyspace::new("engine.probe_synced", &[0x7F, 0x01], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_RELAXED: Keyspace<String> =
    Keyspace::new("engine.probe_relaxed", &[0x7F, 0x02], 1, DurabilityClass::Relaxed);

#[cfg(feature = "test-support")]
pub const PROBE_INDEXED_SOURCE: Keyspace<String> =
    Keyspace::new("engine.probe_indexed_source", &[0x7F, 0x03], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_INDEX: Keyspace<()> =
    Keyspace::new("engine.probe_index", &[0x7F, 0x04], 1, DurabilityClass::Synced);

pub struct IndexSpec {
    pub source: KeyspacePrefix,
    pub index: KeyspacePrefix,
}

pub const REGISTERED_INDEXES: &[IndexSpec] = &[
    #[cfg(feature = "test-support")]
    IndexSpec { source: PROBE_INDEXED_SOURCE.prefix(), index: PROBE_INDEX.prefix() },
];

pub fn registered_keyspaces() -> Vec<KeyspaceDescriptor> {
    let mut keyspaces = vec![
        COMMIT_COUNTER.descriptor(),
        FORMAT_VERSION.descriptor(),
        LEASE_LEDGER.descriptor(),
        HISTORY_SIZE_REPORT.descriptor(),
        AGENT_LOG.descriptor(),
        REPOSITORY_SETTINGS.descriptor(),
        REPOSITORY_COMMAND_OPTIONS.descriptor(),
        PROVIDER_PROFILES.descriptor(),
        PROVIDER_PROFILE_GENERATION.descriptor(),
        SAVED_PR_INBOX_FILTERS.descriptor(),
        PR_INBOX_LAST_USED_FILTER.descriptor(),
        SAVED_PR_INBOX_FILTER_GENERATION.descriptor(),
        LOCAL_PULL_REQUEST_PROJECTIONS.descriptor(),
        LOCAL_PULL_REQUEST_PROJECTION_GENERATION.descriptor(),
        REVIEW_MARK_HEADS.descriptor(),
        REVIEW_MARKS.descriptor(),
        STACK_RECORDED_RESOLUTIONS.descriptor(),
        PREVIEW_SETTINGS.descriptor(),
        PREVIEW_SESSIONS.descriptor(),
        PREVIEW_MAPPINGS.descriptor(),
        PREVIEW_VM_OWNERSHIP.descriptor(),
        PREVIEW_CAPACITY_GUARD.descriptor(),
        FLOW_DEFINITIONS.descriptor(),
        FLOW_VERSIONS.descriptor(),
        FLOW_SIMULATIONS.descriptor(),
        FLOW_EXECUTIONS.descriptor(),
        FLOW_EXECUTIONS_BY_FLOW.descriptor(),
        FLOW_RUNNING_EXECUTIONS.descriptor(),
        FLOW_EXECUTION_RUNS.descriptor(),
        FLOW_EXECUTIONS_BY_MULTIPLAN_PR.descriptor(),
        MULTIPLANS.descriptor(),
        MULTIPLAN_REPOSITORY_PRS.descriptor(),
        MULTIPLAN_ENTITY_OWNERS.descriptor(),
        MCP_APPROVAL_SCOPE.descriptor(),
        APP_SETTINGS.descriptor(),
        AUTHORIZED_REPOSITORIES.descriptor(),
        REMOTE_DEPLOYMENT_CONSENT.descriptor(),
        REPOSITORY_CONFIGURATION.descriptor(),
        TRACKER_BINDINGS.descriptor(),
        TRACKER_CONNECTIONS.descriptor(),
        WORKSPACE_SESSION.descriptor(),
        WORKTREE_VIEW_STATE.descriptor(),
        MCP_APPROVAL_POLICY_DIGESTS.descriptor(),
        MCP_APPROVAL_BOUNDARIES.descriptor(),
        MCP_TOOL_APPROVALS.descriptor(),
        MCP_SERVER_ACTIVATIONS.descriptor(),
        AGENT_EGRESS_HOST_APPROVALS.descriptor(),
        LOCAL_TASK_LAUNCH_PROFILE.descriptor(),
        CONFLICT_AGENT_DRAFTS.descriptor(),
        CONFLICT_AGENT_DRAFT_BY_OPERATION.descriptor(),
        STACK_RECORDS.descriptor(),
        STACK_IDENTITIES.descriptor(),
        STACK_BRANCH_OWNERS.descriptor(),
        STACK_REVISIONS.descriptor(),
        STACK_GROUP_IMPORTS.descriptor(),
        STACK_OPERATIONS.descriptor(),
        STACK_OPERATION_GATES.descriptor(),
        STACK_OPERATION_RESTORE_EDGES.descriptor(),
        STACK_DROPPED_CHANGES.descriptor(),
        STACK_DROPPED_CHANGE_SEQUENCE.descriptor(),
        LOCAL_AGENT_REVIEW_REPORTS.descriptor(),
        LOCAL_AGENT_REPORTS_BY_SCOPE.descriptor(),
        LOCAL_AGENT_SUGGESTION_RUNS.descriptor(),
        LEDGER_HIGH_WATER.descriptor(),
        LEDGER_MARKS.descriptor(),
        LEDGER_ARCHIVED_MARKS.descriptor(),
        ADVISORY_PROVENANCE.descriptor(),
        ADVISORY_PACKAGES.descriptor(),
        ADVISORY_REJECTED.descriptor(),
        ADVISORY_POINTER.descriptor(),
    ];
    #[cfg(feature = "test-support")]
    keyspaces.extend([
        PROBE_SYNCED.descriptor(),
        PROBE_RELAXED.descriptor(),
        PROBE_INDEXED_SOURCE.descriptor(),
        PROBE_INDEX.descriptor(),
    ]);
    keyspaces
}

pub(super) const ENGINE_RESERVED: &[KeyspacePrefix] =
    &[COMMIT_COUNTER.prefix(), FORMAT_VERSION.prefix()];

pub const REGISTERED_PREFIXES: &[KeyspacePrefix] = &[
    COMMIT_COUNTER.prefix(),
    FORMAT_VERSION.prefix(),
    LEASE_LEDGER.prefix(),
    HISTORY_SIZE_REPORT.prefix(),
    AGENT_LOG.prefix(),
    REPOSITORY_SETTINGS.prefix(),
    REPOSITORY_COMMAND_OPTIONS.prefix(),
    PROVIDER_PROFILES.prefix(),
    PROVIDER_PROFILE_GENERATION.prefix(),
    SAVED_PR_INBOX_FILTERS.prefix(),
    PR_INBOX_LAST_USED_FILTER.prefix(),
    SAVED_PR_INBOX_FILTER_GENERATION.prefix(),
    LOCAL_PULL_REQUEST_PROJECTIONS.prefix(),
    LOCAL_PULL_REQUEST_PROJECTION_GENERATION.prefix(),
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
    APP_SETTINGS.prefix(),
    AUTHORIZED_REPOSITORIES.prefix(),
    REMOTE_DEPLOYMENT_CONSENT.prefix(),
    REPOSITORY_CONFIGURATION.prefix(),
    TRACKER_BINDINGS.prefix(),
    TRACKER_CONNECTIONS.prefix(),
    WORKSPACE_SESSION.prefix(),
    WORKTREE_VIEW_STATE.prefix(),
    MCP_APPROVAL_POLICY_DIGESTS.prefix(),
    MCP_APPROVAL_BOUNDARIES.prefix(),
    MCP_TOOL_APPROVALS.prefix(),
    MCP_SERVER_ACTIVATIONS.prefix(),
    AGENT_EGRESS_HOST_APPROVALS.prefix(),
    LOCAL_TASK_LAUNCH_PROFILE.prefix(),
    CONFLICT_AGENT_DRAFTS.prefix(),
    CONFLICT_AGENT_DRAFT_BY_OPERATION.prefix(),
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
    LOCAL_AGENT_REVIEW_REPORTS.prefix(),
    LOCAL_AGENT_REPORTS_BY_SCOPE.prefix(),
    LOCAL_AGENT_SUGGESTION_RUNS.prefix(),
    LEDGER_HIGH_WATER.prefix(),
    LEDGER_MARKS.prefix(),
    LEDGER_ARCHIVED_MARKS.prefix(),
    ADVISORY_PROVENANCE.prefix(),
    ADVISORY_PACKAGES.prefix(),
    ADVISORY_REJECTED.prefix(),
    ADVISORY_POINTER.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_SYNCED.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_RELAXED.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_INDEXED_SOURCE.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_INDEX.prefix(),
];
