mod split_changes;
pub use split_changes::{
    SplitFileText, SplitTrees, create_split_commits, list_split_blocks, read_split_texts,
    refuse_split_markers, split_block_header, split_trees,
};
mod agent_changes;
pub use agent_changes::{agent_commit_range_changes, agent_worktree_changes};
mod agent_snapshot;
mod agent_worktrees;
mod anchor_source;
mod archive;
mod atomic_write;
mod bisect;
mod branch_containment;
mod branch_fast_forward;
mod branch_fast_forward_tip;
mod branch_integration;
mod branch_rename;
mod branch_upstream;
mod branches;
mod change_token;
mod changelog;
mod checkout;
mod checkout_filters;
mod local_change;
mod pull_request_branch;
pub use checkout_filters::require_unfiltered_checkout;
mod cherry_pick;
#[cfg(unix)]
mod clone_process;
mod clone_source;
mod command_failure;
mod commit;
mod commit_churn;
pub use commit_churn::commit_churn;
pub use log_text::format_commits;
pub use log_walk::apply_author_mailmap;
mod commit_graph;
mod commit_heat;
pub use commit_heat::{CommitHeat, commit_heat_batch};
mod commit_message_rules;
pub use commit_message_rules::commit_message_rules;
mod bundle;
mod bundle_file;
mod caller_config;
mod capped_output;
mod code_index;
mod conflict_leftovers;
mod conflicts;
mod consequences;
mod credential_config;
mod credentials;
mod deletion_loss;
mod describe;
mod diff;
mod diff_context;
mod diff_stats;
mod discard;
mod external_filter;
mod file_inspection;
mod git_directory_case;
mod git_environment;
mod graph_pages;
pub mod history_blob_headers;
mod history_edit;
pub mod history_purge;
mod history_reorder;
mod history_search;
mod http_settings;
mod image_blob;
mod init;
mod jujutsu;
mod name_rev;
pub use jujutsu::tracked_jujutsu_paths;
mod lfs_endpoint;
mod lfs_fetch;
mod lfs_fill;
mod lfs_pointer;
mod lfs_push;
mod lfs_server;
mod lfs_upload;
mod local_check_worktree;
mod local_config;
mod local_pull_request;
mod local_pull_request_merge;
mod log_text;
mod log_walk;
#[cfg(unix)]
pub mod managed_review;
#[cfg(unix)]
mod managed_review_commits;
mod merge;
mod merge_cleanup;
mod merge_discard;
mod merge_options;
mod merge_recovery;
mod native_rebase;
pub mod network_timeouts;
mod notes_rewrite;
mod object_inspection;
mod open_change;
pub use open_change::{OpenChange, completed_while_ending, finish_open_changes, is_ending};
mod overlap;
mod own_commits;
mod own_head;
mod patch;
mod purge_repack;
mod revert_file;
pub use revert_file::{MAX_REVERT_FILE_BYTES, revert_file};
mod autostash;
mod commit_message;
mod commit_writer;
mod operation_state;
mod path_identity;
mod pathspecs;
pub use pathspecs::{refuse_unsupported_magic, rooted_pathspec_magic};
mod partial_history;
mod pre_push_hook;
mod preview_configuration_export;
mod preview_snapshot;
mod programs;
mod project_config;
mod promised_contents;
mod promisor;
mod pull;
mod push_target;
mod rebase;
mod ref_ledger;
mod ref_prefixes;
mod release_preview;
mod release_promote;
pub use release_preview::{release_address, release_preview};
pub use release_promote::{promote_branch, release_conflict_open, release_push_hook, release_refs};
mod remote_address;
mod remote_guard;
mod remotes;
mod repository;
mod tag_writer;
mod tree_merge;
pub use tree_merge::rerere;
mod tree_switch;
pub use init::{INIT_OPERATION, InitRepositoryOptions, RepositoryObjectFormat, init_repository};
mod repository_insights;
mod repository_instance;
mod repository_paths;
mod repository_unavailable;
mod reset;
mod revert;
mod review_branches;
mod review_diff;
mod revision;
mod scan_checkpoint;
mod sequence_state;
mod sequencer;
pub mod signing;
mod stack_push;
mod stack_submission;
mod staged_admin_removal;
pub mod staged_directory_removal;
mod staging;
mod stash;
mod status;
pub mod structural_helper;
pub mod structural_identity;
pub mod structural_match;
pub mod structural_merge;
pub mod structural_parse;
pub mod structural_policy;
pub mod structural_print;
pub mod structural_replay;
mod submodule_removal;
mod switch;
pub mod syntax_facts;
mod tree_search;
pub use code_index::{
    BlobSymbol, CODE_INDEX_MAX_BLOB_BYTES, CodeIndexReader, IndexableFile, SymbolKind, code_symbols,
};
pub use structural_policy::StructuralPolicy;
mod ref_transaction;
mod ref_write;
mod submodules;
mod suggestion_apply;
mod team_document_refs;
pub use suggestion_apply::apply_suggestion;
mod sound;
mod subtrees;
mod tag_sort;
mod tags;
mod text_table;
mod uasset;
mod undo;
mod validation;
mod watch_paths;
mod wildmatch;
mod workdir_paths;
mod working_file;
mod worktree_encoding;
mod worktree_file;
mod worktree_update;
mod worktrees;

