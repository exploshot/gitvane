mod anchor_source;
mod atomic_write;
mod branch_integration;
mod branch_rename;
mod branch_upstream;
mod branches;
mod change_token;
mod checkout;
#[cfg(unix)]
mod clone_process;
mod command_failure;
mod commit;
mod commit_graph;
mod conflicts;
mod consequences;
mod credentials;
mod diff;
mod diff_context;
mod diff_stats;
mod git_environment;
mod graph_layout;
mod graph_pages;
mod history_edit;
pub mod history_purge;
mod incremental_graph_layout;
mod local_check_worktree;
mod local_pull_request;
mod local_pull_request_merge;
#[cfg(unix)]
pub mod managed_review;
mod merge;
mod merge_cleanup;
mod native_rebase;
pub mod network_timeouts;
mod patch;
mod path_identity;
mod pre_push_hook;
mod pull;
mod rebase;
mod ref_prefixes;
mod remote_guard;
mod remotes;
mod repository;
mod reset;
mod revert;
mod review_diff;
mod revision;
mod stack_push;
mod stack_submission;
mod staging;
mod stash;
mod status;
pub mod structural_helper;
pub mod structural_identity;
pub mod structural_match;
pub mod structural_merge;
pub mod structural_parse;
pub mod structural_print;
pub mod structural_replay;
mod submodules;
mod subtrees;
mod tags;
mod validation;
mod watch_paths;
mod workdir_paths;
mod working_file;
mod worktrees;

