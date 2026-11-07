pub mod advisory;
#[cfg(unix)]
mod agent_environment_cache;
mod agent_stats_cache;
pub mod guest_layer_cache;
#[cfg(unix)]
mod owned_remote_data;
#[cfg(unix)]
pub use agent_environment_cache::{
    AGENT_ENVIRONMENT_CACHE_BUDGET_BYTES, AgentEnvironmentCache, AgentEnvironmentCacheStatus,
    SelectedAgentEnvironmentSnapshot,
};
pub use agent_stats_cache::{get_agent_run_stats_cache, put_agent_run_stats_cache};
#[cfg(unix)]
pub use owned_remote_data::{
    OWNED_REMOTE_DATA_DIRECTORY, OWNED_REMOTE_DATA_LOCK_FILE, OwnedRemoteData,
};
mod commit_index;
#[cfg(feature = "test-support")]
pub use commit_index::corrupt_commit_index_status_for_test;
pub use commit_index::{
    COMMIT_INDEX_AGGREGATE_BUDGET_BYTES, COMMIT_INDEX_MAX_BYTES, COMMIT_INDEX_MAX_CHUNK,
    COMMIT_INDEX_MAX_NAMESPACES, COMMIT_INDEX_MAX_RANGE, COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES,
    CommitIndexTips, CommitIndexUpdate, append_indexed_commits, append_pinned_layout,
    begin_commit_index, begin_commit_index_with_checkpoint, cleanup_commit_index_batch,
    commit_index_identity, commit_index_layout_is_complete,
    commit_index_layout_is_complete_with_reads, evict_pinned_layouts_except_many,
    finish_commit_index, get_commit_index_membership, get_commit_index_order,
    get_commit_index_row_origin, get_commit_index_status, get_commit_index_tips,
    get_commit_layout_inputs, get_commit_position, get_commit_range, get_commit_range_with_pin,
    get_pinned_layout_coverage, get_repository_indexed_commit_nodes, invalidate_commit_index,
    put_commit_index_tips, rebind_commit_index_snapshot, replace_commit_index_order,
};

