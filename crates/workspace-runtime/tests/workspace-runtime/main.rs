#[path = "../admitted_reads.rs"]
mod admitted_reads;
#[path = "../agent_author.rs"]
mod agent_author;
#[path = "../agent_bus.rs"]
mod agent_bus;
#[path = "../agent_environment.rs"]
mod agent_environment;
#[path = "../agent_history.rs"]
mod agent_history;
#[path = "../agent_leases.rs"]
mod agent_leases;
#[path = "../agent_run_io.rs"]
mod agent_run_io;
#[path = "../agent_run_microvm.rs"]
mod agent_run_microvm;
#[path = "../agent_runs.rs"]
mod agent_runs;
#[path = "../agent_settings.rs"]
mod agent_settings;
#[path = "../agent_tooling.rs"]
mod agent_tooling;
#[path = "../app_data_run_directory.rs"]
mod app_data_run_directory;
#[path = "../author_round_trip.rs"]
mod author_round_trip;
#[path = "../branch_hygiene.rs"]
mod branch_hygiene;
#[path = "../branch_integration_protocol.rs"]
mod branch_integration_protocol;
#[path = "../branch_review_reanchor.rs"]
mod branch_review_reanchor;
#[path = "../build_window.rs"]
mod build_window;
#[path = "../changelog.rs"]
mod changelog;
#[path = "../cherry_pick.rs"]
mod cherry_pick;
#[path = "../ci_insights.rs"]
mod ci_insights;
#[path = "../clone_operation.rs"]
mod clone_operation;
#[path = "../clone_operation_poison.rs"]
mod clone_operation_poison;
#[path = "../conflict_agent.rs"]
mod conflict_agent;
#[path = "../credential_settlement.rs"]
mod credential_settlement;
#[path = "../dashboard.rs"]
mod dashboard;
#[path = "../dashboard_actions.rs"]
mod dashboard_actions;
#[path = "../dashboard_filter.rs"]
mod dashboard_filter;
#[path = "../dashboard_session.rs"]
mod dashboard_session;
#[path = "../database_compatibility.rs"]
mod database_compatibility;
#[path = "../dependency_boundary.rs"]
mod dependency_boundary;
#[path = "../dependency_bump_apply.rs"]
mod dependency_bump_apply;
#[path = "../dependency_index.rs"]
mod dependency_index;
#[path = "../dependency_missing_path.rs"]
mod dependency_missing_path;
#[path = "../diff_stats_cache.rs"]
mod diff_stats_cache;
#[path = "../dispatch_backoff.rs"]
mod dispatch_backoff;
#[path = "../file_hotspots.rs"]
mod file_hotspots;
#[path = "../file_inspection.rs"]
mod file_inspection;
#[path = "../flow_delivery.rs"]
mod flow_delivery;
#[path = "../flow_edit.rs"]
mod flow_edit;
#[path = "../flow_prompt.rs"]
mod flow_prompt;
#[path = "../flow_run_failure.rs"]
mod flow_run_failure;
#[path = "../flows.rs"]
mod flows;
#[path = "../gitvane_account_drop_guard.rs"]
mod gitvane_account_drop_guard;
#[path = "../gitvane_account_service.rs"]
mod gitvane_account_service;
#[path = "../gitvane_account_watch.rs"]
mod gitvane_account_watch;
#[path = "../graph_cache.rs"]
mod graph_cache;
#[path = "../graph_insights_contract.rs"]
mod graph_insights_contract;
#[path = "../common/guarded_mutation_execution.rs"]
mod guarded_mutation_execution;
#[path = "../guarded_transport.rs"]
mod guarded_transport;
#[path = "../guest_layers.rs"]
mod guest_layers;
#[path = "../history_registry.rs"]
mod history_registry;
#[path = "../history_reorder.rs"]
mod history_reorder;
#[path = "../history_search.rs"]
mod history_search;
#[path = "../history_size.rs"]
mod history_size;
#[path = "../indexed_history_contract.rs"]
mod indexed_history_contract;
#[path = "../indexed_history_reads.rs"]
mod indexed_history_reads;
#[path = "../interactive_reads.rs"]
mod interactive_reads;
#[path = "../job_deadlines.rs"]
mod job_deadlines;
#[path = "../jobs.rs"]
mod jobs;
#[path = "../lease_gate.rs"]
mod lease_gate;
#[path = "../lease_repair.rs"]
mod lease_repair;
#[path = "../linked_worktree_refresh.rs"]
mod linked_worktree_refresh;
#[path = "../live_control.rs"]
mod live_control;
#[path = "../local_agent_review.rs"]
mod local_agent_review;
#[path = "../local_agent_review_timeout.rs"]
mod local_agent_review_timeout;
#[path = "../local_check_definitions.rs"]
mod local_check_definitions;
#[path = "../local_checks.rs"]
mod local_checks;
#[path = "../local_clone.rs"]
mod local_clone;
#[path = "../local_review_create_publish.rs"]
mod local_review_create_publish;
#[path = "../local_review_merge_gate.rs"]
mod local_review_merge_gate;
#[path = "../local_review_quality_conversions.rs"]
mod local_review_quality_conversions;
#[path = "../local_review_reanchor.rs"]
mod local_review_reanchor;
#[path = "../long_read_status.rs"]
mod long_read_status;
#[path = "../common/memory_key_vault.rs"]
mod memory_key_vault;
#[path = "../merge_recovery_protocol.rs"]
mod merge_recovery_protocol;
#[path = "../message_insights.rs"]
mod message_insights;
#[path = "../microvm_launch.rs"]
mod microvm_launch;
#[path = "../missing_worktree_identity.rs"]
mod missing_worktree_identity;
#[path = "../multiplan.rs"]
mod multiplan;
#[path = "../multiplan_actions.rs"]
mod multiplan_actions;
#[path = "../multiplan_flow_lifecycle.rs"]
mod multiplan_flow_lifecycle;
#[path = "../multiplan_imports.rs"]
mod multiplan_imports;
#[path = "../multiplan_live_state.rs"]
mod multiplan_live_state;
#[path = "../multiplan_questions.rs"]
mod multiplan_questions;
#[path = "../multiplan_selectors.rs"]
mod multiplan_selectors;
#[path = "../mutations.rs"]
mod mutations;
#[path = "../native_mutation_protocol.rs"]
mod native_mutation_protocol;
#[path = "../operational_repository.rs"]
mod operational_repository;
#[path = "../operational_settings.rs"]
mod operational_settings;
#[path = "../overlap.rs"]
mod overlap;
#[path = "../overlap_coalescing.rs"]
mod overlap_coalescing;
#[path = "../ownership_gaps.rs"]
mod ownership_gaps;
#[path = "../path_probe.rs"]
mod path_probe;
#[path = "../pr_flow_insights.rs"]
mod pr_flow_insights;
#[path = "../presence_trust.rs"]
mod presence_trust;
#[path = "../preview.rs"]
mod preview;
#[path = "../preview_configuration.rs"]
mod preview_configuration;
#[path = "../preview_preflight.rs"]
mod preview_preflight;
#[path = "../profile_writer.rs"]
mod profile_writer;
#[path = "../pull_request_first_screen_budget.rs"]
mod pull_request_first_screen_budget;
#[path = "../pull_request_inbox_gate.rs"]
mod pull_request_inbox_gate;
#[path = "../pull_request_snapshot_sync.rs"]
mod pull_request_snapshot_sync;
#[path = "../pull_request_sync_coordinator.rs"]
mod pull_request_sync_coordinator;
#[path = "../read_invalidation.rs"]
mod read_invalidation;
#[path = "../read_lane_isolation.rs"]
mod read_lane_isolation;
#[path = "../reads.rs"]
mod reads;
#[path = "../recent_repositories_remote.rs"]
mod recent_repositories_remote;
#[path = "../remote_codec.rs"]
mod remote_codec;
#[path = "../remote_control_wrapper.rs"]
mod remote_control_wrapper;
#[path = "../remote_job_control.rs"]
mod remote_job_control;
#[path = "../remote_transport_contract.rs"]
mod remote_transport_contract;
#[path = "../remote_watch.rs"]
mod remote_watch;
#[path = "../repository_admission_schedule.rs"]
mod repository_admission_schedule;
#[path = "../repository_admission_worktrees.rs"]
mod repository_admission_worktrees;
#[path = "../repository_command_options.rs"]
mod repository_command_options;
#[path = "../repository_insights.rs"]
mod repository_insights;
#[path = "../repository_lease_admin.rs"]
mod repository_lease_admin;
#[path = "../repository_leases.rs"]
mod repository_leases;
#[path = "../repository_scope.rs"]
mod repository_scope;
#[path = "../repository_settings.rs"]
mod repository_settings;
#[path = "../repository_watch.rs"]
mod repository_watch;
#[path = "../repository_watch_topology.rs"]
mod repository_watch_topology;
#[path = "../result_accessors.rs"]
mod result_accessors;
#[path = "../review_inventory.rs"]
mod review_inventory;
#[path = "../review_precompute.rs"]
mod review_precompute;
#[path = "../settings_document.rs"]
mod settings_document;
#[path = "../settings_watch.rs"]
mod settings_watch;
#[path = "../source_registry.rs"]
mod source_registry;
#[path = "../stack_mutation.rs"]
mod stack_mutation;
#[path = "../status_coalescer_chain_wait.rs"]
mod status_coalescer_chain_wait;
#[path = "../support/stored_devices.rs"]
mod stored_devices;
#[path = "../team_document_replica_iroh.rs"]
mod team_document_replica_iroh;
#[path = "../team_thread_mirror.rs"]
mod team_thread_mirror;
#[path = "../transport.rs"]
mod transport;
#[path = "../unix_millis.rs"]
mod unix_millis;
#[path = "../worker_control.rs"]
mod worker_control;
#[path = "../worktree_placement.rs"]
mod worktree_placement;
#[path = "../worktree_registry.rs"]
mod worktree_registry;
#[path = "../worktree_settings.rs"]
mod worktree_settings;
