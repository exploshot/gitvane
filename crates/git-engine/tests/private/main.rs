#[path = "../../src/agent_snapshot.rs"]
mod agent_snapshot;
#[path = "../../src/agent_worktrees.rs"]
mod agent_worktrees;
#[path = "../../src/anchor_source.rs"]
mod anchor_source;
#[path = "../../src/archive.rs"]
mod archive;
#[path = "../../src/atomic_write.rs"]
mod atomic_write;
#[path = "../../src/branch_containment.rs"]
mod branch_containment;
#[path = "../../src/branch_fast_forward.rs"]
mod branch_fast_forward;
#[path = "../../src/branch_fast_forward_tip.rs"]
mod branch_fast_forward_tip;
#[path = "../../src/branch_integration.rs"]
mod branch_integration;
#[path = "../../src/branch_rename.rs"]
mod branch_rename;
#[path = "../../src/branch_upstream.rs"]
mod branch_upstream;
#[path = "../../src/branches.rs"]
mod branches;
#[path = "../../src/change_token.rs"]
mod change_token;
#[path = "../../src/changelog.rs"]
mod changelog;
#[path = "../../src/checkout.rs"]
mod checkout;
#[path = "../../src/checkout_filters.rs"]
mod checkout_filters;
pub use checkout_filters::require_unfiltered_checkout;
#[path = "../../src/cherry_pick.rs"]
mod cherry_pick;
#[cfg(unix)]
#[path = "../../src/clone_process.rs"]
mod clone_process;
#[path = "../../src/command_failure.rs"]
mod command_failure;
#[path = "../../src/commit.rs"]
mod commit;
#[path = "../../src/commit_churn.rs"]
mod commit_churn;
pub use commit_churn::commit_churn;
#[path = "../../src/commit_graph.rs"]
mod commit_graph;
#[path = "../../src/commit_heat.rs"]
mod commit_heat;
pub use commit_heat::{CommitHeat, commit_heat_batch};
#[path = "../../src/bundle.rs"]
mod bundle;
#[path = "../../src/capped_output.rs"]
mod capped_output;
#[path = "../../src/code_index.rs"]
mod code_index;
#[path = "../../src/conflicts"]
mod conflicts {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/conflicts.rs"));
}
#[path = "../../src/consequences.rs"]
mod consequences;
#[path = "../../src/credentials.rs"]
mod credentials;
#[path = "../../src/diff.rs"]
mod diff;
#[path = "../../src/diff_context.rs"]
mod diff_context;
#[path = "../../src/diff_stats.rs"]
mod diff_stats;
#[path = "../../src/file_inspection.rs"]
mod file_inspection;
#[path = "../../src/git_directory_case.rs"]
mod git_directory_case;
#[path = "../../src/git_environment.rs"]
mod git_environment;
#[path = "../../src/graph_layout.rs"]
mod graph_layout;
#[path = "../../src/graph_pages"]
mod graph_pages {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/graph_pages.rs"));
}
#[path = "../../src/history_blob_headers.rs"]
pub mod history_blob_headers;
#[path = "../../src/history_edit.rs"]
mod history_edit;
#[path = "../../src/history_purge.rs"]
pub mod history_purge;
#[path = "../../src/history_reorder.rs"]
mod history_reorder;
#[path = "../../src/history_search.rs"]
mod history_search;
mod image_blob {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/image_blob.rs"));
    mod image_blob_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/image_blob.rs"));
    }
}
#[path = "../../src/incremental_graph_layout.rs"]
mod incremental_graph_layout;
#[path = "../../src/init.rs"]
mod init;
#[path = "../../src/local_check_git_cache.rs"]
mod local_check_git_cache;
#[path = "../../src/local_check_worktree.rs"]
mod local_check_worktree;
#[path = "../../src/local_pull_request.rs"]
mod local_pull_request;
#[path = "../../src/local_pull_request_merge.rs"]
mod local_pull_request_merge;
#[cfg(unix)]
#[path = "../../src/managed_review"]
pub mod managed_review {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/managed_review.rs"));
    mod mutation_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/managed_review_mutations.rs"));
    }
    mod recovery_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/managed_review_recovery.rs"));
    }
    #[allow(dead_code)]
    mod managed_review_storage_implementation {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/managed_review/storage.rs"));
        mod tests {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/managed_review_storage.rs"));
        }
    }
}
#[cfg(unix)]
#[path = "../../src/managed_review_commits.rs"]
mod managed_review_commits;
#[path = "../../src/merge.rs"]
mod merge;
#[path = "../../src/merge_cleanup.rs"]
mod merge_cleanup;
#[path = "../../src/merge_discard.rs"]
mod merge_discard;
#[path = "../../src/merge_recovery.rs"]
mod merge_recovery;
#[path = "../../src/native_rebase.rs"]
mod native_rebase;
#[path = "../../src/network_timeouts.rs"]
pub mod network_timeouts;
#[path = "../../src/object_inspection.rs"]
mod object_inspection;
#[path = "../../src/overlap.rs"]
mod overlap;
#[path = "../../src/patch.rs"]
mod patch;
#[path = "../../src/path_identity.rs"]
mod path_identity;
#[path = "../../src/pre_push_hook.rs"]
mod pre_push_hook;
#[path = "../../src/preview_configuration_export.rs"]
mod preview_configuration_export;
#[path = "../../src/preview_snapshot.rs"]
mod preview_snapshot;
#[path = "../../src/project_config.rs"]
mod project_config;
#[path = "../../src/pull.rs"]
mod pull;
#[path = "../../src/push_target.rs"]
mod push_target;
mod rebase {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/rebase.rs"));
    mod rebase_session_lock_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/rebase_session_lock.rs"));
    }
    mod rebase_publication_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/rebase_publication.rs"));
    }
}
#[path = "../../src/ref_prefixes.rs"]
mod ref_prefixes;
#[path = "../../src/remote_guard.rs"]
mod remote_guard;
#[path = "../../src/remotes.rs"]
mod remotes;
mod repository {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/repository.rs"));
    mod repository_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/repository.rs"));
    }
}
pub use init::{INIT_OPERATION, InitRepositoryOptions, RepositoryObjectFormat, init_repository};
#[path = "../../src/repository_insights.rs"]
mod repository_insights;
#[path = "../../src/repository_unavailable.rs"]
mod repository_unavailable;
#[path = "../../src/reset.rs"]
mod reset;
#[path = "../../src/revert.rs"]
mod revert;
#[path = "../../src/review_diff.rs"]
mod review_diff;
#[path = "../../src/revision.rs"]
mod revision;
#[path = "../../src/scan_checkpoint.rs"]
mod scan_checkpoint;
#[path = "../../src/signing.rs"]
pub mod signing;
#[path = "../../src/stack_push.rs"]
mod stack_push;
#[path = "../../src/stack_submission.rs"]
mod stack_submission;
#[path = "../../src/staged_admin_removal.rs"]
mod staged_admin_removal;
#[path = "../../src/staged_directory_removal.rs"]
pub mod staged_directory_removal;
#[path = "../../src/staging.rs"]
mod staging;
#[path = "../../src/stash"]
mod stash {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/stash/mod.rs"));
    #[allow(dead_code)]
    mod stash_identity_implementation {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/stash/locked.rs"));
        mod tests {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/stash_identity.rs"));
        }
    }
}
#[path = "../../src/status.rs"]
mod status;
#[path = "../../src/structural_helper.rs"]
pub mod structural_helper;
#[path = "../../src/structural_identity.rs"]
pub mod structural_identity;
#[path = "../../src/structural_match.rs"]
pub mod structural_match;
#[path = "../../src/structural_merge.rs"]
pub mod structural_merge;
#[path = "../../src/structural_parse.rs"]
pub mod structural_parse;
#[path = "../../src/structural_policy.rs"]
pub mod structural_policy;
#[path = "../../src/structural_print.rs"]
pub mod structural_print;
#[path = "../../src/structural_replay.rs"]
pub mod structural_replay;
#[path = "../../src/submodule_removal.rs"]
mod submodule_removal;
#[path = "../../src/tree_search.rs"]
mod tree_search;
pub use code_index::{BlobSymbol, CODE_INDEX_MAX_BLOB_BYTES, SymbolKind, blob_symbols};
pub use structural_policy::StructuralPolicy;
mod ref_transaction {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/ref_transaction.rs"));
    #[cfg(unix)]
    mod ref_transaction_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/ref_transaction.rs"));
    }
}
#[path = "../../src/ref_write.rs"]
mod ref_write;
#[path = "../../src/submodules"]
mod submodules {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/submodules/mod.rs"));
    #[allow(dead_code)]
    mod submodule_dirty_implementation {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/submodules/dirty.rs"));
        mod tests {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/submodule_dirty.rs"));
        }
    }
}
#[path = "../../src/suggestion_apply.rs"]
mod suggestion_apply;
#[path = "../../src/team_document_refs.rs"]
mod team_document_refs;
pub use suggestion_apply::apply_suggestion;
#[path = "../../src/subtrees"]
mod subtrees {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/subtrees/mod.rs"));
    #[allow(dead_code)]
    mod subtree_fetch_implementation {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/subtrees/mutation.rs"));
        mod tests {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/subtree_fetch.rs"));
        }
    }
}
#[path = "../../src/tag_sort.rs"]
mod tag_sort;
#[path = "../../src/tags.rs"]
mod tags;
mod validation {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/validation.rs"));
    mod validation_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/validation.rs"));
    }
}
#[path = "../../src/watch_paths.rs"]
mod watch_paths;
#[path = "../../src/workdir_paths.rs"]
mod workdir_paths;
#[path = "../../src/working_file.rs"]
mod working_file;
#[path = "../../src/worktrees.rs"]
mod worktrees;

