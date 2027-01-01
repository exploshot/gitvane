pub mod account_disk;
pub mod advisory;
#[cfg(unix)]
mod agent_environment_cache;
pub mod guest_layer_cache;
pub mod host_program;
pub mod jujutsu_index;
#[cfg(unix)]
mod owned_remote_data;
#[cfg(unix)]
pub use agent_environment_cache::{
    AGENT_ENVIRONMENT_CACHE_BUDGET_BYTES, AgentEnvironmentCache, AgentEnvironmentCacheStatus,
    SelectedAgentEnvironmentSnapshot, write_sparse,
};
#[cfg(unix)]
pub use owned_remote_data::{
    OWNED_REMOTE_DATA_DIRECTORY, OWNED_REMOTE_DATA_LOCK_FILE, OwnedRemoteData,
};
mod commit_index;
pub use commit_index::{
    COMMIT_INDEX_AGGREGATE_BUDGET_BYTES, COMMIT_INDEX_MAX_BYTES, COMMIT_INDEX_MAX_CHUNK,
    COMMIT_INDEX_MAX_NAMESPACES, COMMIT_INDEX_MAX_RANGE, COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES,
    CommitIndexTips, CommitIndexUpdate, CommitPosition, MAX_RANGE_JSON_BYTES,
    append_indexed_commits, append_pinned_layout, begin_commit_index,
    begin_commit_index_with_checkpoint, cleanup_commit_index_batch, commit_index_identity,
    commit_index_layout_is_complete, evict_pinned_layouts_except_many, finish_commit_index,
    get_commit_index_membership, get_commit_index_order, get_commit_index_row_origin,
    get_commit_index_status, get_commit_index_tips, get_commit_layout_inputs, get_commit_position,
    get_commit_range, get_commit_range_with_pin, get_pinned_layout_coverage,
    get_repository_indexed_commit_nodes, invalidate_commit_index, put_commit_index_tips,
    rebind_commit_index_snapshot, replace_commit_index_order,
};

