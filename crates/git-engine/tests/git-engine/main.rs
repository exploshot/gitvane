#[path = "../admitted_reopen_structure.rs"]
mod admitted_reopen_structure;
#[path = "../agent_snapshot.rs"]
mod agent_snapshot;
#[path = "../agent_worktrees.rs"]
mod agent_worktrees;
#[path = "../anchor_source.rs"]
mod anchor_source;
#[path = "../atomic_publication_contract.rs"]
mod atomic_publication_contract;
#[path = "../bare_remote_fixture.rs"]
mod bare_remote_fixture;
#[path = "../batched_revision_reader.rs"]
mod batched_revision_reader;
#[path = "../branch_fast_forward.rs"]
mod branch_fast_forward;
#[path = "../branch_hygiene.rs"]
mod branch_hygiene;
#[path = "../branch_integration.rs"]
mod branch_integration;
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
#[path = "../branches_tag_targets.rs"]
mod branches_tag_targets;
#[path = "../bundle.rs"]
mod bundle;
#[path = "../caller_config.rs"]
mod caller_config;
#[path = "../cancel_reads.rs"]
mod cancel_reads;
#[path = "../canonical_oid_validation.rs"]
mod canonical_oid_validation;
#[path = "../../src/capped_output.rs"]
mod capped_output;
#[path = "../change_token.rs"]
mod change_token;
#[path = "../changelog.rs"]
mod changelog;
#[path = "../checkout.rs"]
mod checkout;
#[path = "../checkout_filters.rs"]
mod checkout_filters;
#[path = "../checkout_racy_status_read.rs"]
mod checkout_racy_status_read;
#[path = "../cherry_pick.rs"]
mod cherry_pick;
#[path = "../clean_filter_status.rs"]
mod clean_filter_status;
#[path = "../cleanup_structure.rs"]
mod cleanup_structure;
#[path = "../clone_process.rs"]
mod clone_process;
#[path = "../code_index.rs"]
mod code_index;
#[path = "../commit.rs"]
mod commit;
#[path = "../commit_graph.rs"]
mod commit_graph;
#[path = "../commit_graph_order_cap.rs"]
mod commit_graph_order_cap;
#[path = "../commit_graph_window.rs"]
mod commit_graph_window;
#[path = "../commit_heat.rs"]
mod commit_heat;
#[path = "../commit_hook_output.rs"]
mod commit_hook_output;
#[path = "../commit_identity.rs"]
mod commit_identity;
#[path = "../commit_process_dates.rs"]
mod commit_process_dates;
#[path = "../commit_row_actions.rs"]
mod commit_row_actions;
#[path = "../commit_subprocess_environment.rs"]
mod commit_subprocess_environment;
#[path = "../commit_timezone.rs"]
mod commit_timezone;
#[path = "../common/mod.rs"]
pub mod common;
#[path = "../conflict_checkout_safety.rs"]
mod conflict_checkout_safety;
#[path = "../conflict_collector_structure.rs"]
mod conflict_collector_structure;
#[path = "../conflict_read_structure.rs"]
mod conflict_read_structure;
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
#[path = "../diff_context_missing_subtree.rs"]
mod diff_context_missing_subtree;
#[path = "../diff_lazy_files.rs"]
mod diff_lazy_files;
#[path = "../diff_parser.rs"]
mod diff_parser;
#[path = "../diff_progress.rs"]
mod diff_progress;
#[path = "../diff_renames.rs"]
mod diff_renames;
#[path = "../diff_root_commit.rs"]
mod diff_root_commit;
#[path = "../diff_stats_batch.rs"]
mod diff_stats_batch;
#[path = "../diff_stats_filters.rs"]
mod diff_stats_filters;
#[path = "../diff_stats_symlink.rs"]
mod diff_stats_symlink;
#[path = "../diff_tree_to_workdir.rs"]
mod diff_tree_to_workdir;
#[path = "../e2e_fixtures.rs"]
mod e2e_fixtures;
#[path = "../file_inspection.rs"]
mod file_inspection;
#[path = "../first_parent_history.rs"]
mod first_parent_history;
#[allow(dead_code)]
#[path = "../../src/git_directory_case.rs"]
mod git_directory_case;
#[path = "../git_subprocess_binding.rs"]
mod git_subprocess_binding;
#[path = "../gitmodules_safe_write.rs"]
mod gitmodules_safe_write;
#[path = "../graph_cursor_key_publication.rs"]
mod graph_cursor_key_publication;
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
#[path = "../hunk_identity_scaling.rs"]
mod hunk_identity_scaling;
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
#[path = "../managed_review.rs"]
mod managed_review;
#[path = "../unit/merge_cleanup.rs"]
mod merge_cleanup_unit;
#[path = "../merge_output_limit.rs"]
mod merge_output_limit;
#[path = "../merge_recovery.rs"]
mod merge_recovery;
#[path = "../merge_structural.rs"]
mod merge_structural;
#[path = "../mode_evidence.rs"]
mod mode_evidence;
#[path = "../network_timeouts.rs"]
mod network_timeouts;
#[path = "../overlap.rs"]
mod overlap;
#[path = "../patch_apply.rs"]
mod patch_apply;
#[allow(dead_code)]
#[path = "../../src/path_identity.rs"]
mod path_identity;
#[path = "../persisted_history_layout.rs"]
mod persisted_history_layout;
#[path = "../pinned_directory_resolution.rs"]
mod pinned_directory_resolution;
#[path = "../pre_push_hook.rs"]
mod pre_push_hook;
#[path = "../pull.rs"]
mod pull;
#[path = "../raw_git_paths.rs"]
mod raw_git_paths;
#[path = "../rebase_application.rs"]
mod rebase_application;
#[path = "../rebase_committer.rs"]
mod rebase_committer;
#[path = "../rebase_hooks.rs"]
mod rebase_hooks;
#[path = "../rebase_ignored.rs"]
mod rebase_ignored;
#[path = "../rebase_recovery.rs"]
mod rebase_recovery;
#[path = "../rebase_sequencer.rs"]
mod rebase_sequencer;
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
#[path = "../remote_show_output_limit.rs"]
mod remote_show_output_limit;
#[path = "../remote_show_timeout.rs"]
mod remote_show_timeout;
#[path = "../remotes.rs"]
mod remotes;
#[path = "../repository_binding.rs"]
mod repository_binding;
#[path = "../repository_discovery.rs"]
mod repository_discovery;
#[path = "../repository_insights.rs"]
mod repository_insights;
#[path = "../reset.rs"]
mod reset;
#[path = "../revert.rs"]
mod revert;
#[path = "../review_anchor.rs"]
mod review_anchor;
#[path = "../review_commits.rs"]
mod review_commits;
#[path = "../review_diff_evidence.rs"]
mod review_diff_evidence;
#[path = "../review_diff_scale.rs"]
mod review_diff_scale;
#[path = "../revision.rs"]
mod revision;
#[path = "../revision_tree_listing.rs"]
mod revision_tree_listing;
#[path = "../scan_checkpoint.rs"]
mod scan_checkpoint;
#[path = "../script_fixture.rs"]
mod script_fixture;
#[path = "../seed_header_snapshot.rs"]
mod seed_header_snapshot;
#[path = "../sha256_repository.rs"]
mod sha256_repository;
#[path = "../shared_output_reader.rs"]
mod shared_output_reader;
#[path = "../signing.rs"]
mod signing;
#[path = "../ssh_terminal_handoff.rs"]
mod ssh_terminal_handoff;
#[path = "../ssh_transport.rs"]
mod ssh_transport;
#[path = "../stack_acceptance_fixtures/mod.rs"]
mod stack_acceptance_fixtures;
#[path = "../stack_acceptance_matrix.rs"]
mod stack_acceptance_matrix;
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
#[path = "../staging_publication.rs"]
mod staging_publication;
#[path = "../staging_selection.rs"]
mod staging_selection;
#[path = "../staging_snapshot.rs"]
mod staging_snapshot;
#[path = "../stashes.rs"]
mod stashes;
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
#[path = "../submodule_gitdir_metadata.rs"]
mod submodule_gitdir_metadata;
#[path = "../submodule_review_regressions.rs"]
mod submodule_review_regressions;
#[path = "../submodules.rs"]
mod submodules;
#[path = "../subtrees.rs"]
mod subtrees;
#[path = "../suggestion_apply.rs"]
mod suggestion_apply;
#[path = "../tags.rs"]
mod tags;
#[path = "../team_document_size_cap.rs"]
mod team_document_size_cap;
#[path = "../team_document_transport.rs"]
mod team_document_transport;
#[path = "../transport_tls.rs"]
mod transport_tls;
#[allow(dead_code)]
#[path = "../../src/validation.rs"]
mod validation;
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
#[path = "../worktree_hook_compatibility.rs"]
mod worktree_hook_compatibility;
#[path = "../worktree_lock_and_removal.rs"]
mod worktree_lock_and_removal;
#[path = "../worktree_wip_diff.rs"]
mod worktree_wip_diff;
#[path = "../worktrees.rs"]
mod worktrees;