mod account_registry;
mod authorized_repository;
mod branch_health_cache;
pub use branch_health_cache::{get_branch_health_cache, put_branch_health_cache};
mod bounded_record_codec;
mod cache_compaction;
mod cache_retention;
mod cache_roles;
mod ci_insights;
mod commit_graph;
mod commit_nodes;
mod db;
mod durable;
mod error;
mod graph_insights;
pub use graph_insights::{
    CachedCommitHeat, GRAPH_INSIGHTS_CACHE_BUDGET_BYTES, GraphDateBins, get_commit_heat,
    graph_date_map, graph_date_selection, put_commit_heat,
};
#[cfg(test)]
#[path = "../tests/unit/bounded_record_codec.rs"]
mod bounded_record_codec_tests;
#[cfg(test)]
#[path = "../tests/unit/error.rs"]
mod error_tests;
mod gitlab_review_lock;
mod history_size_cache;
mod job_sequence_ledger;
mod ownership_gaps;
mod pr_flow_insights_cache;
mod provider_profiles;
#[cfg(unix)]
mod sidecar_lock;
pub use pr_flow_insights_cache::{get_pr_flow_insights_cache, put_pr_flow_insights_cache};
mod provider_refresh_lock;
mod pull_request_inbox_lock;
mod recovery;
mod repository_insights;
pub use repository_insights::{
    COUPLING_CACHE_MAX_BYTES, CouplingSnapshotCacheWrite, get_coupling_snapshot,
    put_coupling_snapshot,
};
mod redb_sqlite_migration;
mod repository_activity;
pub use repository_activity::{
    ActivityCachedDay, ActivityCoverage, ActivityDeltaWrites, append_repository_activity,
    append_repository_activity_lines, begin_repository_activity, begin_repository_activity_lines,
    finish_repository_activity, finish_repository_activity_lines, get_repository_activity_commits,
    get_repository_activity_days, get_repository_activity_line_statistics,
    missing_repository_activity, rebind_repository_activity_snapshot,
    replace_repository_activity_prefix, repository_activity_ready,
};
#[cfg(test)]
#[path = "../tests/unit/redb_sqlite_migration.rs"]
mod redb_sqlite_migration_tests;
mod remote_consent;
mod repository_configuration;
mod schema;
mod secure_fs;
mod store_busy;
mod tracker_preview_version;
pub use store_busy::{STORE_BUSY_RETRIES, retry_store_busy, store_busy_backoff};
pub use tracker_preview_version::{
    TrackerCredentialUpdate, TrackerPreviewVersion, begin_tracker_credential_update,
    tracker_preview_version,
};
#[cfg(test)]
#[path = "../tests/unit/secure_fs.rs"]
mod secure_fs_tests;
mod sql;
#[cfg(feature = "test-support")]
pub use sql::OverBudgetJob;
pub use sql::READER_SLOT_POISONED;
pub use sql::agent_egress_host_approvals::{
    agent_egress_hosts_approved, approve_agent_egress_hosts,
};
pub use sql::agent_history::{
    AGENT_ARTIFACTS_PER_RUN_MAX, AGENT_EGRESS_ALLOWED_PER_RUN_MAX,
    AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX, AGENT_RETENTION_BATCH_MAX, AgentArtifactWriteInput,
    AgentEgressAllowedRecordInput, AgentEgressDenialRecordInput,
};
pub use sql::agent_tooling::{
    get_tool_approval_scope, list_server_activations, matching_tool_approvals, put_tool_approval,
    revoke_tool_approval, set_tool_approval_policy_digest, set_tool_approval_scope,
};
pub use sql::conflict_agent_drafts::{
    StoredConflictAgentDraft, get_conflict_agent_draft, latest_conflict_agent_draft,
    record_conflict_agent_run, save_conflict_agent_draft, settle_conflict_agent_draft,
};
pub use sql::local_agent_reviews::{
    get_local_agent_suggestion, list_local_agent_reviews, save_local_agent_review,
    settle_and_carry_local_agent_suggestion, settle_local_agent_suggestion,
};
#[cfg(all(unix, feature = "test-fixtures"))]
pub use sql::with_migration_lock_for_test;
pub use sql::{
    DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT, MAX_POOL_BINDINGS_PER_RUN, MAX_POOL_CAPACITY_SAMPLE_LIMIT,
    ModelPoolBindingLane, PoolTransitionContext,
};
pub use sql::{
    DEFAULT_POOL_HISTORY_RETENTION, MAX_HISTORY_AGE_MS, MAX_POOL_BINDINGS, MAX_TERMINAL_RUNS,
    validate_pool_history_retention,
};
pub use sql::{
    DurablePreviewSession, PREVIEW_LOG_CAPACITY_BYTES, PreviewRecoveryWorkspace,
    StoredPreviewMapping,
};
#[cfg(all(unix, feature = "test-fixtures"))]
pub use sql::{HeldWriterLock, hold_writer_lock_for_test};
pub use sql::{JobKind, MAINTENANCE_JOB_BUDGET, READ_JOB_BUDGET, WRITE_JOB_BUDGET};
pub use sql::{PEER_PRESENCE_LOCK_SUFFIX, WRITER_LOCK_SUFFIX, WRITER_LOCK_WAIT};
#[cfg(feature = "test-fixtures")]
pub fn list_durable_record_keys_for_test(
    connection: &mut diesel::SqliteConnection,
    table: &'static str,
    prefix: Option<&str>,
) -> shared_errors::Result<Vec<String>> {
    let records = match prefix {
        Some(prefix) => sql::durable_records::list_prefix(connection, table, prefix)?,
        None => sql::durable_records::list(connection, table)?,
    };
    Ok(records.into_iter().map(|record| record.record_key).collect())
}
mod view_state;