pub use agent_snapshot::{
    AgentSnapshotSession, HarvestedRef, MICROVM_WORKTREE_GIT_DIRECTORY, ObjectSnapshot,
    create_agent_object_snapshot, discard_unstarted_microvm_worktree_gitdir, harvest_microvm_ref,
    reconcile_microvm_worktree_gitdir, stage_microvm_worktree_gitdir,
};
pub use agent_worktrees::{
    AGENT_WORKTREE_DIRECTORY, AgentWorktreeIdentity, AgentWorktreeInspection, AgentWorktreeRemoval,
    GUEST_SETUP_MERGE_BUILDING, GUEST_SETUP_MERGE_DELETE, GUEST_SETUP_MERGE_INSTALL,
    GUEST_SETUP_MERGE_NEXT, GUEST_SETUP_MERGE_OLD, GUEST_SETUP_MERGE_READY,
    GUEST_SETUP_MERGE_SETTLED, GUEST_SETUP_MERGE_STAGE_PREFIX, agent_worktree_path,
    committed_agent_worktree_head, create_agent_worktree, create_private_builder_worktree,
    identify_agent_worktree, inspect_agent_worktree, inspect_agent_worktree_pinned,
    position_agent_worktree, recover_agent_worktree_microvm_gitdir, refuse_filtered_agent_worktree,
    remove_clean_agent_worktree, remove_terminal_agent_worktree, validate_agent_worktree_directory,
};
pub use archive::{ArchiveFormat, MAX_ARCHIVE_BYTES, archive_tree};
pub use branch_containment::{list_branch_remote_containment, list_branches_containing};
pub use branch_fast_forward::fast_forward_branch;
pub use branch_hygiene::protected_worktree_base_branches;
pub use branch_integration::{
    abort_branch_integration_merge, abort_branch_integration_rebase,
    continue_branch_integration_merge, continue_branch_integration_rebase,
    get_branch_integration_conflicts, integrate_branches, list_branch_integration_moved_commits,
    list_branch_integration_sessions, preview_branch_integration,
    preview_branch_integration_scoped, preview_undo_branch_integration,
    resolve_branch_integration_conflicts, undo_branch_integration,
};
pub use branch_rename::rename_branch;
pub use branch_upstream::set_branch_upstream;
pub use branches::{list_branch_refs, list_branch_refs_bounded, list_branches_with_checkpoint};
pub use bundle::{bundle_create, bundle_fetch, bundle_verify};
pub use change_token::{get_checkout_change_token, get_repository_change_token};
pub use changelog::{ChangelogCommit, read_changelog_commits};
pub use checkout::inspect_context_target;
pub use checkout::{checkout_branch, checkout_commit, create_branch, delete_branch};
pub use cherry_pick::{
    OPERATION as CHERRY_PICK_OPERATION, abort_cherry_pick, cherry_pick_commits,
    cherry_pick_in_progress, continue_cherry_pick, skip_cherry_pick,
};
#[cfg(unix)]
pub use clone_process::{CloneCancelHandle, CloneProcess, GIT_PROGRAM};
pub use commit::{
    amend_commit, author_signature_at, create_commit, current_author_signature, get_commit_identity,
};
pub use commit_graph::{
    CommitGraphBuild, CommitGraphRefSnapshot, CommitGraphSeedTip, INITIAL_COMMIT_GRAPH_NODES,
    MAX_COMMIT_GRAPH_NODES, capture_commit_graph_refs, capture_commit_graph_refs_bounded,
    capture_commit_graph_refs_filtered, capture_commit_graph_refs_for_log, get_commit_graph,
    get_commit_graph_from_snapshot, get_commit_graph_from_snapshot_with_cache,
    get_initial_commit_graph_from_snapshot_with_cache,
};
pub use conflicts::{
    MAX_CONFLICT_RESOLUTIONS, MAX_MERGED_CONFLICT_BATCH_BYTES, MAX_MERGED_CONFLICT_CONTENT_BYTES,
    get_merge_conflicts, resolve_merge_conflicts, resolve_merge_conflicts_pinned,
    seal_conflict_agent_bundle, validate_conflict_resolutions,
};
pub use consequences::preview_destructive_operation;
pub use credentials::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential,
    MissingCredentialSource, RemoteIdentity, RemoteIntent, RemoteScheme, RepositoryCredentials,
    SecretBytes, SshTransport, UNSUPPORTED_REMOTE_SCHEME,
};
pub use diff::{
    diff_tree_to_tree, get_diff, get_diff_file, get_diff_file_with_checkpoint,
    get_diff_path_whitespace_with_checkpoint, get_diff_with_checkpoint, get_diff_with_progress,
    get_worktree_wip_diff, get_worktree_wip_diff_with_checkpoint,
    get_worktree_wip_diff_with_progress, list_diff_files, list_diff_files_filtered,
    list_diff_files_filtered_with_checkpoint, list_diff_files_filtered_with_progress,
    select_diff_file, staged_paths,
};
pub use diff_context::get_diff_context;
pub use diff_stats::{MAX_STATS_PATHS, get_diff_file_stats, get_diff_file_stats_with_checkpoint};
pub use file_inspection::{
    file_at_revision, file_blame, file_history, file_history_with_index, list_files,
};
pub use git_environment::GitEnvironmentPolicy;
pub use graph_layout::layout_commits;
pub use graph_pages::{
    GraphPageLimits, GraphPageSession, GraphPageStore, GraphParentWalkOptions, GraphRenderState,
    LogFilter, LogPageSelection, MAX_STREAMED_LOG_CURSOR_BYTES, RenderedGraphPage, StockLogOptions,
    capture_graph_render_state, capture_streamed_log_selection, render_graph_page_with_details,
    render_graph_page_with_input_state, render_stock_log,
};
pub use history_edit::{apply_history_edit, preview_drop_commit};
pub use history_reorder::history_reorder_preflight;
pub use history_search::{
    MAX_HISTORY_SEARCH_COMMITS, MAX_HISTORY_SEARCH_HITS, MAX_HISTORY_SEARCH_SUMMARY_CHARS,
    MIN_OID_PREFIX_CHARS, search_history,
};
pub use image_blob::{MAX_IMAGE_BLOB_BYTES, read_image_blob};
pub use incremental_graph_layout::IncrementalGraphLayout;
pub use local_check_git_cache::stage_local_check_git_revision;
pub use local_check_worktree::{
    LOCAL_CHECK_WORKTREE_ROOT_PREFIX, LocalCheckWorktree, create_local_check_worktree,
    preview_source_context, recover_local_check_worktree,
};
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
    MAX_LOCAL_MERGE_CHECK_NAME_BYTES, MAX_LOCAL_MERGE_CONFLICT_PATH_BYTES,
    MAX_LOCAL_MERGE_CONFLICT_PATHS, MAX_LOCAL_MERGE_FAILED_CHECKS, MAX_LOCAL_MERGE_INDEX_ENTRIES,
    MAX_LOCAL_MERGE_MESSAGE_BYTES, MAX_LOCAL_MERGE_TARGET_BRANCH_BYTES,
    MAX_LOCAL_MERGE_WORKTREE_STATUS_ENTRIES, MAX_LOCAL_MERGE_WORKTREES,
    MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest, merge_local_pull_request,
    merge_local_pull_request_on_target_with_rendezvous, merge_local_pull_request_with_rendezvous,
};
pub use merge::{
    MergeOutcome, MergeStatus, abort_merge, continue_merge, start_fast_forward_merge, start_merge,
    structurally_resolved_merge_paths,
};
pub use merge_cleanup::{
    BranchCleanupCondition, BranchCleanupPreflight, MergeCleanupCandidate, abandon_merge_cleanup,
    cleanup_branch, cleanup_merged_branch, clear_merge_cleanup_record, merge_cleanup_candidate,
    read_merge_cleanup_record, record_merge_cleanup, validate_merge_cleanup_branch,
};
#[cfg(unix)]
pub use merge_cleanup::{
    merge_cleanup_journal_path, move_merge_cleanup_recovery_with, recovery_checkout_with,
    remove_merge_cleanup_snapshot_with, stage_merge_cleanup_worktree_with,
};
pub use merge_discard::MERGE_DISCARD_WORKING_PATCH;
pub use merge_recovery::{
    abort_merge_recovery, discard_merge_recovery, merge_recovery_state, resume_merge,
};
pub use native_rebase::{
    abort_native_rebase, continue_native_rebase, run_native_rebase, run_native_rebase_onto,
    skip_native_rebase,
};
pub use object_inspection::{ObjectRead, read_object};
pub use overlap::{
    BoundedChangedRanges, MAX_OVERLAP_FILES, MAX_OVERLAP_RANGES_PER_FILE, changed_ranges_bounded,
};
pub use patch::{HunkRange, MAX_PATCH_BYTES, apply_patch, create_patch_from_commit, revert_hunk};
pub use path_identity::{is_raw_path_identity, literal_path_identity};
pub use preview_configuration_export::export_preview_configuration_file;
pub use preview_snapshot::{
    PREVIEW_SNAPSHOT_ROOT, PreviewSnapshot, materialize_preview_revision,
    materialize_preview_revision_with_record, recover_preview_snapshot,
};
pub use project_config::{read_project_file, write_project_files};
pub use pull::{
    PullCheckpoint, configured_pull_policy, pull_branch,
    pull_branch_aborting_conflicts_with_checkpoint, pull_branch_with_checkpoint, pull_remote_name,
};
pub use push_target::{configured_push_target, publish_push_target, reject_push_mapped_remote};
#[cfg(unix)]
pub use rebase::verify_retained_rebase_sequencer_directory;
#[cfg(unix)]
pub use rebase::verify_retained_rebase_sequencer_identity;
pub use rebase::{
    abort_rebase, build_rebase_plan, cleanup_rebase_session, continue_rebase_plan,
    execute_rebase_plan, is_retained_rebase_sequencer_path, list_rebase_recoveries,
    parse_rebase_plan, rebase_availability,
};
pub use ref_write::{delete_ref, set_ref};
pub use remote_guard::{is_scp_like_remote_url, validated_fetch_refspec};
pub use remotes::{
    DeleteRemoteBranchOutcome, DeleteRemoteBranchRequest, FetchOutcome, FetchRequest, PushDecision,
    PushOutcome, PushRefspecRequest, PushRequest, RefUpdate, RemoteEntry, RemoteMutationOutcome,
    RemotePushUrl, RemoteShowOutcome, RemoteTrackingSnapshot, RemoteTrackingSnapshotOutcome,
    RemoteUrlViews, ReviewCommitFetch, TransportCheckpointPhase, add_remote,
    capture_remote_tracking_snapshot, configured_fetch_refspecs,
    configured_remote_credential_identity, delete_remote_branch,
    delete_remote_branch_with_checkpoint, fetch_missing_review_commits,
    fetch_preserves_local_branches, fetch_remote, fetch_remote_with_checkpoint,
    list_remote_push_urls, list_remote_url_views, list_remote_url_views_pinned, list_remotes,
    missing_review_commits, push_branch, push_branch_with_checkpoint, push_refspec_with_checkpoint,
    remote_credential_identity, remote_tip, remove_remote, rename_remote, show_remote,
    ssh_login_user,
};
pub use repository::{
    RepositoryMetadata, configure_repository_selection, discover_repository_root,
    linked_worktree_registration_intact, repository_identity, repository_metadata,
    status_relative_paths, take_read_open_time, with_child_repository_binding,
    with_repository_binding,
};
#[cfg(unix)]
pub use repository::{
    confirm_pinned_directory_path, pinned_directory_path, repository_metadata_with_common_pin,
};
pub use repository_insights::{
    COUPLING_FILE_CAP, COUPLING_WINDOW, CouplingWalk, coupling_commits, coupling_head,
};
pub use repository_unavailable::{git_directory_unavailable_reason, repository_unavailable_reason};
pub use reset::{reset_branch, reset_hard_consequence, reset_holder};
pub use revert::{
    abort_revert, continue_revert, revert_commit, revert_commit_aborting_conflicts,
    revert_commit_consequence, revert_no_commit,
};
pub use review_diff::{
    MAX_REVIEW_DIFF_PATCH_BYTES, REVIEW_COPY_SIMILARITY_THRESHOLD, REVIEW_DIFF_SIMILARITY_POLICY,
    REVIEW_RENAME_SIMILARITY_THRESHOLD, REVIEW_SIMILARITY_SOURCE_LIMIT, ReviewDiffCompatibleFile,
    ReviewDiffEofMarkerEvidence, ReviewDiffFileEvidence, ReviewDiffHunkEvidence,
    ReviewDiffInventoryFile, ReviewDiffLineEvidence, ReviewDiffLineOrigin, ReviewDiffPatchEvidence,
    ReviewDiffPatchUnavailableReason, ReviewDiffSimilarityPolicy, checked_review_file_diff,
    exact_tree_to_tree_review_evidence, review_commit_pair_present,
};
pub use revision::{
    FirstParentCommit, FirstParentWindow, first_parent_root, first_parent_window, is_ancestor,
    resolve_head_commit, resolve_merge_base, resolve_revision,
};
pub use signing::{get_signing_settings, set_global_signing_value};
pub use stack_push::{
    SubmissionLeasePushOutcome, decide_submission_lease, lease_push_submission_layer,
    observe_remote_branch_tips,
};
pub use stack_submission::{
    SubmissionCreateTarget, plan_stack_subtree_submission_for_creation,
    verify_submission_preview_is_current_for_creation,
};
pub use staging::{
    discard_hunk, ignore_file, restore_paths, stage_file, stage_hunk, unstage_file, unstage_hunk,
};
pub use stash::{
    StashShowConfig, apply_stash, drop_stash, list_stashes, pop_stash, save_stash,
    stash_show_config, stash_show_patch,
};
pub use status::{
    InProgressOperations, MAX_STATUS_SNAPSHOT_HASH_BYTES, MAX_STATUS_SNAPSHOT_PATHS,
    STATUS_RUN_DEADLINE, StatusIdentity, StatusSnapshot, get_repository_status,
    get_repository_status_with_checkpoint, get_status_snapshot,
    get_status_snapshot_with_checkpoint, ignored_worktree_top_level_paths, in_progress_operations,
};
pub use submodules::{
    checkout_submodule_commit, init_submodule, inspect_submodule, list_submodules,
    remove_submodule, submodule_credential_identity, submodule_refusal_text,
    submodule_update_source, sync_submodule_url, update_submodule_to_recorded_commit,
    update_submodule_with_credentials,
};
pub use subtrees::{
    SubtreeSource, add_subtree, add_subtree_with_remote, list_subtrees, pull_subtree,
    pull_subtree_with_remote, push_subtree_with_remote, subtree_push_credential_identity,
    subtree_source,
};
pub use tags::{create_tag, delete_tag, list_tags};
pub use team_document_refs::{
    Converged, MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH, SkippedTeamDocumentRef, TeamDocumentReads,
    TeamDocumentUpdate, fetch_team_documents, publish_team_document, push_team_document,
    read_team_document_updates, seed_team_document_ref, validated_team_document_identifier,
};
pub use tree_search::{
    GrepMatch, GrepReport, MAX_GREP_MATCHES, MAX_TREE_ENTRIES, TreeEntry, TreeScan, grep_tree,
    list_tree, scan_tree,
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
    MAX_EDIT_BYTES, WorkingFileInspection, inspect_working_file, read_working_file,
    save_working_file,
};
pub use worktrees::{
    BranchStart, MAX_WORKTREE_STATE_PATHS, StagedPathOutcome, StagedPathReason, StagedPathStatus,
    WorktreeBranch, WorktreePlacement, WorktreePruneResult, WorktreeStatusReader,
    add_detached_worktree, add_worktree, add_worktree_at_revision,
    add_worktree_at_revision_with_placement, add_worktree_from_start,
    add_worktree_from_start_with_placement, add_worktree_with_placement, current_worktree_branch,
    current_worktree_path, get_worktree_state, get_worktree_states_with_hook, list_worktrees,
    preview_worktree_removal_with_branch, prune_worktrees, remove_worktree,
    remove_worktree_registration, remove_worktree_with_branch, set_worktree_lock,
    validate_worktree_state_paths,
};

