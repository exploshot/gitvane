pub mod agent_egress_host_approvals;
pub mod agent_history;
mod agent_run_usage;
pub mod agent_runs;
pub mod agent_tooling;
mod backup;
mod bus;
pub mod conditional_validators;
pub mod conflict_agent_drafts;
pub(crate) mod connection;
pub(crate) mod database_identity;
mod db_models;
mod dropped_entity_change;
pub(crate) mod durable_records;
pub(crate) mod error;
mod filter;
pub mod flow_executions;
pub mod flows;
mod job_budget;
mod lane_queue;
mod limits;
pub mod local_agent_reviews;
mod local_checks;
mod local_task_launch_profile;
pub mod microvm;
mod migrate;
mod model_account_pool;
mod model_pool_history;
#[cfg(test)]
#[path = "../../tests/unit/model_pool_history.rs"]
mod model_pool_history_tests;
pub mod multiplan;
mod multiplan_flow_executions;
pub mod network_mount;
mod open;
mod pool_history_retention;
mod presets;
mod profile_changes;
pub mod provider_account_teams;
pub mod pull_request_cache;
pub mod pull_request_inbox;
mod pull_request_inbox_poll;
pub use pull_request_inbox_poll::PullRequestInboxPollClaim;
mod preview;
pub use preview::{
    DurablePreviewSession, PREVIEW_LOG_CAPACITY_BYTES, PreviewRecoveryWorkspace,
    StoredPreviewMapping,
};
pub mod pull_request_inbox_filters;
pub mod pull_request_sync;
mod recent_repositories;
mod records;
mod repositories;
mod repository_command_options;
mod repository_settings;
pub mod review_marks;
pub mod schema;
mod sqlite_catalog;
pub mod stack;
pub mod stack_operation;
mod stack_records;
mod stack_resolution;
mod store;
pub(crate) mod tables;
mod types;
mod worker;
pub(crate) mod writer_lock;

#[cfg(test)]
#[path = "../../tests/unit/sql_error.rs"]
mod sql_error_tests;

