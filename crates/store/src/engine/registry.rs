use shared_types::{
    DependencyPolicyState, LocalCheckDefinition, RepositoryCommandOptions, RepositorySettings,
    StoredAiHelpConsent, StoredFitSuggestions,
    agent_tooling::ToolApprovalScope,
    automatic_fetch::AutomaticFetchChoice,
    automatic_review::{
        AutomaticReviewSettings, StoredAutomaticReview, StoredAutomaticReviewRepository,
    },
    companion::{CompanionActionRecord, CompanionDevice},
    explain::StoredExplainAnswer,
    pull_request_snapshot::PullRequestSnapshotManifest,
    repository_agent_choice::{StoredForkRunConfirmation, StoredRepositoryAgentChoice},
    repository_insights::HistorySizeReport,
};

use super::keyspace::{DurabilityClass, Keyspace, KeyspaceDescriptor, KeyspacePrefix};
use crate::commit_drafts::CommitDraft;
use crate::dependency_inventory_cache::CachedDependencyInventory;
use crate::sql::review_analysis_records::{
    StoredReviewAnalysis, StoredReviewAnalysisChunk, StoredReviewAnalysisSection,
    StoredReviewComparison, StoredReviewNodeExpansion, StoredReviewPublicationState,
};
use crate::{
    advisory::records::{AdvisoryPointerRecord, AdvisoryProvenanceRecord, StoredAdvisoryPackage},
    agent_records::{
        StoredAgentArtifact, StoredAgentEgressAllowed, StoredAgentEgressDenial, StoredAgentRun,
        StoredAgentRunCommits, StoredAgentRunDelivery, StoredAgentRunInboxWake,
        StoredAgentRunProcessIdentity, StoredAgentRunProvenance, StoredAgentRunStep,
        StoredAgentRunUnreadOutput, StoredAgentRunUsage, StoredAgentRunUserLayer,
        StoredAgentToolCall, StoredBusClockState, StoredBusDeliveryRow, StoredBusGrant,
        StoredBusMailboxRow, StoredBusMessage, StoredBusPrincipal, StoredBusRetentionCursor,
        StoredBusThread, StoredMicroVmResidue, StoredMicroVmSession, StoredModelPoolBinding,
        StoredModelPoolCapacitySample, StoredPoolHistoryRetention, StoredPoolState, StoredSpending,
    },
    code_embeddings::{StoredEmbeddingModel, StoredEmbeddingShard},
    code_index::{CodeSegment, CodeTreeFiles, StoredCodeManifest, StoredCodePostings},
    confirmed_lfs_address::ConfirmedLfsAddress,
    confirmed_lore_host::ConfirmedLoreHost,
    conflict_agent_drafts::StoredDraftRow,
    durable_blob::DurableBlob,
    job_sequence_ledger::LedgerHighWater,
    lease_ledger::LeaseLedger,
    local_task_launch_profile::LocalTaskLaunchOverride,
    mcp_approvals::{StoredMcpServerActivation, StoredToolApproval},
    pr_inbox_filters::{StoredPrInboxLastUsedFilter, StoredSavedPrInboxFilter},
    preview::{
        StoredPreviewMappingEntry, StoredPreviewSession, StoredPreviewSettings, StoredPreviewVm,
    },
    preview_place::StoredPreviewPlace,
    preview_setup::StoredPreviewSetup,
    provider_profiles::StoredProviderProfile,
    pull_request_deferrals::StoredPullRequestDeferral,
    review_marks::{StoredReviewMark, StoredReviewMarkHead},
    sql::{
        ProviderAccountRecord, ProviderRepositoryHistoryRecord, PullRequestInboxState,
        PullRequestRefreshFacts, PullRequestReviewer, RecordId, RepositoryProviderLinkRecord,
        RepositoryRecord, StackImportRecord, StackOperationRecord, StackPlanDraft, StackRecord,
        StoredDraftComment, StoredPullRequest, StoredPullRequestInboxEntry,
        StoredPullRequestSyncState, StoredReviewDraft, StoredSavedPrView, WorktreeRecord,
        conditional_validators::StoredConditionalValidator,
        flow_executions::StoredFlowExecution,
        flows::StoredFlow,
        local_agent_reviews::StoredLocalAgentReport,
        multiplan::StoredMultiplan,
        recent_repositories::StoredRecentRepository,
        stack_group::StoredDroppedChange,
        team_document_generations::StoredGeneration,
        team_spaces::{LinkRecord, StoredSpaceDocument, StoredSpaceEntry, StoredSpaceRecord},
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

pub const DEPENDENCY_INVENTORY: Keyspace<CachedDependencyInventory> =
    Keyspace::new("cache.dependency_inventory", &[0x20, 0x02], 9, DurabilityClass::Relaxed);

pub const CODE_INDEX_MANIFESTS: Keyspace<StoredCodeManifest> =
    Keyspace::new("cache.code_index_manifests", &[0x20, 0x03], 1, DurabilityClass::Relaxed);

pub const CODE_INDEX_SEGMENTS: Keyspace<CodeSegment> =
    Keyspace::new("cache.code_index_segments", &[0x20, 0x04], 1, DurabilityClass::Relaxed);

pub const CODE_INDEX_POSTINGS: Keyspace<StoredCodePostings> =
    Keyspace::new("cache.code_index_postings", &[0x20, 0x05], 1, DurabilityClass::Relaxed);

pub const CODE_INDEX_FILES: Keyspace<CodeTreeFiles> =
    Keyspace::new("cache.code_index_files", &[0x20, 0x07], 1, DurabilityClass::Relaxed);

pub const CODE_INDEX_USES: Keyspace<i64> =
    Keyspace::new("cache.code_index_uses", &[0x20, 0x06], 1, DurabilityClass::Relaxed);

pub const CODE_EMBEDDING_MODELS: Keyspace<Vec<StoredEmbeddingModel>> =
    Keyspace::new("cache.code_embedding_models", &[0x20, 0x0b], 1, DurabilityClass::Relaxed);

pub const CODE_EMBEDDINGS: Keyspace<StoredEmbeddingShard> =
    Keyspace::new("cache.code_embeddings", &[0x20, 0x0c], 1, DurabilityClass::Relaxed);

pub const EXPLAIN_ANSWERS: Keyspace<StoredExplainAnswer> =
    Keyspace::new("cache.explain_answers", &[0x20, 0x08], 1, DurabilityClass::Relaxed);

pub const EXPLAIN_ANSWER_USES: Keyspace<i64> =
    Keyspace::new("cache.explain_answer_uses", &[0x20, 0x09], 1, DurabilityClass::Relaxed);

pub const EXPLAIN_ANSWER_LAST_USE: Keyspace<i64> =
    Keyspace::new("cache.explain_answer_last_use", &[0x20, 0x0a], 1, DurabilityClass::Relaxed);

pub const FIT_SUGGESTIONS: Keyspace<StoredFitSuggestions> =
    Keyspace::new("cache.fit_suggestions", &[0x20, 0x0d], 1, DurabilityClass::Relaxed);

pub(crate) const REGISTRY_RELEASES: Keyspace<crate::registry_release_cache::CachedReleases> =
    Keyspace::new("cache.registry_releases", &[0x20, 0x0e], 1, DurabilityClass::Relaxed);

pub const REPOSITORY_SETTINGS: Keyspace<RepositorySettings> =
    Keyspace::new("durable.repository_settings", &[0x30, 0x01], 3, DurabilityClass::Synced);

pub const REPOSITORY_COMMAND_OPTIONS: Keyspace<RepositoryCommandOptions> =
    Keyspace::new("durable.repository_command_options", &[0x30, 0x02], 1, DurabilityClass::Synced);

pub const PROVIDER_PROFILES: Keyspace<StoredProviderProfile> =
    Keyspace::new("durable.provider_profiles", &[0x30, 0x03], 1, DurabilityClass::Synced);

pub const PROVIDER_PROFILE_GENERATION: Keyspace<()> =
    Keyspace::new("durable.provider_profile_generation", &[0x30, 0x04], 1, DurabilityClass::Synced);

pub const AGENT_RUN_CHOICES: Keyspace<StoredRepositoryAgentChoice> =
    Keyspace::new("durable.agent_run_choices", &[0x30, 0x05], 1, DurabilityClass::Synced);

pub const AGENT_RUN_FORK_CONFIRMATIONS: Keyspace<StoredForkRunConfirmation> = Keyspace::new(
    "durable.agent_run_fork_confirmations",
    &[0x30, 0x06],
    1,
    DurabilityClass::Synced,
);

pub const CODE_MEANING_CHOICE: Keyspace<String> =
    Keyspace::new("durable.code_meaning_choice", &[0x70, 0x32], 1, DurabilityClass::Synced);
pub const CODE_INDEX_SHARING: Keyspace<bool> =
    Keyspace::new("durable.code_index_sharing", &[0x70, 0x33], 1, DurabilityClass::Synced);

pub const AI_HELP_SETTINGS: Keyspace<String> =
    Keyspace::new("durable.ai_help_settings", &[0x30, 0x07], 1, DurabilityClass::Synced);

pub const AI_HELP_CONSENT: Keyspace<StoredAiHelpConsent> =
    Keyspace::new("durable.ai_help_consent", &[0x30, 0x08], 1, DurabilityClass::Synced);

pub const AI_HELP_PAID_USE: Keyspace<String> =
    Keyspace::new("durable.ai_help_paid_use", &[0x30, 0x09], 1, DurabilityClass::Synced);

pub const COMMIT_DRAFTS: Keyspace<CommitDraft> =
    Keyspace::new("durable.commit_drafts", &[0x30, 0x0E], 1, DurabilityClass::Synced);

pub const CONFLICT_CHOICES: Keyspace<String> =
    Keyspace::new("durable.conflict_choices", &[0x30, 0x0D], 1, DurabilityClass::Synced);

pub const AUTOMATIC_REVIEW_DEFAULTS: Keyspace<AutomaticReviewSettings> =
    Keyspace::new("durable.automatic_review_defaults", &[0x30, 0x0A], 1, DurabilityClass::Synced);

pub const AUTOMATIC_REVIEW_REPOSITORIES: Keyspace<StoredAutomaticReviewRepository> = Keyspace::new(
    "durable.automatic_review_repositories",
    &[0x30, 0x0B],
    1,
    DurabilityClass::Synced,
);

pub const AUTOMATIC_REVIEWS: Keyspace<StoredAutomaticReview> =
    Keyspace::new("durable.automatic_reviews", &[0x30, 0x0C], 1, DurabilityClass::Synced);

pub(crate) const JIRA_PROGRESS: Keyspace<crate::jira_triage::Progress> =
    Keyspace::new("durable.jira_progress", &[0x31, 0x05], 1, DurabilityClass::Synced);

pub(crate) const JIRA_QUEUE: Keyspace<shared_types::jira_outbox::JiraQueue> =
    Keyspace::new("durable.jira_queue", &[0x31, 0x06], 1, DurabilityClass::Synced);

pub(crate) const ISSUE_MARKS: Keyspace<(String, i64)> =
    Keyspace::new("durable.issue_marks", &[0x31, 0x08], 1, DurabilityClass::Synced);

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

pub const PULL_REQUEST_DEFERRALS: Keyspace<StoredPullRequestDeferral> =
    Keyspace::new("durable.pull_request_deferrals", &[0x3F, 0x01], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_DEFER_LAST_MINUTES: Keyspace<u64> = Keyspace::new(
    "durable.pull_request_defer_last_minutes",
    &[0x3F, 0x02],
    1,
    DurabilityClass::Synced,
);

pub const PULL_REQUEST_ISSUE_LINKS: Keyspace<Vec<String>> =
    Keyspace::new("durable.pull_request_issue_links", &[0x34, 0x01], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_SNAPSHOT_MANIFESTS: Keyspace<PullRequestSnapshotManifest> = Keyspace::new(
    "durable.pull_request_snapshot_manifests",
    &[0x34, 0x02],
    2,
    DurabilityClass::Synced,
);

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

pub const PREVIEW_PLACES: Keyspace<Vec<StoredPreviewPlace>> =
    Keyspace::new("durable.preview_places", &[0x36, 0x06], 1, DurabilityClass::Synced);

pub const PREVIEW_SETUPS: Keyspace<Vec<StoredPreviewSetup>> =
    Keyspace::new("durable.preview_setups", &[0x36, 0x07], 1, DurabilityClass::Synced);

pub const APP_SETTINGS: Keyspace<DurableBlob> =
    Keyspace::new("durable.app_settings", &[0x3C, 0x01], 1, DurabilityClass::Synced);

pub const AUTHORIZED_REPOSITORIES: Keyspace<DurableBlob> =
    Keyspace::new("durable.authorized_repositories", &[0x3C, 0x02], 1, DurabilityClass::Synced);

pub const REMOTE_DEPLOYMENT_CONSENT: Keyspace<DurableBlob> =
    Keyspace::new("durable.remote_deployment_consent", &[0x3C, 0x03], 1, DurabilityClass::Synced);

pub const CONFIRMED_LFS_ADDRESSES: Keyspace<ConfirmedLfsAddress> =
    Keyspace::new("durable.confirmed_lfs_addresses", &[0x3C, 0x09], 1, DurabilityClass::Synced);

pub const CONFIRMED_LORE_HOSTS: Keyspace<ConfirmedLoreHost> =
    Keyspace::new("durable.confirmed_lore_hosts", &[0x3C, 0x0B], 1, DurabilityClass::Synced);

pub const AUTOMATIC_FETCH_CHOICES: Keyspace<AutomaticFetchChoice> =
    Keyspace::new("durable.automatic_fetch_choices", &[0x3C, 0x0A], 1, DurabilityClass::Synced);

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

pub const MULTIPLAN_REVISIONS: Keyspace<StoredMultiplan> =
    Keyspace::new("durable.multiplan_revisions", &[0x39, 0x04], 1, DurabilityClass::Synced);

pub const MULTIPLAN_PR_HEADS: Keyspace<(String, String)> =
    Keyspace::new("durable.multiplan_pr_heads", &[0x39, 0x05], 1, DurabilityClass::Synced);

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

pub const TEAM_TRUSTED_DEVICES: Keyspace<()> =
    Keyspace::new("durable.team_trusted_devices", &[0x3E, 0x01], 1, DurabilityClass::Synced);

pub const TEAM_CHANGE_LOG: Keyspace<Vec<u8>> =
    Keyspace::new("durable.team_change_log", &[0x3E, 0x02], 1, DurabilityClass::Synced);

pub const TEAM_PEER_ADDRESSES: Keyspace<()> =
    Keyspace::new("durable.team_peer_addresses", &[0x3E, 0x03], 1, DurabilityClass::Synced);

pub const TEAM_DOCUMENT_BINDINGS: Keyspace<String> =
    Keyspace::new("durable.team_document_bindings", &[0x3E, 0x04], 1, DurabilityClass::Synced);

pub const TEAM_DOCUMENT_CONTESTS: Keyspace<()> =
    Keyspace::new("durable.team_document_contests", &[0x3E, 0x05], 1, DurabilityClass::Synced);

pub const TEAM_SPACES: Keyspace<StoredSpaceRecord> =
    Keyspace::new("durable.team_spaces", &[0x3E, 0x06], 1, DurabilityClass::Synced);

pub const TEAM_SPACE_ENTRIES: Keyspace<StoredSpaceEntry> =
    Keyspace::new("durable.team_space_entries", &[0x3E, 0x07], 1, DurabilityClass::Synced);

pub const TEAM_SPACE_DOCUMENTS: Keyspace<StoredSpaceDocument> =
    Keyspace::new("durable.team_space_documents", &[0x3E, 0x08], 1, DurabilityClass::Synced);

pub const TEAM_SPACE_LINKS: Keyspace<LinkRecord> =
    Keyspace::new("durable.team_space_links", &[0x3E, 0x09], 1, DurabilityClass::Synced);

pub const TEAM_REPOSITORY_IDS: Keyspace<String> =
    Keyspace::new("durable.team_repository_ids", &[0x3E, 0x0C], 1, DurabilityClass::Synced);

pub const COMPANION_DEVICES: Keyspace<CompanionDevice> =
    Keyspace::new("durable.companion_devices", &[0x3E, 0x0A], 1, DurabilityClass::Synced);

pub const COMPANION_ACTIONS: Keyspace<CompanionActionRecord> =
    Keyspace::new("durable.companion_actions", &[0x3E, 0x0B], 1, DurabilityClass::Synced);

pub const TEAM_DOCUMENT_GENERATIONS: Keyspace<StoredGeneration> =
    Keyspace::new("durable.team_document_generations", &[0x3E, 0x0D], 1, DurabilityClass::Synced);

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

pub const STACK_PLAN_DRAFTS: Keyspace<StackPlanDraft> =
    Keyspace::new("durable.stack_plan_drafts", &[0x3B, 0x0B], 1, DurabilityClass::Synced);

pub const STACK_PLAN_TITLES: Keyspace<String> =
    Keyspace::new("durable.stack_plan_titles", &[0x3B, 0x0C], 1, DurabilityClass::Synced);

pub const STACK_LANDINGS: Keyspace<String> =
    Keyspace::new("durable.stack_landings", &[0x3B, 0x0D], 1, DurabilityClass::Synced);

pub const RECENT_REPOSITORIES: Keyspace<StoredRecentRepository> =
    Keyspace::new("durable.recent_repositories", &[0x60, 0x01], 1, DurabilityClass::Synced);

pub const TEAM_DOCUMENT_PEERS: Keyspace<u64> =
    Keyspace::new("durable.team_document_peers", &[0x65, 0x01], 1, DurabilityClass::Synced);

pub const PINNED_REPOSITORIES: Keyspace<String> =
    Keyspace::new("durable.pinned_repositories", &[0x60, 0x02], 1, DurabilityClass::Synced);

pub const DEPENDENCY_POLICIES: Keyspace<DependencyPolicyState> =
    Keyspace::new("durable.dependency_policies", &[0x62, 0x01], 2, DurabilityClass::Synced);

pub const LOCAL_CHECK_DEFINITIONS: Keyspace<LocalCheckDefinition> =
    Keyspace::new("durable.local_check_definitions", &[0x61, 0x01], 1, DurabilityClass::Synced);

pub const LOCAL_CHECK_RUNS: Keyspace<String> =
    Keyspace::new("durable.local_check_runs", &[0x61, 0x02], 1, DurabilityClass::Synced);

pub const CONDITIONAL_REQUEST_VALIDATORS: Keyspace<StoredConditionalValidator> = Keyspace::new(
    "durable.conditional_request_validators",
    &[0x64, 0x01],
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

pub const AGENT_RUNS: Keyspace<StoredAgentRun> =
    Keyspace::new("durable.agent_runs", &[0x55, 0x01], 1, DurabilityClass::Synced);

pub const AGENT_RUNS_BY_GROUP: Keyspace<()> =
    Keyspace::new("durable.agent_runs_by_group", &[0x55, 0x02], 1, DurabilityClass::Synced);

pub const AGENT_RUNS_BY_SESSION: Keyspace<()> = Keyspace::new(
    "durable.agent_runs_by_resume_session",
    &[0x55, 0x03],
    1,
    DurabilityClass::Synced,
);

pub const AGENT_RUN_STEPS: Keyspace<StoredAgentRunStep> =
    Keyspace::new("durable.agent_run_steps", &[0x55, 0x04], 1, DurabilityClass::Synced);

pub const AGENT_RUN_STEPS_BY_RUN: Keyspace<u64> =
    Keyspace::new("durable.agent_run_steps_by_run", &[0x55, 0x05], 1, DurabilityClass::Synced);

pub const AGENT_RUN_USAGE: Keyspace<StoredAgentRunUsage> =
    Keyspace::new("durable.agent_run_usage", &[0x55, 0x06], 1, DurabilityClass::Synced);

pub const AGENT_RUN_PROVENANCE: Keyspace<StoredAgentRunProvenance> =
    Keyspace::new("durable.agent_run_provenance", &[0x55, 0x07], 1, DurabilityClass::Synced);

pub const AGENT_RUN_PROCESS_IDENTITY: Keyspace<StoredAgentRunProcessIdentity> =
    Keyspace::new("durable.agent_run_process_identity", &[0x55, 0x08], 1, DurabilityClass::Synced);

pub const AGENT_RUN_DELIVERIES: Keyspace<StoredAgentRunDelivery> =
    Keyspace::new("durable.agent_run_deliveries", &[0x55, 0x11], 1, DurabilityClass::Synced);

pub const AGENT_RUN_COMMITS: Keyspace<StoredAgentRunCommits> =
    Keyspace::new("durable.agent_run_commits", &[0x55, 0x13], 1, DurabilityClass::Synced);

pub const AGENT_RUN_USER_LAYERS: Keyspace<StoredAgentRunUserLayer> =
    Keyspace::new("durable.agent_run_user_layers", &[0x55, 0x09], 1, DurabilityClass::Synced);

pub const AGENT_RUN_UNREAD_OUTPUT: Keyspace<StoredAgentRunUnreadOutput> =
    Keyspace::new("durable.agent_run_unread_output", &[0x55, 0x0A], 1, DurabilityClass::Synced);

pub const AGENT_RUN_INBOX_WAKES: Keyspace<StoredAgentRunInboxWake> =
    Keyspace::new("durable.agent_run_inbox_wakes", &[0x55, 0x0B], 1, DurabilityClass::Synced);

pub const AGENT_RUN_INJECTED_CREDENTIALS: Keyspace<()> = Keyspace::new(
    "durable.agent_run_injected_credentials",
    &[0x55, 0x10],
    1,
    DurabilityClass::Synced,
);

pub const AGENT_RUN_SPENDING: Keyspace<StoredSpending> =
    Keyspace::new("durable.agent_run_spending", &[0x55, 0x12], 1, DurabilityClass::Synced);

pub const AGENT_TOOL_CALLS: Keyspace<StoredAgentToolCall> =
    Keyspace::new("durable.agent_tool_calls", &[0x55, 0x0C], 1, DurabilityClass::Synced);

pub const AGENT_ARTIFACTS: Keyspace<StoredAgentArtifact> =
    Keyspace::new("durable.agent_artifacts", &[0x55, 0x0D], 1, DurabilityClass::Synced);

pub const AGENT_ARTIFACTS_BY_RUN: Keyspace<String> =
    Keyspace::new("durable.agent_artifacts_by_run", &[0x55, 0x0E], 1, DurabilityClass::Synced);

pub const AGENT_RUN_EVENT_CLOCK: Keyspace<i64> =
    Keyspace::new("durable.agent_run_event_clock", &[0x55, 0x0F], 1, DurabilityClass::Synced);

pub const AGENT_EGRESS_DENIALS: Keyspace<StoredAgentEgressDenial> =
    Keyspace::new("durable.agent_egress_denials", &[0x51, 0x01], 1, DurabilityClass::Synced);

pub const AGENT_EGRESS_DENIAL_OVERFLOW: Keyspace<i64> = Keyspace::new(
    "durable.agent_egress_denial_overflow",
    &[0x51, 0x02],
    1,
    DurabilityClass::Synced,
);

pub const AGENT_EGRESS_ALLOWED: Keyspace<StoredAgentEgressAllowed> =
    Keyspace::new("durable.agent_egress_allowed", &[0x51, 0x03], 1, DurabilityClass::Synced);

pub const AGENT_EGRESS_ALLOWED_OVERFLOW: Keyspace<i64> = Keyspace::new(
    "durable.agent_egress_allowed_overflow",
    &[0x51, 0x04],
    1,
    DurabilityClass::Synced,
);

pub const BUS_CLOCK_STATE: Keyspace<StoredBusClockState> =
    Keyspace::new("durable.bus_clock_state", &[0x52, 0x01], 1, DurabilityClass::Synced);

pub const BUS_RETENTION_CURSOR: Keyspace<StoredBusRetentionCursor> =
    Keyspace::new("durable.bus_retention_cursor", &[0x52, 0x02], 1, DurabilityClass::Synced);

pub const BUS_PRINCIPALS: Keyspace<StoredBusPrincipal> =
    Keyspace::new("durable.bus_principals", &[0x52, 0x03], 1, DurabilityClass::Synced);

pub const BUS_PRINCIPALS_BY_RUN: Keyspace<String> =
    Keyspace::new("durable.bus_principals_by_run", &[0x52, 0x04], 1, DurabilityClass::Synced);

pub const BUS_PRINCIPALS_BY_SESSION: Keyspace<()> =
    Keyspace::new("durable.bus_principals_by_session", &[0x52, 0x05], 1, DurabilityClass::Synced);

pub const BUS_MAILBOXES: Keyspace<StoredBusMailboxRow> =
    Keyspace::new("durable.bus_mailboxes", &[0x52, 0x06], 1, DurabilityClass::Synced);

pub const BUS_GRANTS: Keyspace<StoredBusGrant> =
    Keyspace::new("durable.bus_grants", &[0x52, 0x07], 1, DurabilityClass::Synced);

pub const BUS_GRANTS_BY_RECIPIENT: Keyspace<()> =
    Keyspace::new("durable.bus_grants_by_recipient", &[0x52, 0x08], 1, DurabilityClass::Synced);

pub const BUS_THREADS: Keyspace<StoredBusThread> =
    Keyspace::new("durable.bus_threads", &[0x52, 0x09], 1, DurabilityClass::Synced);

pub const BUS_MESSAGES: Keyspace<StoredBusMessage> =
    Keyspace::new("durable.bus_messages", &[0x52, 0x0A], 1, DurabilityClass::Synced);

pub const BUS_MESSAGES_BY_ID: Keyspace<i64> =
    Keyspace::new("durable.bus_messages_by_id", &[0x52, 0x0B], 1, DurabilityClass::Synced);

pub const BUS_MESSAGES_BY_IDEMPOTENCY: Keyspace<i64> =
    Keyspace::new("durable.bus_messages_by_idempotency", &[0x52, 0x0C], 1, DurabilityClass::Synced);

pub const BUS_MESSAGES_BY_THREAD: Keyspace<i64> =
    Keyspace::new("durable.bus_messages_by_thread", &[0x52, 0x0D], 1, DurabilityClass::Synced);

pub const BUS_MESSAGES_BY_SENT_AT: Keyspace<i64> =
    Keyspace::new("durable.bus_messages_by_sent_at", &[0x52, 0x0E], 1, DurabilityClass::Synced);

pub const BUS_MESSAGES_BY_PARENT: Keyspace<()> =
    Keyspace::new("durable.bus_messages_by_parent", &[0x52, 0x0F], 1, DurabilityClass::Synced);

pub const BUS_DELIVERIES: Keyspace<StoredBusDeliveryRow> =
    Keyspace::new("durable.bus_deliveries", &[0x52, 0x10], 1, DurabilityClass::Synced);

pub const BUS_DELIVERIES_BY_MESSAGE: Keyspace<String> =
    Keyspace::new("durable.bus_deliveries_by_message", &[0x52, 0x11], 1, DurabilityClass::Synced);

pub const BUS_DELIVERIES_BY_RECIPIENT_STATE: Keyspace<String> = Keyspace::new(
    "durable.bus_deliveries_by_recipient_state",
    &[0x52, 0x12],
    1,
    DurabilityClass::Synced,
);

pub const BUS_DELIVERIES_BY_LEASE_EXPIRY: Keyspace<String> = Keyspace::new(
    "durable.bus_deliveries_by_lease_expiry",
    &[0x52, 0x13],
    1,
    DurabilityClass::Synced,
);

pub const MICROVM_SESSIONS: Keyspace<StoredMicroVmSession> =
    Keyspace::new("durable.microvm_sessions", &[0x56, 0x01], 1, DurabilityClass::Synced);

pub const MICROVM_SESSIONS_BY_RUN: Keyspace<String> =
    Keyspace::new("durable.microvm_sessions_by_run", &[0x56, 0x02], 1, DurabilityClass::Synced);

pub const MICROVM_RESIDUE: Keyspace<StoredMicroVmResidue> =
    Keyspace::new("durable.microvm_residue", &[0x56, 0x03], 1, DurabilityClass::Synced);

pub const MODEL_ACCOUNT_POOL_STATE: Keyspace<StoredPoolState> =
    Keyspace::new("durable.model_account_pool_state", &[0x54, 0x01], 1, DurabilityClass::Synced);

pub const MODEL_POOL_BINDINGS: Keyspace<StoredModelPoolBinding> =
    Keyspace::new("durable.model_pool_bindings", &[0x54, 0x02], 1, DurabilityClass::Synced);

pub const MODEL_POOL_BINDINGS_BY_ACCOUNT: Keyspace<(String, i64)> = Keyspace::new(
    "durable.model_pool_bindings_by_account",
    &[0x54, 0x03],
    1,
    DurabilityClass::Synced,
);

pub const MODEL_POOL_BINDINGS_BY_RELEASE: Keyspace<(String, i64)> = Keyspace::new(
    "durable.model_pool_bindings_by_release",
    &[0x54, 0x04],
    1,
    DurabilityClass::Synced,
);

pub const MODEL_POOL_CAPACITY_SAMPLES: Keyspace<StoredModelPoolCapacitySample> =
    Keyspace::new("durable.model_pool_capacity_samples", &[0x54, 0x05], 1, DurabilityClass::Synced);

pub const POOL_HISTORY_RETENTION: Keyspace<StoredPoolHistoryRetention> = Keyspace::new(
    "durable.pool_history_retention_settings",
    &[0x54, 0x06],
    1,
    DurabilityClass::Synced,
);

pub const DURABLE_ACCOUNT_REGISTRY: Keyspace<Vec<u8>> =
    Keyspace::new("durable.durable_account_registry", &[0x54, 0x07], 1, DurabilityClass::Synced);

pub const REPOSITORIES: Keyspace<RepositoryRecord> =
    Keyspace::new("durable.repositories", &[0x70, 0x01], 1, DurabilityClass::Synced);

pub const REPOSITORY_BY_GIT_DIR: Keyspace<RecordId> =
    Keyspace::new("durable.repository_by_git_dir", &[0x70, 0x02], 1, DurabilityClass::Synced);

pub const WORKTREES: Keyspace<WorktreeRecord> =
    Keyspace::new("durable.worktrees", &[0x70, 0x03], 1, DurabilityClass::Synced);

pub const WORKTREES_BY_REPOSITORY: Keyspace<RecordId> =
    Keyspace::new("durable.worktrees_by_repository", &[0x70, 0x04], 1, DurabilityClass::Synced);

pub const PROVIDER_ACCOUNTS: Keyspace<ProviderAccountRecord> =
    Keyspace::new("durable.provider_accounts", &[0x70, 0x05], 1, DurabilityClass::Synced);

pub const PROVIDER_ACCOUNTS_BY_NATURAL_KEY: Keyspace<RecordId> = Keyspace::new(
    "durable.provider_accounts_by_natural_key",
    &[0x70, 0x06],
    1,
    DurabilityClass::Synced,
);

pub const PROVIDER_ACCOUNTS_BY_HOST: Keyspace<RecordId> =
    Keyspace::new("durable.provider_accounts_by_host", &[0x70, 0x07], 1, DurabilityClass::Synced);

pub const PROVIDER_REPOSITORIES: Keyspace<ProviderRepositoryHistoryRecord> =
    Keyspace::new("durable.provider_repositories", &[0x70, 0x08], 1, DurabilityClass::Synced);

pub const PROVIDER_REPOSITORIES_BY_REMOTE_ID: Keyspace<RecordId> = Keyspace::new(
    "durable.provider_repositories_by_remote_id",
    &[0x70, 0x09],
    1,
    DurabilityClass::Synced,
);

pub const PROVIDER_REPOSITORIES_BY_FULL_PATH: Keyspace<RecordId> = Keyspace::new(
    "durable.provider_repositories_by_full_path",
    &[0x70, 0x0A],
    1,
    DurabilityClass::Synced,
);

pub const REPOSITORY_PROVIDER_LINKS: Keyspace<RepositoryProviderLinkRecord> =
    Keyspace::new("durable.repository_provider_links", &[0x70, 0x0B], 1, DurabilityClass::Synced);

pub const REPOSITORY_PROVIDER_LINKS_BY_LOCAL: Keyspace<RecordId> = Keyspace::new(
    "durable.repository_provider_links_by_local",
    &[0x70, 0x0C],
    1,
    DurabilityClass::Synced,
);

pub const REPOSITORY_PROVIDER_LINKS_BY_PROVIDER: Keyspace<RecordId> = Keyspace::new(
    "durable.repository_provider_links_by_provider",
    &[0x70, 0x0D],
    1,
    DurabilityClass::Synced,
);

pub const PROVIDER_ACCOUNT_TEAMS: Keyspace<String> =
    Keyspace::new("durable.provider_account_teams", &[0x70, 0x0E], 1, DurabilityClass::Synced);

pub const PROVIDER_ACCOUNT_TEAM_REFRESHES: Keyspace<i64> = Keyspace::new(
    "durable.provider_account_team_refreshes",
    &[0x70, 0x0F],
    1,
    DurabilityClass::Synced,
);

pub const PULL_REQUESTS: Keyspace<StoredPullRequest> =
    Keyspace::new("durable.pull_requests", &[0x70, 0x10], 1, DurabilityClass::Synced);

pub const PULL_REQUESTS_BY_REMOTE_ID: Keyspace<RecordId> =
    Keyspace::new("durable.pull_requests_by_remote_id", &[0x70, 0x11], 1, DurabilityClass::Synced);

pub const PULL_REQUESTS_BY_REPOSITORY: Keyspace<RecordId> =
    Keyspace::new("durable.pull_requests_by_repository", &[0x70, 0x12], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_REVIEWERS: Keyspace<Vec<PullRequestReviewer>> =
    Keyspace::new("durable.pull_request_reviewers", &[0x70, 0x13], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_CACHE_REVISIONS: Keyspace<i64> = Keyspace::new(
    "durable.pull_request_cache_revisions",
    &[0x70, 0x14],
    1,
    DurabilityClass::Synced,
);

pub const PULL_REQUEST_SYNC_STATES: Keyspace<StoredPullRequestSyncState> =
    Keyspace::new("durable.pull_request_sync_states", &[0x70, 0x15], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_INBOX_ENTRIES: Keyspace<StoredPullRequestInboxEntry> =
    Keyspace::new("durable.pull_request_inbox_entries", &[0x70, 0x16], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_INBOX_STATES: Keyspace<PullRequestInboxState> =
    Keyspace::new("durable.pull_request_inbox_states", &[0x70, 0x17], 1, DurabilityClass::Synced);

pub const REVIEW_ANALYSES: Keyspace<StoredReviewAnalysis> =
    Keyspace::new("durable.review_analyses", &[0x70, 0x18], 1, DurabilityClass::Synced);

pub const REVIEW_ANALYSIS_CHUNKS: Keyspace<StoredReviewAnalysisChunk> =
    Keyspace::new("durable.review_analysis_chunks", &[0x70, 0x19], 1, DurabilityClass::Synced);

pub const REVIEW_ANALYSIS_FILE_INDEX: Keyspace<u32> =
    Keyspace::new("durable.review_analysis_file_index", &[0x70, 0x1a], 1, DurabilityClass::Synced);

pub const REVIEW_ANALYSIS_SECTIONS: Keyspace<StoredReviewAnalysisSection> =
    Keyspace::new("durable.review_analysis_sections", &[0x70, 0x1b], 1, DurabilityClass::Synced);

pub const REVIEW_ANALYSIS_TEAMMATES: Keyspace<String> =
    Keyspace::new("durable.review_analysis_teammates", &[0x70, 0x1c], 1, DurabilityClass::Synced);

pub const REVIEW_ANALYSIS_NODE_EXPANSIONS: Keyspace<StoredReviewNodeExpansion> = Keyspace::new(
    "durable.review_analysis_node_expansions",
    &[0x70, 0x1d],
    1,
    DurabilityClass::Synced,
);

pub const REVIEW_ANALYSIS_SETTINGS: Keyspace<String> =
    Keyspace::new("durable.review_analysis_settings", &[0x70, 0x1e], 1, DurabilityClass::Synced);

pub const REVIEW_COMPARISONS: Keyspace<StoredReviewComparison> =
    Keyspace::new("durable.review_comparisons", &[0x70, 0x1f], 1, DurabilityClass::Synced);

pub const REVIEW_PUBLICATION_STATES: Keyspace<StoredReviewPublicationState> =
    Keyspace::new("durable.review_publication_states", &[0x70, 0x20], 1, DurabilityClass::Synced);

pub const REVIEW_DRAFTS: Keyspace<StoredReviewDraft> =
    Keyspace::new("durable.review_drafts", &[0x70, 0x21], 1, DurabilityClass::Synced);

pub const REVIEW_DRAFTS_BY_PULL_REQUEST: Keyspace<RecordId> = Keyspace::new(
    "durable.review_drafts_by_pull_request",
    &[0x70, 0x22],
    1,
    DurabilityClass::Synced,
);

pub const DRAFT_COMMENTS: Keyspace<StoredDraftComment> =
    Keyspace::new("durable.draft_comments", &[0x70, 0x23], 1, DurabilityClass::Synced);

pub const DRAFT_COMMENT_OWNERS: Keyspace<RecordId> =
    Keyspace::new("durable.draft_comment_owners", &[0x70, 0x24], 1, DurabilityClass::Synced);

pub const SAVED_PR_VIEWS: Keyspace<StoredSavedPrView> =
    Keyspace::new("durable.saved_pr_views", &[0x70, 0x25], 1, DurabilityClass::Synced);

pub const SAVED_PR_VIEW_PRESET_SEEDS: Keyspace<i64> =
    Keyspace::new("durable.saved_pr_view_preset_seeds", &[0x70, 0x26], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_REFRESH_FACTS: Keyspace<PullRequestRefreshFacts> =
    Keyspace::new("durable.pull_request_refresh_facts", &[0x70, 0x27], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_SNAPSHOT_COMMENTS: Keyspace<String> = Keyspace::new(
    "durable.pull_request_snapshot_comments",
    &[0x70, 0x29],
    1,
    DurabilityClass::Synced,
);

pub const PULL_REQUEST_SNAPSHOT_CHECKS: Keyspace<String> = Keyspace::new(
    "durable.pull_request_snapshot_checks",
    &[0x70, 0x2A],
    1,
    DurabilityClass::Synced,
);

pub const PULL_REQUEST_SNAPSHOT_FILES: Keyspace<String> =
    Keyspace::new("durable.pull_request_snapshot_files", &[0x70, 0x2B], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_SNAPSHOT_COMMITS: Keyspace<String> = Keyspace::new(
    "durable.pull_request_snapshot_commits",
    &[0x70, 0x2C],
    1,
    DurabilityClass::Synced,
);

pub const OUTBOX_OPERATIONS: Keyspace<String> =
    Keyspace::new("durable.outbox_operations", &[0x70, 0x2d], 1, DurabilityClass::Synced);

pub const OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY: Keyspace<u64> = Keyspace::new(
    "durable.outbox_sequences_by_idempotency_key",
    &[0x70, 0x2e],
    1,
    DurabilityClass::Synced,
);

pub const TEAM_DOCUMENTS: Keyspace<Vec<u8>> =
    Keyspace::new("durable.team_documents", &[0x70, 0x2f], 1, DurabilityClass::Synced);

pub const BRANCH_REVIEW_ROOTS: Keyspace<String> =
    Keyspace::new("durable.branch_review_roots", &[0x70, 0x30], 1, DurabilityClass::Synced);

pub const PULL_REQUEST_SNAPSHOT_BODY_BYTES: Keyspace<u64> = Keyspace::new(
    "durable.pull_request_snapshot_body_bytes",
    &[0x70, 0x31],
    1,
    DurabilityClass::Synced,
);

pub struct IndexSpec {
    pub source: KeyspacePrefix,
    pub index: KeyspacePrefix,
}

pub const REGISTERED_INDEXES: &[IndexSpec] = &[];

pub fn registered_keyspaces() -> Vec<KeyspaceDescriptor> {
    let keyspaces = vec![
        COMMIT_COUNTER.descriptor(),
        FORMAT_VERSION.descriptor(),
        LEASE_LEDGER.descriptor(),
        HISTORY_SIZE_REPORT.descriptor(),
        DEPENDENCY_INVENTORY.descriptor(),
        CODE_INDEX_MANIFESTS.descriptor(),
        CODE_INDEX_FILES.descriptor(),
        CODE_INDEX_SEGMENTS.descriptor(),
        CODE_INDEX_POSTINGS.descriptor(),
        CODE_INDEX_USES.descriptor(),
        CODE_EMBEDDING_MODELS.descriptor(),
        CODE_EMBEDDINGS.descriptor(),
        EXPLAIN_ANSWERS.descriptor(),
        EXPLAIN_ANSWER_USES.descriptor(),
        EXPLAIN_ANSWER_LAST_USE.descriptor(),
        FIT_SUGGESTIONS.descriptor(),
        REGISTRY_RELEASES.descriptor(),
        AGENT_LOG.descriptor(),
        REPOSITORY_SETTINGS.descriptor(),
        REPOSITORY_COMMAND_OPTIONS.descriptor(),
        DEPENDENCY_POLICIES.descriptor(),
        PROVIDER_PROFILES.descriptor(),
        PROVIDER_PROFILE_GENERATION.descriptor(),
        AGENT_RUN_CHOICES.descriptor(),
        AGENT_RUN_FORK_CONFIRMATIONS.descriptor(),
        AI_HELP_SETTINGS.descriptor(),
        CODE_MEANING_CHOICE.descriptor(),
        CODE_INDEX_SHARING.descriptor(),
        AI_HELP_CONSENT.descriptor(),
        AI_HELP_PAID_USE.descriptor(),
        COMMIT_DRAFTS.descriptor(),
        CONFLICT_CHOICES.descriptor(),
        AUTOMATIC_REVIEW_DEFAULTS.descriptor(),
        AUTOMATIC_REVIEW_REPOSITORIES.descriptor(),
        AUTOMATIC_REVIEWS.descriptor(),
        JIRA_PROGRESS.descriptor(),
        JIRA_QUEUE.descriptor(),
        ISSUE_MARKS.descriptor(),
        SAVED_PR_INBOX_FILTERS.descriptor(),
        PR_INBOX_LAST_USED_FILTER.descriptor(),
        SAVED_PR_INBOX_FILTER_GENERATION.descriptor(),
        REVIEW_MARK_HEADS.descriptor(),
        REVIEW_MARKS.descriptor(),
        PULL_REQUEST_DEFERRALS.descriptor(),
        PULL_REQUEST_DEFER_LAST_MINUTES.descriptor(),
        PULL_REQUEST_ISSUE_LINKS.descriptor(),
        PULL_REQUEST_SNAPSHOT_MANIFESTS.descriptor(),
        PULL_REQUEST_SNAPSHOT_COMMENTS.descriptor(),
        PULL_REQUEST_SNAPSHOT_CHECKS.descriptor(),
        PULL_REQUEST_SNAPSHOT_FILES.descriptor(),
        PULL_REQUEST_SNAPSHOT_COMMITS.descriptor(),
        PULL_REQUEST_SNAPSHOT_BODY_BYTES.descriptor(),
        STACK_RECORDED_RESOLUTIONS.descriptor(),
        PREVIEW_SETTINGS.descriptor(),
        PREVIEW_SESSIONS.descriptor(),
        PREVIEW_MAPPINGS.descriptor(),
        PREVIEW_VM_OWNERSHIP.descriptor(),
        PREVIEW_CAPACITY_GUARD.descriptor(),
        PREVIEW_PLACES.descriptor(),
        PREVIEW_SETUPS.descriptor(),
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
        MULTIPLAN_REVISIONS.descriptor(),
        MULTIPLAN_PR_HEADS.descriptor(),
        MCP_APPROVAL_SCOPE.descriptor(),
        APP_SETTINGS.descriptor(),
        AUTHORIZED_REPOSITORIES.descriptor(),
        REMOTE_DEPLOYMENT_CONSENT.descriptor(),
        CONFIRMED_LFS_ADDRESSES.descriptor(),
        CONFIRMED_LORE_HOSTS.descriptor(),
        AUTOMATIC_FETCH_CHOICES.descriptor(),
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
        TEAM_TRUSTED_DEVICES.descriptor(),
        TEAM_CHANGE_LOG.descriptor(),
        TEAM_PEER_ADDRESSES.descriptor(),
        TEAM_DOCUMENT_BINDINGS.descriptor(),
        TEAM_DOCUMENT_CONTESTS.descriptor(),
        TEAM_SPACES.descriptor(),
        TEAM_SPACE_ENTRIES.descriptor(),
        TEAM_SPACE_DOCUMENTS.descriptor(),
        TEAM_SPACE_LINKS.descriptor(),
        TEAM_REPOSITORY_IDS.descriptor(),
        COMPANION_DEVICES.descriptor(),
        COMPANION_ACTIONS.descriptor(),
        TEAM_DOCUMENT_GENERATIONS.descriptor(),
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
        STACK_PLAN_DRAFTS.descriptor(),
        STACK_LANDINGS.descriptor(),
        STACK_PLAN_TITLES.descriptor(),
        RECENT_REPOSITORIES.descriptor(),
        PINNED_REPOSITORIES.descriptor(),
        TEAM_DOCUMENT_PEERS.descriptor(),
        LOCAL_CHECK_DEFINITIONS.descriptor(),
        LOCAL_CHECK_RUNS.descriptor(),
        CONDITIONAL_REQUEST_VALIDATORS.descriptor(),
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
        AGENT_RUNS.descriptor(),
        AGENT_RUNS_BY_GROUP.descriptor(),
        AGENT_RUNS_BY_SESSION.descriptor(),
        AGENT_RUN_STEPS.descriptor(),
        AGENT_RUN_STEPS_BY_RUN.descriptor(),
        AGENT_RUN_EVENT_CLOCK.descriptor(),
        AGENT_RUN_USAGE.descriptor(),
        AGENT_RUN_DELIVERIES.descriptor(),
        AGENT_RUN_COMMITS.descriptor(),
        AGENT_RUN_PROVENANCE.descriptor(),
        AGENT_RUN_PROCESS_IDENTITY.descriptor(),
        AGENT_RUN_USER_LAYERS.descriptor(),
        AGENT_RUN_UNREAD_OUTPUT.descriptor(),
        AGENT_RUN_INBOX_WAKES.descriptor(),
        AGENT_RUN_INJECTED_CREDENTIALS.descriptor(),
        AGENT_RUN_SPENDING.descriptor(),
        AGENT_TOOL_CALLS.descriptor(),
        AGENT_ARTIFACTS.descriptor(),
        AGENT_ARTIFACTS_BY_RUN.descriptor(),
        AGENT_EGRESS_DENIALS.descriptor(),
        AGENT_EGRESS_DENIAL_OVERFLOW.descriptor(),
        AGENT_EGRESS_ALLOWED.descriptor(),
        AGENT_EGRESS_ALLOWED_OVERFLOW.descriptor(),
        BUS_CLOCK_STATE.descriptor(),
        BUS_RETENTION_CURSOR.descriptor(),
        BUS_PRINCIPALS.descriptor(),
        BUS_PRINCIPALS_BY_RUN.descriptor(),
        BUS_PRINCIPALS_BY_SESSION.descriptor(),
        BUS_MAILBOXES.descriptor(),
        BUS_GRANTS.descriptor(),
        BUS_GRANTS_BY_RECIPIENT.descriptor(),
        BUS_THREADS.descriptor(),
        BUS_MESSAGES.descriptor(),
        BUS_MESSAGES_BY_ID.descriptor(),
        BUS_MESSAGES_BY_IDEMPOTENCY.descriptor(),
        BUS_MESSAGES_BY_THREAD.descriptor(),
        BUS_MESSAGES_BY_SENT_AT.descriptor(),
        BUS_MESSAGES_BY_PARENT.descriptor(),
        BUS_DELIVERIES.descriptor(),
        BUS_DELIVERIES_BY_MESSAGE.descriptor(),
        BUS_DELIVERIES_BY_RECIPIENT_STATE.descriptor(),
        BUS_DELIVERIES_BY_LEASE_EXPIRY.descriptor(),
        MICROVM_SESSIONS.descriptor(),
        MICROVM_SESSIONS_BY_RUN.descriptor(),
        MICROVM_RESIDUE.descriptor(),
        MODEL_ACCOUNT_POOL_STATE.descriptor(),
        MODEL_POOL_BINDINGS.descriptor(),
        MODEL_POOL_BINDINGS_BY_ACCOUNT.descriptor(),
        MODEL_POOL_BINDINGS_BY_RELEASE.descriptor(),
        MODEL_POOL_CAPACITY_SAMPLES.descriptor(),
        POOL_HISTORY_RETENTION.descriptor(),
        DURABLE_ACCOUNT_REGISTRY.descriptor(),
        REPOSITORIES.descriptor(),
        REPOSITORY_BY_GIT_DIR.descriptor(),
        WORKTREES.descriptor(),
        WORKTREES_BY_REPOSITORY.descriptor(),
        PROVIDER_ACCOUNTS.descriptor(),
        PROVIDER_ACCOUNTS_BY_NATURAL_KEY.descriptor(),
        PROVIDER_ACCOUNTS_BY_HOST.descriptor(),
        PROVIDER_REPOSITORIES.descriptor(),
        PROVIDER_REPOSITORIES_BY_REMOTE_ID.descriptor(),
        PROVIDER_REPOSITORIES_BY_FULL_PATH.descriptor(),
        REPOSITORY_PROVIDER_LINKS.descriptor(),
        REPOSITORY_PROVIDER_LINKS_BY_LOCAL.descriptor(),
        REPOSITORY_PROVIDER_LINKS_BY_PROVIDER.descriptor(),
        PROVIDER_ACCOUNT_TEAMS.descriptor(),
        PROVIDER_ACCOUNT_TEAM_REFRESHES.descriptor(),
        PULL_REQUESTS.descriptor(),
        PULL_REQUESTS_BY_REMOTE_ID.descriptor(),
        PULL_REQUESTS_BY_REPOSITORY.descriptor(),
        PULL_REQUEST_REFRESH_FACTS.descriptor(),
        OUTBOX_OPERATIONS.descriptor(),
        OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY.descriptor(),
        TEAM_DOCUMENTS.descriptor(),
        BRANCH_REVIEW_ROOTS.descriptor(),
        PULL_REQUEST_REVIEWERS.descriptor(),
        PULL_REQUEST_CACHE_REVISIONS.descriptor(),
        PULL_REQUEST_SYNC_STATES.descriptor(),
        PULL_REQUEST_INBOX_ENTRIES.descriptor(),
        PULL_REQUEST_INBOX_STATES.descriptor(),
        REVIEW_ANALYSES.descriptor(),
        REVIEW_ANALYSIS_CHUNKS.descriptor(),
        REVIEW_ANALYSIS_FILE_INDEX.descriptor(),
        REVIEW_ANALYSIS_SECTIONS.descriptor(),
        REVIEW_ANALYSIS_TEAMMATES.descriptor(),
        REVIEW_ANALYSIS_NODE_EXPANSIONS.descriptor(),
        REVIEW_ANALYSIS_SETTINGS.descriptor(),
        REVIEW_COMPARISONS.descriptor(),
        REVIEW_PUBLICATION_STATES.descriptor(),
        REVIEW_DRAFTS.descriptor(),
        REVIEW_DRAFTS_BY_PULL_REQUEST.descriptor(),
        DRAFT_COMMENTS.descriptor(),
        DRAFT_COMMENT_OWNERS.descriptor(),
        SAVED_PR_VIEWS.descriptor(),
        SAVED_PR_VIEW_PRESET_SEEDS.descriptor(),
    ];
    [keyspaces, probe_keyspaces()].concat()
}

fn probe_keyspaces() -> Vec<KeyspaceDescriptor> {
    Vec::new()
}

pub(super) const ENGINE_RESERVED: &[KeyspacePrefix] =
    &[COMMIT_COUNTER.prefix(), FORMAT_VERSION.prefix()];

pub const REGISTERED_PREFIXES: &[KeyspacePrefix] = &[
    COMMIT_COUNTER.prefix(),
    FORMAT_VERSION.prefix(),
    LEASE_LEDGER.prefix(),
    HISTORY_SIZE_REPORT.prefix(),
    DEPENDENCY_INVENTORY.prefix(),
    CODE_INDEX_MANIFESTS.prefix(),
    CODE_INDEX_FILES.prefix(),
    CODE_INDEX_SEGMENTS.prefix(),
    CODE_INDEX_POSTINGS.prefix(),
    CODE_INDEX_USES.prefix(),
    CODE_EMBEDDING_MODELS.prefix(),
    CODE_EMBEDDINGS.prefix(),
    EXPLAIN_ANSWERS.prefix(),
    EXPLAIN_ANSWER_USES.prefix(),
    EXPLAIN_ANSWER_LAST_USE.prefix(),
    FIT_SUGGESTIONS.prefix(),
    REGISTRY_RELEASES.prefix(),
    AGENT_LOG.prefix(),
    REPOSITORY_SETTINGS.prefix(),
    REPOSITORY_COMMAND_OPTIONS.prefix(),
    DEPENDENCY_POLICIES.prefix(),
    PROVIDER_PROFILES.prefix(),
    PROVIDER_PROFILE_GENERATION.prefix(),
    AGENT_RUN_CHOICES.prefix(),
    AGENT_RUN_FORK_CONFIRMATIONS.prefix(),
    AI_HELP_SETTINGS.prefix(),
    CODE_MEANING_CHOICE.prefix(),
    CODE_INDEX_SHARING.prefix(),
    AI_HELP_CONSENT.prefix(),
    AI_HELP_PAID_USE.prefix(),
    COMMIT_DRAFTS.prefix(),
    CONFLICT_CHOICES.prefix(),
    AUTOMATIC_REVIEW_DEFAULTS.prefix(),
    AUTOMATIC_REVIEW_REPOSITORIES.prefix(),
    AUTOMATIC_REVIEWS.prefix(),
    JIRA_PROGRESS.prefix(),
    JIRA_QUEUE.prefix(),
    ISSUE_MARKS.prefix(),
    SAVED_PR_INBOX_FILTERS.prefix(),
    PR_INBOX_LAST_USED_FILTER.prefix(),
    SAVED_PR_INBOX_FILTER_GENERATION.prefix(),
    REVIEW_MARK_HEADS.prefix(),
    REVIEW_MARKS.prefix(),
    PULL_REQUEST_DEFERRALS.prefix(),
    PULL_REQUEST_DEFER_LAST_MINUTES.prefix(),
    PULL_REQUEST_ISSUE_LINKS.prefix(),
    PULL_REQUEST_SNAPSHOT_MANIFESTS.prefix(),
    PULL_REQUEST_SNAPSHOT_COMMENTS.prefix(),
    PULL_REQUEST_SNAPSHOT_CHECKS.prefix(),
    PULL_REQUEST_SNAPSHOT_FILES.prefix(),
    PULL_REQUEST_SNAPSHOT_COMMITS.prefix(),
    PULL_REQUEST_SNAPSHOT_BODY_BYTES.prefix(),
    STACK_RECORDED_RESOLUTIONS.prefix(),
    PREVIEW_SETTINGS.prefix(),
    PREVIEW_SESSIONS.prefix(),
    PREVIEW_MAPPINGS.prefix(),
    PREVIEW_VM_OWNERSHIP.prefix(),
    PREVIEW_CAPACITY_GUARD.prefix(),
    PREVIEW_PLACES.prefix(),
    PREVIEW_SETUPS.prefix(),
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
    MULTIPLAN_REVISIONS.prefix(),
    MULTIPLAN_PR_HEADS.prefix(),
    MCP_APPROVAL_SCOPE.prefix(),
    APP_SETTINGS.prefix(),
    AUTHORIZED_REPOSITORIES.prefix(),
    REMOTE_DEPLOYMENT_CONSENT.prefix(),
    CONFIRMED_LFS_ADDRESSES.prefix(),
    CONFIRMED_LORE_HOSTS.prefix(),
    AUTOMATIC_FETCH_CHOICES.prefix(),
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
    TEAM_TRUSTED_DEVICES.prefix(),
    TEAM_CHANGE_LOG.prefix(),
    TEAM_PEER_ADDRESSES.prefix(),
    TEAM_DOCUMENT_BINDINGS.prefix(),
    TEAM_DOCUMENT_CONTESTS.prefix(),
    TEAM_SPACES.prefix(),
    TEAM_SPACE_ENTRIES.prefix(),
    TEAM_SPACE_DOCUMENTS.prefix(),
    TEAM_SPACE_LINKS.prefix(),
    TEAM_REPOSITORY_IDS.prefix(),
    COMPANION_DEVICES.prefix(),
    COMPANION_ACTIONS.prefix(),
    TEAM_DOCUMENT_GENERATIONS.prefix(),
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
    STACK_PLAN_DRAFTS.prefix(),
    STACK_LANDINGS.prefix(),
    STACK_PLAN_TITLES.prefix(),
    RECENT_REPOSITORIES.prefix(),
    PINNED_REPOSITORIES.prefix(),
    TEAM_DOCUMENT_PEERS.prefix(),
    LOCAL_CHECK_DEFINITIONS.prefix(),
    LOCAL_CHECK_RUNS.prefix(),
    CONDITIONAL_REQUEST_VALIDATORS.prefix(),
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
    AGENT_RUNS.prefix(),
    AGENT_RUNS_BY_GROUP.prefix(),
    AGENT_RUNS_BY_SESSION.prefix(),
    AGENT_RUN_STEPS.prefix(),
    AGENT_RUN_STEPS_BY_RUN.prefix(),
    AGENT_RUN_EVENT_CLOCK.prefix(),
    AGENT_RUN_USAGE.prefix(),
    AGENT_RUN_DELIVERIES.prefix(),
    AGENT_RUN_COMMITS.prefix(),
    AGENT_RUN_PROVENANCE.prefix(),
    AGENT_RUN_PROCESS_IDENTITY.prefix(),
    AGENT_RUN_USER_LAYERS.prefix(),
    AGENT_RUN_UNREAD_OUTPUT.prefix(),
    AGENT_RUN_INBOX_WAKES.prefix(),
    AGENT_RUN_INJECTED_CREDENTIALS.prefix(),
    AGENT_RUN_SPENDING.prefix(),
    AGENT_TOOL_CALLS.prefix(),
    AGENT_ARTIFACTS.prefix(),
    AGENT_ARTIFACTS_BY_RUN.prefix(),
    AGENT_EGRESS_DENIALS.prefix(),
    AGENT_EGRESS_DENIAL_OVERFLOW.prefix(),
    AGENT_EGRESS_ALLOWED.prefix(),
    AGENT_EGRESS_ALLOWED_OVERFLOW.prefix(),
    BUS_CLOCK_STATE.prefix(),
    BUS_RETENTION_CURSOR.prefix(),
    BUS_PRINCIPALS.prefix(),
    BUS_PRINCIPALS_BY_RUN.prefix(),
    BUS_PRINCIPALS_BY_SESSION.prefix(),
    BUS_MAILBOXES.prefix(),
    BUS_GRANTS.prefix(),
    BUS_GRANTS_BY_RECIPIENT.prefix(),
    BUS_THREADS.prefix(),
    BUS_MESSAGES.prefix(),
    BUS_MESSAGES_BY_ID.prefix(),
    BUS_MESSAGES_BY_IDEMPOTENCY.prefix(),
    BUS_MESSAGES_BY_THREAD.prefix(),
    BUS_MESSAGES_BY_SENT_AT.prefix(),
    BUS_MESSAGES_BY_PARENT.prefix(),
    BUS_DELIVERIES.prefix(),
    BUS_DELIVERIES_BY_MESSAGE.prefix(),
    BUS_DELIVERIES_BY_RECIPIENT_STATE.prefix(),
    BUS_DELIVERIES_BY_LEASE_EXPIRY.prefix(),
    MICROVM_SESSIONS.prefix(),
    MICROVM_SESSIONS_BY_RUN.prefix(),
    MICROVM_RESIDUE.prefix(),
    MODEL_ACCOUNT_POOL_STATE.prefix(),
    MODEL_POOL_BINDINGS.prefix(),
    MODEL_POOL_BINDINGS_BY_ACCOUNT.prefix(),
    MODEL_POOL_BINDINGS_BY_RELEASE.prefix(),
    MODEL_POOL_CAPACITY_SAMPLES.prefix(),
    POOL_HISTORY_RETENTION.prefix(),
    DURABLE_ACCOUNT_REGISTRY.prefix(),
    REPOSITORIES.prefix(),
    REPOSITORY_BY_GIT_DIR.prefix(),
    WORKTREES.prefix(),
    WORKTREES_BY_REPOSITORY.prefix(),
    PROVIDER_ACCOUNTS.prefix(),
    PROVIDER_ACCOUNTS_BY_NATURAL_KEY.prefix(),
    PROVIDER_ACCOUNTS_BY_HOST.prefix(),
    PROVIDER_REPOSITORIES.prefix(),
    PROVIDER_REPOSITORIES_BY_REMOTE_ID.prefix(),
    PROVIDER_REPOSITORIES_BY_FULL_PATH.prefix(),
    REPOSITORY_PROVIDER_LINKS.prefix(),
    REPOSITORY_PROVIDER_LINKS_BY_LOCAL.prefix(),
    REPOSITORY_PROVIDER_LINKS_BY_PROVIDER.prefix(),
    PROVIDER_ACCOUNT_TEAMS.prefix(),
    PROVIDER_ACCOUNT_TEAM_REFRESHES.prefix(),
    PULL_REQUESTS.prefix(),
    PULL_REQUESTS_BY_REMOTE_ID.prefix(),
    PULL_REQUESTS_BY_REPOSITORY.prefix(),
    PULL_REQUEST_REFRESH_FACTS.prefix(),
    OUTBOX_OPERATIONS.prefix(),
    OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY.prefix(),
    TEAM_DOCUMENTS.prefix(),
    BRANCH_REVIEW_ROOTS.prefix(),
    PULL_REQUEST_REVIEWERS.prefix(),
    PULL_REQUEST_CACHE_REVISIONS.prefix(),
    PULL_REQUEST_SYNC_STATES.prefix(),
    PULL_REQUEST_INBOX_ENTRIES.prefix(),
    PULL_REQUEST_INBOX_STATES.prefix(),
    REVIEW_ANALYSES.prefix(),
    REVIEW_ANALYSIS_CHUNKS.prefix(),
    REVIEW_ANALYSIS_FILE_INDEX.prefix(),
    REVIEW_ANALYSIS_SECTIONS.prefix(),
    REVIEW_ANALYSIS_TEAMMATES.prefix(),
    REVIEW_ANALYSIS_NODE_EXPANSIONS.prefix(),
    REVIEW_ANALYSIS_SETTINGS.prefix(),
    REVIEW_COMPARISONS.prefix(),
    REVIEW_PUBLICATION_STATES.prefix(),
    REVIEW_DRAFTS.prefix(),
    REVIEW_DRAFTS_BY_PULL_REQUEST.prefix(),
    DRAFT_COMMENTS.prefix(),
    DRAFT_COMMENT_OWNERS.prefix(),
    SAVED_PR_VIEWS.prefix(),
    SAVED_PR_VIEW_PRESET_SEEDS.prefix(),
];