#[path = "../../src/history_stream.rs"]
mod history_stream;
#[cfg(unix)]
mod history_topology {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/history_topology.rs"));
    mod history_topology_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/history_topology.rs"));
    }
}
pub use history_stream::{
    CommitHistorySnapshot, cached_history_matches, capture_commit_history_snapshot,
    capture_commit_history_snapshot_trusting, capture_first_window_preview, preserved_tip_history,
    stream_commit_history, stream_commit_history_from_cache, stream_commit_history_with_membership,
    stream_commit_history_with_progress, stream_first_parent_history,
};

#[path = "../../src/watch_snapshot.rs"]
mod watch_snapshot;
pub use watch_snapshot::{
    RepositoryWatchSnapshot, RepositoryWatchSnapshotReader, repository_watch_snapshot,
};

#[path = "../../src/index_lock_retry.rs"]
mod index_lock_retry;
pub use index_lock_retry::SystemIndexLockWait;
pub use staging::{
    StagePathspecOutcome, StagePathspecWarning, intent_to_add_paths_with_retry,
    rooted_pathspec_magic, stage_file_with_retry, stage_pathspec_with_retry,
    unstage_file_with_retry, unstage_paths_with_retry,
};

#[path = "../../src/mode_evidence.rs"]
mod mode_evidence;

