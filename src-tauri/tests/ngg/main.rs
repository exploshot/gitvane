#[path = "../admitted_worktree_lookup.rs"]
mod admitted_worktree_lookup;
#[path = "../agent_bus_commands.rs"]
mod agent_bus_commands;
#[path = "../agent_environment_key_parity.rs"]
mod agent_environment_key_parity;
#[path = "../agent_leases.rs"]
mod agent_leases;
#[path = "../agent_run_commands.rs"]
mod agent_run_commands;
#[path = "../agent_run_retention.rs"]
mod agent_run_retention;
#[path = "../agent_run_subscription.rs"]
mod agent_run_subscription;
#[path = "../agent_tooling_error_redaction.rs"]
mod agent_tooling_error_redaction;
#[path = "../agent_tooling_ipc.rs"]
mod agent_tooling_ipc;
#[path = "../blocking_ipc.rs"]
mod blocking_ipc;
#[path = "../branch_upstream_contract.rs"]
mod branch_upstream_contract;
#[path = "../capability_embedding.rs"]
mod capability_embedding;
#[path = "../capability_sync.rs"]
mod capability_sync;
#[path = "../change_request_browser.rs"]
mod change_request_browser;
#[path = "../checkout.rs"]
mod checkout;
#[path = "../commit_identity.rs"]
mod commit_identity;
#[path = "../commit_outcome_binding_contract.rs"]
mod commit_outcome_binding_contract;
#[path = "../common/mod.rs"]
mod common;
#[path = "../conflict_agent_commands.rs"]
mod conflict_agent_commands;
#[path = "../context_menu_commands.rs"]
mod context_menu_commands;
#[path = "../core_commands.rs"]
mod core_commands;
#[path = "../credential_file_error.rs"]
mod credential_file_error;
#[path = "../delete_remote_branch_contract.rs"]
mod delete_remote_branch_contract;
#[path = "../dependency_corpus_scheduler.rs"]
mod dependency_corpus_scheduler;
#[path = "../dependency_corpus_sync.rs"]
mod dependency_corpus_sync;
#[path = "../dependency_insights_ipc.rs"]
mod dependency_insights_ipc;
#[path = "../dependency_insights_unit.rs"]
mod dependency_insights_unit;
#[path = "../desktop_git_config_credentials.rs"]
mod desktop_git_config_credentials;
#[path = "../desktop_mutations.rs"]
mod desktop_mutations;
#[path = "../desktop_transport.rs"]
mod desktop_transport;
#[path = "../desktop_workers_uninitialized.rs"]
mod desktop_workers_uninitialized;
#[path = "../dialog_reply_cancellation.rs"]
mod dialog_reply_cancellation;
#[path = "../diff_context.rs"]
mod diff_context;
#[path = "../diff_lazy_files.rs"]
mod diff_lazy_files;
#[path = "../enum_field_bindings.rs"]
mod enum_field_bindings;
#[path = "../flow_commands.rs"]
mod flow_commands;
#[path = "../graph_cache.rs"]
mod graph_cache;
#[path = "../history_status_dispatch.rs"]
mod history_status_dispatch;
#[path = "../indexed_read_dispatch.rs"]
mod indexed_read_dispatch;
#[path = "../ipc_command_signatures.rs"]
mod ipc_command_signatures;
#[path = "../ipc_dispatch.rs"]
mod ipc_dispatch;
#[path = "../ipc_error_codes.rs"]
mod ipc_error_codes;
#[path = "../ipc_refusal_contract.rs"]
mod ipc_refusal_contract;
#[path = "../ipc_request_limits.rs"]
mod ipc_request_limits;
#[path = "../issue_tracker_bindings.rs"]
mod issue_tracker_bindings;
#[path = "../issue_tracker_commands.rs"]
mod issue_tracker_commands;
#[path = "../job_query_identity.rs"]
mod job_query_identity;
#[path = "../jobs.rs"]
mod jobs;
#[path = "../lease_settlement_error.rs"]
mod lease_settlement_error;
#[path = "../linux_display.rs"]
mod linux_display;
#[path = "../local_agent_review_ipc.rs"]
mod local_agent_review_ipc;
#[path = "../local_checks_ipc.rs"]
mod local_checks_ipc;
#[path = "../local_clone.rs"]
mod local_clone;
#[path = "../local_merge_ipc.rs"]
mod local_merge_ipc;
#[path = "../local_merge_projection.rs"]
mod local_merge_projection;
#[path = "../local_review_thread_projection.rs"]
mod local_review_thread_projection;
#[path = "../local_review_threads_ipc.rs"]
mod local_review_threads_ipc;
#[cfg(feature = "mcp-bridge")]
#[path = "../../../tools/tauri-mcp/vendor/tauri-plugin-mcp-bridge/tests/authentication.rs"]
mod mcp_authentication;
#[path = "../model_provider_snapshot.rs"]
mod model_provider_snapshot;
#[path = "../overlap_watch.rs"]
mod overlap_watch;
#[path = "../preview_isolation.rs"]
mod preview_isolation;
#[path = "../provider_restoration.rs"]
mod provider_restoration;
#[path = "../provider_token_kind.rs"]
mod provider_token_kind;
#[path = "../pull.rs"]
mod pull;
#[path = "../pull_request_commands.rs"]
mod pull_request_commands;
#[path = "../pull_request_inbox_bindings.rs"]
mod pull_request_inbox_bindings;
#[path = "../pull_request_inbox_commands.rs"]
mod pull_request_inbox_commands;
#[path = "../pull_request_sync.rs"]
mod pull_request_sync;
#[path = "../recent_repository_commands.rs"]
mod recent_repository_commands;
#[path = "../remote_deployment_consent.rs"]
mod remote_deployment_consent;
#[path = "../remote_event_bindings.rs"]
mod remote_event_bindings;
#[path = "../remote_protocol_error.rs"]
mod remote_protocol_error;
#[path = "../repository_directory.rs"]
mod repository_directory;
#[path = "../repository_insights.rs"]
mod repository_insights;
#[path = "../repository_path_resolution.rs"]
mod repository_path_resolution;
#[path = "../repository_provider_link_commands.rs"]
mod repository_provider_link_commands;
#[path = "../repository_scope.rs"]
mod repository_scope;
#[path = "../repository_scope_coverage.rs"]
mod repository_scope_coverage;
#[path = "../repository_watch.rs"]
mod repository_watch;
#[path = "../review_repository.rs"]
mod review_repository;
#[path = "../saved_pr_view_commands.rs"]
mod saved_pr_view_commands;
#[path = "../shared_app_data_wiring.rs"]
mod shared_app_data_wiring;
#[path = "../shutdown_decline.rs"]
mod shutdown_decline;
#[path = "../shutdown_drain.rs"]
mod shutdown_drain;
#[path = "../stack_bindings.rs"]
mod stack_bindings;
#[path = "../stack_commands.rs"]
mod stack_commands;
#[path = "../stack_import_provider_source.rs"]
mod stack_import_provider_source;
#[path = "../stack_submission_action_conversion.rs"]
mod stack_submission_action_conversion;
#[path = "../structural_helper_bundle.rs"]
mod structural_helper_bundle;
#[path = "../submodule_wire_contract.rs"]
mod submodule_wire_contract;
#[path = "../subtree_merge_conflict_error.rs"]
mod subtree_merge_conflict_error;
#[path = "../unreachable_recents.rs"]
mod unreachable_recents;
#[path = "../unused_ipc_commands.rs"]
mod unused_ipc_commands;
#[path = "../worker_channel_bindings.rs"]
mod worker_channel_bindings;
#[path = "../worktree_rollback_error.rs"]
mod worktree_rollback_error;
