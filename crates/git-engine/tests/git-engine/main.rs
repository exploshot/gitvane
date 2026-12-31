#[path = "../split_changes.rs"]
mod split_changes;
use git_engine as validation;

#[path = "../admitted_reopen_structure.rs"]
mod admitted_reopen_structure;
#[path = "../agent_snapshot.rs"]
mod agent_snapshot;
#[path = "../agent_worktrees.rs"]
mod agent_worktrees;
#[path = "../anchor_source.rs"]
mod anchor_source;
#[cfg(unix)]
#[path = "../autostash_marked_edit_twin.rs"]
mod autostash_marked_edit_twin;
#[path = "../bisect.rs"]
mod bisect;
#[cfg(unix)]
#[path = "../bisect_twin.rs"]
mod bisect_twin;
#[path = "../branch_fast_forward.rs"]
mod branch_fast_forward;
#[path = "../branch_hygiene.rs"]
mod branch_hygiene;
#[path = "../branch_integration.rs"]
mod branch_integration;
#[path = "../branch_push_target.rs"]
mod branch_push_target;
#[path = "../branch_removal.rs"]
mod branch_removal;
#[path = "../branch_rename.rs"]
mod branch_rename;
#[path = "../branch_upstream.rs"]
mod branch_upstream;
#[path = "../branches.rs"]
mod branches;
#[path = "../branches_batch.rs"]
mod branches_batch;
#[path = "../bundle.rs"]
mod bundle;
#[path = "../caller_config.rs"]
mod caller_config;
#[path = "../cancel_reads.rs"]
mod cancel_reads;
#[path = "../case_fold_data_loss.rs"]
mod case_fold_data_loss;
#[path = "../case_only_rename_abort.rs"]
mod case_only_rename_abort;
#[path = "../change_token.rs"]
mod change_token;
#[path = "../changelog.rs"]
mod changelog;
#[path = "../checkout.rs"]
mod checkout;
#[path = "../checkout_filters.rs"]
mod checkout_filters;
#[path = "../cherry_pick.rs"]
mod cherry_pick;
#[path = "../clean_filter_status.rs"]
mod clean_filter_status;
#[path = "../clone_process.rs"]
mod clone_process;
#[path = "../code_index.rs"]
mod code_index;
#[path = "../commit.rs"]
mod commit;
#[path = "../commit_graph.rs"]
mod commit_graph;
#[path = "../commit_graph_window.rs"]
mod commit_graph_window;
#[path = "../commit_heat.rs"]
mod commit_heat;
#[path = "../commit_identity.rs"]
mod commit_identity;
#[path = "../commit_message_rules.rs"]
mod commit_message_rules;
#[cfg(unix)]
#[path = "../commit_review_twin.rs"]
mod commit_review_twin;
#[path = "../commit_row_actions.rs"]
mod commit_row_actions;
#[path = "../commit_subprocess_environment.rs"]
mod commit_subprocess_environment;
#[path = "../commit_timezone.rs"]
mod commit_timezone;
#[cfg(unix)]
#[path = "../commit_twin.rs"]
mod commit_twin;
#[path = "../common/mod.rs"]
pub mod common;
#[path = "../conflicted_index_paths.rs"]
mod conflicted_index_paths;
#[path = "../conflicts.rs"]
mod conflicts;
#[path = "../conflicts_pathspec.rs"]
mod conflicts_pathspec;
#[path = "../consequences.rs"]
mod consequences;
#[path = "../credential_contract.rs"]
mod credential_contract;
#[path = "../../src/credentials.rs"]
pub mod credentials;
#[path = "../diff_cancellation.rs"]
mod diff_cancellation;
#[path = "../diff_context.rs"]
mod diff_context;
#[path = "../diff_lazy_files.rs"]
mod diff_lazy_files;
#[path = "../diff_lfs.rs"]
mod diff_lfs;
#[path = "../diff_parser.rs"]
mod diff_parser;
#[path = "../diff_renames.rs"]
mod diff_renames;
#[path = "../diff_root_commit.rs"]
mod diff_root_commit;
#[path = "../diff_stats_filters.rs"]
mod diff_stats_filters;
#[path = "../diff_stats_symlink.rs"]
mod diff_stats_symlink;
#[path = "../diff_tree_to_index.rs"]
mod diff_tree_to_index;
#[path = "../diff_tree_to_workdir.rs"]
mod diff_tree_to_workdir;
#[path = "../discard.rs"]
mod discard;
#[path = "../file_inspection.rs"]
mod file_inspection;
#[path = "../first_parent_history.rs"]
mod first_parent_history;
#[cfg(unix)]
#[path = "../forced_write_filters.rs"]
mod forced_write_filters;
#[path = "../git_subprocess_binding.rs"]
mod git_subprocess_binding;
#[path = "../gitmodules_safe_write.rs"]
mod gitmodules_safe_write;
#[path = "../graph_layout.rs"]
mod graph_layout;
#[path = "../graph_pages.rs"]
mod graph_pages;
#[path = "../history_edit.rs"]
mod history_edit;
#[path = "../history_purge.rs"]
mod history_purge;
#[path = "../history_search.rs"]
mod history_search;
#[path = "../history_stream.rs"]
mod history_stream;
#[path = "../image_blob.rs"]
mod image_blob;
#[path = "../incremental_history.rs"]
mod incremental_history;
#[path = "../index_empty_pathspec_callback.rs"]
mod index_empty_pathspec_callback;
#[path = "../index_lock_retry.rs"]
mod index_lock_retry;
#[path = "../initial_commit_graph.rs"]
mod initial_commit_graph;
#[path = "../jujutsu.rs"]
mod jujutsu;
#[path = "../lfs_fetch.rs"]
mod lfs_fetch;
#[path = "../line_staging.rs"]
mod line_staging;
#[path = "../local_check_git_cache.rs"]
mod local_check_git_cache;
#[path = "../local_check_worktree.rs"]
mod local_check_worktree;
#[path = "../local_pull_request.rs"]
mod local_pull_request;
#[path = "../local_pull_request_merge.rs"]
mod local_pull_request_merge;
#[cfg(unix)]
#[path = "../merge_cleanup_no_git.rs"]
mod merge_cleanup_no_git;
#[cfg(unix)]
#[path = "../merge_operations_twin.rs"]
mod merge_operations_twin;
#[path = "../merge_recovery.rs"]
mod merge_recovery;
#[cfg(unix)]
#[path = "../merge_review_twin.rs"]
mod merge_review_twin;
#[cfg(unix)]
#[path = "../merge_strategy_options.rs"]
mod merge_strategy_options;
#[path = "../merge_structural.rs"]
mod merge_structural;
#[cfg(unix)]
#[path = "../merge_twin.rs"]
mod merge_twin;
#[path = "../named_status.rs"]
mod named_status;
#[path = "../no_git_subprocess_structure.rs"]
mod no_git_subprocess_structure;
#[path = "../overlap.rs"]
mod overlap;
#[path = "../partial_clone_fetch.rs"]
mod partial_clone_fetch;
#[path = "../patch_apply.rs"]
mod patch_apply;
#[path = "../persisted_history_layout.rs"]
mod persisted_history_layout;
#[path = "../pinned_directory_resolution.rs"]
mod pinned_directory_resolution;
#[path = "../pre_push_hook.rs"]
mod pre_push_hook;
#[path = "../pull.rs"]
mod pull;
#[path = "../pull_request_branch.rs"]
mod pull_request_branch;
#[path = "../purge_repack.rs"]
mod purge_repack;
#[path = "../push_over_http.rs"]
mod push_over_http;
#[path = "../raw_git_paths.rs"]
mod raw_git_paths;
#[path = "../rebase_application.rs"]
mod rebase_application;
#[path = "../rebase_committer.rs"]
mod rebase_committer;
#[path = "../rebase_crash_recovery.rs"]
mod rebase_crash_recovery;
#[path = "../rebase_findings_twin.rs"]
mod rebase_findings_twin;
#[path = "../rebase_hooks.rs"]
mod rebase_hooks;
#[path = "../rebase_ignored.rs"]
mod rebase_ignored;
#[path = "../rebase_recovery.rs"]
mod rebase_recovery;
#[path = "../rebase_sequencer.rs"]
mod rebase_sequencer;
#[cfg(unix)]
#[path = "../rebase_twin.rs"]
mod rebase_twin;
#[path = "../../src/ref_prefixes.rs"]
mod ref_prefixes;
#[path = "../ref_snapshot.rs"]
mod ref_snapshot;
#[path = "../ref_write.rs"]
mod ref_write;
#[path = "../remote_guard.rs"]
mod remote_guard;
#[path = "../remote_guard_rejections.rs"]
mod remote_guard_rejections;
#[path = "../remote_show_timeout.rs"]
mod remote_show_timeout;
#[path = "../remotes.rs"]
mod remotes;
#[path = "../repository_binding.rs"]
mod repository_binding;
#[path = "../repository_discovery.rs"]
mod repository_discovery;
#[cfg(unix)]
#[path = "../rerere_twin.rs"]
mod rerere_twin;
#[path = "../reset.rs"]
mod reset;
#[cfg(unix)]
#[path = "../reset_twin.rs"]
mod reset_twin;
#[path = "../revert.rs"]
mod revert;
#[path = "../review_anchor.rs"]
mod review_anchor;
#[path = "../review_commits.rs"]
mod review_commits;
#[path = "../review_diff_evidence.rs"]
mod review_diff_evidence;
#[path = "../review_diff_lfs.rs"]
mod review_diff_lfs;
#[path = "../revision.rs"]
mod revision;
#[path = "../revision_tree_listing.rs"]
mod revision_tree_listing;
#[path = "../sha256_repository.rs"]
mod sha256_repository;
#[path = "../signing.rs"]
mod signing;
#[path = "../sparse_split_index_twin.rs"]
mod sparse_split_index_twin;
#[path = "../ssh_transport.rs"]
mod ssh_transport;
#[path = "../stack_export_projection.rs"]
mod stack_export_projection;
#[path = "../stack_graph.rs"]
mod stack_graph;
#[path = "../stack_interop_gh_stack.rs"]
mod stack_interop_gh_stack;
#[path = "../stack_interop_git_butler.rs"]
mod stack_interop_git_butler;
#[path = "../stack_interop_graphite.rs"]
mod stack_interop_graphite;
#[path = "../stack_interop_support/mod.rs"]
pub mod stack_interop_support;
#[path = "../stack_merge_detection.rs"]
mod stack_merge_detection;
#[path = "../stack_push.rs"]
mod stack_push;
#[path = "../stack_repository.rs"]
mod stack_repository;
#[path = "../stack_restack.rs"]
mod stack_restack;
#[path = "../stack_restack_renames.rs"]
mod stack_restack_renames;
#[path = "../stack_submission_plan.rs"]
mod stack_submission_plan;
#[path = "../stack_view.rs"]
mod stack_view;
#[path = "../staging.rs"]
mod staging;
#[path = "../staging_embedded_repository.rs"]
mod staging_embedded_repository;
#[path = "../staging_ignore.rs"]
mod staging_ignore;
#[path = "../staging_matches_git.rs"]
mod staging_matches_git;
#[path = "../staging_publication.rs"]
mod staging_publication;
#[path = "../staging_selection.rs"]
mod staging_selection;
#[path = "../staging_snapshot.rs"]
mod staging_snapshot;
#[path = "../stashes.rs"]
mod stashes;
#[path = "../status_matches_git.rs"]
mod status_matches_git;
#[path = "../status_read_leaves_index.rs"]
mod status_read_leaves_index;
#[path = "../structural_helper.rs"]
mod structural_helper;
#[path = "../structural_helper_sidecar.rs"]
mod structural_helper_sidecar;
#[path = "../structural_identity.rs"]
mod structural_identity;
#[path = "../structural_match.rs"]
mod structural_match;
#[path = "../structural_merge.rs"]
mod structural_merge;
#[path = "../structural_parse.rs"]
mod structural_parse;
#[path = "../structural_print.rs"]
mod structural_print;
#[path = "../structural_replay_dropped.rs"]
mod structural_replay_dropped;
#[path = "../submodule_add.rs"]
mod submodule_add;
#[path = "../submodule_review_regressions.rs"]
mod submodule_review_regressions;
#[path = "../submodules.rs"]
mod submodules;
#[path = "../subtrees.rs"]
mod subtrees;
#[path = "../suggestion_apply.rs"]
mod suggestion_apply;
#[path = "../switch.rs"]
mod switch;
#[path = "../syntax_facts.rs"]
mod syntax_facts;
#[path = "../tags.rs"]
mod tags;
#[path = "../team_document_transport.rs"]
mod team_document_transport;
#[path = "../text_table.rs"]
mod text_table;
#[path = "../tls/server.rs"]
mod tls_server;
#[path = "../transport_tls.rs"]
mod transport_tls;
#[cfg(unix)]
#[path = "../tree_merge_config_twin.rs"]
mod tree_merge_config_twin;
#[cfg(unix)]
#[path = "../tree_merge_findings_twin.rs"]
mod tree_merge_findings_twin;
#[path = "../undo_ledger.rs"]
mod undo_ledger;
#[path = "../watch_paths_recovery_roots.rs"]
mod watch_paths_recovery_roots;
#[path = "../watch_snapshot.rs"]
mod watch_snapshot;
#[path = "../workdir_paths.rs"]
mod workdir_paths;
#[path = "../working_file.rs"]
mod working_file;
#[path = "../worktree_checkout_integration.rs"]
mod worktree_checkout_integration;
#[path = "../worktree_lock_and_removal.rs"]
mod worktree_lock_and_removal;
#[path = "../worktree_safety.rs"]
mod worktree_safety;
#[path = "../worktree_wip_diff.rs"]
mod worktree_wip_diff;
#[path = "../worktrees.rs"]
mod worktrees;