mod account_registry;
mod agent_records;
mod agent_run_choice;
mod ai_help_settings;
pub use ai_help_settings::{
    SavedAiHelpConsent, ai_help_paid_use_recorded, forget_ai_help_consent, get_ai_help_consent,
    get_ai_help_settings, get_code_meaning_choice, list_ai_help_consents, record_ai_help_paid_use,
    set_ai_help_consent, set_ai_help_settings, set_code_meaning_choice,
};
mod agent_run_process_identity;
mod authorized_repository;
mod automatic_fetch_choice;
mod automatic_review;
mod branch_health_cache;
mod issue_cache_store;
pub use issue_cache_store::Reconciliation;
mod account_email_logins_cache;
pub use account_email_logins_cache::{
    CachedEmailLogins, get_account_email_logins, put_account_email_logins,
};
mod registry_release_cache;
pub use branch_health_cache::{
    CachedBranch, get_branch_classification_cache, put_branch_classification_cache,
};
pub use registry_release_cache::{
    get_registry_release_cache, put_registry_release_cache, read_saved_releases,
};
mod bounded_record_codec;
mod cache_compaction;
mod cache_engine;
mod cache_retention;
mod cache_roles;
mod code_embeddings;
pub use code_embeddings::{
    CODE_EMBEDDING_MODEL_BUDGET_BYTES, CODE_EMBEDDING_RESIDENT_MODELS, CodeEmbedding,
    EmbeddingModel,
};
mod code_index;
pub use code_index::{
    CODE_INDEX_BUDGET_BYTES, CODE_INDEX_FILE_NAME, CODE_INDEX_REPOSITORY_BUDGET_BYTES, CodeChunk,
    CodeIndexNamespace, CodeIndexStore, CodeIndexView, CodePosting, CodePostings, CodeSegment,
    CodeSegmentEntry, CodeTreeFiles, unreadable_code_index,
};
mod ci_insights;
mod commit_graph;
mod commit_nodes;
mod confirmed_lfs_address;
mod confirmed_lore_host;
mod conflict_agent_drafts;
mod db;
mod durable;
mod durable_blob;
pub use durable_blob::DurableBlob;
mod durable_engine;
pub mod engine;
mod error;
mod graph_insights;
pub use graph_insights::{
    CachedCommitHeat, GraphDateBins, get_commit_heat, graph_date_map, graph_date_selection,
    put_commit_heat,
};
mod commit_drafts;
mod conflict_choices;
mod dependency_inventory_cache;
mod dependency_policy;
mod explain_cache;
mod fit_suggestion_cache;
mod gitlab_review_lock;
mod history_size_cache;
pub mod issue_cache;
pub mod jira_triage;
mod job_sequence_ledger;
mod last_status;
pub mod lease_ledger;
mod legacy_state_notice;
mod local_task_launch_profile;
mod mcp_approvals;
mod outbox;
mod ownership_gaps;
mod pr_flow_insights_cache;
mod pr_inbox_filters;
mod preview;
mod preview_place;
mod preview_setup;
mod provider_profiles;
mod pull_request_deferrals;
mod repository_command_options;
mod repository_settings;
mod settings_file;
pub use settings_file::{
    SETTINGS_FILE_NAME, SavedSettings, SettingsCondition, SettingsMigrationFailure,
    SettingsMigrationReport, aside_path as settings_aside_path, configured_microvm_scratch_root_in,
    global_path as global_settings_path, repository_path as repository_settings_path,
    settings_condition, start_default_settings,
};
mod pull_request_issue_links;
mod pull_request_snapshot;
pub use outbox::OUTBOX_TABLE;
pub use pull_request_snapshot::{PULL_REQUEST_SNAPSHOT_TABLE, SnapshotEvictionOutcome};
mod pull_request_snapshot_bodies;
pub use pull_request_snapshot_bodies::SnapshotBody;
mod review_marks;
mod stack_landings;
mod stack_resolution;
pub use agent_run_choice::{
    confirm_fork_run, get_repository_agent_choice, has_confirmed_fork_run,
    set_first_repository_agent_choice, set_repository_agent_choice,
};
pub use agent_run_process_identity::{
    AgentRunProcessIdentity, get_agent_run_process_identity, put_agent_run_process_identity,
};
pub use automatic_review::{
    ReviewBudget, ReviewRepository, ReviewStart, clear_muted_review_patterns,
    forget_unlisted_automatic_reviews, get_automatic_review, get_automatic_review_of_run,
    get_default_review_settings, get_review_repository, list_automatic_reviews,
    mark_review_finding_not_useful, put_default_review_settings, put_repository_review_settings,
    reopen_automatic_review, start_automatic_review, update_automatic_review, with_user_marks,
};
pub use commit_drafts::{
    CommitDraft, commit_draft_fits, forget_committed_draft, get_commit_draft, put_commit_draft,
};
pub use conflict_choices::{get_conflict_choices, put_conflict_choices};
pub use dependency_policy::{get_dependency_policy_state, update_dependency_policy_state};
pub use durable_engine::{
    DURABLE_ENGINE_FILE_NAME, copy_durable_store, durable_store_holders, restore_durable_store,
};
pub use legacy_state_notice::{
    LEGACY_STATE_FILE_NAME, LEGACY_STATE_MARKER_FILE_NAME, LegacyStateDiscarded,
    legacy_state_present, take_legacy_state_notice,
};
pub use pr_inbox_filters::{
    SavedPrInboxFilterLoad, SavedPrInboxFilterRecord, StoredPrInboxLastUsedFilter,
    StoredSavedPrInboxFilter, delete_saved_pr_inbox_filter, load_saved_pr_inbox_filters,
    upsert_saved_pr_inbox_filter,
};
pub use pull_request_deferrals::{
    StoredPullRequestDeferral, defer_pull_request, last_pull_request_defer_minutes,
    list_pull_request_deferrals, undefer_pull_request,
};
pub use repository_command_options::{
    get_repository_command_options, put_repository_command_options,
};
pub use repository_settings::{get_repository_settings, update_repository_settings};
pub use review_marks::{
    MAX_REVIEW_MARK_NODE_ID_BYTES, MAX_REVIEW_MARKS_PER_PR, RETAINED_REVIEW_MARK_HEADS,
    StoredReviewMark, StoredReviewMarkHead,
};
pub use stack_landings::{
    forget_stack_landing, remember_stack_landing, remembered_stack_landings,
    stack_landing_remembered,
};
pub use stack_resolution::{load_stack_resolution, record_stack_resolution};
#[cfg(unix)]
mod sidecar_lock;
mod sign_in_file;
pub use sign_in_file::{MAX_SIGN_IN_FILE_BYTES, SignInFile, SignInFileLock};
mod user_data_dir;
pub use pr_flow_insights_cache::{get_pr_flow_insights_cache, put_pr_flow_insights_cache};
pub use user_data_dir::{APP_IDENTIFIER, user_data_dir};
mod provider_refresh_lock;
mod pull_request_inbox_lock;
mod repository_insights;
pub use repository_insights::{
    COUPLING_CACHE_MAX_BYTES, CouplingSnapshotCacheWrite, get_coupling_snapshot,
    put_coupling_snapshot,
};
mod repository_activity;
pub use repository_activity::{
    ActivityCachedDay, ActivityCoverage, ActivityDeltaWrites, append_repository_activity,
    append_repository_activity_lines, begin_repository_activity, begin_repository_activity_lines,
    finish_repository_activity, finish_repository_activity_lines, get_repository_activity_commits,
    get_repository_activity_days, get_repository_activity_line_statistics,
    missing_repository_activity, rebind_repository_activity_snapshot,
    replace_repository_activity_prefix, repository_activity_ready,
};
mod remote_consent;
mod repository_configuration;
pub use repository_configuration::{repository_configuration, update_repository_configuration};
mod schema;
mod secure_fs;
mod store_busy;
mod window_bounds;
pub use window_bounds::{SavedPaneWidths, SavedWindowBounds, WindowMode, WindowRect};
mod tracker_preview_version;
pub use store_busy::{STORE_BUSY_RETRIES, store_busy_backoff};
pub use tracker_preview_version::{
    TrackerCredentialUpdate, TrackerPreviewVersion, begin_tracker_credential_update,
    begin_tracker_removal_update, renew_jira_credentials, tracker_preview_version,
};
mod sql;
pub use conflict_agent_drafts::{
    StoredConflictAgentDraft, get_conflict_agent_draft, latest_conflict_agent_draft,
    record_conflict_agent_run, save_conflict_agent_draft, settle_conflict_agent_draft,
};
pub use mcp_approvals::{
    ToolApprovalEntry, clear_tool_approvals, get_tool_approval_scope, list_server_activations,
    list_tool_approvals, matching_tool_approvals, put_tool_approval, revoke_tool_approvals,
    set_server_activation, set_tool_approval_policy_digest, set_tool_approval_scope,
};
pub use preview::{
    DurablePreviewSession, PREVIEW_LOG_CAPACITY_BYTES, PreviewRecoveryWorkspace,
    StoredPreviewMapping,
};
pub use preview_place::{PREVIEW_PLACE_LIMIT, StoredPreviewPlace};
pub use preview_setup::{PREVIEW_SETUP_LIMIT, StoredPreviewSetup};
pub use sql::ProfileChangeFeed;
pub use sql::StackGroup;
pub use sql::agent_egress_host_approvals::{
    agent_egress_hosts_approved, approve_agent_egress_hosts,
};
pub use sql::agent_history::{
    AGENT_ARTIFACT_CHUNK_MAX_BYTES, AGENT_ARTIFACT_MAX_BYTES, AGENT_ARTIFACTS_PER_RUN_MAX,
    AGENT_EGRESS_ALLOWED_PER_RUN_MAX, AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX,
    AGENT_RETENTION_BATCH_MAX, AgentArtifactWriteInput, AgentEgressAllowedRecordInput,
    AgentEgressDenialRecordInput,
};
pub use sql::branch_review_roots::{branch_review_root, review_roots, reviewed_branches};
pub use sql::companion::{
    begin_companion_action, companion_device, finish_companion_action, list_companion_actions,
    list_companion_devices, pair_companion_device, record_companion_activity,
    revoke_companion_device, set_companion_capabilities, settle_companion_action,
};
pub use sql::local_agent_reviews::{
    get_local_agent_suggestion, list_local_agent_reviews, save_local_agent_review,
    settle_and_carry_local_agent_suggestion, settle_local_agent_suggestion,
};
pub use sql::team_docs::{
    DocumentHolding, ForeignOwner, ReboundTeamDocuments, TeamLogHead, TeamLogRead,
    append_team_change_after, claim_team_document, create_team_document, has_team_changes,
    keep_team_document_copy, list_all_trusted_devices, list_team_changes, list_team_documents_of,
    list_trusted_devices, merge_team_snapshot, migrate_team_document, read_team_log,
    rebind_team_documents, recognise_team_repository, remember_team_peer_address,
    replace_team_changes, team_document_holding, team_document_repository, team_peer_addresses,
    trust_device, untrust_device,
};
pub use sql::team_document_generations::{
    GenerationStep, StoredGeneration, advance_generation, forget_generation_copy,
    team_document_generations, withdraw_generation,
};
pub use sql::team_document_peers::{
    LinkedPullRequests, fresh_team_document_peer, linked_pull_requests, repository_document_peer,
};
pub use sql::team_spaces::{
    MAX_ENTRY_SPANS, MAX_EPOCH_RECORD_BYTES, MAX_UNANSWERED_CUTS, SpaceHash, SpaceKey,
    SpaceLogPage, SpacePendingReason, SpaceRejection, StoredSpace, StoredSpaceAdminWork,
    StoredSpaceChange, StoredSpaceDocument, StoredSpaceEntry, StoredSpaceEntryKind,
    StoredSpaceEntryState, StoredSpaceLink, StoredSpaceRecord, StoredSpaceSeat, adopt_space,
    allow_git_publishing, answer_programme_question, commit_space_page, get_space, get_space_link,
    git_publishing_refusal, link_space_repository, list_programme_links, list_space_documents,
    list_space_entries, list_space_links, list_spaces, programmes_undecided,
    register_linked_document, remove_space, rewind_space_cursor, set_code_index_sharing,
    share_repository_programmes, shares_code_index, unlink_space_repository, update_space,
};
pub use sql::{
    DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT, MAX_POOL_BINDINGS_PER_RUN, MAX_POOL_CAPACITY_SAMPLE_LIMIT,
    ModelPoolBindingLane, PoolTransitionContext,
};
pub use sql::{
    DEFAULT_POOL_HISTORY_RETENTION, MAX_HISTORY_AGE_MS, MAX_POOL_BINDINGS, MAX_TERMINAL_RUNS,
    validate_pool_history_retention,
};
pub use sql::{JobKind, MAINTENANCE_JOB_BUDGET, READ_JOB_BUDGET, WRITE_JOB_BUDGET};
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
pub use cache_engine::{
    CACHE_ENGINE_FILE_NAME, RebuildableEngine, cache_engine_metrics, cache_engine_path,
    cache_engine_peer_metrics, compact_cache_engine, inspect_cache_engine, open_cache_engine,
    verify_cache_engine,
};
pub use cache_roles::{
    CacheCleanup, CacheCleanupResidue, CacheInstance, CacheRole, compact_cache_store,
    open_cache_store, open_gui_cache_store, seal_cache_store,
};
pub use ci_insights::{get_ci_check_attempts, merge_ci_check_attempts};
pub use commit_graph::{
    GLOBAL_CACHE_BUDGET_BYTES, REPOSITORY_CACHE_BUDGET_BYTES, get_commit_graph, put_commit_graph,
};
pub use commit_nodes::{get_repository_cached_commit_nodes, put_cached_commit_nodes};
pub use db::{StoreHandle, open_in_memory, open_or_create};
pub use dependency_inventory_cache::{
    get_dependency_inventory, latest_dependency_inventory, put_dependency_inventory,
};
pub use durable::{
    DURABLE_RECORD_BUDGET_BYTES, DURABLE_RECORD_ENCODING_VERSION, get_app_settings,
    get_app_update_preferences, get_password_vault, get_pull_request_panes, get_review_panes,
    get_scheduled_advisory_corpus_snapshot, get_terminal_panel_height, get_window_bounds,
    get_workspace_session, is_own_review_comment, put_app_settings, put_app_update_preferences,
    put_password_vault, put_pull_request_panes, put_review_panes, put_terminal_panel_height,
    put_window_bounds, put_workspace_session, record_own_review_comment, store_identity,
    update_app_settings,
};
pub use explain_cache::{
    EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET, ExplainAnswerKey, forget_explain_answers,
    forget_saved_explain_answers, get_explain_answer, put_explain_answer,
    record_explain_answer_use,
};
pub use fit_suggestion_cache::{FIT_SUGGESTIONS_BUDGET, get_fit_suggestions, put_fit_suggestions};
pub use gitlab_review_lock::{GitlabReviewLockGuard, acquire_gitlab_review_lock};
pub use history_size_cache::{get_history_size_report, put_history_size_report};
pub use last_status::LastStatus;
pub use local_task_launch_profile::{
    LocalTaskLaunchOverride, clear_local_task_launch_override, load_local_task_launch_override,
    put_local_task_launch_override,
};
pub use ownership_gaps::{get_ownership_gaps, put_ownership_gaps};
pub use provider_refresh_lock::ProviderRefreshLock;
pub use pull_request_inbox_lock::{PullRequestInboxLock, PullRequestInboxLockGuard};
pub use schema::{
    APP_SETTINGS_CURRENT_KEY, CACHE_ENTRY_BYTES_TABLE, CACHE_IDENTITY_TABLE,
    CACHE_TOTAL_BYTES_TABLE, CI_INSIGHTS_CACHE_TABLE, COMMIT_GRAPH_CACHE_TABLE,
    COMMIT_NODE_CACHE_TABLE, META_TABLE, OWNERSHIP_GAPS_CACHE_TABLE, PR_FLOW_INSIGHTS_CACHE_TABLE,
    SCHEMA_VERSION, SCHEMA_VERSION_KEY, STORE_FILE_NAME, WORKSPACE_SESSION_CURRENT_SLOT,
    WORKTREE_VIEW_STATE_TABLE, commit_graph_cache_key, worktree_view_state_key,
};
pub use view_state::{
    WORKTREE_VIEW_STATE_ROW_LIMIT, WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES, WorktreeViewStateRead,
    get_worktree_view_state, patch_worktree_view_state,
};

