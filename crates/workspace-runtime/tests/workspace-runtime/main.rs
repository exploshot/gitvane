#[path = "../admitted_reads.rs"]
mod admitted_reads;
#[path = "../agent_author.rs"]
mod agent_author;
#[path = "../agent_bus.rs"]
mod agent_bus;
#[path = "../agent_commit_marks.rs"]
mod agent_commit_marks;
#[path = "../agent_deliveries.rs"]
mod agent_deliveries;
#[path = "../agent_environment.rs"]
mod agent_environment;
#[path = "../agent_history.rs"]
mod agent_history;
#[path = "../agent_leases.rs"]
mod agent_leases;
#[path = "../agent_notes.rs"]
mod agent_notes;
#[path = "../agent_run_io.rs"]
mod agent_run_io;
#[path = "../private/agent_run_microvm.rs"]
mod agent_run_microvm;
#[path = "../agent_runs.rs"]
mod agent_runs;
#[path = "../agent_tooling.rs"]
mod agent_tooling;
#[path = "../app_data_run_directory.rs"]
mod app_data_run_directory;
#[path = "../automatic_fetch.rs"]
mod automatic_fetch;
#[path = "../automatic_review.rs"]
mod automatic_review;
#[path = "../bisect_run.rs"]
mod bisect_run;
#[path = "../branch_hygiene.rs"]
mod branch_hygiene;
#[path = "../branch_integration_protocol.rs"]
mod branch_integration_protocol;
#[path = "../branch_review_reanchor.rs"]
mod branch_review_reanchor;
#[path = "../build_window.rs"]
mod build_window;
#[path = "../../../store/tests/support/bus_seed.rs"]
mod bus_seed;
#[path = "../changelog.rs"]
mod changelog;
#[path = "../cherry_pick.rs"]
mod cherry_pick;
#[path = "../ci_insights.rs"]
mod ci_insights;
#[path = "../ci_workflow.rs"]
mod ci_workflow;
#[path = "../common/clone_fixture.rs"]
mod clone_fixture;
#[path = "../clone_operation.rs"]
mod clone_operation;
#[path = "../code_index.rs"]
mod code_index;
#[path = "../code_notes.rs"]
mod code_notes;
#[path = "../code_share.rs"]
mod code_share;
#[path = "../conflict_agent.rs"]
mod conflict_agent;
#[path = "../dashboard.rs"]
mod dashboard;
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
#[path = "../jujutsu_exchange.rs"]
mod jujutsu_exchange;
#[path = "../jujutsu_refusals.rs"]
mod jujutsu_refusals;
#[path = "../jujutsu_repository.rs"]
mod jujutsu_repository;
#[path = "../last_status.rs"]
mod last_status;
#[path = "../lease_gate.rs"]
mod lease_gate;
#[path = "../lease_repair.rs"]
mod lease_repair;
#[path = "../lfs_files.rs"]
mod lfs_files;
#[path = "../linked_worktree_refresh.rs"]
mod linked_worktree_refresh;
#[path = "../live_control.rs"]
mod live_control;
#[path = "../local_agent_review.rs"]
mod local_agent_review;
#[path = "../local_check_definitions.rs"]
mod local_check_definitions;
#[path = "../local_checks.rs"]
mod local_checks;
#[path = "../local_clone.rs"]
mod local_clone;
#[path = "../local_review_merge_gate.rs"]
mod local_review_merge_gate;
#[path = "../local_review_reanchor.rs"]
mod local_review_reanchor;
#[path = "../lore_repository.rs"]
mod lore_repository;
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
#[path = "../common/multiplan_fixture.rs"]
mod multiplan_fixture;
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
#[path = "../preview_service_disk.rs"]
mod preview_service_disk;
#[path = "../preview_service_start.rs"]
mod preview_service_start;
#[path = "../preview_setup.rs"]
mod preview_setup;
#[path = "../profile_writer.rs"]
mod profile_writer;
#[path = "../pull_request_inbox_gate.rs"]
mod pull_request_inbox_gate;
#[path = "../pull_request_snapshot_sync.rs"]
mod pull_request_snapshot_sync;
#[path = "../pull_request_sync_coordinator.rs"]
mod pull_request_sync_coordinator;
#[path = "../../../store/tests/support/raw_records.rs"]
mod raw_records;
#[path = "../read_invalidation.rs"]
mod read_invalidation;
#[path = "../read_lane_isolation.rs"]
mod read_lane_isolation;
#[path = "../reads.rs"]
mod reads;
#[path = "../recent_repositories_remote.rs"]
mod recent_repositories_remote;
#[path = "../../../store/tests/support/record_seed.rs"]
mod record_seed;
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
#[path = "../repository_admission_worktrees.rs"]
mod repository_admission_worktrees;
#[path = "../repository_insights.rs"]
mod repository_insights;
#[path = "../repository_instructions.rs"]
mod repository_instructions;
#[path = "../repository_lease_admin.rs"]
mod repository_lease_admin;
#[path = "../repository_leases.rs"]
mod repository_leases;
#[path = "../repository_scope.rs"]
mod repository_scope;
#[path = "../repository_watch.rs"]
mod repository_watch;
#[path = "../repository_watch_topology.rs"]
mod repository_watch_topology;
#[path = "../resolve_isolation_choice.rs"]
mod resolve_isolation_choice;
#[path = "../review_generations.rs"]
mod review_generations;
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
#[path = "../space_admin.rs"]
mod space_admin;
#[path = "../space_programmes.rs"]
mod space_programmes;
#[path = "../space_sync.rs"]
mod space_sync;
#[path = "../split_changes.rs"]
mod split_changes;
#[path = "../stack_mutation.rs"]
mod stack_mutation;
#[path = "../status_cache.rs"]
mod status_cache;
#[path = "../support/stored_devices.rs"]
mod stored_devices;
#[path = "../team_document_replica_iroh.rs"]
mod team_document_replica_iroh;
#[path = "../team_identity.rs"]
mod team_identity;
#[path = "../team_thread_mirror.rs"]
mod team_thread_mirror;
#[path = "../tool_patch.rs"]
mod tool_patch;
#[path = "../transport.rs"]
mod transport;
#[path = "../unattended_key_account.rs"]
mod unattended_key_account;
#[path = "../vm_terminal.rs"]
mod vm_terminal;
#[path = "../waiting_tool_calls.rs"]
mod waiting_tool_calls;
#[path = "../worker_control.rs"]
mod worker_control;
#[path = "../worktree_registry.rs"]
mod worktree_registry;
#[path = "../worktree_settings.rs"]
mod worktree_settings;

#[path = "../release_contract.rs"]
mod release_contract;
#[path = "../release_run.rs"]
mod release_run;