pub use branch_integration::{
    abort_branch_integration_merge, abort_branch_integration_rebase,
    continue_branch_integration_merge, continue_branch_integration_rebase,
    get_branch_integration_conflicts, integrate_branches, list_branch_integration_moved_commits,
    list_branch_integration_sessions, preview_branch_integration,
    resolve_branch_integration_conflicts, undo_branch_integration,
};
pub use branch_rename::rename_branch;
pub use branch_upstream::set_branch_upstream;
pub use branches::list_branches;
pub use change_token::get_repository_change_token;
pub use checkout::{checkout_branch, checkout_commit, create_branch, delete_branch};
#[cfg(unix)]
pub use clone_process::{
    classify_clone_failure, parse_clone_progress_record, CloneCancelHandle, CloneProcess,
    GIT_PROGRAM, STDERR_FAILURE_MARKERS,
};
pub use commit::{
    amend_commit, author_signature_at, create_commit, current_author_signature, get_commit_identity,
};
pub use commit_graph::{
    capture_commit_graph_refs, capture_commit_graph_refs_filtered,
    capture_commit_graph_refs_for_log, get_commit_graph, get_commit_graph_from_snapshot,
    get_commit_graph_from_snapshot_with_cache, get_initial_commit_graph_from_snapshot_with_cache,
    CommitGraphBuild, CommitGraphRefSnapshot, CommitGraphSeedTip, INITIAL_COMMIT_GRAPH_NODES,
    MAX_COMMIT_GRAPH_NODES,
};
pub use conflicts::{get_merge_conflicts, resolve_merge_conflicts};
pub use consequences::preview_destructive_operation;
pub use credentials::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIdentity,
    RemoteIntent, RemoteScheme, RepositoryCredentials, SecretBytes, SshTransport,
    UNSUPPORTED_REMOTE_SCHEME,
};
pub use diff::{
    diff_index_to_head, diff_tree_to_tree, diff_workdir_to_index, get_diff, get_diff_file,
    get_diff_file_with_checkpoint, get_diff_path_with_checkpoint, get_diff_with_checkpoint,
    get_worktree_wip_diff, get_worktree_wip_diff_with_checkpoint, list_diff_files,
    list_diff_files_filtered, list_diff_files_filtered_with_checkpoint,
};
pub use diff_context::get_diff_context;
pub use diff_stats::{get_diff_file_stats, get_diff_file_stats_with_checkpoint, MAX_STATS_PATHS};
pub use git_environment::GitEnvironmentPolicy;
pub use graph_layout::layout_commits;
pub use graph_pages::{
    pin_requires_reserved_lane, render_graph_page, render_graph_page_with_details,
    render_stock_log, GraphPageLimits, GraphPageSession, GraphPageStore, GraphParentWalkOptions,
    LogFilter, LogPageSelection, PinLaneWindow, RenderedGraphPage, StockLogOptions,
};
pub use history_edit::{apply_history_edit, preview_drop_commit};
pub use incremental_graph_layout::IncrementalGraphLayout;
pub use local_check_worktree::{
    create_local_check_worktree, LocalCheckWorktree, LOCAL_CHECK_WORKTREE_ROOT_PREFIX,
};
pub use local_pull_request::{
    advance_local_pull_request_head, create_local_pull_request, create_local_review_thread,
    list_local_pull_requests, list_local_review_threads, open_local_pull_request,
    reply_local_review_thread, set_local_review_thread_resolution,
    unresolved_local_review_thread_count, AdvanceLocalPullRequestHeadOutcome,
    AdvanceLocalPullRequestHeadRequest, CreateLocalPullRequestOutcome,
    CreateLocalPullRequestRequest, CreateLocalReviewThreadRequest, ListLocalPullRequestsOutcome,
    ListLocalReviewThreadsOutcome, LocalPullRequest, LocalPullRequestAdvanceRefusal,
    LocalPullRequestCorruption, LocalPullRequestCreateRefusal, LocalPullRequestId,
    LocalPullRequestReadRefusal, LocalPullRequestState, LocalReviewAnchorOutcome,
    LocalReviewAuthor, LocalReviewComment, LocalReviewThread, LocalReviewThreadMutationOutcome,
    LocalReviewThreadRefusal, OpenLocalPullRequestOutcome, ReplyLocalReviewThreadRequest,
    SetLocalReviewThreadResolutionRequest, LOCAL_PULL_REQUEST_REF_PREFIX,
    MAX_LOCAL_PR_MANIFEST_BYTES, MAX_LOCAL_PR_METADATA_COMMIT_BYTES, MAX_LOCAL_PR_METADATA_PARENTS,
    MAX_LOCAL_PR_METADATA_TREE_BYTES, MAX_LOCAL_PULL_REQUESTS, MAX_LOCAL_PULL_REQUEST_ID_BYTES,
    MAX_LOCAL_PULL_REQUEST_TITLE_BYTES, MAX_LOCAL_REVIEW_AUTHOR_NAME_BYTES,
    MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD, MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES,
    MAX_LOCAL_REVIEW_ID_BYTES, MAX_LOCAL_REVIEW_THREADS,
};
pub use local_pull_request_merge::{
    merge_local_pull_request, merge_local_pull_request_with_rendezvous, LocalCheckVerdict,
    LocalMergeGate, LocalMergeRefusal, LocalMergeStrategy, MergeLocalPullRequestOutcome,
    MergeLocalPullRequestRequest, MAX_LOCAL_MERGE_CHECK_NAME_BYTES, MAX_LOCAL_MERGE_CONFLICT_PATHS,
    MAX_LOCAL_MERGE_CONFLICT_PATH_BYTES, MAX_LOCAL_MERGE_FAILED_CHECKS,
    MAX_LOCAL_MERGE_INDEX_ENTRIES, MAX_LOCAL_MERGE_MESSAGE_BYTES,
    MAX_LOCAL_MERGE_TARGET_BRANCH_BYTES, MAX_LOCAL_MERGE_WORKTREES,
    MAX_LOCAL_MERGE_WORKTREE_STATUS_ENTRIES,
};
pub use merge::{
    abort_merge, continue_merge, start_merge, structurally_resolved_merge_paths, MergeOutcome,
    MergeStatus,
};
pub use merge_cleanup::{
    cleanup_branch, cleanup_merged_branch, clear_merge_cleanup_record, merge_cleanup_candidate,
    read_merge_cleanup_record, record_merge_cleanup, validate_merge_cleanup_branch,
    BranchCleanupCondition, MergeCleanupCandidate,
};
pub use native_rebase::{
    abort_native_rebase, continue_native_rebase, native_rebase_in_progress, run_native_rebase,
    skip_native_rebase,
};
pub use patch::{apply_patch, create_patch_from_commit, MAX_PATCH_BYTES};
pub use pull::{
    configured_pull_policy, pull_branch, pull_branch_aborting_conflicts, pull_remote_name,
};
pub use rebase::{
    abort_rebase, build_rebase_plan, cleanup_rebase_session, continue_rebase_plan,
    execute_rebase_plan, list_rebase_recoveries, parse_rebase_plan,
};
pub use remote_guard::is_scp_like_remote_url;
pub use remotes::{
    add_remote, capture_remote_tracking_snapshot, configured_fetch_refspecs,
    configured_remote_credential_identity, delete_remote_branch,
    delete_remote_branch_with_checkpoint, fetch_missing_review_commits, fetch_remote,
    fetch_remote_with_checkpoint, list_remote_push_urls, list_remotes, missing_review_commits,
    push_branch, push_branch_with_checkpoint, push_refspec_with_checkpoint,
    remote_credential_identity, remove_remote, rename_remote, show_remote, ssh_login_user,
    DeleteRemoteBranchOutcome, DeleteRemoteBranchRequest, FetchOutcome, FetchRequest, PushDecision,
    PushOutcome, PushRefspecRequest, PushRequest, RefUpdate, RemoteEntry, RemoteMutationOutcome,
    RemotePushUrl, RemoteShowOutcome, RemoteTrackingSnapshot, RemoteTrackingSnapshotOutcome,
    ReviewCommitFetch, TransportCheckpointPhase,
};
pub use repository::{
    configure_repository_selection, discover_repository_root, repository_identity,
    repository_metadata, status_relative_paths, with_repository_binding,
    worktree_metadata_directory, RepositoryMetadata,
};
pub use reset::{reset_branch, reset_hard_consequence};
pub use revert::{
    abort_revert, continue_revert, revert_commit, revert_commit_aborting_conflicts,
    revert_commit_consequence, revert_no_commit,
};
pub use review_diff::{
    checked_review_file_diff, exact_tree_to_tree_review_evidence, review_commit_pair_present,
    ReviewDiffCompatibleFile, ReviewDiffEofMarkerEvidence, ReviewDiffFileEvidence,
    ReviewDiffHunkEvidence, ReviewDiffInventoryFile, ReviewDiffLineEvidence, ReviewDiffLineOrigin,
    ReviewDiffPatchEvidence, ReviewDiffPatchUnavailableReason, ReviewDiffSimilarityPolicy,
    MAX_REVIEW_DIFF_PATCH_BYTES, REVIEW_COPY_SIMILARITY_THRESHOLD, REVIEW_DIFF_SIMILARITY_POLICY,
    REVIEW_RENAME_SIMILARITY_THRESHOLD, REVIEW_SIMILARITY_SOURCE_LIMIT,
};
pub use revision::{resolve_merge_base, resolve_revision};
pub use stack_push::{
    decide_submission_lease, lease_push_submission_layer, observe_remote_branch_tips,
    SubmissionLeasePushOutcome,
};
pub use stack_submission::{
    plan_stack_submission, plan_stack_subtree_submission, verify_submission_preview_is_current,
};
pub use staging::{discard_hunk, ignore_file, stage_file, stage_hunk, unstage_file, unstage_hunk};
pub use stash::{
    apply_stash, drop_stash, list_stashes, pop_stash, save_stash, stash_show_config,
    stash_show_patch, StashShowConfig,
};
pub use status::{get_repository_status, get_status_snapshot, StatusIdentity, StatusSnapshot};
pub use submodules::{
    init_submodule, inspect_submodule, list_submodules, remove_submodule, sync_submodule_url,
    update_submodule_to_recorded_commit,
};
pub use subtrees::{add_subtree, list_subtrees, pull_subtree};
pub use tags::{create_tag, delete_tag, list_tags};
pub use validation::{is_canonical_oid, STACK_RESTACK_WORKTREE_DIR_NAME};
pub use watch_paths::{
    repository_recovery_ref_watch_root, repository_recovery_watch_roots, repository_watch_paths,
    repository_watch_relevance, RepositoryWatchRelevance,
};
pub use workdir_paths::{resolve_workdir_file, resolve_workdir_file_for_open, VerifiedWorkdirFile};
pub use working_file::{read_working_file, save_working_file};
pub use worktrees::{
    add_detached_worktree, add_worktree, add_worktree_at_revision,
    add_worktree_at_revision_with_placement, add_worktree_from_start,
    add_worktree_from_start_with_placement, add_worktree_with_placement, get_worktree_state,
    get_worktree_states, list_worktrees, preview_worktree_removal_with_branch, prune_worktrees,
    remove_worktree, remove_worktree_with_branch, remove_worktree_with_deletion, set_worktree_lock,
    WorktreePlacement,
};