pub use agent_snapshot::{
    MICROVM_MOUNT_NONCE_FILE, MICROVM_WORKTREE_GIT_DIRECTORY,
    discard_unstarted_microvm_worktree_gitdir, reconcile_microvm_worktree_gitdir,
    stage_microvm_worktree_gitdir,
};
pub use agent_worktrees::{
    AGENT_WORKTREE_DIRECTORY, AgentWorktreeHoldings, AgentWorktreeIdentity,
    AgentWorktreeInspection, GUEST_SETUP_MERGE_BUILDING, GUEST_SETUP_MERGE_DELETE,
    GUEST_SETUP_MERGE_INSTALL, GUEST_SETUP_MERGE_NEXT, GUEST_SETUP_MERGE_OLD,
    GUEST_SETUP_MERGE_READY, GUEST_SETUP_MERGE_SETTLED, GUEST_SETUP_MERGE_STAGE_PREFIX,
    agent_worktree_disk_error, agent_worktree_holdings, agent_worktree_path,
    agent_worktree_stands_at, agent_worktree_unchanged, commit_agent_worktree_changes,
    committed_agent_worktree_head, create_agent_worktree, create_private_builder_worktree,
    identify_agent_worktree, inspect_agent_worktree, inspect_agent_worktree_pinned,
    position_agent_worktree, recover_agent_worktree_microvm_gitdir, refuse_filtered_agent_worktree,
    remove_clean_agent_worktree, remove_unheld_agent_worktree, uncommitted_agent_worktree_files,
    validate_agent_worktree_directory,
};
pub use archive::{
    ArchiveFormat, ArchivedTree, MAX_ARCHIVE_BYTES, archive_tree, archive_tree_into,
};
pub use bisect::{
    BisectRangeQuery, BisectStopOptions, is_own_bisect_worktree_path, mark_bisect_run,
    possible_bisect_commits, preview_bisect, read_bisect_states, start_bisect, step_bisect,
    stop_bisect, take_bisect_run_mark, validate_bisect_run_worktree,
};
pub use branch_containment::{list_branch_remote_containment, list_branches_containing};
pub use branch_fast_forward::fast_forward_branch;
pub use branch_hygiene::protected_worktree_base_branches;
pub use branch_integration::{
    abort_branch_integration_merge, abort_branch_integration_rebase,
    continue_branch_integration_merge, continue_branch_integration_rebase,
    get_branch_integration_conflicts, integrate_branches, list_branch_integration_moved_commits,
    list_branch_integration_sessions, preview_branch_integration,
    preview_branch_integration_scoped, resolve_branch_integration_conflicts,
};
pub use branch_rename::rename_branch;
pub use branch_upstream::set_branch_upstream;
pub use branches::{
    count_branch_divergence, is_default_branch, list_branch_refs, list_branch_refs_bounded,
    list_branches_with_checkpoint, reference_commit,
};
pub use bundle::{bundle_create, bundle_fetch, bundle_verify};
pub use change_token::{get_checkout_change_token, get_repository_change_token, get_watch_token};
pub use changelog::{ChangelogCommit, read_changelog_commits};
pub use checkout::{checkout_branch, checkout_commit, create_branch, delete_branch};
pub use checkout::{inspect_context_target, unmerged_branches};
pub use cherry_pick::{
    abort_cherry_pick, cherry_pick_commits, cherry_pick_in_progress, continue_cherry_pick,
    forget_sequence, skip_cherry_pick,
};
#[cfg(unix)]
pub use clone_process::{CloneCancelHandle, CloneProcess};
pub use commit::{
    amend_commit, amend_commit_as, author_signature_at, commit_identity_outside_repositories,
    create_commit, current_author_signature, get_commit_identity, head_commit_message,
    require_commit_identity, staged_fingerprint,
};
pub use commit_graph::{
    CommitGraphBuild, CommitGraphRefSnapshot, CommitGraphSeedTip, INITIAL_COMMIT_GRAPH_NODES,
    MAX_COMMIT_GRAPH_NODES, OwnTips, capture_commit_graph_refs, capture_commit_graph_refs_bounded,
    capture_commit_graph_refs_filtered, capture_commit_graph_refs_for_log, get_commit_graph,
    get_commit_graph_from_snapshot, get_commit_graph_from_snapshot_with_cache,
    get_initial_commit_graph_from_snapshot_with_cache, with_own_tips,
};
pub use commit_writer::{COMMIT_IDENTITY_MISSING, EMPTY_INDEX};
pub use conflict_leftovers::{
    refuse_marked_conflicts, refuse_sequencer_markers, refuse_staged_markers,
};
pub use conflicts::{
    MAX_CONFLICT_RESOLUTIONS, MAX_MERGED_CONFLICT_BATCH_BYTES, MAX_MERGED_CONFLICT_CONTENT_BYTES,
    compose_conflict_both, get_merge_conflicts, resolve_merge_conflicts,
    resolve_merge_conflicts_pinned, seal_conflict_agent_bundle, validate_conflict_resolutions,
};
pub use consequences::preview_destructive_operation;
pub use credential_config::{CredentialConfig, RepositoryHelpers, credential_config};
pub use credentials::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential,
    MissingCredentialSource, RemoteIdentity, RemoteIntent, RemoteScheme, RepositoryCredentials,
    SecretBytes, SecretHeader, SshTransport, UNSUPPORTED_REMOTE_SCHEME,
};
pub use describe::{
    DEFAULT_DIRTY_MARK, DESCRIBE_OPERATION, DescribeOutcome, DescribeSpec, describe,
};
pub use diff::{
    diff_tree_to_tree, get_diff, get_diff_file, get_diff_file_with_checkpoint,
    get_diff_path_whitespace_with_checkpoint, get_diff_with_checkpoint, get_diff_with_progress,
    get_worktree_wip_diff, get_worktree_wip_diff_with_progress, is_lfs_pointer_change,
    is_lfs_text_pointer_change, list_diff_files, list_diff_files_filtered_with_checkpoint,
    list_diff_files_filtered_with_progress, select_diff_file, staged_paths,
};
pub use diff_context::get_diff_context;
pub use diff_stats::{MAX_STATS_PATHS, get_diff_file_stats, get_diff_file_stats_with_checkpoint};
pub use discard::{delete_discard, expire_discards, list_discards, restore_discard};
pub use external_filter::{Cancellation, with_cancellation};
pub use file_inspection::{
    file_at_revision, file_blame, file_history, file_history_with_index, list_files,
};
pub use git_environment::{
    GitEnvironmentPolicy, remove_repository_location, with_process_limit, with_process_stop,
};
pub use graph_pages::{
    GraphPageLimits, GraphPageSession, GraphPageStore, GraphParentWalkOptions, GraphRenderState,
    LogFilter, LogPageSelection, MAX_STREAMED_LOG_CURSOR_BYTES, StockLogOptions,
    capture_graph_render_state, capture_streamed_log_selection, render_graph_page_with_input_state,
    render_stock_log,
};
pub use history_edit::{apply_history_edit, preview_drop_commit};
pub use history_reorder::history_reorder_preflight;
pub use history_search::{
    MAX_HISTORY_SEARCH_COMMITS, MAX_HISTORY_SEARCH_HITS, MAX_HISTORY_SEARCH_SUMMARY_CHARS,
    MIN_OID_PREFIX_CHARS, search_history,
};
pub use http_settings::{ClientCertificate, ConnectionSettings, HttpSettings};
pub use image_blob::{
    EXCALIDRAW_MIME, MAX_IMAGE_BLOB_BYTES, is_drawing_path, is_image_path, read_image_blob,
};
pub use lfs_endpoint::{LfsEndpointSource, lfs_endpoint_source, remote_workspace_lfs_endpoint};
pub use lfs_fetch::{
    FailedObjects, LeftPointer, LfsFile, LfsLock, LfsObjectSource, configure_lfs_objects,
};
pub use lfs_fill::{fill_lfs_pointers, fill_stored_lfs_object};
pub use lfs_pointer::{
    LfsObject, lfs_file_to_send, lfs_object_is_stored, lfs_object_to_download, store_lfs_object,
    take_lfs_file,
};
pub use lfs_server::{LfsAddress, LfsHop, LfsPermission, LfsServer, TransferAgent, lfs_origin};
pub use lfs_upload::{abandon_lfs_upload, receive_lfs_part, retire_lfs_uploads};
pub use local_change::{ChangeSource, open_change_source};
pub use local_check_worktree::{
    LOCAL_CHECK_WORKTREE_ROOT_PREFIX, LocalCheckWorktree, create_local_check_worktree,
    preview_source_context, recover_local_check_worktree,
};
pub use local_config::{local_config_value, set_local_config_value, unset_local_config_value};
pub use local_pull_request::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, LOCAL_PULL_REQUEST_REF_PREFIX,
    ListLocalPullRequestsOutcome, ListLocalReviewThreadsOutcome, LocalPullRequest,
    LocalPullRequestAdvanceRefusal, LocalPullRequestCorruption, LocalPullRequestCreateRefusal,
    LocalPullRequestId, LocalPullRequestReadRefusal, LocalPullRequestState,
    LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewComment, LocalReviewThread,
    LocalReviewThreadRefusal, MAX_LOCAL_PR_MANIFEST_BYTES, MAX_LOCAL_PR_METADATA_COMMIT_BYTES,
    MAX_LOCAL_PR_METADATA_PARENTS, MAX_LOCAL_PR_METADATA_TREE_BYTES,
    MAX_LOCAL_PULL_REQUEST_ID_BYTES, MAX_LOCAL_PULL_REQUEST_TITLE_BYTES, MAX_LOCAL_PULL_REQUESTS,
    OpenLocalPullRequestOutcome, advance_local_pull_request_head, create_local_pull_request,
    list_local_pull_requests, list_local_review_threads,
    local_pull_request_predecessor_revision_oid, local_review_anchor,
    matches_local_pull_request_head_advance, migrate_local_pull_request_manifest,
    open_local_pull_request, open_local_pull_request_revision, reconcile_local_review_anchor,
};
pub use local_pull_request_merge::{
    LocalCheckVerdict, LocalMergeGate, LocalMergeRefusal, LocalMergeStrategy,
    MAX_LOCAL_MERGE_CHECK_NAME_BYTES, MAX_LOCAL_MERGE_CONFLICT_PATHS,
    MAX_LOCAL_MERGE_FAILED_CHECKS, MAX_LOCAL_MERGE_INDEX_ENTRIES, MAX_LOCAL_MERGE_MESSAGE_BYTES,
    MAX_LOCAL_MERGE_TARGET_BRANCH_BYTES, MAX_LOCAL_MERGE_WORKTREES, MergeLocalPullRequestOutcome,
    MergeLocalPullRequestRequest, merge_local_pull_request_on_target_with_rendezvous,
    merge_local_pull_request_with_rendezvous,
};
pub use merge::{
    MergeOutcome, MergeStatus, abort_merge, continue_merge, start_fast_forward_merge, start_merge,
    structurally_resolved_merge_paths,
};
pub use merge_cleanup::{
    BranchCleanupCondition, BranchCleanupPreflight, MergeCleanupCandidate, abandon_merge_cleanup,
    cleanup_branch, clear_merge_cleanup_record, merge_cleanup_candidate, read_merge_cleanup_record,
    record_merge_cleanup, stage_branch_cleanup, validate_merge_cleanup_branch,
};
#[cfg(unix)]
pub use merge_cleanup::{
    merge_cleanup_journal_path, move_merge_cleanup_recovery_with, recovery_checkout_with,
    stage_merge_cleanup_worktree_with,
};
pub use merge_recovery::{
    abort_merge_recovery, discard_merge_recovery, merge_recovery_state, resume_merge,
};
pub use native_rebase::{
    REBASE_MESSAGE_REQUIRED, abort_native_rebase, abort_native_rebase_keeping,
    continue_native_rebase, continue_native_rebase_with_message, require_no_ignored_collision,
    run_native_rebase, run_native_rebase_alone, run_native_rebase_onto, skip_native_rebase,
    waiting_rebase_step,
};
pub use object_inspection::{ObjectRead, read_object, read_object_batch};
pub use overlap::{
    BoundedChangedRanges, MAX_OVERLAP_FILES, MAX_OVERLAP_RANGES_PER_FILE, changed_ranges_bounded,
};
pub use own_commits::{
    adopt_agent_commits, amended_commits, is_earlier_agent_version, is_own_commit,
    worktree_created_commits,
};
pub use own_head::{OwnHead, with_own_head};
pub use patch::{HunkRange, MAX_PATCH_BYTES, apply_patch, create_patch_from_commit, revert_hunk};
pub use path_identity::{
    is_raw_path_identity, literal_path_identity, marked_name, readable_path, shown_path,
};
pub use preview_configuration_export::{
    export_preview_configuration_file, read_preview_configuration_file,
    save_preview_configuration_file,
};
pub use preview_snapshot::{
    PREVIEW_SNAPSHOT_ROOT, PreviewSnapshot, materialize_preview_revision_with_record,
    recover_preview_snapshot,
};
pub use project_config::{read_project_file, write_project_files};
pub use promised_contents::{fetch_missing_contents, promisor_remote_name};
pub use promisor::configure_promisor_credentials;
pub use pull::{
    PullCheckpoint, configured_pull_policy, disposable_worktree_folders, has_tracked_changes,
    pull_branch, pull_branch_aborting_conflicts_with_checkpoint, pull_branch_with_changes,
    pull_branch_with_checkpoint, pull_remote_name, range_has_merge,
};
pub use pull_request_branch::prepare_pull_request_branch;
pub use push_target::{
    branch_push_target, configured_push_target, publish_push_target, push_address_digest,
    reject_push_mapped_remote,
};
#[cfg(unix)]
pub use rebase::verify_retained_rebase_sequencer_directory;
#[cfg(unix)]
pub use rebase::verify_retained_rebase_sequencer_identity;
pub use rebase::{
    abort_rebase, autosquash_rebase_plan, build_rebase_plan, cleanup_rebase_session,
    continue_rebase_plan, execute_rebase_plan, is_retained_rebase_sequencer_path,
    list_rebase_recoveries, parse_rebase_plan, rebase_availability,
};
pub use ref_write::{delete_ref, review_branches, set_ref};
pub use remote_address::remote_login;
pub use remote_guard::{is_scp_like_remote_url, validated_fetch_refspec};
pub use remotes::{
    DeleteRemoteBranchOutcome, DeleteRemoteBranchRequest, FetchOutcome, FetchRequest, PushDecision,
    PushOutcome, PushRefspecRequest, PushRequest, REMOTE_SHOW_CREDENTIALS_REQUIRED, RefUpdate,
    RemoteEntry, RemoteMutationOutcome, RemotePushUrl, RemoteShowOutcome, RemoteTrackingSnapshot,
    RemoteTrackingSnapshotOutcome, RemoteUrlViews, ReviewCommitFetch, TransportCheckpointPhase,
    add_remote, automatic_fetch_question, automatic_fetch_status, capture_remote_tracking_snapshot,
    checkout_of_git_directory, configured_fetch_refspecs, configured_remote_credential_identity,
    delete_remote_branch, delete_remote_branch_with_checkpoint, fetch_missing_review_commits,
    fetch_preserves_local_branches, fetch_remote, fetch_remote_with_checkpoint,
    list_remote_push_urls, list_remote_url_views, list_remote_url_views_pinned, list_remotes,
    missing_review_commits, push_branch, push_branch_with_checkpoint, push_branch_with_progress,
    push_refspec_with_checkpoint, push_refspec_with_progress, pushes_to_default_branch,
    rejected_push, remote_credential_identity, remote_refs, remote_tip, remove_remote,
    rename_remote, set_remote_url, show_remote, ssh_login_user, unshallow_remote,
};
pub use repository::{
    RepositoryMetadata, configure_repository_selection, discover_repository_root,
    linked_worktree_registration_intact, repository_identity, repository_metadata,
    status_relative_paths, take_read_open_time, trust_folder, trustable_folder,
    with_child_repository_binding, with_repository_binding,
};
#[cfg(unix)]
pub use repository::{
    confirm_pinned_directory_path, pinned_directory_path, repository_metadata_with_common_pin,
};
pub use repository_insights::{
    COUPLING_FILE_CAP, COUPLING_WINDOW, CouplingWalk, PeriodBounds, coupling_commits,
    coupling_head, period_bounds,
};
pub use repository_instance::repository_instance_id;
pub use repository_paths::{RepositoryPathQuery, repository_path_of};
pub use repository_unavailable::{git_directory_unavailable_reason, repository_unavailable_reason};
pub use reset::{reset_branch, reset_hard_consequence, reset_holder};
pub use revert::{
    abort_revert, continue_revert, revert_commit, revert_commit_aborting_conflicts,
    revert_commit_consequence, revert_no_commit,
};
pub use review_branches::review_branch_ref;
pub use review_diff::{
    MAX_REVIEW_DIFF_PATCH_BYTES, REVIEW_COPY_SIMILARITY_THRESHOLD, REVIEW_DIFF_SIMILARITY_POLICY,
    REVIEW_RENAME_SIMILARITY_THRESHOLD, REVIEW_SIMILARITY_SOURCE_LIMIT, ReviewDiffCompatibleFile,
    ReviewDiffContent, ReviewDiffEofMarkerEvidence, ReviewDiffFileEvidence, ReviewDiffHunkEvidence,
    ReviewDiffInventoryFile, ReviewDiffLineEvidence, ReviewDiffLineOrigin, ReviewDiffPatchEvidence,
    ReviewDiffPatchUnavailableReason, ReviewDiffSimilarityPolicy, checked_review_file_diff,
    exact_tree_to_tree_review_evidence, review_commit_pair_present,
};
pub use revision::{
    FirstParentCommit, FirstParentWindow, first_parent_root, first_parent_window, is_ancestor,
    is_shallow_repository, resolve_head_commit, resolve_merge_base, resolve_object_id,
    resolve_revision,
};
pub use sequence_state::AbortChoice;
pub use signing::{
    check_identity_value, get_signing_settings, included_local_value_source,
    set_global_signing_value, set_repository_identity_value,
};
pub use sound::{MAX_SOUND_BLOB_BYTES, SOUND_EXTENSIONS, is_sound_path, read_sound_blob};
pub use stack_push::{
    SubmissionLeasePushOutcome, decide_submission_lease, lease_push_submission_layer,
    observe_remote_branch_tips, refuse_pushes_over_unseen_commits, upload_submission_content,
};
pub use stack_submission::{
    SubmissionCreateTarget, plan_stack_subtree_submission_for_creation,
    verify_submission_preview_is_current_for_creation,
};
pub use staging::{
    discard_hunk, ignore_file, ignore_paths, restore_paths, stage_file, stage_hunk, unstage_file,
    unstage_hunk,
};
pub use stash::{
    StashShowConfig, apply_stash, clear_index_marks, drop_stash, list_stashes, pop_stash,
    save_stash, stash_apply_would_conflict, stash_show_config, stash_show_patch,
};
pub use status::{
    InProgressOperations, MAX_NAMED_STATUS_PATHS, MAX_STATUS_SNAPSHOT_HASH_BYTES,
    MAX_STATUS_SNAPSHOT_PATHS, OpenSequence, STATUS_RUN_DEADLINE, StatusIdentity, StatusSnapshot,
    get_refreshing_repository_status, get_repository_status, get_repository_status_with_checkpoint,
    get_status_snapshot_with_checkpoint, ignored_worktree_top_level_paths, in_progress_operations,
    paused_merge, status_of_named_paths,
};
pub use submodules::{
    add_submodule, checkout_submodule_commit, init_submodule, inspect_submodule, list_submodules,
    remove_submodule, set_submodule_url, submodule_address, submodule_credential_identity,
    submodule_fetch_source, submodule_refusal_text, submodule_update_disabled,
    submodule_update_source, submodules_to_update, sync_submodule_url,
    update_submodule_to_recorded_commit, update_submodule_with_credentials,
};
pub use subtrees::{
    SubtreeSource, add_subtree_with_remote, list_subtrees, pull_subtree_with_remote,
    push_subtree_with_remote, subtree_push_credential_identity, subtree_source,
};
pub use switch::{
    IntegrationChangesMode, require_expected_head, resolve_head_state, switch_with_changes,
    unborn_branch, with_integration_changes,
};
pub use tags::{
    MAX_LIST_TAG_BYTES, TAG_LIST_LIMIT, TagList, TagTarget, create_tag, delete_tag, list_tags,
    tag_object, tag_targets,
};
pub use team_document_refs::{
    Converged, MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH, SkippedTeamDocumentRef, TeamDocumentReads,
    TeamDocumentUpdate, fetch_team_documents, publish_team_document, push_team_document,
    read_team_document_updates, seed_team_document_ref, validated_team_document_identifier,
};
pub use text_table::{
    TableCell, TableColumn, TableDiff, TableFormat, TableRow, TableSummary, TextTable,
    compare_tables, diff_table_texts, read_table, table_format,
};
pub use tree_search::{
    GrepMatch, GrepReport, MAX_GREP_MATCHES, MAX_TREE_ENTRIES, TreeEntry, TreeScan, grep_tree,
    list_tree, scan_tree, working_blob_oid, working_line_count,
};
pub use uasset::{MAX_UASSET_BLOB_BYTES, is_uasset_path, read_table_blob, read_uasset_summary};
pub use undo::{
    PendingUndo, UndoScope, apply_redo, apply_undo, begin_undo, finish_undo, list_undo_steps,
    undo_rebase_branches,
};
pub use validation::{
    MAX_OID_HEX_LEN, PATHSPEC_MAGIC_MARKER, SHA1_OID_HEX_LEN, SHA256_OID_HEX_LEN,
    STACK_RESTACK_WORKTREE_DIR_NAME, is_canonical_oid, is_full_oid_hex, is_oid_hex_len,
    is_repository_oid_hex, oid_hex_len, parse_oid, parse_repository_oid, repository_oid_hex_len,
    repository_zero_oid, split_pathspec_magic,
};
pub use watch_paths::{
    RepositoryWatchImpact, RepositoryWatchRelevance, repository_recovery_ref_watch_root,
    repository_recovery_watch_roots, repository_watch_paths, repository_watch_relevance,
};
pub use workdir_paths::{VerifiedWorkdirFile, resolve_workdir_file, resolve_workdir_file_for_open};
#[cfg(unix)]
pub use workdir_paths::{resolve_workdir_file_at, resolve_workdir_file_for_open_at};
pub use working_file::{
    MAX_EDIT_BYTES, WorkingFileInspection, read_working_file, save_working_file,
};
pub use worktrees::{
    BranchStart, MAX_WORKTREE_STATE_PATHS, StagedPathOutcome, StagedPathReason, StagedPathStatus,
    StagedPaths, StagedWorktreeRemoval, WorktreeBranch, WorktreePlacement, WorktreePruneResult,
    WorktreeStatusReader, add_detached_worktree, add_worktree, add_worktree_at_revision,
    add_worktree_at_revision_with_placement, add_worktree_from_start,
    add_worktree_from_start_with_placement, add_worktree_with_placement, current_worktree_branch,
    current_worktree_path, get_worktree_state, get_worktree_states_with_hook, list_worktrees,
    preview_worktree_removal_with_branch, prune_worktrees, prune_worktrees_keeping,
    remove_worktree_registration, remove_worktree_with_branch, require_removable_registration,
    set_worktree_lock, settle_staged_worktree_removal, stage_worktree_removal,
    stage_worktree_removal_with_branch, staged_worktree_paths, validate_worktree_state_paths,
};