#[path = "../../src/checkout_reservations.rs"]
mod checkout_reservations;

pub use anchor_source::{
    MAX_BLOB_TEXT_BYTES, MAX_MANIFEST_BLOB_BYTES, MAX_MANIFEST_MATCHES, MAX_MANIFEST_TREE_DEPTH,
    MAX_MANIFEST_TREE_ENTRIES_WALKED, RevisionBlobReader, RevisionBlobSource, RevisionTreeListing,
    RevisionTreeListingTruncation, VENDORED_TREE_DIRECTORY_NAMES,
};

#[path = "../../src/review_anchor.rs"]
mod review_anchor;
pub use review_anchor::{
    AnchorReconciliationRequest, AnchorRequest, MAX_ANCHOR_SPAN_LINES, MAX_REVISION_LINES,
    RevisionText, build_anchor, reconcile_anchor,
};

#[path = "../../src/stack_graph.rs"]
mod stack_graph;
pub use stack_graph::{
    BlockedJoin, CommitAncestry, JoinGateQuery, JoinMergeGate, JoinSecondaryParent,
    STACK_MAX_EDGES, STACK_MAX_NODES, ValidatedStack, reconcile_stack, stack_subtree_branches,
    validate_stack, validate_stack_membership, validated_branch_name,
};

