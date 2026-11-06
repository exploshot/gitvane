pub const SQL_RECORD_SUBJECT: &str = "sql_record";
pub const SQL_DATABASE_SUBJECT: &str = "sql_database";
pub const AGENT_RUNS_TABLE: &str = "agent_runs";
pub const AGENT_RUN_PROCESS_IDENTITY_TABLE: &str = "agent_run_process_identity";
pub const AGENT_RUN_USAGE_TABLE: &str = "agent_run_usage";
pub const AGENT_ARTIFACTS_TABLE: &str = "agent_artifacts";
pub const AGENT_EGRESS_DENIALS_TABLE: &str = "agent_egress_denials";
pub const AGENT_EGRESS_DENIAL_OVERFLOW_TABLE: &str = "agent_egress_denial_overflow";
pub const AGENT_EGRESS_ALLOWED_TABLE: &str = "agent_egress_allowed";
pub const AGENT_EGRESS_ALLOWED_OVERFLOW_TABLE: &str = "agent_egress_allowed_overflow";
pub const AGENT_EGRESS_HOST_APPROVALS_TABLE: &str = "agent_egress_host_approvals";
pub const AGENT_RUN_STEPS_TABLE: &str = "agent_run_steps";
pub const AGENT_RUN_PROVENANCE_TABLE: &str = "agent_run_provenance";
pub const AGENT_TOOL_CALLS_TABLE: &str = "agent_tool_calls";
pub const MCP_SERVER_ACTIVATIONS_TABLE: &str = "mcp_server_activations";
pub const MCP_APPROVAL_SCOPE_TABLE: &str = "mcp_approval_scope";
pub const MCP_APPROVAL_POLICY_DIGESTS_TABLE: &str = "mcp_approval_policy_digests";
pub const MCP_APPROVAL_BOUNDARIES_TABLE: &str = "mcp_approval_boundaries";
pub const MCP_TOOL_APPROVALS_TABLE: &str = "mcp_tool_approvals";
pub const AGENT_RUN_UNREAD_OUTPUT_TABLE: &str = "agent_run_unread_output";
pub const AGENT_RUN_INBOX_WAKES_TABLE: &str = "agent_run_inbox_wakes";
pub const BUS_PRINCIPALS_TABLE: &str = "bus_principals";
pub const BUS_MAILBOXES_TABLE: &str = "bus_mailboxes";
pub const BUS_GRANTS_TABLE: &str = "bus_grants";
pub const BUS_THREADS_TABLE: &str = "bus_threads";
pub const BUS_MESSAGES_TABLE: &str = "bus_messages";
pub const BUS_DELIVERIES_TABLE: &str = "bus_deliveries";
pub const BUS_CLOCK_STATE_TABLE: &str = "bus_clock_state";
pub const BUS_RETENTION_CURSOR_TABLE: &str = "bus_retention_cursor";
pub const MICROVM_SESSIONS_TABLE: &str = "microvm_sessions";
pub const AGENT_RUN_USER_LAYERS_TABLE: &str = "agent_run_user_layers";
pub const MICROVM_RESIDUE_TABLE: &str = "microvm_residue";
pub const REPOSITORY_TABLE: &str = "repository";
pub const REPOSITORY_SETTINGS_TABLE: &str = "repository_settings";
pub const REPOSITORY_COMMAND_OPTIONS_TABLE: &str = "repository_command_options";
pub const RECENT_REPOSITORY_TABLE: &str = "recent_repository";
pub const RECENT_REPOSITORY_IMPORT_TABLE: &str = "recent_repository_import";
pub const WORKTREE_TABLE: &str = "worktree";
pub const PROVIDER_ACCOUNT_TABLE: &str = "provider_account";
pub const PROVIDER_REPOSITORY_TABLE: &str = "provider_repository";
pub const REPOSITORY_PROVIDER_LINK_TABLE: &str = "repository_provider_link";
pub const PULL_REQUEST_TABLE: &str = "pull_request";
pub const PULL_REQUEST_CACHE_REVISION_TABLE: &str = "pull_request_cache_revision";
pub const PULL_REQUEST_REVIEW_COMPARISON_TABLE: &str = "pull_request_review_comparison";
pub const PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE: &str =
    "pull_request_review_publication_state";