mod history_stream;
mod history_topology;
pub use history_stream::{
    CommitHistorySnapshot, cached_history_matches, capture_commit_history_snapshot,
    capture_commit_history_snapshot_trusting, capture_first_window_preview, preserved_tip_history,
    stream_commit_history, stream_commit_history_from_cache,
};

mod watch_snapshot;
pub use watch_snapshot::{
    RepositoryWatchSnapshot, RepositoryWatchSnapshotReader, repository_watch_snapshot,
};

mod index_add;
mod index_lock_retry;
pub use index_lock_retry::SystemIndexLockWait;
pub use staging::{
    StagePathspecOutcome, StagePathspecWarning, intent_to_add_paths_with_retry,
    stage_file_with_retry, stage_pathspec_with_retry, unstage_file_with_retry,
    unstage_paths_with_retry,
};

mod mode_evidence;

mod checkout_reservations;

pub use anchor_source::{
    MAX_BLOB_TEXT_BYTES, MAX_MANIFEST_BLOB_BYTES, MAX_MANIFEST_MATCHES, MAX_MANIFEST_TREE_DEPTH,
    MAX_MANIFEST_TREE_ENTRIES_WALKED, RangeCommit, RevisionBlobReader, RevisionBlobSource,
    RevisionTreeListing, RevisionTreeListingTruncation, VENDORED_TREE_DIRECTORY_NAMES,
};

