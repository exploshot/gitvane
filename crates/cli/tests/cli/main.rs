#[path = "../account_model_shape.rs"]
mod account_model_shape;
#[path = "../account_provider_map_shape.rs"]
mod account_provider_map_shape;
#[path = "../accounts_issues.rs"]
mod accounts_issues;
#[path = "../agent_bus_interaction.rs"]
mod agent_bus_interaction;
#[path = "../agent_conflict_interaction.rs"]
mod agent_conflict_interaction;
#[path = "../agent_interaction.rs"]
mod agent_interaction;
#[path = "../agent_lease.rs"]
mod agent_lease;
#[path = "../agent_runs.rs"]
mod agent_runs;
#[path = "../agent_settings.rs"]
mod agent_settings;
#[path = "../agent_tool_interaction.rs"]
mod agent_tool_interaction;
#[path = "../agent_tooling_error_redaction.rs"]
mod agent_tooling_error_redaction;
#[path = "../ai_consent.rs"]
mod ai_consent;
#[path = "../bisect.rs"]
mod bisect;
#[path = "../branch.rs"]
mod branch;
#[path = "../branch_hygiene_leases.rs"]
mod branch_hygiene_leases;
#[path = "../branch_integration.rs"]
mod branch_integration;
#[path = "../bundle.rs"]
mod bundle;
#[path = "../cat_file.rs"]
mod cat_file;
#[path = "../changelog.rs"]
mod changelog;
#[path = "../checkout.rs"]
mod checkout;
#[path = "../checks.rs"]
mod checks;
#[path = "../cherry_pick.rs"]
mod cherry_pick;
#[path = "../ci_insights.rs"]
mod ci_insights;
#[path = "../cli.rs"]
mod cli;
#[path = "../code.rs"]
mod code;
#[path = "../code_note_terminal.rs"]
mod code_note_terminal;
#[path = "../commit.rs"]
mod commit;
#[path = "../commit_git_parity.rs"]
mod commit_git_parity;
#[path = "../commit_suggest.rs"]
mod commit_suggest;
#[path = "../common/mod.rs"]
mod common;
#[path = "../concurrent_linked_commits.rs"]
mod concurrent_linked_commits;
#[path = "../conflicts.rs"]
mod conflicts;
#[path = "../daemon_mutation_limit.rs"]
mod daemon_mutation_limit;
#[path = "../daemon_token.rs"]
mod daemon_token;
#[path = "../diff.rs"]
mod diff;
#[path = "../diff_git_parity.rs"]
mod diff_git_parity;
#[path = "../e2e_guard.rs"]
mod e2e_guard;
#[path = "../explain.rs"]
mod explain;
#[cfg(target_os = "linux")]
#[path = "../feedback.rs"]
mod feedback;
#[path = "../fetch.rs"]
mod fetch;
#[path = "../file_inspection.rs"]
mod file_inspection;
#[path = "../file_open_reveal.rs"]
mod file_open_reveal;
#[path = "../flow.rs"]
mod flow;
#[path = "../git_editing.rs"]
mod git_editing;
#[path = "../global_args.rs"]
mod global_args;
#[path = "../graph.rs"]
mod graph;
#[path = "../grep.rs"]
mod grep;
#[path = "../history.rs"]
mod history;
#[path = "../init.rs"]
mod init;
#[path = "../interface_scale_settings.rs"]
mod interface_scale_settings;
#[path = "../interrupted.rs"]
mod interrupted;
#[path = "../issue_browse.rs"]
mod issue_browse;
#[path = "../jira_commands.rs"]
mod jira_commands;
#[path = "../job.rs"]
mod job;
#[path = "../job_remote.rs"]
mod job_remote;
#[path = "../language.rs"]
mod language;
#[path = "../lease.rs"]
mod lease;
#[path = "../lease_repair.rs"]
mod lease_repair;
#[path = "../live_client.rs"]
mod live_client;
#[path = "../local_clone.rs"]
mod local_clone;
#[path = "../local_review_quality.rs"]
mod local_review_quality;
#[path = "../local_review_workflows.rs"]
mod local_review_workflows;
#[path = "../log.rs"]
mod log;
#[path = "../ls_tree.rs"]
mod ls_tree;
#[path = "../mcp.rs"]
mod mcp;
#[path = "../merge.rs"]
mod merge;
#[path = "../merge_base.rs"]
mod merge_base;
#[path = "../merge_cleanup_recovery.rs"]
mod merge_cleanup_recovery;
#[path = "../merge_recovery.rs"]
mod merge_recovery;
#[path = "../multiplan.rs"]
mod multiplan;
#[path = "../network_startup.rs"]
mod network_startup;
#[path = "../no_git_binary.rs"]
mod no_git_binary;
#[path = "../../../store/tests/support/record_seed.rs"]
mod record_seed;
#[path = "../review_auto.rs"]
mod review_auto;
#[cfg(unix)]
#[path = "../unit/review_local.rs"]
mod review_local_binding;
#[path = "../split_changes.rs"]
mod split_changes;
#[cfg(unix)]
#[path = "../uasset.rs"]
mod uasset;
const NETWORK_STARTUP_BINARY: &str = env!("CARGO_BIN_EXE_gv");
#[path = "../parity_1859.rs"]
mod parity_1859;
#[path = "../pr_cache.rs"]
mod pr_cache;
#[path = "../pr_inbox.rs"]
mod pr_inbox;
#[path = "../pr_parity.rs"]
mod pr_parity;
#[path = "../pr_review_tab.rs"]
mod pr_review_tab;
#[path = "../preview.rs"]
mod preview;
#[path = "../provider_commands.rs"]
mod provider_commands;
#[path = "../provider_review.rs"]
mod provider_review;
#[path = "../rebase.rs"]
mod rebase;
#[path = "../reflog_differential.rs"]
mod reflog_differential;
#[path = "../refs.rs"]
mod refs;
#[path = "../release_lease.rs"]
mod release_lease;
#[path = "../remote.rs"]
mod remote;
#[path = "../remote_repository_open.rs"]
mod remote_repository_open;
#[path = "../remote_repository_settings.rs"]
mod remote_repository_settings;
#[path = "../remote_workflows.rs"]
mod remote_workflows;
#[path = "../repository_control.rs"]
mod repository_control;
#[path = "../reset.rs"]
mod reset;
#[path = "../review.rs"]
mod review;
#[path = "../schema.rs"]
mod schema;
#[path = "../scripting.rs"]
mod scripting;
#[path = "../settings_scopes.rs"]
mod settings_scopes;
#[path = "../show.rs"]
mod show;
#[path = "../stack.rs"]
mod stack;
#[path = "../stack_recovery.rs"]
mod stack_recovery;
#[path = "../stage.rs"]
mod stage;
#[path = "../stage_exact.rs"]
mod stage_exact;
#[path = "../stash.rs"]
mod stash;
#[path = "../status.rs"]
mod status;
#[path = "../store_engine.rs"]
mod store_engine;
#[path = "../store_transfer.rs"]
mod store_transfer;
#[path = "../subprojects.rs"]
mod subprojects;
#[path = "../switch.rs"]
mod switch;
#[path = "../tag.rs"]
mod tag;
#[path = "../../../git-engine/tests/tls/server.rs"]
mod tls_server;
#[path = "../transport.rs"]
mod transport;
#[path = "../typed_daemon_failure.rs"]
mod typed_daemon_failure;
#[path = "../undo.rs"]
mod undo;
#[path = "../user_layers.rs"]
mod user_layers;
#[path = "../views.rs"]
mod views;
#[path = "../worktree.rs"]
mod worktree;