pub use provider_profiles::{
    PROVIDER_PROFILE_BUDGET_BYTES, PROVIDER_PROFILE_ENCODING_VERSION,
    PROVIDER_PROFILE_LEGACY_ENCODING_VERSION, PROVIDER_PROFILE_LIMIT, PROVIDER_PROFILE_MAX_SCOPES,
    ProviderProfileFailure, ProviderProfileLoad, StoredProviderProfile, get_provider_profile,
    list_provider_profiles, preflight_provider_profile, put_provider_profile,
    remove_provider_profile, validate_provider_profile,
};

pub use automatic_fetch_choice::{automatic_fetch_choices, set_automatic_fetch_choice};
pub use confirmed_lfs_address::{
    ConfirmedLfsAddress, confirm_lfs_address, confirmed_lfs_address, forget_lfs_address,
};
pub use confirmed_lore_host::{
    ConfirmedLoreHost, confirm_lore_host, confirmed_lore_hosts, forget_lore_host,
};

pub use remote_consent::{
    REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION, REMOTE_DEPLOYMENT_CONSENT_LIMIT,
    REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES, RemoteDeploymentConsentLoad,
    get_remote_deployment_consent, list_remote_deployment_consent, put_remote_deployment_consent,
    record_remote_deployment_consent, remove_remote_deployment_consent,
};