mod history_stream;
#[cfg(unix)]
mod history_topology;
pub use history_stream::{
    capture_commit_history_snapshot, stream_commit_history, stream_commit_history_with_membership,
    stream_commit_history_with_membership_ready, stream_commit_history_with_progress,
    stream_first_parent_history, CommitHistorySnapshot,
};

mod watch_snapshot;
pub use watch_snapshot::{
    repository_watch_snapshot, RepositoryWatchSnapshot, RepositoryWatchSnapshotReader,
};

mod index_lock_retry;
pub use index_lock_retry::{IndexLockWait, SystemIndexLockWait};
pub use staging::{
    stage_file_with_retry, stage_pathspec_with_retry, unstage_file_with_retry,
    unstage_paths_with_retry,
};
pub use status::get_repository_status_with_retry;

mod mode_evidence;
pub use mode_evidence::is_mode_only_change;

mod checkout_reservations;

pub use anchor_source::{
    RevisionBlobReader, RevisionBlobSource, RevisionTreeListing, RevisionTreeListingTruncation,
    MAX_BLOB_TEXT_BYTES, MAX_MANIFEST_BLOB_BYTES, MAX_MANIFEST_MATCHES, MAX_MANIFEST_TREE_DEPTH,
    MAX_MANIFEST_TREE_ENTRIES_WALKED, VENDORED_TREE_DIRECTORY_NAMES,
};

