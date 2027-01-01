#[cfg(unix)]
#[path = "../account_disk.rs"]
mod account_disk;
#[path = "../advisory_store.rs"]
mod advisory_store;
#[cfg(unix)]
#[path = "../agent_environment_cache.rs"]
mod agent_environment_cache;
#[path = "../agent_records_migration.rs"]
mod agent_records_migration;
#[path = "../agent_run_choice.rs"]
mod agent_run_choice;
#[path = "../agent_run_choice_migration.rs"]
mod agent_run_choice_migration;
#[path = "../agent_run_process_identity.rs"]
mod agent_run_process_identity;
#[path = "../agent_tooling.rs"]
mod agent_tooling;
#[path = "../ai_help_settings.rs"]
mod ai_help_settings;
#[path = "../authorized_repository.rs"]
mod authorized_repository;
#[path = "../automatic_review.rs"]
mod automatic_review;
#[path = "../automatic_review_migration.rs"]
mod automatic_review_migration;
#[path = "../support/bus_seed.rs"]
mod bus_seed;
#[path = "../cache_budget.rs"]
mod cache_budget;
#[path = "../cache_engine.rs"]
mod cache_engine;
#[path = "../cache_roles.rs"]
mod cache_roles;
#[path = "../ci_insights_cache.rs"]
mod ci_insights_cache;
#[path = "../code_embeddings.rs"]
mod code_embeddings;
#[path = "../code_index.rs"]
mod code_index;
#[path = "../commit_drafts.rs"]
mod commit_drafts;
#[path = "../commit_graph_cache.rs"]
mod commit_graph_cache;
#[path = "../commit_index.rs"]
mod commit_index;
#[path = "../commit_index_layout_migration.rs"]
mod commit_index_layout_migration;
#[path = "../commit_node_cache.rs"]
mod commit_node_cache;
#[path = "../companion_stored_numbers.rs"]
mod companion_stored_numbers;
#[path = "../confirmed_lfs_address.rs"]
mod confirmed_lfs_address;
#[path = "../confirmed_lore_host.rs"]
mod confirmed_lore_host;
#[path = "../dependency_inventory_cache.rs"]
mod dependency_inventory_cache;
#[path = "../dependency_inventory_migration.rs"]
mod dependency_inventory_migration;
#[path = "../dependency_policy_migration.rs"]
mod dependency_policy_migration;
#[path = "../durable_engine_reopen.rs"]
mod durable_engine_reopen;
#[path = "../durable_payload_limit.rs"]
mod durable_payload_limit;
#[path = "../durable_workspace.rs"]
mod durable_workspace;
#[path = "../engine.rs"]
mod engine;
#[path = "../support/engine_format.rs"]
mod engine_format;
#[path = "../engine_ops.rs"]
mod engine_ops;
#[path = "../engine_safety.rs"]
mod engine_safety;
#[path = "../explain_cache.rs"]
mod explain_cache;
#[path = "../graph_insights.rs"]
mod graph_insights;
#[path = "../guest_layer_cache.rs"]
mod guest_layer_cache;
#[path = "../guest_layer_copy.rs"]
mod guest_layer_copy;
#[path = "../host_program.rs"]
mod host_program;
#[path = "../issue_cache.rs"]
mod issue_cache;
#[path = "../issue_cache_migration.rs"]
mod issue_cache_migration;
#[path = "../issue_tracker.rs"]
mod issue_tracker;
#[path = "../jira_progress_window_migration.rs"]
mod jira_progress_window_migration;
#[path = "../jira_triage.rs"]
mod jira_triage;
#[path = "../job_sequence_ledger.rs"]
mod job_sequence_ledger;
#[path = "../jujutsu_index.rs"]
mod jujutsu_index;
#[path = "../late_review_delivery_migration.rs"]
mod late_review_delivery_migration;
#[path = "../lease_ledger.rs"]
mod lease_ledger;
#[path = "../support/legacy_records.rs"]
mod legacy_records;
#[path = "../legacy_state_notice.rs"]
mod legacy_state_notice;
#[path = "../mcp_approvals.rs"]
mod mcp_approvals;
#[path = "../migration_seam.rs"]
mod migration_seam;
#[path = "../multiplan.rs"]
mod multiplan;
#[path = "../multiplan_goal_migration.rs"]
mod multiplan_goal_migration;
#[path = "../multiplan_revisions.rs"]
mod multiplan_revisions;
#[path = "../outbox.rs"]
mod outbox;
#[path = "../peer_metrics_processes.rs"]
mod peer_metrics_processes;
#[path = "../pr_inbox_filters.rs"]
mod pr_inbox_filters;
#[path = "../preview.rs"]
mod preview;
#[path = "../preview_place.rs"]
mod preview_place;
#[path = "../provider_profiles.rs"]
mod provider_profiles;
#[path = "../provider_refresh_lock.rs"]
mod provider_refresh_lock;
#[path = "../pull_request_conflict_attempts_migration.rs"]
mod pull_request_conflict_attempts_migration;
#[path = "../pull_request_issue_links.rs"]
mod pull_request_issue_links;
#[path = "../pull_request_refresh_facts_conflict_attempts_migration.rs"]
mod pull_request_refresh_facts_conflict_attempts_migration;
#[path = "../pull_request_snapshot.rs"]
mod pull_request_snapshot;
#[path = "../pull_request_snapshot_bodies.rs"]
mod pull_request_snapshot_bodies;
#[path = "../pull_request_snapshot_delta.rs"]
mod pull_request_snapshot_delta;
#[path = "../pull_request_snapshot_manifest_migration.rs"]
mod pull_request_snapshot_manifest_migration;
#[path = "../support/raw_records.rs"]
mod raw_records;
#[path = "../support/record_seed.rs"]
mod record_seed;
#[path = "../recovery_retention.rs"]
mod recovery_retention;
#[path = "../remote_deployment_consent.rs"]
mod remote_deployment_consent;
#[path = "../removed_family_rows.rs"]
mod removed_family_rows;
#[path = "../repository_settings_migration.rs"]
mod repository_settings_migration;
#[path = "../review_marks.rs"]
mod review_marks;
#[path = "../settings_file.rs"]
mod settings_file;
#[path = "../settings_file_processes.rs"]
mod settings_file_processes;
#[path = "../sql_agent_bus.rs"]
mod sql_agent_bus;
#[path = "../sql_agent_egress_host_approvals.rs"]
mod sql_agent_egress_host_approvals;
#[path = "../sql_agent_retention_sweep.rs"]
mod sql_agent_retention_sweep;
#[path = "../sql_agent_runs.rs"]
mod sql_agent_runs;
#[path = "../sql_conflict_agent_drafts.rs"]
mod sql_conflict_agent_drafts;
#[path = "../sql_dependency_policy.rs"]
mod sql_dependency_policy;
#[path = "../sql_dropped_entity_change.rs"]
mod sql_dropped_entity_change;
#[path = "../sql_durable_concurrency.rs"]
mod sql_durable_concurrency;
#[path = "../sql_durable_row_bounds.rs"]
mod sql_durable_row_bounds;
#[path = "../sql_flows.rs"]
mod sql_flows;
#[path = "../sql_invariants.rs"]
mod sql_invariants;
#[path = "../sql_local_agent_reviews.rs"]
mod sql_local_agent_reviews;
#[path = "../sql_local_checks.rs"]
mod sql_local_checks;
#[path = "../sql_microvm.rs"]
mod sql_microvm;
#[path = "../sql_model_account_registry.rs"]
mod sql_model_account_registry;
#[path = "../sql_model_pool_history.rs"]
mod sql_model_pool_history;
#[path = "../sql_permissions.rs"]
mod sql_permissions;
#[path = "../sql_pool_history_retention.rs"]
mod sql_pool_history_retention;
#[path = "../sql_pr_inbox_filters.rs"]
mod sql_pr_inbox_filters;
#[path = "../sql_pr_query_account_scope.rs"]
mod sql_pr_query_account_scope;
#[path = "../sql_profile_changes.rs"]
mod sql_profile_changes;
#[path = "../sql_provider_repository_keys.rs"]
mod sql_provider_repository_keys;
#[path = "../sql_pull_request_cache.rs"]
mod sql_pull_request_cache;
#[path = "../sql_pull_request_inbox.rs"]
mod sql_pull_request_inbox;
#[path = "../sql_pull_request_reviewer.rs"]
mod sql_pull_request_reviewer;
#[path = "../sql_pull_request_sync.rs"]
mod sql_pull_request_sync;
#[path = "../sql_pull_request_team_review.rs"]
mod sql_pull_request_team_review;
#[path = "../sql_recent_repositories.rs"]
mod sql_recent_repositories;
#[path = "../sql_repository_command_options.rs"]
mod sql_repository_command_options;
#[path = "../sql_repository_settings.rs"]
mod sql_repository_settings;
#[path = "../sql_review_analysis.rs"]
mod sql_review_analysis;
#[path = "../sql_review_draft_lifecycle.rs"]
mod sql_review_draft_lifecycle;
#[path = "../sql_review_draft_recovery.rs"]
mod sql_review_draft_recovery;
#[path = "../sql_roundtrip.rs"]
mod sql_roundtrip;
#[path = "../sql_saved_view_filter.rs"]
mod sql_saved_view_filter;
#[path = "../sql_stack_operation_repository.rs"]
mod sql_stack_operation_repository;
#[path = "../sql_stack_repository.rs"]
mod sql_stack_repository;
#[path = "../sql_stack_restack_completion.rs"]
mod sql_stack_restack_completion;
#[path = "../sql_stack_revision.rs"]
mod sql_stack_revision;
#[path = "../sql_stack_team_order.rs"]
mod sql_stack_team_order;
#[path = "../sql_support/mod.rs"]
mod sql_support;
#[path = "../sql_types.rs"]
mod sql_types;
#[path = "../sql_worker.rs"]
mod sql_worker;
#[path = "../stack_landings.rs"]
mod stack_landings;
#[path = "../stack_resolution.rs"]
mod stack_resolution;
#[path = "../team_spaces.rs"]
mod team_spaces;
#[path = "../team_trusted_devices_migration.rs"]
mod team_trusted_devices_migration;
#[path = "../window_bounds.rs"]
mod window_bounds;
#[path = "../worktree_view_state.rs"]
mod worktree_view_state;
#[path = "../write_set_staging.rs"]
mod write_set_staging;