pub const PULL_REQUEST_REVIEWER_TABLE: &str = "pull_request_reviewer";
pub const PULL_REQUEST_SYNC_STATE_TABLE: &str = "pull_request_sync_state";
pub const REVIEW_DRAFT_TABLE: &str = "review_draft";
pub const LOCAL_PULL_REQUEST_PROJECTION_TABLE: &str = "local_pull_request_projection";
pub const LOCAL_CHECK_DEFINITIONS_TABLE: &str = "local_check_definitions";
pub const LOCAL_CHECK_RUNS_TABLE: &str = "local_check_runs";
pub const LOCAL_AGENT_REVIEW_REPORTS_TABLE: &str = "local_agent_review_reports";
pub const LOCAL_AGENT_REVIEW_SUGGESTIONS_TABLE: &str = "local_agent_review_suggestions";
pub const CONFLICT_AGENT_DRAFTS_TABLE: &str = "conflict_agent_drafts";
pub const REVIEW_ANALYSIS_TABLE: &str = "review_analysis";
pub const REVIEW_ANALYSIS_CHUNK_TABLE: &str = "review_analysis_chunk";
pub const REVIEW_ANALYSIS_FILE_INDEX_TABLE: &str = "review_analysis_file_index";
pub const REVIEW_ANALYSIS_SECTIONS_TABLE: &str = "review_analysis_sections";
pub const REVIEW_MARK_TABLE: &str = "review_mark";
pub const REVIEW_MARK_HEAD_TABLE: &str = "review_mark_head";
pub const REVIEW_ANALYSIS_NODE_EXPANSION_TABLE: &str = "review_analysis_node_expansion";
pub const REVIEW_ANALYSIS_SETTINGS_TABLE: &str = "review_analysis_settings";
pub const REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE: &str = "review_analysis_configured_teammate";
pub const DRAFT_COMMENT_TABLE: &str = "draft_comment";
pub const SAVED_PR_VIEW_TABLE: &str = "saved_pr_view";
pub const SAVED_PR_VIEW_PRESET_SEED_TABLE: &str = "saved_pr_view_preset_seed";
pub const PULL_REQUEST_INBOX_ENTRY_TABLE: &str = "pull_request_inbox_entry";
pub const PULL_REQUEST_INBOX_STATE_TABLE: &str = "pull_request_inbox_state";
pub const SAVED_PR_INBOX_FILTER_TABLE: &str = "saved_pr_inbox_filter";
pub const PR_INBOX_LAST_USED_FILTER_TABLE: &str = "pr_inbox_last_used_filter";
pub const CONDITIONAL_REQUEST_VALIDATOR_TABLE: &str = "conditional_request_validator";
pub const PROVIDER_ACCOUNT_TEAM_TABLE: &str = "provider_account_team";
pub const PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE: &str = "provider_account_team_refresh";
pub const STACK_TABLE: &str = "stack";
pub const STACK_REVISION_TABLE: &str = "stack_revision";
pub const STACK_NODE_TABLE: &str = "stack_node";
pub const STACK_EDGE_TABLE: &str = "stack_edge";
pub const STACK_FROZEN_BRANCH_TABLE: &str = "stack_frozen_branch";
pub const STACK_PROVIDER_BINDING_TABLE: &str = "stack_provider_binding";
pub const STACK_IMPORT_TABLE: &str = "stack_import";
pub const STACK_OPERATION_TABLE: &str = "stack_operation";
pub const STACK_OPERATION_STEP_TABLE: &str = "stack_operation_step";
pub const STACK_OPERATION_RESTORE_EDGE_TABLE: &str = "stack_operation_restore_edge";
pub const STACK_RECORDED_RESOLUTION_TABLE: &str = "stack_recorded_resolution";
pub const DROPPED_ENTITY_CHANGE_TABLE: &str = "dropped_entity_change";
pub const STACK_NATIVE_CHAIN_OVERRIDE_TABLE: &str = "stack_native_chain_override";
pub const DURABLE_APP_SETTINGS_TABLE: &str = "durable_app_settings";
pub const LOCAL_TASK_LAUNCH_PROFILE_TABLE: &str = "local_task_launch_profile";
pub const DURABLE_WORKSPACE_SESSION_TABLE: &str = "durable_workspace_session";
pub const DURABLE_WORKTREE_VIEW_STATE_TABLE: &str = "durable_worktree_view_state";
pub const DURABLE_PROVIDER_PROFILES_TABLE: &str = "durable_provider_profiles";
pub const DURABLE_AUTHORIZED_REPOSITORIES_TABLE: &str = "durable_authorized_repositories";
pub const DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE: &str = "durable_remote_deployment_consent";
pub const DURABLE_REPOSITORY_CONFIGURATION_TABLE: &str = "durable_repository_configuration";
pub const REPOSITORY_CONFIGURATION_LEGACY_KEYS_TABLE: &str = "repository_configuration_legacy_keys";
pub const DURABLE_ACCOUNT_REGISTRY_TABLE: &str = "durable_account_registry";
pub const DURABLE_TRACKER_CONNECTIONS_TABLE: &str = "durable_tracker_connections";
pub const DURABLE_TRACKER_BINDINGS_TABLE: &str = "durable_tracker_bindings";
pub const DURABLE_IMPORT_COMPLETION_TABLE: &str = "durable_import_completion";
pub const ADVISORY_CORPUS_POINTER_TABLE: &str = "advisory_corpus_pointer";
pub const DEPENDENCY_ANALYSIS_PROVENANCE_TABLE: &str = "dependency_analysis_provenance";
pub const MODEL_ACCOUNT_POOL_TABLE: &str = "model_account_pool_state";
pub const MODEL_POOL_BINDINGS_TABLE: &str = "model_pool_bindings";
pub const MODEL_POOL_CAPACITY_SAMPLES_TABLE: &str = "model_pool_capacity_samples";
pub const POOL_HISTORY_RETENTION_SETTINGS_TABLE: &str = "pool_history_retention_settings";
pub const FLOW_DEFINITIONS_TABLE: &str = "flow_definitions";
pub const FLOW_VERSIONS_TABLE: &str = "flow_versions";
pub const FLOW_SIMULATIONS_TABLE: &str = "flow_simulations";
pub const FLOW_EXECUTIONS_TABLE: &str = "flow_executions";
pub const FLOW_EXECUTION_AGENT_RUNS_TABLE: &str = "flow_execution_agent_runs";
pub const PREVIEW_SETTINGS_TABLE: &str = "preview_settings";
pub const PREVIEW_SESSIONS_TABLE: &str = "preview_sessions";
pub const PREVIEW_MAPPING_TABLE: &str = "preview_mapping";
pub const PREVIEW_VM_OWNERSHIP_TABLE: &str = "preview_vm_ownership";
pub const PROGRAMME_TABLE: &str = "programme";
pub const PROGRAMME_GROUP_TABLE: &str = "programme_group";
pub const PROGRAMME_PR_TABLE: &str = "programme_pr";
pub const PROGRAMME_DEPENDENCY_TABLE: &str = "programme_dependency";
pub const PROGRAMME_QUESTION_TABLE: &str = "programme_question";
pub const PROGRAMME_DECISION_TABLE: &str = "programme_decision";
pub const PROGRAMME_APPROVAL_TABLE: &str = "programme_approval";
pub const PROGRAMME_READ_MARK_TABLE: &str = "programme_read_mark";
pub const PROGRAMME_BUILD_WINDOW_TABLE: &str = "programme_build_window";