mod review_anchor;
pub use review_anchor::{
    build_anchor, reconcile_anchor, AnchorReconciliationRequest, AnchorRequest, RevisionText,
    MAX_ANCHOR_SPAN_LINES, MAX_REVISION_LINES,
};

mod stack_graph;
pub use stack_graph::{
    reconcile_stack, stack_subtree_branches, validate_stack, validate_stack_membership,
    BlockedJoin, CommitAncestry, JoinGateQuery, JoinMergeGate, JoinSecondaryParent, ValidatedStack,
    STACK_MAX_EDGES, STACK_MAX_NODES,
};

mod stack_navigation;
pub use stack_navigation::stack_navigation_view;

mod stack_restack;
mod stack_restore_points;
pub use stack_restack::{
    abort_restack, apply_restack, apply_restack_with_drops, continue_restack,
    continue_restack_with_drops, delete_restore_points, has_abort_residue,
    list_restore_point_operations, preview_restack, preview_subtree_restack,
    refresh_stack_restore_checkouts, require_consumable_restore_point, restore_stack_backup,
    skip_restack_node, skip_restack_node_with_drops, stack_step_excluded_from_restack,
    RestackDroppedEntity, RestackResult, StackOperationJournal, StackOperationsInFlight,
    StackResolutionKey, StackRestackCancellation, StackRestackContext,
    STACK_OPERATION_ID_MAX_BYTES, STACK_RESTACK_BACKUP_REF_PREFIX, STACK_RESTACK_BASE_REF_PREFIX,
    STACK_RESTACK_CANCELLED_REF_PREFIX, STACK_RESTACK_CARRY_REF_PREFIX,
    STACK_RESTACK_MAX_REPLAY_COMMITS, STACK_RESTACK_PICK_REF_PREFIX,
    STACK_RESTACK_PROVISIONAL_REF_PREFIX, STACK_RESTACK_REPAUSE_BASE_REF_PREFIX,
    STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX, STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICK_REF_PREFIX, STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX,
    STACK_RESTACK_RESTORE_REF_PREFIX, STACK_RESTACK_SCOPE_EXCLUDED_REF_PREFIX,
    STACK_RESTACK_SECONDARY_REF_PREFIX,
};
pub use stack_restore_points::{
    inspect_stack_restore_point, list_stack_restore_point_refs, StackRestorePointRefs,
};