pub use bus::{
    BUS_DELIVERY_MAX_ATTEMPTS, BUS_MESSAGE_MAX_BODY_BYTES, BUS_RETENTION_BATCH_SIZE, BusClock,
    StoredBusAck, StoredBusClaim, StoredBusConversationReceipt, StoredBusConversationRow,
    StoredBusDelivery, StoredBusExisting, StoredBusMailbox, StoredBusMailboxRevision,
    StoredBusPageRow, StoredBusReceiptState, StoredBusRecipient, StoredBusRecipientContext,
    StoredBusRefusalKind, StoredBusRefusalReceipt, StoredBusRetentionOutcome,
    StoredBusRunPrincipal, StoredBusSend, StoredBusSendContext, StoredBusSendDecision,
    StoredBusSendOutcome, StoredBusSendRequest, SystemBusClock,
};
pub use conditional_validators::{
    DELETE_CONDITIONAL_VALIDATOR_OPERATION, DELETE_SCOPE_CONDITIONAL_VALIDATORS_OPERATION,
    LOAD_CONDITIONAL_VALIDATORS_OPERATION, UPSERT_CONDITIONAL_VALIDATOR_OPERATION,
    delete_conditional_validator, delete_conditional_validators_for_scope,
    load_conditional_validators, upsert_conditional_validator,
};
pub use connection::{BUSY_TIMEOUT_MILLISECONDS, WAL_AUTOCHECKPOINT_PAGES};
pub use database_identity::DATABASE_REPLACED;
pub use error::REJECTED_VALUE_PREFIX_CHARS;
pub use filter::{
    SAVED_VIEW_FILTER_MAX_CLAUSES, SAVED_VIEW_FILTER_MAX_DEPTH, SAVED_VIEW_FILTER_MAX_TEXT_BYTES,
    SavedPrViewDefect, SavedPrViewFailure, SavedPrViewLoad, SavedPrViewRecord, SavedViewFilter,
    UNDECODABLE_FILTER_MESSAGE, UNSUPPORTED_ASSIGNEE, UNSUPPORTED_CI_STATUS,
    UNSUPPORTED_HAS_CONFLICT, UNSUPPORTED_IS_STACKED, UNSUPPORTED_PREDICATE_MESSAGE,
    UnsupportedPredicate, parse_persisted_filter, unsupported_predicate,
    unsupported_predicate_error, validate_supported,
};
#[cfg(feature = "test-support")]
pub use job_budget::OverBudgetJob;
pub use job_budget::{JobKind, MAINTENANCE_JOB_BUDGET, READ_JOB_BUDGET, WRITE_JOB_BUDGET};
pub use limits::{
    DRAFT_COMMENT_LIST_LIMIT, DURABLE_RECORD_LIST_LIMIT, MAX_CONFIGURED_REVIEW_TEAMMATES,
    MAX_DRAFT_COMMENTS_PER_DRAFT, MAX_DROPPED_ENTITY_CHANGES_PER_STACK, MAX_LABEL_BYTES,
    MAX_PR_INBOX_ACCOUNTS, MAX_PULL_REQUEST_LABELS, MAX_PULL_REQUEST_PAGE_SIZE,
    MAX_PULL_REQUEST_REVIEWERS, MAX_SERIALIZED_LABELS_JSON_BYTES, PROVIDER_ACCOUNT_LIST_LIMIT,
    PROVIDER_ACCOUNT_PER_HOST_LIMIT, PROVIDER_REPOSITORY_LIST_LIMIT, PULL_REQUEST_LIST_LIMIT,
    PULL_REQUEST_REVIEWER_LIST_LIMIT, REPOSITORY_LIST_LIMIT, REVIEW_DRAFT_LIST_LIMIT,
    SAVED_PR_INBOX_FILTER_LIST_LIMIT, SAVED_PR_VIEW_LIST_LIMIT,
    STACK_INCOMPLETE_OPERATION_LIST_LIMIT, STACK_LIST_LIMIT, STACK_MAX_BINDINGS, STACK_MAX_EDGES,
    STACK_MAX_NATIVE_CHAIN_OVERRIDES, STACK_MAX_NODES, STACK_MAX_STEPS_PER_OPERATION,
    STACK_OPERATION_RETENTION_LIMIT, WORKTREE_LIST_LIMIT,
};
pub use local_checks::{
    MAX_LOCAL_CHECK_RUNS_PER_HEAD, latest_local_check_run, latest_local_check_verdict,
    list_local_check_definitions, put_local_check_definition, record_local_check_run,
    remove_local_check_definition, validate_local_check_definition,
};
pub use local_task_launch_profile::{
    LocalTaskLaunchOverride, clear_local_task_launch_override, load_local_task_launch_override,
    put_local_task_launch_override,
};
pub use migrate::{DIESEL_MIGRATION_TABLE, MIGRATIONS, SQLITE_INTERNAL_TABLE_PATTERN};
pub use model_account_pool::{
    AccountRegistryMutation, DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT, MAX_POOL_BINDINGS_PER_RUN,
    MAX_POOL_CAPACITY_SAMPLE_LIMIT, ModelPoolBindingLane, PoolTransitionContext,
};
#[cfg(all(unix, feature = "test-fixtures"))]
pub use open::with_migration_lock_for_test;
pub use open::{
    SHM_SIDECAR_SUFFIX, SQL_DATABASE_FILE_NAME, WAL_SIDECAR_SUFFIX, open_migrated, sidecar_path,
    sql_database_path,
};
pub(crate) use open::{restrict_sidecars, with_migration_lock};
pub use pool_history_retention::{
    DEFAULT_POOL_HISTORY_RETENTION, MAX_HISTORY_AGE_MS, MAX_POOL_BINDINGS, MAX_TERMINAL_RUNS,
    validate as validate_pool_history_retention,
};
pub use presets::{
    CURRENT_ACCOUNT_IDENTITY, DEFAULT_PRESET_COUNT, DefaultPresetSeed, PRESET_ASSIGNED_TO_ME_NAME,
    PRESET_ASSIGNED_TO_ME_SLOT, PRESET_FAILING_CI_NAME, PRESET_FAILING_CI_SLOT,
    PRESET_FAILING_CI_VALUE, PRESET_ID_PREFIX, PRESET_LOGIN_ABSENT, PRESET_REVIEW_REQUESTED_NAME,
    PRESET_REVIEW_REQUESTED_SLOT, PRESET_STACKED_ON_MY_BRANCHES_NAME,
    PRESET_STACKED_ON_MY_BRANCHES_SLOT, PresetSeedOutcome, default_presets, preset_id,
};
pub use profile_changes::BUS_CROSS_PROCESS_POLL_INTERVAL;
pub use provider_account_teams::{
    ProviderAccountTeamRefresh, UNAVAILABLE_TEAM_REFRESH_TIMESTAMP,
    find_provider_account_team_refresh, replace_provider_account_teams,
    replace_provider_account_teams_if_newer,
};
pub use pull_request_cache::{
    ProviderAccountRegistration, PullRequestCacheCursor, PullRequestCacheRegistration,
    PullRequestCacheSnapshot, PullRequestCacheTarget, PullRequestCacheTargetCursor,
    PullRequestCacheTargets, RegisteredPullRequestCache, list_pull_request_cache_targets,
    next_conflict_retry_after, read_pull_request_cache, read_pull_request_cache_filtered,
    rebind_pull_request_cache_account, register_provider_account, register_pull_request_cache,
};
pub use pull_request_inbox::{
    APPLY_INBOX_PAGE_OPERATION, BEGIN_INBOX_SWEEP_OPERATION, FINISH_INBOX_SWEEP_OPERATION,
    FIRST_INBOX_SWEEP_GENERATION, LIST_INBOX_OPERATION, PullRequestInboxListing,
    PullRequestInboxObservation, PullRequestInboxPageOutcome, PullRequestInboxRow,
    PullRequestInboxState, PullRequestInboxSweep, PullRequestInboxSweepFinish,
    PullRequestInboxSweepOutcome, apply_pull_request_inbox_page, begin_pull_request_inbox_sweep,
    finish_pull_request_inbox_sweep, list_pull_request_inbox,
};
pub use pull_request_inbox_filters::{
    DELETE_SAVED_INBOX_FILTER_OPERATION, GET_LAST_USED_INBOX_FILTER_OPERATION,
    LAST_USED_INBOX_FILTER_SLOT, LOAD_SAVED_INBOX_FILTERS_OPERATION, PrInboxLastUsedFilterRecord,
    SET_LAST_USED_INBOX_FILTER_OPERATION, SavedPrInboxFilterLoad, SavedPrInboxFilterRecord,
    UPSERT_SAVED_INBOX_FILTER_OPERATION, delete_saved_pr_inbox_filter,
    get_pr_inbox_last_used_filter, load_saved_pr_inbox_filters, set_pr_inbox_last_used_filter,
    upsert_saved_pr_inbox_filter,
};
pub use pull_request_sync::{
    PullRequestObservation, PullRequestPage, PullRequestPageOutcome, PullRequestSyncScope,
    PullRequestSyncState,
};
pub use recent_repositories::{
    RECENT_REPOSITORY_LIMIT, RECENT_REPOSITORY_PATH_MAX_BYTES, list_recent_repositories,
    load_recent_repositories, replace_recent_repositories,
};
pub use records::{
    DraftCommentRecord, LocalPullRequestProjectionRecord, MAX_BODY_BYTES, MAX_TEXT_FIELD_BYTES,
    MIN_LINE_NUMBER, ProviderAccountRecord, ProviderRepositoryHistoryRecord,
    ProviderRepositoryListing, ProviderRepositoryRecord, PullRequestFacts, PullRequestRecord,
    PullRequestReviewer, RepositoryProviderLinkOutcome, RepositoryProviderLinkRecord,
    RepositoryRecord, ReviewDraftRecord, StoredDraftComment, WorktreeRecord, validate_body_field,
    validate_text_field,
};
pub use repositories::pr_query::{
    SavedPrViewMatchCount, SavedPrViewMatches, SavedPrViewRepository,
};
pub use repositories::pull_request::HeadReconciliation;
pub use repositories::pull_request_reviewer::ReviewerReplacement;
#[cfg(feature = "test-fixtures")]
pub use repositories::review_analysis::backfill_review_analysis_file_index;
#[cfg(feature = "test-fixtures")]
pub use repositories::review_analysis::backfill_review_analysis_sections;
#[cfg(feature = "test-fixtures")]
pub use repositories::review_analysis::take_review_analysis_page_decode_count;
pub use repositories::review_analysis::{
    ReviewComparisonCapture, ReviewPublicationBaseline, ReviewPublicationSelector,
};
pub use repository_command_options::{
    get_repository_command_options, put_repository_command_options,
};
pub use repository_settings::{get_repository_settings, put_repository_settings};
pub use stack::{
    APPLY_STACK_IMPORT_OPERATION, DELETE_STACK_OPERATION, IMPORT_STACK_OPERATION,
    REPLACE_STACK_IF_UNCHANGED_OPERATION, StackImportApplication, StackImportWrite,
    WRITE_STACK_OPERATION, apply_stack_import, create_stack, delete_stack, import_stack,
    list_stacks_for_repository, load_stack, load_stack_with_import, record_submission_binding,
    rename_stack, replace_stack_if_unchanged, stack_revision, write_stack, write_stack_at_revision,
};
pub use stack_operation::{
    APPEND_STACK_OPERATION_STEPS, BEGIN_STACK_OPERATION, COMPLETE_STACK_RESTACK,
    LOAD_STACK_OPERATION_RESTORE_EDGES, PRUNE_STACK_OPERATION_RETENTION,
    SET_STACK_OPERATION_STEP_STATE, STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX,
    StackRestackCompletion, TRANSITION_STACK_OPERATION, append_stack_operation_steps,
    begin_stack_operation, complete_stack_restack, find_stack_operation,
    list_incomplete_stack_operations, list_recoverable_stack_operations,
    load_stack_operation_restore_edges, prune_stack_operation_retention,
    set_stack_operation_step_state, stack_operation_in_flight, transition_stack_operation_state,
};
pub use stack_records::{
    CHANGE_REQUEST_STACK_STEP_ACTION_VERSION, LEGACY_STACK_STEP_ACTION_VERSION,
    SUBMISSION_STACK_STEP_ACTION_VERSION, StackEdgeRecord, StackImportRecord,
    StackNativeChainOverrideRecord, StackNodeRecord, StackOperationRecord,
    StackOperationStateRecord, StackOperationStepRecord, StackProvenanceRecord,
    StackProviderBindingDetails, StackRecord, StackWithImport, StoredStackMergeBaseCollapse,
    StoredStackPause, StoredStackPauseReason, StoredStackResolutionDetail, StoredStackStepAction,
    StoredStackSyntheticAnchorVerdict,
};
pub use store::{
    advance_pull_request_head, append_draft_comment, begin_pull_request_full_refresh,
    begin_pull_request_refresh, begin_review_analysis_publication, begin_review_draft_submission,
    cache_provider_repository, complete_review_analysis_publication,
    confirm_review_draft_submission, count_draft_comments,
    count_pull_requests_matching_filter_for_accounts, current_review_analysis_scope,
    delete_draft_comment, delete_local_pull_request_projection,
    delete_local_pull_request_projection_if_unchanged, delete_saved_pr_view, discard_review_draft,
    fail_pull_request_refresh, find_linked_repositories_by_accounts_and_full_path,
    find_provider_account, find_provider_account_by_natural_key, find_provider_accounts_by_host,
    find_provider_repositories_by_accounts_and_full_path, find_provider_repository,
    find_provider_repository_by_full_path, find_provider_repository_by_remote_id,
    find_provider_repository_history, find_pull_request,
    find_pull_request_by_provider_repository_and_number, find_pull_request_sync_state,
    find_repository, find_repository_by_canonical_git_dir,
    find_repository_provider_link_by_local_repository,
    find_repository_provider_link_by_provider_repository, find_review_draft,
    find_review_draft_submission_started_at, find_saved_pr_view, find_saved_pr_view_for_account,
    find_worktree, get_local_pull_request_projection, get_review_analysis_file,
    get_review_analysis_manifest, get_review_analysis_order_rule_digest, get_review_analysis_page,
    has_review_analysis, ingest_pull_request_page, insert_review_pull_request_if_missing,
    list_configured_review_teammates, list_draft_comments, list_local_pull_request_projections,
    list_provider_accounts, list_provider_repositories, list_pull_request_reviewers,
    list_pull_requests, list_pull_requests_matching_filter,
    list_pull_requests_matching_filter_for_accounts, list_pull_requests_matching_saved_view,
    list_repositories, list_review_drafts_by_state, list_review_drafts_for_pull_request,
    list_worktrees, load_review_node_expansions, load_saved_pr_views,
    load_saved_pr_views_for_account, load_saved_pr_views_owned_by_account,
    persist_repository_provider_link, publish_review_analysis, publish_review_analysis_stack,
    relink_repository_provider_link, relink_repository_provider_link_if_current,
    relocate_draft_comment, relocate_draft_comment_if_current, remove_repository_provider_link,
    rename_provider_repository, reopen_unconfirmed_review_draft, reorder_saved_pr_views,
    replace_configured_review_teammates, replace_current_review_comparison, review_density,
    save_review_analysis, save_review_draft, seed_default_presets, seed_default_presets_once,
    set_review_density, set_review_node_expanded, set_review_nodes_expanded,
    snapshot_review_publication, supersede_provider_repository_path, transition_review_draft_state,
    upsert_local_pull_request_projection, upsert_local_pull_request_projection_if_unchanged,
    upsert_provider_account, upsert_pull_request, upsert_saved_pr_view,
    upsert_saved_pr_view_for_account, upsert_worktree,
};
#[cfg(feature = "test-fixtures")]
pub use store::{upsert_provider_repository, upsert_repository};
pub use tables::{
    CONDITIONAL_REQUEST_VALIDATOR_TABLE, DRAFT_COMMENT_TABLE, LOCAL_PULL_REQUEST_PROJECTION_TABLE,
    PR_INBOX_LAST_USED_FILTER_TABLE, PROVIDER_ACCOUNT_TABLE, PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE,
    PROVIDER_ACCOUNT_TEAM_TABLE, PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_INBOX_ENTRY_TABLE,
    PULL_REQUEST_INBOX_STATE_TABLE, PULL_REQUEST_REVIEW_COMPARISON_TABLE,
    PULL_REQUEST_REVIEW_PUBLICATION_STATE_TABLE, PULL_REQUEST_REVIEWER_TABLE,
    PULL_REQUEST_SYNC_STATE_TABLE, PULL_REQUEST_TABLE, REPOSITORY_PROVIDER_LINK_TABLE,
    REPOSITORY_TABLE, REVIEW_ANALYSIS_CONFIGURED_TEAMMATE_TABLE,
    REVIEW_ANALYSIS_NODE_EXPANSION_TABLE, REVIEW_ANALYSIS_SETTINGS_TABLE, REVIEW_ANALYSIS_TABLE,
    REVIEW_DRAFT_TABLE, SAVED_PR_INBOX_FILTER_TABLE, SAVED_PR_VIEW_PRESET_SEED_TABLE,
    SAVED_PR_VIEW_TABLE, SQL_DATABASE_SUBJECT, SQL_RECORD_SUBJECT, SQL_TABLE_NAMES,
    STACK_EDGE_TABLE, STACK_IMPORT_TABLE, STACK_NATIVE_CHAIN_OVERRIDE_TABLE, STACK_NODE_TABLE,
    STACK_OPERATION_RESTORE_EDGE_TABLE, STACK_OPERATION_STEP_TABLE, STACK_OPERATION_TABLE,
    STACK_PROVIDER_BINDING_TABLE, STACK_TABLE, WORKTREE_TABLE,
};
pub use types::{
    AnchorState, CREDENTIAL_REFERENCE_MAX_BYTES, CREDENTIAL_REFERENCE_MIN_HANDLE_BYTES,
    CREDENTIAL_REFERENCE_SCHEME, CommitOid, CredentialReference, DiffSide, LONG_OID_LENGTH,
    LocalDirectoryPath, MAX_PATH_BYTES, MAX_PROVIDER_HOST_BYTES,
    MAX_PULL_REQUEST_SYNC_FAILURE_CODE_BYTES, MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES,
    ProviderHost, PullRequestInboxBucket, PullRequestInboxStatus, PullRequestProviderFailure,
    PullRequestReviewDecision, PullRequestReviewerKind, PullRequestReviewerState, PullRequestState,
    PullRequestSyncFailure, PullRequestSyncStatus, RECORD_ID_BYTES, RECORD_ID_LENGTH, RecordId,
    RepoRelativePath, ReviewDraftState, ReviewDraftVerdict, SHORT_OID_LENGTH, StoredDeployment,
    StoredForeignStackTool, StoredProviderKind, StoredProviderRequestState,
    StoredStackOperationKind, StoredStackOperationStateTag, StoredStackProvenanceTag,
    StoredStackResolutionProvenance, StoredStackResolutionTier, StoredStackStepState,
    WorktreePresence,
};
pub use worker::{
    CONNECTION_CLOSED, FlowExecutionDecisionLock, FlowExecutionDriverLock, GuiBusStore,
    READER_SLOT_POISONED, ReviewSubmissionGuard, SQL_WORKER_QUEUE_CAPACITY,
    SQL_WRITER_BATCH_BYTE_LIMIT, SQL_WRITER_BATCH_JOB_LIMIT, SqlStore, contain_job_panic,
    open_app_sql_store, open_cli_bus_sql_store, open_peer_sql_store, try_open_cli_bus_sql_store,
    try_open_peer_sql_store,
};
pub(crate) use worker::{PayloadBytes, payload_bytes_of};
#[cfg(all(unix, feature = "test-fixtures"))]
pub use writer_lock::{HeldWriterLock, hold_writer_lock_for_test};
pub use writer_lock::{PEER_PRESENCE_LOCK_SUFFIX, WRITER_LOCK_SUFFIX, WRITER_LOCK_WAIT};