pub const SQL_TABLE_NAMES: [&str; 121] = [
    PROGRAMME_TABLE,
    PROGRAMME_GROUP_TABLE,
    PROGRAMME_PR_TABLE,
    PROGRAMME_DEPENDENCY_TABLE,
    PROGRAMME_QUESTION_TABLE,
    PROGRAMME_DECISION_TABLE,
    PROGRAMME_APPROVAL_TABLE,
    PROGRAMME_READ_MARK_TABLE,
    PROGRAMME_BUILD_WINDOW_TABLE,
    FLOW_EXECUTIONS_TABLE,
    FLOW_EXECUTION_AGENT_RUNS_TABLE,
    PREVIEW_SETTINGS_TABLE,
    PREVIEW_SESSIONS_TABLE,
    PREVIEW_MAPPING_TABLE,
    PREVIEW_VM_OWNERSHIP_TABLE,
    MCP_APPROVAL_SCOPE_TABLE,
    MCP_APPROVAL_POLICY_DIGESTS_TABLE,
    MCP_APPROVAL_BOUNDARIES_TABLE,
    MCP_TOOL_APPROVALS_TABLE,
    AGENT_RUNS_TABLE,
    AGENT_RUN_USER_LAYERS_TABLE,
    AGENT_RUN_PROCESS_IDENTITY_TABLE,
    AGENT_RUN_USAGE_TABLE,
    AGENT_ARTIFACTS_TABLE,
    AGENT_EGRESS_DENIALS_TABLE,
    AGENT_EGRESS_DENIAL_OVERFLOW_TABLE,
    AGENT_EGRESS_ALLOWED_TABLE,
    AGENT_EGRESS_ALLOWED_OVERFLOW_TABLE,
    AGENT_EGRESS_HOST_APPROVALS_TABLE,
    MODEL_ACCOUNT_POOL_TABLE,
    MODEL_POOL_BINDINGS_TABLE,
    MODEL_POOL_CAPACITY_SAMPLES_TABLE,
    POOL_HISTORY_RETENTION_SETTINGS_TABLE,
    FLOW_DEFINITIONS_TABLE,
    FLOW_VERSIONS_TABLE,
    FLOW_SIMULATIONS_TABLE,
    AGENT_RUN_STEPS_TABLE,
    AGENT_RUN_PROVENANCE_TABLE,
    AGENT_TOOL_CALLS_TABLE,
    MCP_SERVER_ACTIVATIONS_TABLE,
    AGENT_RUN_UNREAD_OUTPUT_TABLE,
    AGENT_RUN_INBOX_WAKES_TABLE,
    BUS_PRINCIPALS_TABLE,
    BUS_MAILBOXES_TABLE,
    BUS_GRANTS_TABLE,
    BUS_THREADS_TABLE,
    BUS_MESSAGES_TABLE,
    BUS_DELIVERIES_TABLE,
    BUS_CLOCK_STATE_TABLE,
    BUS_RETENTION_CURSOR_TABLE,
    MICROVM_SESSIONS_TABLE,
    MICROVM_RESIDUE_TABLE,
    RECENT_REPOSITORY_TABLE,
    RECENT_REPOSITORY_IMPORT_TABLE,
    DROPPED_ENTITY_CHANGE_TABLE,
    DURABLE_APP_SETTINGS_TABLE,
    LOCAL_TASK_LAUNCH_PROFILE_TABLE,
    DURABLE_WORKSPACE_SESSION_TABLE,
    DURABLE_WORKTREE_VIEW_STATE_TABLE,
    DURABLE_PROVIDER_PROFILES_TABLE,
    DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
    DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
    DURABLE_REPOSITORY_CONFIGURATION_TABLE,
    REPOSITORY_CONFIGURATION_LEGACY_KEYS_TABLE,
    DURABLE_ACCOUNT_REGISTRY_TABLE,
    DURABLE_TRACKER_CONNECTIONS_TABLE,
    DURABLE_TRACKER_BINDINGS_TABLE,
    DURABLE_IMPORT_COMPLETION_TABLE,
    REPOSITORY_TABLE,
    REPOSITORY_SETTINGS_TABLE,
    REPOSITORY_COMMAND_OPTIONS_TABLE,
    WORKTREE_TABLE,
    PROVIDER_ACCOUNT_TABLE,
    PROVIDER_REPOSITORY_TABLE,
    REPOSITORY_PROVIDER_LINK_TABLE,
    PULL_REQUEST_TABLE,
    PULL_REQUEST_CACHE_REVISION_TABLE,
    PULL_REQUEST_REVIEW_COMPARISON_TABLE,
    PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE,
    PULL_REQUEST_REVIEWER_TABLE,
    PULL_REQUEST_SYNC_STATE_TABLE,
    REVIEW_DRAFT_TABLE,
    LOCAL_PULL_REQUEST_PROJECTION_TABLE,
    LOCAL_CHECK_DEFINITIONS_TABLE,
    LOCAL_CHECK_RUNS_TABLE,
    LOCAL_AGENT_REVIEW_REPORTS_TABLE,
    LOCAL_AGENT_REVIEW_SUGGESTIONS_TABLE,
    CONFLICT_AGENT_DRAFTS_TABLE,
    REVIEW_ANALYSIS_TABLE,
    REVIEW_ANALYSIS_CHUNK_TABLE,
    REVIEW_ANALYSIS_FILE_INDEX_TABLE,
    REVIEW_ANALYSIS_SECTIONS_TABLE,
    REVIEW_MARK_TABLE,
    REVIEW_MARK_HEAD_TABLE,
    REVIEW_ANALYSIS_NODE_EXPANSION_TABLE,
    REVIEW_ANALYSIS_SETTINGS_TABLE,
    REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE,
    DRAFT_COMMENT_TABLE,
    SAVED_PR_VIEW_TABLE,
    SAVED_PR_VIEW_PRESET_SEED_TABLE,
    PULL_REQUEST_INBOX_ENTRY_TABLE,
    PULL_REQUEST_INBOX_STATE_TABLE,
    SAVED_PR_INBOX_FILTER_TABLE,
    PR_INBOX_LAST_USED_FILTER_TABLE,
    CONDITIONAL_REQUEST_VALIDATOR_TABLE,
    PROVIDER_ACCOUNT_TEAM_TABLE,
    PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE,
    STACK_TABLE,
    STACK_REVISION_TABLE,
    STACK_NODE_TABLE,
    STACK_EDGE_TABLE,
    STACK_FROZEN_BRANCH_TABLE,
    STACK_PROVIDER_BINDING_TABLE,
    STACK_IMPORT_TABLE,
    STACK_OPERATION_TABLE,
    STACK_OPERATION_STEP_TABLE,
    STACK_OPERATION_RESTORE_EDGE_TABLE,
    STACK_RECORDED_RESOLUTION_TABLE,
    STACK_NATIVE_CHAIN_OVERRIDE_TABLE,
    ADVISORY_CORPUS_POINTER_TABLE,
    DEPENDENCY_ANALYSIS_PROVENANCE_TABLE,
];