mod stack_repository;
pub use stack_repository::{
    ProviderBaseLink, RejectedStackCandidate, StackDiscovery, StackRepository,
    STACK_ANCESTRY_MAX_COMMITS, STACK_DISCOVERY_MAX_BRANCHES,
};

mod branch_hygiene;
pub use branch_hygiene::{
    classify_local_branch, classify_local_branches, BranchHygieneLimits,
    BRANCH_HYGIENE_MAX_BRANCHES, BRANCH_HYGIENE_MAX_WALK_COMMITS, BRANCH_HYGIENE_MAX_WORKTREES,
};
mod branch_removal;
pub use branch_removal::{
    remove_branch_and_worktree, undo_branch_removal, BRANCH_REMOVAL_BACKUP_REF_PREFIX,
    BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH,
};
mod stack_merge_detection;
pub use stack_merge_detection::{
    evaluate_join_merge_gate, reparent_onto_merged_upstream, BoundedCommitWalk, StackMergeDetector,
    UpstreamContentContainment, WalkedCommit, STACK_MERGE_DETECTION_MAX_COMMITS,
};
mod stack_interop;
pub use stack_interop::{
    confirm_foreign_stack_import, detect_foreign_stack, preview_foreign_stack_import,
    ForeignStackDetection, ForeignStackImportRequest, StackImportPlan,
    FOREIGN_STACK_DATABASE_MAX_BYTES, FOREIGN_STACK_JSON_MAX_BYTES, FOREIGN_STACK_MAX_BRANCHES,
    FOREIGN_STACK_MAX_PULL_REQUESTS, FOREIGN_STACK_MAX_STACKS,
    FOREIGN_STACK_PULL_REQUEST_INFO_MAX_BYTES, FOREIGN_STACK_TEXT_MAX_BYTES,
};

mod stack_export_projection;
pub use stack_export_projection::{
    diff_against_observed, project_for_providers, ChangeRequestKey, NativeStackFallback,
    NativeStackFallbackReason, ObservedChangeRequest, ObservedNativeStack,
    ObservedNativeStackMember, ObservedNativeStackRepository, ObservedNativeStackSupport,
    ObservedProviderState, ProviderRepositoryKey, StackProviderSyncPlan, StackProviderSyncStep,
    STACK_EXPORT_MAX_OBSERVED_ITEMS,
};

#[cfg(unix)]
pub use managed_review::{
    ensure_managed_review_repository, open_managed_review_repository, ManagedReviewControl,
    ManagedReviewKey, ManagedReviewLease, ManagedReviewRemote, ManagedReviewRequest,
    ManagedReviewRoot,
};