#[path = "../../src/stack_navigation.rs"]
mod stack_navigation;
pub use stack_navigation::stack_navigation_view;

#[path = "../../src/stack_restack"]
mod stack_restack {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/stack_restack/mod.rs"));
    #[allow(dead_code)]
    mod stack_restack_checkout_implementation {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/stack_restack/refs.rs"));
        #[cfg(target_os = "macos")]
        mod tests {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/stack_restack_checkout.rs"));
        }
    }
    #[allow(dead_code)]
    mod stack_restack_replay_implementation {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/stack_restack/replay.rs"));
        mod tests {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/stack_restack_replay.rs"));
        }
    }
}
#[path = "../../src/stack_restore_points.rs"]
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

#[path = "../../src/stack_plan.rs"]
mod stack_plan;
#[path = "../../src/stack_repository.rs"]
mod stack_repository;
#[path = "../../src/stack_view.rs"]
mod stack_view;
pub use stack_plan::{MaterializedStackBranch, StackPlanSource, materialize_stack_plan};
pub use stack_repository::{
    ProviderBaseLink, RejectedStackCandidate, STACK_ANCESTRY_MAX_COMMITS,
    STACK_DISCOVERY_MAX_BRANCHES, StackDiscovery, StackRepository,
};
pub use stack_view::read_stack_branch_summaries;