pub use authorized_repository::{
    AUTHORIZED_REPOSITORY_ENCODING_VERSION, AUTHORIZED_REPOSITORY_LIST_LIMIT,
    AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES, AUTHORIZED_REPOSITORY_MAX_PATH_BYTES,
    AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES, AuthorizedRepositoryGrant, AuthorizedRepositoryLoad,
    DurableGrantee, load_authorized_repositories, record_authorized_repository,
    rekey_authorized_repository, remove_authorized_repository, restore_authorized_repository,
};
pub use cache_compaction::{
    CACHE_COMPACTION_FLOOR_BYTES, CACHE_COMPACTION_LIVE_RATIO_PERCENT, CacheCompaction,
};
pub use cache_roles::{
    CACHE_FILE_LOGICAL_BUDGET_BYTES, CACHE_RETENTION_POLICY, CacheCleanup, CacheCleanupResidue,
    CacheInstance, CacheRole, cache_aggregate_logical_budget_bytes, open_cache_store,
    open_cache_store_report, open_gui_cache_store, open_gui_cache_store_report,
};
pub use ci_insights::{get_ci_check_attempts, merge_ci_check_attempts};
pub use commit_graph::{
    GLOBAL_CACHE_BUDGET_BYTES, REPOSITORY_CACHE_BUDGET_BYTES, get_commit_graph, put_commit_graph,
};
pub use commit_nodes::{
    get_cached_commit_nodes, get_repository_cached_commit_nodes, put_cached_commit_nodes,
};
pub use db::{StoreHandle, open_for_durable_migration, open_in_memory, open_or_create};
pub use durable::{
    DURABLE_RECORD_BUDGET_BYTES, DURABLE_RECORD_ENCODING_VERSION, get_app_settings,
    get_scheduled_advisory_corpus_snapshot, get_workspace_session, put_app_settings,
    put_scheduled_advisory_corpus_snapshot, put_workspace_session, store_identity,
};
pub use gitlab_review_lock::{GitlabReviewLockGuard, acquire_gitlab_review_lock};
pub use history_size_cache::{get_history_size_report, put_history_size_report};
pub use ownership_gaps::{get_ownership_gaps, put_ownership_gaps};
pub use provider_refresh_lock::ProviderRefreshLock;
pub use pull_request_inbox_lock::{PullRequestInboxLock, PullRequestInboxLockGuard};
pub use recovery::{
    CommitGraphRead, get_or_compute_commit_graph, get_or_compute_commit_graph_report,
};
pub use redb_sqlite_migration::{
    FRESH_DURABLE_MIGRATION_ID, LEGACY_DURABLE_MIGRATION_ID, LEGACY_DURABLE_TABLE_COUNT,
    LegacyDurableMigration, has_valid_legacy_durable_completion, initialize_fresh_durable_state,
    migrate_legacy_durable_state,
};
pub use schema::{
    APP_SETTINGS_CURRENT_KEY, APP_SETTINGS_TABLE, AUTHORIZED_REPOSITORY_TABLE,
    CACHE_ENTRY_BYTES_TABLE, CACHE_IDENTITY_TABLE, CACHE_TOTAL_BYTES_TABLE,
    CI_INSIGHTS_CACHE_TABLE, COMMIT_GRAPH_CACHE_TABLE, COMMIT_NODE_CACHE_TABLE,
    HISTORY_SIZE_CACHE_TABLE, META_TABLE, OWNERSHIP_GAPS_CACHE_TABLE, PR_FLOW_INSIGHTS_CACHE_TABLE,
    SCHEMA_VERSION, SCHEMA_VERSION_KEY, STORE_FILE_NAME, WORKSPACE_SESSION_CURRENT_SLOT,
    WORKSPACE_SESSION_TABLE, WORKTREE_VIEW_STATE_TABLE, commit_graph_cache_key,
    durable_table_registry, worktree_view_state_key,
};
pub use sql::{
    LocalTaskLaunchOverride, clear_local_task_launch_override, load_local_task_launch_override,
    put_local_task_launch_override,
};
pub use view_state::{
    WORKTREE_VIEW_STATE_ROW_LIMIT, WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES, WorktreeViewStateLoad,
    WorktreeViewStateRead, get_worktree_view_state, load_worktree_view_states,
    patch_worktree_view_state, put_worktree_view_state,
};

pub use provider_profiles::{
    PROVIDER_PROFILE_BUDGET_BYTES, PROVIDER_PROFILE_ENCODING_VERSION,
    PROVIDER_PROFILE_LEGACY_ENCODING_VERSION, PROVIDER_PROFILE_LIMIT, PROVIDER_PROFILE_MAX_SCOPES,
    ProviderProfileFailure, ProviderProfileLoad, get_provider_profile, list_provider_profiles,
    preflight_provider_profile, put_provider_profile, remove_provider_profile,
    validate_provider_profile,
};
pub use schema::PROVIDER_PROFILES_TABLE;