mod review_anchor;
pub use review_anchor::{
    AnchorReconciliationRequest, AnchorRequest, MAX_ANCHOR_SPAN_LINES, MAX_REVISION_LINES,
    RevisionText, build_anchor, carry_anchor, reconcile_anchor,
};

mod stack_graph;
pub use stack_graph::{
    BlockedJoin, CommitAncestry, JoinGateQuery, JoinMergeGate, JoinSecondaryParent,
    STACK_MAX_EDGES, STACK_MAX_NODES, ValidatedStack, reconcile_stack, stack_subtree_branches,
    validate_stack, validate_stack_membership, validated_branch_name,
};

mod stack_navigation;
pub use stack_navigation::stack_navigation_view;

mod stack_restack;
mod stack_restore_points;
pub use stack_restack::{
    RestackDroppedEntity, RestackResult, STACK_OPERATION_ID_MAX_BYTES,
    STACK_RESTACK_BACKUP_REF_PREFIX, STACK_RESTACK_BASE_REF_PREFIX,
    STACK_RESTACK_CANCELLED_REF_PREFIX, STACK_RESTACK_CARRY_REF_PREFIX,
    STACK_RESTACK_MAX_REPLAY_COMMITS, STACK_RESTACK_PICK_REF_PREFIX,
    STACK_RESTACK_PROVISIONAL_REF_PREFIX, STACK_RESTACK_REPAUSE_BASE_REF_PREFIX,
    STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX, STACK_RESTACK_REPAUSE_PICK_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX, STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX,
    STACK_RESTACK_RESTORE_REF_PREFIX, STACK_RESTACK_SCOPE_EXCLUDED_REF_PREFIX,
    STACK_RESTACK_SECONDARY_REF_PREFIX, StackOperationJournal, StackOperationsInFlight,
    StackResolutionKey, StackRestackCancellation, StackRestackContext, abort_restack,
    apply_restack, apply_restack_with_drops, continue_restack, continue_restack_with_drops,
    delete_restore_points, has_abort_residue, preview_restack, preview_subtree_restack,
    refresh_stack_restore_checkouts, require_consumable_restore_point, restore_stack_backup,
    skip_restack_node, skip_restack_node_with_drops, stack_step_excluded_from_restack,
};
pub use stack_restore_points::{
    StackRestorePointRefs, inspect_stack_restore_point, list_stack_restore_point_refs,
    list_stack_restore_point_refs_for_operations,
};