pub use sql::AccountRegistryMutation;

pub use agent_records::{
    StoredAgentRunCommits, StoredAgentRunDelivery, StoredDeliveredCommits,
    StoredDeliveredPullRequest, StoredDeliveryMerge,
};
pub use job_sequence_ledger::{JobSequenceLedger, MAX_ADMITTED_QUERY_KEYS};
pub use secure_fs::{PRIVATE_DIRECTORY_MODE, PRIVATE_FILE_MODE};
pub use sql::AgentRunTool;
pub use sql::agent_run_spending::{RunSpending, SpendingAdmission};
pub use sql::agent_runs::{AGENT_RUN_PAGE_LIMIT, AgentRunRecord, AgentRunRecordPage};
pub use sql::agent_tooling::{MAX_TOOL_CALLS_PER_RUN, append_tool_call, list_tool_calls};
pub use sql::flow_executions::{FLOW_EXECUTION_PAGE_SIZE, MAX_EXECUTION_JSON_BYTES};
pub use sql::microvm::{MicroVmRecord, NewMicroVmRecord};
pub use sql::multiplan::{
    INVALIDATED_APPROVAL_PREFIX, delete_multiplan, list_multiplan_revision_numbers,
    list_multiplans, load_multiplan, load_multiplan_at_revision, load_multiplan_pr_heads,
    multiplan_prs_for_repository, pr_content_hash, question_content_hash,
    record_multiplan_pr_heads, refresh_multiplan_content_hashes, save_multiplan_at_revision,
    save_multiplan_observing_heads, validate_multiplan_build_window, with_multiplan_merge_guard,
};
pub use sql::network_mount::{is_local_linux_filesystem, is_local_macos_filesystem};
pub use sql::{
    AnchorState, CREDENTIAL_REFERENCE_MAX_BYTES, CREDENTIAL_REFERENCE_MIN_HANDLE_BYTES,
    CREDENTIAL_REFERENCE_SCHEME, CURRENT_ACCOUNT_IDENTITY, CommentPlacement, CommitOid,
    ConflictRetrySchedule, CredentialReference, DEFAULT_PRESET_COUNT, DRAFT_COMMENT_LIST_LIMIT,
    DURABLE_RECORD_LIST_LIMIT, DefaultPresetSeed, DiffSide, DraftCommentRecord,
    FIRST_INBOX_SWEEP_GENERATION, FlowExecutionDecisionLock, FlowExecutionDriverLock, GuiBusStore,
    HeadReconciliation, LONG_OID_LENGTH, LocalDirectoryPath, MAX_BODY_BYTES,
    MAX_CONFIGURED_REVIEW_TEAMMATES, MAX_DRAFT_COMMENTS_PER_DRAFT,
    MAX_DROPPED_ENTITY_CHANGES_PER_STACK, MAX_LABEL_BYTES, MAX_LOCAL_CHECK_RUNS_PER_HEAD,
    MAX_PATH_BYTES, MAX_PR_INBOX_ACCOUNTS, MAX_PROVIDER_HOST_BYTES, MAX_PULL_REQUEST_LABELS,
    MAX_PULL_REQUEST_PAGE_SIZE, MAX_PULL_REQUEST_REVIEWERS,
    MAX_PULL_REQUEST_SYNC_FAILURE_CODE_BYTES, MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES,
    MAX_SERIALIZED_LABELS_JSON_BYTES, MAX_TEXT_FIELD_BYTES, MIN_LINE_NUMBER, OutboxConflictReason,
    OutboxState, PRESET_ASSIGNED_TO_ME_NAME, PRESET_ASSIGNED_TO_ME_SLOT, PRESET_FAILING_CI_NAME,
    PRESET_FAILING_CI_SLOT, PRESET_FAILING_CI_VALUE, PRESET_ID_PREFIX, PRESET_LOGIN_ABSENT,
    PRESET_REVIEW_REQUESTED_NAME, PRESET_REVIEW_REQUESTED_SLOT, PRESET_STACKED_ON_MY_BRANCHES_NAME,
    PRESET_STACKED_ON_MY_BRANCHES_SLOT, PROVIDER_ACCOUNT_LIST_LIMIT,
    PROVIDER_ACCOUNT_PER_HOST_LIMIT, PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_LIST_LIMIT,
    PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_LIST_LIMIT, PULL_REQUEST_SYNC_STATE_TABLE,
    PULL_REQUEST_TABLE, PresetSeedOutcome, ProfileChanges, ProviderAccountRecord,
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
    PullRequestSyncState, PullRequestSyncStatus, RECORD_ID_BYTES, RECORD_ID_LENGTH, RECORD_SUBJECT,
    REJECTED_VALUE_PREFIX_CHARS, REPOSITORY_LIST_LIMIT, REPOSITORY_PROVIDER_LINK_TABLE,
    REPOSITORY_TABLE, REVIEW_DRAFT_LIST_LIMIT, REVIEW_DRAFT_REVISION_CONFLICT, RecordId,
    RegisteredPullRequestCache, RepoRelativePath, RepositoryProviderLinkOutcome,
    RepositoryProviderLinkRecord, RepositoryRecord, ReviewComparisonCapture, ReviewDraftRecord,
    ReviewDraftVerdict, ReviewPublicationBaseline, ReviewPublicationSelector,
    ReviewSubmissionGuard, ReviewerReplacement, SAVED_PR_INBOX_FILTER_LIST_LIMIT,
    SAVED_PR_VIEW_LIST_LIMIT, SAVED_VIEW_FILTER_MAX_CLAUSES, SAVED_VIEW_FILTER_MAX_DEPTH,
    SAVED_VIEW_FILTER_MAX_TEXT_BYTES, SHORT_OID_LENGTH, STORE_SUBJECT, SavedPrViewDefect,
    SavedPrViewFailure, SavedPrViewLoad, SavedPrViewMatchCount, SavedPrViewMatches,
    SavedPrViewRecord, SavedPrViewRepository, SavedViewFilter, SqlStore, StoredDeployment,
    StoredDraftComment, StoredProviderKind, UNDECODABLE_FILTER_MESSAGE, UNSUPPORTED_ASSIGNEE,
    UNSUPPORTED_CI_STATUS, UNSUPPORTED_HAS_CONFLICT, UNSUPPORTED_IS_STACKED,
    UNSUPPORTED_PREDICATE_MESSAGE, UnsupportedPredicate, WORKER_QUEUE_CAPACITY,
    WORKTREE_LIST_LIMIT, WORKTREE_TABLE, WRITER_BATCH_BYTE_LIMIT, WRITER_BATCH_JOB_LIMIT,
    WorktreePresence, WorktreeRecord, contain_job_panic, count_draft_comments,
    count_pull_requests_matching_filter_for_accounts, default_presets,
    delete_conditional_validator, delete_conditional_validators_for_scope, durable_engine_path,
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
    find_worktree, latest_local_check_run, latest_local_check_verdict, list_draft_comments,
    list_local_check_definitions, list_open_pull_request_numbers, list_provider_accounts,
    list_provider_repositories, list_pull_request_cache_targets, list_pull_request_inbox,
    list_pull_requests, list_pull_requests_matching_filter,
    list_pull_requests_matching_filter_for_accounts, list_pull_requests_matching_saved_view,
    list_repositories, list_review_drafts_by_state, list_review_drafts_for_pull_request,
    list_worktrees, load_conditional_validators, load_saved_pr_views,
    load_saved_pr_views_for_account, load_saved_pr_views_owned_by_account,
    next_conflict_retry_after, open_app_sql_store, open_cli_bus_sql_store, open_peer_sql_store,
    parse_persisted_filter, preset_id, put_local_check_definition, read_pull_request_cache,
    read_pull_request_cache_filtered, record_local_check_run, remove_local_check_definition,
    review_draft_revision, sidecar_path, unsupported_predicate, unsupported_predicate_error,
    upsert_conditional_validator, validate_body_field, validate_local_check_definition,
    validate_supported, validate_text_field,
};
pub use sql::{
    BUS_DELIVERY_MAX_ATTEMPTS, BUS_MESSAGE_MAX_BODY_BYTES, BUS_RETENTION_BATCH_SIZE, BusClock,
    StoredBusAck, StoredBusClaim, StoredBusConversationReceipt, StoredBusConversationRow,
    StoredBusDelivery, StoredBusExisting, StoredBusMailbox, StoredBusMailboxRevision,
    StoredBusPageRow, StoredBusReceiptState, StoredBusRecipient, StoredBusRecipientContext,
    StoredBusRefusalKind, StoredBusRefusalReceipt, StoredBusRetentionOutcome,
    StoredBusRunPrincipal, StoredBusSend, StoredBusSendContext, StoredBusSendDecision,
    StoredBusSendOutcome, StoredBusSendRequest, SystemBusClock,
};
pub use sql::{
    CHANGE_REQUEST_STACK_STEP_ACTION_VERSION, LEGACY_STACK_STEP_ACTION_VERSION,
    STACK_INCOMPLETE_OPERATION_LIST_LIMIT, STACK_LIST_LIMIT, STACK_MAX_BINDINGS, STACK_MAX_EDGES,
    STACK_MAX_NATIVE_CHAIN_OVERRIDES, STACK_MAX_NODES, STACK_MAX_STEPS_PER_OPERATION,
    STACK_OPERATION_RETENTION_LIMIT, STACK_OPERATION_TABLE,
    STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX, STACK_TABLE, SUBMISSION_STACK_STEP_ACTION_VERSION,
    StackEdgeRecord, StackImportApplication, StackImportRecord, StackImportWrite,
    StackNativeChainOverrideRecord, StackNodeRecord, StackOperationRecord,
    StackOperationStateRecord, StackOperationStepRecord, StackProvenanceRecord,
    StackProviderBindingDetails, StackRecord, StackRestackCompletion, StackWithImport,
    StoredForeignStackTool, StoredProviderRequestState, StoredStackMergeBaseCollapse,
    StoredStackOperationKind, StoredStackOperationStateTag, StoredStackPause,
    StoredStackPauseReason, StoredStackProvenanceTag, StoredStackResolutionDetail,
    StoredStackResolutionProvenance, StoredStackResolutionTier, StoredStackStepAction,
    StoredStackStepState, StoredStackSyntheticAnchorVerdict,
};
pub use sql::{
    RECENT_REPOSITORY_LIMIT, RECENT_REPOSITORY_PATH_MAX_BYTES, StoredRecentRepository,
    list_pinned_repositories, list_recent_repositories, record_recent_repository,
    remove_recent_repository, replace_recent_repositories, set_pinned_repository,
};
pub use sql::{
    StackPlanDraft, StackPlanLayer, StackPlanLayerSource, discard_stack_plan_draft,
    discard_stack_plan_title, load_stack_plan_draft, load_stack_plan_title, save_stack_plan_draft,
    save_stack_plan_titles,
};
pub use sql::{UNAVAILABLE_TEAM_REFRESH_TIMESTAMP, team_organizations};

mod issue_tracker;
pub use issue_tracker::{
    TRACKER_BINDING_LIMIT, TRACKER_CONNECTION_LIMIT, TRACKER_ENCODING_VERSION,
    TRACKER_RECORD_BUDGET_BYTES, get_repository_tracker_bindings, get_tracker_connection,
    list_bound_repository_keys, list_tracker_connections, put_repository_tracker_binding,
    put_tracker_connection, remove_repository_tracker_binding, remove_tracker_connection,
    validate_tracker_connection,
};

#[cfg(test)]
#[path = "../tests/unit/bounded_record_codec.rs"]
mod bounded_record_codec_tests;
#[cfg(test)]
#[path = "../tests/unit/error.rs"]
mod error_tests;
#[cfg(test)]
#[path = "../tests/unit/secure_fs.rs"]
mod secure_fs_tests;