#[path = "../../src/branch_hygiene.rs"]
mod branch_hygiene;
pub use branch_hygiene::{
    BRANCH_HYGIENE_MAX_BRANCHES, BRANCH_HYGIENE_MAX_WALK_COMMITS, BRANCH_HYGIENE_MAX_WORKTREES,
    BranchHygieneLimits, LocalBranchScan, branch_divergences, branch_tip_activity,
    classify_local_branch, linked_worktree_admin_is_fresh, scan_local_branches,
};
#[path = "../../src/branch_removal.rs"]
mod branch_removal;
pub use branch_removal::{
    BRANCH_REMOVAL_BACKUP_REF_PREFIX, BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH,
    delete_branch_if_tip, remove_branch_and_worktree, undo_branch_removal,
};
#[path = "../../src/stack_merge_detection.rs"]
mod stack_merge_detection;
pub use stack_merge_detection::{
    BoundedCommitWalk, STACK_MERGE_DETECTION_MAX_COMMITS, StackMergeDetector,
    UpstreamContentContainment, WalkedCommit, reparent_onto_merged_upstream,
};
#[path = "../../src/stack_interop/mod.rs"]
mod stack_interop;
pub use stack_interop::{
    FOREIGN_STACK_DATABASE_MAX_BYTES, FOREIGN_STACK_JSON_MAX_BYTES, FOREIGN_STACK_MAX_BRANCHES,
    FOREIGN_STACK_MAX_PULL_REQUESTS, FOREIGN_STACK_MAX_STACKS,
    FOREIGN_STACK_PULL_REQUEST_INFO_MAX_BYTES, FOREIGN_STACK_TEXT_MAX_BYTES, ForeignStackDetection,
    ForeignStackImportRequest, StackImportPlan, confirm_foreign_stack_import, detect_foreign_stack,
    preview_foreign_stack_import,
};

#[path = "../../src/stack_export_projection.rs"]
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