mod stack_plan;
mod stack_repository;
mod stack_view;
pub use stack_plan::{MaterializedStackBranch, StackPlanSource, materialize_stack_plan};
pub use stack_repository::{
    DEFAULT_BRANCH_NAMES, ProviderBaseLink, RejectedStackCandidate, STACK_ANCESTRY_MAX_COMMITS,
    STACK_DISCOVERY_MAX_BRANCHES, StackDiscovery, StackRepository,
};
pub use stack_view::read_stack_branch_summaries;

mod branch_hygiene;
pub use branch_hygiene::{
    BRANCH_HYGIENE_MAX_BRANCHES, BRANCH_HYGIENE_MAX_WALK_COMMITS, BRANCH_HYGIENE_MAX_WORKTREES,
    BranchHygieneLimits, LocalBranchScan, branch_divergences, branch_tip_activity,
    classify_local_branch, linked_worktree_admin_is_fresh, scan_local_branches,
};
mod branch_removal;
pub use branch_removal::stage_branch_and_worktree_removal;
mod stack_merge_detection;
pub use stack_merge_detection::{
    BoundedCommitWalk, STACK_MERGE_DETECTION_MAX_COMMITS, StackMergeDetector,
    UpstreamContentContainment, WalkedCommit, reparent_onto_merged_upstream,
};
mod stack_interop;
pub use stack_interop::{
    FOREIGN_STACK_DATABASE_MAX_BYTES, FOREIGN_STACK_JSON_MAX_BYTES, FOREIGN_STACK_MAX_BRANCHES,
    FOREIGN_STACK_MAX_PULL_REQUESTS, FOREIGN_STACK_MAX_STACKS,
    FOREIGN_STACK_PULL_REQUEST_INFO_MAX_BYTES, FOREIGN_STACK_TEXT_MAX_BYTES, ForeignStackDetection,
    ForeignStackImportRequest, StackImportPlan, confirm_foreign_stack_import, detect_foreign_stack,
    preview_foreign_stack_import,
};

mod stack_export_projection;
pub use stack_export_projection::{
    ChangeRequestKey, NativeStackFallback, NativeStackFallbackReason, ObservedChangeRequest,
    ObservedNativeStack, ObservedNativeStackMember, ObservedNativeStackRepository,
    ObservedNativeStackSupport, ObservedProviderState, ProviderRepositoryKey,
    STACK_EXPORT_MAX_OBSERVED_ITEMS, StackProviderSyncPlan, StackProviderSyncStep,
    diff_against_observed, project_for_providers,
};

#[cfg(unix)]
pub use managed_review::{
    ManagedReviewControl, ManagedReviewKey, ManagedReviewLease, ManagedReviewRemote,
    ManagedReviewRequest, ManagedReviewRoot, ensure_managed_review_repository,
    managed_review_repository_bytes, open_managed_review_repository,
    remove_managed_review_repository,
};
#[cfg(unix)]
pub use managed_review_commits::{ManagedReviewCommitDelta, managed_review_commit_nodes_since};

mod push_loss;
pub use partial_history::{explain_missing_content, history_cut};
pub use push_loss::{PUSH_LOSS_EXPANDED_LIMIT, PUSH_LOSS_LIST_LIMIT, PUSH_LOSS_MAX_COMMITS};