pub use remote_consent::{
    REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION, REMOTE_DEPLOYMENT_CONSENT_LIMIT,
    REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES, RemoteDeploymentConsentLoad,
    get_remote_deployment_consent, list_remote_deployment_consent, put_remote_deployment_consent,
    record_remote_deployment_consent, remove_remote_deployment_consent,
};
pub use schema::REMOTE_DEPLOYMENT_CONSENT_TABLE;

pub use schema::{REPOSITORY_CONFIGURATION_TABLE, repository_configuration_identity};

pub use schema::ACCOUNT_REGISTRY_TABLE;
pub use sql::AccountRegistryMutation;

pub use job_sequence_ledger::{JobSequenceLedger, MAX_ADMITTED_QUERY_KEYS};
pub use secure_fs::{PRIVATE_DIRECTORY_MODE, PRIVATE_FILE_MODE};
pub use sql::UNAVAILABLE_TEAM_REFRESH_TIMESTAMP;
pub use sql::agent_runs::{
    AGENT_RUN_PAGE_LIMIT, AgentRunProcessIdentity, AgentRunRecord, AgentRunRecordPage,
    AgentRunRepository,
};
pub use sql::agent_tooling::{
    MAX_TOOL_CALLS_PER_RUN, append_tool_call, list_tool_calls, put_model_provenance,
    set_server_activation,
};
pub use sql::cache_provider_repository;
pub use sql::flow_executions::{
    FLOW_EXECUTION_PAGE_SIZE, MAX_EXECUTION_JSON_BYTES, create_flow_execution, get_flow_execution,
    get_flow_execution_for_run, list_flow_executions, list_flow_executions_page,
    list_running_flow_executions, update_flow_execution,
};
pub use sql::flows::{
    create_flow, get_flow, list_flows, record_flow_simulation, save_flow_draft, save_flow_version,
    set_flow_archived,
};
pub use sql::microvm::{MicroVmRecord, MicroVmRepository, NewMicroVmRecord};
pub use sql::multiplan::{
    delete_multiplan, list_multiplans, load_multiplan, multiplan_prs_for_repository,
    pr_content_hash, question_content_hash, refresh_multiplan_content_hashes,
    save_multiplan_at_revision, validate_multiplan_build_window, with_multiplan_merge_guard,
    with_multiplan_revision_guard,
};
pub use sql::network_mount::{
    is_local_linux_filesystem, is_local_macos_filesystem, require_local_linux_filesystem,
    require_local_macos_filesystem,
};
pub use sql::review_marks::{
    MAX_REVIEW_MARK_NODE_ID_BYTES, MAX_REVIEW_MARKS_PER_PR, RETAINED_REVIEW_MARK_HEADS,
    clear_review_mark, list_review_marks, prune_review_marks, set_review_mark,
    set_review_mark_for_current_scope,
};
pub use sql::schema as sql_schema;
pub use sql::{
    APPEND_STACK_OPERATION_STEPS, APPLY_STACK_IMPORT_OPERATION, BEGIN_STACK_OPERATION,
    CHANGE_REQUEST_STACK_STEP_ACTION_VERSION, COMPLETE_STACK_RESTACK, DELETE_STACK_OPERATION,
    IMPORT_STACK_OPERATION, LEGACY_STACK_STEP_ACTION_VERSION, LOAD_STACK_OPERATION_RESTORE_EDGES,
    PRUNE_STACK_OPERATION_RETENTION, REPLACE_STACK_IF_UNCHANGED_OPERATION,
    SET_STACK_OPERATION_STEP_STATE, STACK_EDGE_TABLE, STACK_IMPORT_TABLE,
    STACK_INCOMPLETE_OPERATION_LIST_LIMIT, STACK_LIST_LIMIT, STACK_MAX_BINDINGS, STACK_MAX_EDGES,
    STACK_MAX_NATIVE_CHAIN_OVERRIDES, STACK_MAX_NODES, STACK_MAX_STEPS_PER_OPERATION,
    STACK_NATIVE_CHAIN_OVERRIDE_TABLE, STACK_NODE_TABLE, STACK_OPERATION_RESTORE_EDGE_TABLE,
    STACK_OPERATION_RETENTION_LIMIT, STACK_OPERATION_STEP_TABLE, STACK_OPERATION_TABLE,
    STACK_PROVIDER_BINDING_TABLE, STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX, STACK_TABLE,
    SUBMISSION_STACK_STEP_ACTION_VERSION, StackEdgeRecord, StackImportApplication,
    StackImportRecord, StackImportWrite, StackNativeChainOverrideRecord, StackNodeRecord,
    StackOperationRecord, StackOperationStateRecord, StackOperationStepRecord,
    StackProvenanceRecord, StackProviderBindingDetails, StackRecord, StackRestackCompletion,
    StackWithImport, StoredForeignStackTool, StoredProviderRequestState,
    StoredStackMergeBaseCollapse, StoredStackOperationKind, StoredStackOperationStateTag,
    StoredStackPause, StoredStackPauseReason, StoredStackProvenanceTag,
    StoredStackResolutionDetail, StoredStackResolutionProvenance, StoredStackResolutionTier,
    StoredStackStepAction, StoredStackStepState, StoredStackSyntheticAnchorVerdict,
    TRANSITION_STACK_OPERATION, WRITE_STACK_OPERATION, append_stack_operation_steps,
    apply_stack_import, begin_stack_operation, complete_stack_restack, create_stack, delete_stack,
    find_stack_operation, import_stack, list_incomplete_stack_operations,
    list_recoverable_stack_operations, list_stacks_for_repository, load_stack,
    load_stack_operation_restore_edges, load_stack_with_import, prune_stack_operation_retention,
    record_submission_binding, rename_stack, replace_stack_if_unchanged,
    set_stack_operation_step_state, stack_operation_in_flight, stack_revision,
    transition_stack_operation_state, write_stack, write_stack_at_revision,
};
pub use sql::{
    APPLY_INBOX_PAGE_OPERATION, AnchorState, BEGIN_INBOX_SWEEP_OPERATION,
    BUSY_TIMEOUT_MILLISECONDS, CONDITIONAL_REQUEST_VALIDATOR_TABLE, CONNECTION_CLOSED,
    CREDENTIAL_REFERENCE_MAX_BYTES, CREDENTIAL_REFERENCE_MIN_HANDLE_BYTES,
    CREDENTIAL_REFERENCE_SCHEME, CURRENT_ACCOUNT_IDENTITY, CommitOid, CredentialReference,
    DATABASE_REPLACED, DEFAULT_PRESET_COUNT, DELETE_CONDITIONAL_VALIDATOR_OPERATION,
    DELETE_SAVED_INBOX_FILTER_OPERATION, DELETE_SCOPE_CONDITIONAL_VALIDATORS_OPERATION,
    DIESEL_MIGRATION_TABLE, DRAFT_COMMENT_LIST_LIMIT, DRAFT_COMMENT_TABLE,
    DURABLE_RECORD_LIST_LIMIT, DefaultPresetSeed, DiffSide, DraftCommentRecord,
    FINISH_INBOX_SWEEP_OPERATION, FIRST_INBOX_SWEEP_GENERATION, FlowExecutionDecisionLock,
    FlowExecutionDriverLock, GET_LAST_USED_INBOX_FILTER_OPERATION, GuiBusStore, HeadReconciliation,
    LAST_USED_INBOX_FILTER_SLOT, LIST_INBOX_OPERATION, LOAD_CONDITIONAL_VALIDATORS_OPERATION,
    LOAD_SAVED_INBOX_FILTERS_OPERATION, LOCAL_PULL_REQUEST_PROJECTION_TABLE, LONG_OID_LENGTH,
    LocalDirectoryPath, LocalPullRequestProjectionRecord, MAX_BODY_BYTES,
    MAX_CONFIGURED_REVIEW_TEAMMATES, MAX_DRAFT_COMMENTS_PER_DRAFT,
    MAX_DROPPED_ENTITY_CHANGES_PER_STACK, MAX_LABEL_BYTES, MAX_LOCAL_CHECK_RUNS_PER_HEAD,
    MAX_PATH_BYTES, MAX_PR_INBOX_ACCOUNTS, MAX_PROVIDER_HOST_BYTES, MAX_PULL_REQUEST_LABELS,
    MAX_PULL_REQUEST_PAGE_SIZE, MAX_PULL_REQUEST_REVIEWERS,
    MAX_PULL_REQUEST_SYNC_FAILURE_CODE_BYTES, MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES,
    MAX_SERIALIZED_LABELS_JSON_BYTES, MAX_TEXT_FIELD_BYTES, MIGRATIONS, MIN_LINE_NUMBER,
    PR_INBOX_LAST_USED_FILTER_TABLE, PRESET_ASSIGNED_TO_ME_NAME, PRESET_ASSIGNED_TO_ME_SLOT,
    PRESET_FAILING_CI_NAME, PRESET_FAILING_CI_SLOT, PRESET_FAILING_CI_VALUE, PRESET_ID_PREFIX,
    PRESET_LOGIN_ABSENT, PRESET_REVIEW_REQUESTED_NAME, PRESET_REVIEW_REQUESTED_SLOT,
    PRESET_STACKED_ON_MY_BRANCHES_NAME, PRESET_STACKED_ON_MY_BRANCHES_SLOT,
    PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_PER_HOST_LIMIT, PROVIDER_ACCOUNT_TABLE,
    PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE, PROVIDER_ACCOUNT_TEAM_TABLE,
    PROVIDER_REPOSITORY_LIST_LIMIT, PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_INBOX_ENTRY_TABLE,
    PULL_REQUEST_INBOX_STATE_TABLE, PULL_REQUEST_LIST_LIMIT, PULL_REQUEST_REVIEW_COMPARISON_TABLE,
    PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE, PULL_REQUEST_REVIEWER_LIST_LIMIT,
    PULL_REQUEST_REVIEWER_TABLE, PULL_REQUEST_SYNC_STATE_TABLE, PULL_REQUEST_TABLE,
    PrInboxLastUsedFilterRecord, PresetSeedOutcome, ProviderAccountRecord,
    ProviderAccountRegistration, ProviderAccountTeamRefresh, ProviderHost,
    ProviderRepositoryHistoryRecord, ProviderRepositoryListing, ProviderRepositoryRecord,
    PullRequestCacheCursor, PullRequestCacheRegistration, PullRequestCacheSnapshot,
    PullRequestCacheTarget, PullRequestCacheTargetCursor, PullRequestCacheTargets,
    PullRequestFacts, PullRequestInboxBucket, PullRequestInboxListing, PullRequestInboxObservation,
    PullRequestInboxPageOutcome, PullRequestInboxPollClaim, PullRequestInboxRow,
    PullRequestInboxState, PullRequestInboxStatus, PullRequestInboxSweep,
    PullRequestInboxSweepFinish, PullRequestInboxSweepOutcome, PullRequestObservation,
    PullRequestPage, PullRequestPageOutcome, PullRequestProviderFailure, PullRequestRecord,
    PullRequestReviewDecision, PullRequestReviewer, PullRequestReviewerKind,
    PullRequestReviewerState, PullRequestState, PullRequestSyncFailure, PullRequestSyncScope,
    PullRequestSyncState, PullRequestSyncStatus, RECORD_ID_BYTES, RECORD_ID_LENGTH,
    REJECTED_VALUE_PREFIX_CHARS, REPOSITORY_LIST_LIMIT, REPOSITORY_PROVIDER_LINK_TABLE,
    REPOSITORY_TABLE, REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE,
    REVIEW_ANALYSIS_NODE_EXPANSION_TABLE, REVIEW_ANALYSIS_SETTINGS_TABLE, REVIEW_ANALYSIS_TABLE,
    REVIEW_DRAFT_LIST_LIMIT, REVIEW_DRAFT_TABLE, RecordId, RegisteredPullRequestCache,
    RepoRelativePath, RepositoryProviderLinkOutcome, RepositoryProviderLinkRecord,
    RepositoryRecord, ReviewComparisonCapture, ReviewDraftRecord, ReviewDraftState,
    ReviewDraftVerdict, ReviewPublicationBaseline, ReviewPublicationSelector,
    ReviewSubmissionGuard, ReviewerReplacement, SAVED_PR_INBOX_FILTER_LIST_LIMIT,
    SAVED_PR_INBOX_FILTER_TABLE, SAVED_PR_VIEW_LIST_LIMIT, SAVED_PR_VIEW_PRESET_SEED_TABLE,
    SAVED_PR_VIEW_TABLE, SAVED_VIEW_FILTER_MAX_CLAUSES, SAVED_VIEW_FILTER_MAX_DEPTH,
    SAVED_VIEW_FILTER_MAX_TEXT_BYTES, SET_LAST_USED_INBOX_FILTER_OPERATION, SHM_SIDECAR_SUFFIX,
    SHORT_OID_LENGTH, SQL_DATABASE_FILE_NAME, SQL_DATABASE_SUBJECT, SQL_RECORD_SUBJECT,
    SQL_TABLE_NAMES, SQL_WORKER_QUEUE_CAPACITY, SQL_WRITER_BATCH_BYTE_LIMIT,
    SQL_WRITER_BATCH_JOB_LIMIT, SQLITE_INTERNAL_TABLE_PATTERN, SavedPrInboxFilterLoad,
    SavedPrInboxFilterRecord, SavedPrViewDefect, SavedPrViewFailure, SavedPrViewLoad,
    SavedPrViewMatchCount, SavedPrViewMatches, SavedPrViewRecord, SavedPrViewRepository,
    SavedViewFilter, SqlStore, StoredDeployment, StoredDraftComment, StoredProviderKind,
    UNDECODABLE_FILTER_MESSAGE, UNSUPPORTED_ASSIGNEE, UNSUPPORTED_CI_STATUS,
    UNSUPPORTED_HAS_CONFLICT, UNSUPPORTED_IS_STACKED, UNSUPPORTED_PREDICATE_MESSAGE,
    UPSERT_CONDITIONAL_VALIDATOR_OPERATION, UPSERT_SAVED_INBOX_FILTER_OPERATION,
    UnsupportedPredicate, WAL_AUTOCHECKPOINT_PAGES, WAL_SIDECAR_SUFFIX, WORKTREE_LIST_LIMIT,
    WORKTREE_TABLE, WorktreePresence, WorktreeRecord, advance_pull_request_head,
    append_draft_comment, apply_pull_request_inbox_page, begin_pull_request_full_refresh,
    begin_pull_request_inbox_sweep, begin_pull_request_refresh, begin_review_analysis_publication,
    begin_review_draft_submission, complete_review_analysis_publication,
    confirm_review_draft_submission, contain_job_panic, count_draft_comments,
    count_pull_requests_matching_filter_for_accounts, current_review_analysis_scope,
    default_presets, delete_conditional_validator, delete_conditional_validators_for_scope,
    delete_draft_comment, delete_local_pull_request_projection,
    delete_local_pull_request_projection_if_unchanged, delete_saved_pr_inbox_filter,
    delete_saved_pr_view, discard_review_draft, fail_pull_request_refresh,
    find_linked_repositories_by_accounts_and_full_path, find_provider_account,
    find_provider_account_by_natural_key, find_provider_account_team_refresh,
    find_provider_accounts_by_host, find_provider_repositories_by_accounts_and_full_path,
    find_provider_repository, find_provider_repository_by_full_path,
    find_provider_repository_by_remote_id, find_provider_repository_history, find_pull_request,
    find_pull_request_by_provider_repository_and_number, find_pull_request_sync_state,
    find_repository, find_repository_by_canonical_git_dir,
    find_repository_provider_link_by_local_repository,
    find_repository_provider_link_by_provider_repository, find_review_draft,
    find_review_draft_submission_started_at, find_saved_pr_view, find_saved_pr_view_for_account,
    find_worktree, finish_pull_request_inbox_sweep, get_local_pull_request_projection,
    get_pr_inbox_last_used_filter, get_review_analysis_file, get_review_analysis_manifest,
    get_review_analysis_order_rule_digest, get_review_analysis_page, has_review_analysis,
    ingest_pull_request_page, insert_review_pull_request_if_missing, latest_local_check_run,
    latest_local_check_verdict, list_configured_review_teammates, list_draft_comments,
    list_local_check_definitions, list_local_pull_request_projections, list_provider_accounts,
    list_provider_repositories, list_pull_request_cache_targets, list_pull_request_inbox,
    list_pull_request_reviewers, list_pull_requests, list_pull_requests_matching_filter,
    list_pull_requests_matching_filter_for_accounts, list_pull_requests_matching_saved_view,
    list_repositories, list_review_drafts_by_state, list_review_drafts_for_pull_request,
    list_worktrees, load_conditional_validators, load_review_node_expansions,
    load_saved_pr_inbox_filters, load_saved_pr_views, load_saved_pr_views_for_account,
    load_saved_pr_views_owned_by_account, next_conflict_retry_after, open_app_sql_store,
    open_cli_bus_sql_store, open_migrated, open_peer_sql_store, parse_persisted_filter,
    persist_repository_provider_link, preset_id, publish_review_analysis,
    publish_review_analysis_stack, put_local_check_definition, read_pull_request_cache,
    read_pull_request_cache_filtered, rebind_pull_request_cache_account, record_local_check_run,
    register_provider_account, register_pull_request_cache, relink_repository_provider_link,
    relink_repository_provider_link_if_current, relocate_draft_comment,
    relocate_draft_comment_if_current, remove_local_check_definition,
    remove_repository_provider_link, rename_provider_repository, reopen_unconfirmed_review_draft,
    reorder_saved_pr_views, replace_configured_review_teammates, replace_current_review_comparison,
    replace_provider_account_teams, replace_provider_account_teams_if_newer, review_density,
    save_review_analysis, save_review_draft, seed_default_presets, seed_default_presets_once,
    set_pr_inbox_last_used_filter, set_review_density, set_review_node_expanded,
    set_review_nodes_expanded, sidecar_path, snapshot_review_publication, sql_database_path,
    supersede_provider_repository_path, transition_review_draft_state, try_open_cli_bus_sql_store,
    try_open_peer_sql_store, unsupported_predicate, unsupported_predicate_error,
    upsert_conditional_validator, upsert_local_pull_request_projection,
    upsert_local_pull_request_projection_if_unchanged, upsert_provider_account,
    upsert_pull_request, upsert_saved_pr_inbox_filter, upsert_saved_pr_view,
    upsert_saved_pr_view_for_account, upsert_worktree, validate_body_field,
    validate_local_check_definition, validate_supported, validate_text_field,
};
pub use sql::{
    BUS_CROSS_PROCESS_POLL_INTERVAL, BUS_DELIVERY_MAX_ATTEMPTS, BUS_MESSAGE_MAX_BODY_BYTES,
    BUS_RETENTION_BATCH_SIZE, BusClock, StoredBusAck, StoredBusClaim, StoredBusConversationReceipt,
    StoredBusConversationRow, StoredBusDelivery, StoredBusExisting, StoredBusMailbox,
    StoredBusMailboxRevision, StoredBusPageRow, StoredBusReceiptState, StoredBusRecipient,
    StoredBusRecipientContext, StoredBusRefusalKind, StoredBusRefusalReceipt,
    StoredBusRetentionOutcome, StoredBusRunPrincipal, StoredBusSend, StoredBusSendContext,
    StoredBusSendDecision, StoredBusSendOutcome, StoredBusSendRequest, SystemBusClock,
};
pub use sql::{
    RECENT_REPOSITORY_LIMIT, RECENT_REPOSITORY_PATH_MAX_BYTES, list_recent_repositories,
    load_recent_repositories, replace_recent_repositories,
};
#[cfg(feature = "test-fixtures")]
pub use sql::{
    backfill_review_analysis_file_index, backfill_review_analysis_sections,
    take_review_analysis_page_decode_count,
};
pub use sql::{
    get_repository_command_options, get_repository_settings, put_repository_command_options,
    put_repository_settings,
};
#[cfg(feature = "test-fixtures")]
pub use sql::{upsert_provider_repository, upsert_repository};

mod issue_tracker;
pub use issue_tracker::{
    TRACKER_BINDING_LIMIT, TRACKER_CONNECTION_LIMIT, TRACKER_ENCODING_VERSION,
    TRACKER_RECORD_BUDGET_BYTES, get_repository_tracker_bindings, get_tracker_connection,
    list_tracker_connections, put_repository_tracker_binding, put_tracker_connection,
    remove_repository_tracker_binding, remove_tracker_connection, validate_tracker_connection,
};
pub use schema::{TRACKER_BINDINGS_TABLE, TRACKER_CONNECTIONS_TABLE};
