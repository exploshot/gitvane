#!/usr/bin/env python3
import hashlib
import importlib.util
import json
import platform
import re
import subprocess
import sys
from pathlib import Path

SNAPSHOT = 'tools/ci/cargo_test_targets.py'
HEADERS = 'headers'
EXPECTED_TEST_COUNT = 'expected-test-count'
GATED = 'gated'
PLATFORM = 'platform'
SOURCE_SEPARATOR = ','
TARGET_ARGUMENT = '--target'
LIB_SELECTOR = '--lib'
NAMED_SELECTORS = ('--test', '--bin', '--bench', '--example')
AMBIGUOUS_SELECTORS = ('--tests', '--bins', '--benches', '--examples', '--all-targets')
HARNESS_HEADER = re.compile(r'^\s*Running (.+)$')
POPULATION_HEADER = re.compile(r'^running (\d+) tests?$', re.MULTILINE)
HARNESS_PATH = re.compile(r'^\s*Running (\S+)')
TEST_RESULT = re.compile(r'^test (\S+) \.\.\. \w+')
COMPILER_ARTIFACT = 'compiler-artifact'
EXPECTED_IGNORED_TESTS = {
    'workspace-runtime/workspace_runtime_integration': (
        'local_clone::clone_repository_helper',
        'guest_layers::debug_override_embeds_and_fetches_dev_pins',
    ),
    'providers/providers_integration': (
        'egress::production_gateway_public_tls_denial_rebinding_and_redirect',
    ),
    'agents/agents_integration': (
        'live_linux::live_linux_packaged_profile_guest_true_and_device_probe',
        'os_sandbox::os_sandbox_denies_host_write_ssh_read_and_egress',
        'os_sandbox::os_sandbox_descendant_denies_host_write_and_egress',
        'os_sandbox::os_sandbox_denies_worktree_symlink_escape',
        'os_sandbox::os_sandbox_denies_host_metadata_changes',
        'os_sandbox::linux_sandbox_refuses_profile_lock_sidecars_inside_the_worktree',
        'os_sandbox::linux_sandbox_refuses_profile_lock_sidecars_under_every_read_root',
        'os_sandbox::linux_sandbox_launches_with_profile_lock_sidecars_outside_worktree_and_read_roots',
        'overlay::live_guest_installed_package_is_absent_after_restart_and_layers_are_discarded',
        'overlay::live_failed_native_session_boot_reaps_the_retained_actor_before_discarding_scratch',
        'overlay::live_failed_preview_launch_reaps_actor_before_discarding_scratch',
        'overlay::live_preview_recovery_reaps_retained_actor_before_reclaiming_layer',
        'overlay::live_failed_worker_launch_reaps_actor_before_discarding_scratch',
        'overlay::live_guest_refuses_writes_beyond_scratch_quota_without_growing_host_file',
        'overlay::killed_native_guest_reconciles_layer_and_inventories_files',
        'session::live_microvm_subscription_reaches_ready',
        'session::live_guest_reads_embedded_manifest_from_base_image',
        'session::live_guest_selected_cli_profile_stays_in_tmpfs_and_is_revoked',
        'session::live_guest_agent_reads_file_written_by_setup_overlay',
        'session::live_guest_agent_with_environment_overlay_cannot_change_staged_conflict_bundle',
        'session::live_guest_agent_with_git_overlay_cannot_change_staged_conflict_bundle',
        'session::live_guest_bundle_verification_has_bounded_memory',
        'session::live_guest_bundle_memory_controls_reject_retained_content',
        'session::live_guest_allocation_past_memory_ceiling_is_refused_and_vm_survives',
        'session::live_guest_large_stdout_survives_delayed_reader_in_order',
        'session::live_guest_egress_selected_model_package_and_denials_reach_run_stream',
        'session::live_guest_egress_dns_rebinding_refusal_reaches_run_stream',
        'session::live_guest_delivers_inbox_doorbell_during_running_task',
        'share::live_guest_share_preserves_bytes_mode_and_mtime_and_refuses_escape_after_removal',
        'share::live_guest_share_transfer_times_real_repository_fixture',
    ),
    'agents/advisory_lifecycle': ('advisory_lock_holder',),
    'agents/os_sandbox': (
        'os_sandbox_denies_host_write_ssh_read_and_egress',
        'os_sandbox_descendant_denies_host_write_and_egress',
        'os_sandbox_denies_worktree_symlink_escape',
        'os_sandbox_denies_host_metadata_changes',
        'linux_sandbox_refuses_profile_lock_sidecars_inside_the_worktree',
        'linux_sandbox_refuses_profile_lock_sidecars_under_every_read_root',
        'linux_sandbox_launches_with_profile_lock_sidecars_outside_worktree_and_read_roots',
    ),
    'review-analysis/reconciliation_scale': ('measures_reconciliation_scale_budgets',),
    'review-analysis/analysis_scale': ('measures_analysis_scale_phase_budgets',),
    'git-engine/git_engine_integration': (
        'clone_process::clone_process_repository_helper',
        'commit_identity::identity_fixture_child',
        'commit_process_dates::process_date_child',
        'commit_timezone::author_time_child',
        'review_diff_scale::measures_review_diff_lookup_scale_budget',
        'review_diff_scale::measures_small_card_diff_budget_without_traversing_unrelated_large_subtrees',
        'signing::absent_global_configuration_child',
        'signing::global_signing_configuration_child',
        'signing::missing_global_variable_child',
        'stack_restack::representative::measure_project_histories',
        'stack_restack_renames::measure_rename_detection_cost',
        'tags::missing_tag_identity_child',
    ),
    'providers-remote/live_remote': (
        'production_connect_path_reaches_typed_rpc_and_matches_independent_ssh_ground_truth',
        'killed_remote_daemon_process_ends_the_client_driver_and_a_fresh_connect_recovers',
        'each_connect_reprovisions_from_scratch_so_a_deleted_daemon_binary_cannot_block_recovery',
        'consented_stage_lifecycle_cleans_remote_resources',
        'external_git_commit_over_ssh_surfaces_a_repository_invalidation_and_prints_delivery_latency',
        'burst_of_working_tree_edits_coalesces_into_a_bounded_number_of_invalidations',
    ),
    'providers-remote/ssh_launcher': ('ssh_launcher_process_helper',),
    'providers-remote/ssh_bootstrap': ('bootstrap_process_helper',),
    'providers-remote/ssh_tunnel': ('ssh_process_helper',),
    'providers-remote/ssh_probe': ('ssh_probe_helper',),
    'providers-remote/ssh_connect': ('connect_process_helper',),
    'gitvane-gpui/managed_settings': ('every_managed_page_loads_child', 'signing_edits_child'),
}
SERIAL_BUDGET_TESTS = {
    'daemon-binding/watch_binding': (
        'native_commit_pushes_bound_metadata_and_revocation_stops_the_watch',
    ),
    'daemon-binding/worker_binding': (
        'aborted_launch_releases_owner_lock_on_same_runtime_before_deadline',
    ),
    'gitvane-daemon/probe': (
        'probe_is_config_free_exits_and_prints_only_one_bounded_identity_line',
        'probe_requires_exactly_one_argument_and_invalid_config_still_refuses_startup',
        'version_is_config_free_and_prints_only_the_package_version',
        'version_rejects_extra_arguments_and_mixed_discovery_flags',
    ),
    'git-engine/git_engine': (
        'subtrees::fetch_process::tests::stalled_http_server_has_a_deadline_and_its_socket_is_closed',
        'subtrees::fetch_process::tests::authentication_refusal_never_prompts',
        'subtrees::fetch_process::tests::deadline_closes_descendant_held_stderr_and_stops_descendant_work',
    ),
    'git-engine/git_engine_integration': (
        'clone_process::clone_process_cancel_terminates_the_child_and_removes_the_partial_destination',
        'clone_process::clone_process_cancel_observed_after_a_successful_exit_keeps_the_clone',
        'clone_process::clone_process_cancel_racing_a_fast_exit_never_hangs_or_deletes_a_finished_clone',
        'review_diff_scale::measures_review_diff_lookup_scale_budget',
        'review_diff_scale::measures_small_card_diff_budget_without_traversing_unrelated_large_subtrees',
        'ssh_transport::stalled_ssh_fetch_times_out_and_kills_its_process_group',
        'ssh_transport::ssh_pull_cancellation_stops_an_active_transfer',
        'ssh_transport::stopped_ssh_group_returns_without_hanging',
        'merge_recovery::lane_merge_recovery_refuses_in_place_merge_head_aba',
    ),
    'gitvane-gpui/ref_reveal': (
        'revealing_a_tip_a_mid_history_commit_and_the_root_over_a_warm_index_lands_on_the_selected_row',
    ),
    'gitvane-cli/gitvane_cli_integration': (
        'pr_parity::browser_launcher_returns_before_a_long_running_handler_exits',
        'remote_invalidation::remote_flow_start_alias_overflow_returns_running_admission',
        'remote_invalidation::remote_flow_start_overflow_recovers_once_and_returns_running_admission',
        'remote_invalidation::remote_flow_start_returns_running_admission_without_polling',
        'remote_invalidation::remote_flow_start_snapshot_disconnect_preserves_admission',
        'remote_invalidation::remote_flow_start_snapshot_refusal_preserves_admission',
        'remote_invalidation::remote_flow_start_snapshot_timeout_preserves_admission',
        'remote_invalidation::remote_status_overflow_recovers_one_production_snapshot_and_exits_with_json',
        'remote_invalidation::remote_status_snapshot_disconnect_preserves_original_json_and_exits_within_ten_seconds',
        'remote_invalidation::remote_status_snapshot_refusal_preserves_original_json_and_exits_within_ten_seconds',
        'remote_invalidation::remote_status_snapshot_timeout_preserves_original_json_and_exits_within_ten_seconds',
    ),
    'gitvane-core/accounts_issues_success': (
        'jira_peer_rotation_after_timed_out_read_is_observed_without_sync',
    ),
    'providers/providers_integration': (
        'credential_store::keyring_call_slower_than_the_deadline_is_slow_not_a_prompt',
        'credential_store::retry_replaces_a_timed_out_pending_call',
    ),
    'providers-remote/clone_progress': (
        'client_invalidation_overflow_resyncs_once_during_an_admitted_command',
        'admitted_command_completes_while_invalidations_remain_continuously_ready',
    ),
    'providers-remote/daemon_artifact': (
        'artifact_verification_rejects_missing_links_directories_and_fifos_without_blocking',
    ),
    'providers-remote/ssh_destination': (
        'hanging_ssh_configuration_is_stopped',
        'timed_out_descendant_does_not_retain_the_reader_pipe',
        'oversized_ssh_configuration_stops_the_child_immediately',
    ),
    'providers-remote/ssh_directory': (
        'a_stalled_session_times_out_within_its_deadline',
    ),
    'providers-remote/ssh_probe': (
        'inherited_pipes_are_bounded_after_the_direct_child_exits',
    ),
    'review-analysis/analysis_scale': (
        'measures_analysis_scale_phase_budgets',
        'records_authoritative_diff_for_bounded_review_inventory',
        'bounded_authoritative_diff_stays_within_recorded_ceiling',
    ),
    'review-analysis/reconciliation_scale': (
        'measures_reconciliation_scale_budgets',
    ),
    'store/store_integration': (
        'engine::synced_writes_commit_without_lingering',
        'engine::relaxed_writes_coalesce_and_a_synced_write_flushes_them',
        'worktree_view_state::large_ref_filter_recovers_within_a_bounded_time',
        'sql_agent_retention_sweep::one_sweep_batch_over_a_150000_binding_history_removes_at_most_one_batch',
        'sql_agent_retention_sweep::an_unrelated_store_read_completes_while_sweeps_loop',
    ),
    'workspace-runtime/workspace_runtime_integration': (
        'interactive_reads::interactive_status_and_diff_reads_meet_budget_with_saturated_background_lane',
        'jobs::interactive_admission_is_prompt_and_background_admission_is_bounded',
        'jobs::queued_interactive_read_precedes_background_stream_with_one_permit',
        'guarded_transport::blocked_credential_phase_does_not_hold_the_lease_against_an_independent_gate',
        'lease_gate::idle_runtime_admission_does_not_block_a_second_runtime_mutation',
        'indexed_history_reads::revealing_a_commit_over_a_warm_index_stays_within_the_latency_budget',
    ),
    'agents/agents_integration': (
        'backend::preview_forwarding_releases_idle_stream_slots_and_stops_promptly',
        'session::native_handshake_reader_rejects_silent_guest_within_deadline',
        'session::native_task_close_still_requires_peer_eof_before_deadline',
        'session::guest_mcp_exchange_times_out_and_closes_session',
        'session::stop_during_worktree_scan_confirms_teardown_and_ends_checks',
    ),
    'agents/worker': (
        'non_cooperative_job_keeps_quarantined_lease_until_thread_finishes',
    ),
    'gitvane-daemon/process': (
        'bus_receipts::peer_process_receipts_keep_waking_after_transient_watcher_and_reconcile_faults',
        'bus_receipts::peer_process_receipts_wake_the_subscribed_gui_recipient_within_the_bound',
        'bus_receipts::peer_process_repository_writes_never_wake_the_subscribed_gui_recipient',
        'profile_writers::child_processes_commit_every_profile_write_beside_the_daemon_without_busy',
    ),
}
DISCOVERED_TEST = re.compile(r'^([^\s].*): test$', re.MULTILINE)
LISTED_BINARY = re.compile(r'^\s*Running .+ \(.*/deps/(\w+)-[0-9a-f]+\)$')
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
CONSOLIDATED_TESTS = {
    'agent-mcp': ('agent_mcp_integration', 88),
    'git-engine': ('git_engine_integration', 2496),
    'agents': ('agents_integration', 605),
    'gitvane-core': ('issue_tracker_origin', 32),
    'store': ('store_integration', 1022),
    'providers': ('providers_integration', 1085),
    'shared-errors': ('shared_errors_integration', 61),
    'shared-types': ('shared_types_integration', 523),
    'workspace-runtime': ('workspace_runtime_integration', 1883),
    'gitvane-cli': ('gitvane_cli_integration', 1574),
}
AARCH64_MACHINES = ('aarch64', 'arm64')
AARCH64_LINUX_CONSOLIDATED_TESTS = {
    ('agents', 'agents_integration', None, None): 585,
}
MACOS_CONSOLIDATED_TESTS = {'agents': 606, 'git-engine': 2492, 'shared-types': 524, 'workspace-runtime': 1886, 'gitvane-cli': 1574}
MACOS_FEATURE_TESTS = {('workspace-runtime', 'lease-test-support'): 1909}
ADDITIONAL_TESTS = (
    ('gitvane-core', 'remote_consent', 20),
    ('gitvane-core', 'issue_intake', 5),
    ('gitvane-core', 'remote_integrations', 2),
    ('gitvane-core', 'remote_reopen', 22),
    ('gitvane-core', 'remote_session_workers', 4),
    ('gitvane-core', 'stack_land', 27),
    ('gitvane-core', 'stack_import_binding', 23),
    ('agents', 'process', 42),
    ('agents', 'cli_driver', 59),
    ('agents', 'run_output', 18),
    ('agents', 'run_lifecycle', 29),
    ('daemon-binding', 'worker_binding', 51),
    ('daemon-binding', 'binding_unit', 75),
    ('gitvane-daemon', 'daemon_unit', 31),
    ('gitvane-daemon', 'owned_process', 25),
    ('gitvane-core', 'review_analysis', 15),
    ('review-analysis', 'ordering', 76),
    ('agents', 'conflict_delivery', 11),
    ('gitvane-gpui', 'dashboard_flow', 76),
    ('gitvane-gpui', 'footer_parity', 28),
    ('gitvane-gpui', 'status_footer', 9),
    ('gitvane-gpui', 'shortcuts', 20),
    ('gitvane-gpui', 'core_flow_smoke', 8),
    ('gitvane-gpui', 'command_palette', 16),
    ('gitvane-gpui', 'surface_exclusivity', 13),
    ('gitvane-gpui', 'ref_reveal', 8),
    ('gitvane-gpui', 'worktree_inspection', 4),
    ('gitvane-gpui', 'history_job', 1),
    ('gitvane-gpui', 'history_load_work', 3),
    ('gitvane-gpui', 'source_open_split', 8),
    ('gitvane-gpui', 'byte_lru', 2),
    ('gitvane-gpui', 'recent_display', 2),
    ('gitvane-gpui', 'times', 1),
    ('gitvane-gpui', 'icons', 5),
    ('gitvane-gpui', 'ref_row', 3),
    ('gitvane-gpui', 'pull_request_card', 14),
    ('gitvane-gpui', 'window_placement', 9),
    ('gitvane-gpui', 'repository_model', 61),
    ('gitvane-gpui', 'repository_pull_requests', 26),
    ('gitvane-core', 'repository_pull_requests', 4),
    ('gitvane-gpui', 'commit_graph', 97),
    ('gitvane-gpui', 'diff_viewer', 24),
    ('gitvane-gpui', 'diff_presentation', 19),
    ('gitvane-gpui', 'diff_context', 12),
    ('gitvane-gpui', 'diff_close', 5),
    ('gitvane-gpui', 'commit_detail', 27),
    ('gitvane-gpui', 'commit_trailer_breaks', 1),
    ('gitvane-gpui', 'diff_reload_keeps_view', 1),
    ('workspace-runtime', 'dashboard_status_memo', 2),
    ('workspace-runtime', 'hotspot_memo', 1),
    ('gitvane-gpui', 'changed_files', 11),
    ('gitvane-gpui', 'managed_settings', 45),
    ('gitvane-gpui', 'settings_view', 35),
    ('gitvane-gpui', 'working_tree', 36),
    ('gitvane-gpui', 'repository_commands', 21),
    ('gitvane-gpui', 'file_inspection', 10),
    ('gitvane-gpui', 'repository_insights', 19),
    ('gitvane-gpui', 'insights_view', 3),
    ('gitvane-gpui', 'ci_insights', 3),
    ('gitvane-gpui', 'dependency_insights', 10),
    ('gitvane-core', 'dependency_diff_summary', 2),
    ('gitvane-gpui', 'operations', 45),
    ('gitvane-gpui', 'stack_panel', 14),
    ('gitvane-gpui', 'issue_intake', 26),
    ('gitvane-gpui', 'management', 45),
    ('gitvane-gpui', 'context_menu', 23),
    ('gitvane-gpui', 'repository_settings', 11),
    ('gitvane-gpui', 'appearance_palette', 9),
    ('gitvane-gpui', 'settings_numbers', 3),
    ('gitvane-gpui', 'settings_editors', 14),
    ('gitvane-gpui', 'remote_workers', 17),
    ('gitvane-gpui', 'remote_worker_panel', 7),
    ('gitvane-gpui', 'remote_worker_view', 36),
    ('gitvane-gpui', 'messages_tracing', 1),
    ('gitvane-gpui', 'watch_refresh', 8),
    ('gitvane-gpui', 'no_inline_banners', 2),
    ('gitvane-gpui', 'splitter_paint', 1),
    ('gitvane-gpui', 'selection_check', 11),
    ('gitvane-core', 'jira_triage', 2),
    ('store', 'owned_remote_data', 11),
)
TOOLS_CI_TEST_COUNT = 923
TOOLS_CI_TEST_DIGEST = '6d2daaa81cefdcc956aa032d374bf7630948f63e629c5c89b3833a51224651a8'
RESTORED_COMMIT_ROW_TESTS = (
    'arbitrary_commit_worktree_is_detached_and_creates_no_branch',
    'checkout_arbitrary_commit_detaches_head_without_moving_branch',
    'checkout_branch_runs_post_checkout_hook_with_attached_head',
    'checkout_commit_ignores_a_branch_named_like_the_oid',
    'checkout_commit_reports_failed_hook_after_updating_head',
    'checkout_commit_runs_configured_post_checkout_hook_after_detaching_head',
    'dirty_checkout_refuses_without_changing_head_or_bytes',
    'empty_commit_does_not_export_a_header_only_patch',
    'failed_partial_worktree_add_removes_filter_created_content',
    'failed_worktree_checkout_removes_directory_registration_and_branch',
    'failed_worktree_rollback_preserves_original_and_cleanup_errors',
    'generated_commit_patch_contains_a_real_diff',
    'oversized_worktree_gitlink_is_refused_during_failed_add_rollback',
    'preexisting_worktree_admin_directory_is_preserved',
    'preexisting_worktree_target_is_preserved',
)
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 1906)
EXPECTED_NAME_DIGESTS = {
    'gitvane-core/remote_reopen': '97db40725f47f1b968ec09dbfeeacdc4382c8982f16350c14b62b4424af870c2',
    'gitvane-core/remote_session_workers': '2be8d158ec06769b8ff7666a34a41fc47ed1417fb745c77571c0f614c5a51974',
    'gitvane-gpui/settings_numbers': '50d723431a86cda1ff2c52eeab37588e1fe870d77f95889473bec45ff7051f74',
    'gitvane-gpui/settings_editors': 'bb3e80b05f508f8a6798227eb6ab0eeb40b30fde065cfa6a4e0f42b581f56728',
    'gitvane-gpui/appearance_palette': '90a0c7516c165fa93cb6698f479654d2d32b4e1e7d458522aa7f93f287b4c70e',
    'gitvane-gpui/ref_row': '0857bb4bb999ff916f640e34235ec3b0ae7b1a9da46ff148f12cca4bb025b8d3',
    'agent-mcp': '13a99fe23e691bd6d3804be542e5afe9bf3182cd90d034cfffd4184bf3b5db94',
    'git-engine': '873f5308868dd441f406a7c228beb5e25a29f986138448bcab4748099707dda0',
    'agents': '8eb21a5138b6be560e64923a5c6efd90e5d15c81297a989126d889867b9cb0fa',
    'gitvane-core': 'b414d745436f127d94cdfeb4dce3ac6b50bc9941ce8b3bb726e8574e33079480',
    'gitvane-core/remote_integrations': 'd7e35922b4edd0bcce70f88a56cdd859eae2d6499ea99e2326c661b49c71080d',
    'gitvane-core/repository_pull_requests': '07a69c03f4c36cadcd9d46f111b72112964606abd8aceaee90ef617c16586c45',
    'gitvane-core/remote_consent': '0b8a640fce436a56122b3cafdf0b9a21fc9a095c5b0299f1a217c114744937cb',
    'gitvane-core/review_analysis': '9a9f53c062aa55690e903be28388164a4ecbf8ad82cf1f4cc025d7ea3fc43e32',
    'gitvane-core/dependency_diff_summary': 'efdbe85aaccc6dbf60df83ad1cb4fb959f2ee07089531f1957d56c8f2ffbbb79',
    'gitvane-core/issue_intake': 'b49ff62a06cd972df72fa78ae851db651380c9385dc3dfe93110df05d1d609da',
    'gitvane-core/stack_land': 'c8b4a542e9a3db9225fc7f6356103f9afdaffa62ed66305bc176240f647a0ec9',
    'gitvane-core/stack_import_binding': '74fbd6048733c71e398f8e9adc448a3b880f6ed85f6a8c93509f71603ef963f7',
    'agents/process': '70e87ecdae42c10b7518cc526ce58f0009bb4056e3ef7e69750efa40262dbe8b',
    'agents/cli_driver': '857926bea4bec1c32d8f0a04d7e001ae58beabb52a1d4767b806b99278d666b5',
    'agents/run_output': '186ce590d3a8f2961e66cbfacf03e0ab8068f9d99e15667f9828aec4e780f587',
    'agents/run_lifecycle': '2230fc9384765bc28b856d079bfaaf6fa026fdafc0337f806d0027d121e941c7',
    'daemon-binding/worker_binding': '1d6030ebc0e9dc7439f52d83bb4292c3cf69f2931fd9b408ef78934fe7477ac5',
    'daemon-binding/binding_unit': 'f552a2b2763904af3a86e10ecbb9cbcf4e8ec994dc1399ae3bdae2e0410ecbf0',
    'gitvane-daemon/daemon_unit': 'd254c3c2d9243c23e58831a6a87f00b5ae95dcc4d518314a70db788d12319227',
    'gitvane-daemon/owned_process': 'ac8fe2a9cf7e84636ea1e6e6b7ce08015da88fcecefac9e5cc43fc94bd1ba3ae',
    'store': 'c2c6f230d42f39e87576685c88968e24b3f59f011bbfcd8722ba48ac3273e0cc',
    'providers': 'e4d0ca0027cab41f9974a365865f3b38dc33e1ff1f52f8e9b3f0c0c01dd5e0c7',
    'shared-errors': 'ca720818a0c0499d300c0212fd3e830830876ff0ec15ebee23fe2ed831b81699',
    'shared-types': '708731cc9e9ad4482ca134c15df416eba5cf8bde3ae84d9c33f832c9ea6b2a55',
    'gitvane-cli': '7644f16f90dc073667caa490cc6659c7c7f5e754de544929b10fe17ccc4faca1',
    'workspace-runtime': '8a518d9390db17a2775c6ef93891075a41cb17e8af9f4e2db7b330352ab5f1c1',
    'workspace-runtime+lease-test-support': '77a3da43e2f120bdc4c5b178be96baf82f6bbbdcea73012a6bcae41711dbd294',
    'review-analysis/ordering': 'c61db2883734efc8e5ee8f6a188efcc43efda3dd967524f68830b6888f5881b4',
    'agents/conflict_delivery': '3ff798f3579c3ab55eb297edce6cb5e6ae7e221c50e67a6bc7086310b75925c8',
    'gitvane-gpui/dashboard_flow': '4e97c929310377d6e2b28055e4b53b8af178f758d88eb8a4b2bb1dbd13141e63',
    'gitvane-gpui/footer_parity': 'a212df578f0e6979cebe5b8b7117fc658ce3a9b75783a82f99ea97baf447bb5b',
    'gitvane-gpui/command_palette': 'c2cf2db666ce905cafd25c6cba914388e85d573bfdf8df3d6c1f1b36bc2abb30',
    'gitvane-gpui/surface_exclusivity': '27784390e1440ca761c726024d1f15f89c30d74450019185c834f9894263519b',
    'gitvane-gpui/ref_reveal': 'e7407733667e31b2102dd3b056719d6b72ea75750c4be43360cd76868950a0cb',
    'gitvane-gpui/worktree_inspection': '0e1b7e492b8bdc557018e6c1a98af54ce94b89405994c663a2ede60914d89488',
    'gitvane-gpui/history_job': '2e9cf2159a00255af9322a8d93118aacb5e60e325d53de2347f193fa64340899',
    'gitvane-gpui/history_load_work': 'a376d6b183247b1c5129f3d3c9f174a4757d7365dbb962f9f9df0dde27ee12a2',
    'gitvane-gpui/source_open_split': 'e29e02a9d05913eb2394c4488ba99ff08cf7fc9f30483247b784fda2f282feca',
    'gitvane-gpui/shortcuts': '2410f684cd11296a87c77c71685c4a69442ad1e08bed89557f16316dd6d8513f',
    'gitvane-gpui/core_flow_smoke': '5adeea37bcf1708e667b6cc13b78e0608d8688e363c176b79d7e560997b73437',
    'gitvane-gpui/status_footer': '87cf065ba6c1bef94b81b5e10d9fe0d672b0492bc6b5d27587ec027f9b1d80ec',
    'gitvane-gpui/byte_lru': '8115a3ca49d343517407844ce3aa32783f27d2de23f641d4c1694cf906bcba3a',
    'gitvane-gpui/recent_display': '0b3a3a1aefb23e9770994a19b2c9909e5f1dfb00bd19e20607a71fcde49d3ced',
    'gitvane-gpui/icons': '0e103ca4dac7029bc93db616113e56004548339b1cef8d9c31e98eb46740afa5',
    'gitvane-gpui/times': '28dca4c4225cbb23f4ecf7e970ed10af8b704f64a90a8042fa6821fbf8c1b4ba',
    'gitvane-gpui/window_placement': '810db3f8c17145fe1c39bdb0110fcb53979287c26812a4a80fb1a5fd7b3f1d22',
    'gitvane-gpui/pull_request_card': 'cd6d5edafe965b591259a4b7384548d4832af361761bb9a64192c07fb075d08f',
    'gitvane-gpui/repository_model': 'c498f4e3e6a4f06c6efba80523701bf61bef31bf35f75127614c68867024a51d',
    'gitvane-gpui/repository_pull_requests': 'f75a7eeeba86fba6b815e2610b42b32f64ae57ad682710d993872d7d73dde47f',
    'gitvane-gpui/diff_viewer': '872ff08a96893e405b39246d78900f046bd48f08b1026f6b34849d0c7a54565a',
    'gitvane-gpui/diff_presentation': 'a2436d89838d267aad907488a3b5ae4da716e5e4017ae8ba0515dbc208d3a13a',
    'gitvane-gpui/diff_context': 'e2997d273566a1df5a2949eddc558dfe90139efc79344d99c102cdf0705d5715',
    'gitvane-gpui/diff_close': '3d905ad5d124c1b0abb82347c5513175eeb56279ac7edd0436af9324af1f6be4',
    'gitvane-gpui/managed_settings': '129eeeb20912be913ab1589c09aad73e9a3add981d39836f6a00ed62e828263b',
    'gitvane-gpui/settings_view': '7e06493f18088e7d149e1936209420d78e5796c19c8bf982fd2997478a25f788',
    'gitvane-gpui/commit_detail': 'c64a2b7313bc242180a0a65665f20a12f640d7a01d3f080f0b9784f0b74d79e3',
    'gitvane-gpui/commit_trailer_breaks': 'a6070f9d0813043c79406fed0fa664db638e2c584da0914fb42030a5951b1100',
    'gitvane-gpui/diff_reload_keeps_view': '0b58ed760f2d7f5d5fc87bdc71b93bdf970c427f0a5d7d989ef9e72edef2894d',
    'workspace-runtime/dashboard_status_memo': 'eb2fdc821e7c7a3684c33091615d7e70aedee1009a649532ccae276f5e6f1735',
    'workspace-runtime/hotspot_memo': '47f6336aaa7d6375709760bb8a878abd960ef5a41881da264988950a4e4c733d',
    'gitvane-gpui/changed_files': '5c309af59c7a020c56e57daa88b4864f6c65f4a35015a2e9438bd5d09650676d',
    'gitvane-gpui/commit_graph': '1cdc7cc8fc503c6d4097520bafbb73b308e0fb832d65177f2e2e5dced3ad65d4',
    'gitvane-gpui/working_tree': '840c06e7e093acdfe13a6373c4fc892afdaeb081d680684e68a83f84ff7e7c47',
    'gitvane-gpui/repository_commands': 'da96cd11d9c62248ea7f835f03ffb207ff45db6a643f34c4487d838eceae0654',
    'gitvane-gpui/selection_check': '84d3464377cdcb7f9bff1e998c01fc12822072bffbc9dbf34dc51242e0a04563',
    'gitvane-gpui/watch_refresh': 'a4fc9335d97a5ae218de8baee28a85fd2c4cb417d59c18ac301a25d86cf14ea2',
    'gitvane-gpui/messages_tracing': '6ac923bf43571caad7002b4d8b49ae70c0599744fb8ecff2693f44c5c4fbb86c',
    'gitvane-gpui/remote_worker_view': '96a0ed5678a7359bc0eb8d395e7a9617a30c85e1157ba88e854ef79cc29da2c5',
    'gitvane-gpui/remote_workers': '0a004d7833d573ff99224fe5feb02f5a158f3364ba75d11d2f4633b7a382fe1b',
    'gitvane-gpui/remote_worker_panel': '9e0de7106bdcc4d983c36fd9734718735183f3acf587fd56d792269006243cde',
    'gitvane-gpui/file_inspection': '69cc92d783e5b0ed329f8ee4a52933e9f786c6c10a18e53e06c0b09366632cf7',
    'gitvane-gpui/ci_insights': '0f7c9911b2f0edc76cde406acaa80110974068d1986bcfc3e6db456e19963f83',
    'gitvane-gpui/dependency_insights': '6d19f198e10e14e1467e7549cda1d171c912002311773d7a0cac3d3752955429',
    'gitvane-gpui/insights_view': '6afa4e233226ffab67bb9538f7f105599f44c77112a4877ec73b2fbbbe329bb2',
    'gitvane-gpui/repository_insights': '913b10aff2db64be2b5100c12dad0fc681369576aecb15aaea4c6c05819e6c3e',
    'gitvane-gpui/stack_panel': 'e2f1f42945b87d40a011be9e239b38a8d590107ed8bd6833e782d036f8edf1db',
    'gitvane-gpui/issue_intake': 'c7bfb4ccbbc718065554d5a0eb99c9d3103c6dec464c16a8b5ac0d9f93341f14',
    'gitvane-gpui/operations': '15040abe211409768691f0d230632b86e2e672cd995bb32fc187df9b6c5a6061',
    'gitvane-gpui/management': 'd7f32bce8bb9dd88f8874154980e2002970279b973f3595cbcd5bd94067f5355',
    'gitvane-gpui/context_menu': '3c07a14e6be13a04a3c4c225fac21cd2ad141e8d1defc7405c463460252889f5',
    'gitvane-gpui/repository_settings': 'd170f89f945961436f7ad0ffea806721d6f9ee4fd8932fdbe5b44073871f8906',
    'gitvane-gpui/no_inline_banners': '7b15449890c0833cc49ce67f9201e24de771ad5caa121ad91319bb6096c1fceb',
    'gitvane-gpui/splitter_paint': 'f0be1325e51286afbaab870838f0e034d53eaae931569a5669811961a5b3f5d0',
    'gitvane-core/jira_triage': '8a130439cb17b5192d0f873a6894817feab27de552b866b421e3ab4fbefecd8d',
    'store/owned_remote_data': 'caa994bc9961cff09e4fcbe032e48d10c709fec920edd32c98670e2901203616',
}
AARCH64_LINUX_NAME_DIGESTS = {
    'agents': 'f4099a120020f1f27f282dfc6c4ba92d9e0a1c7d765e4d7052edc6f6faa88ae5',
}
MACOS_NAME_DIGESTS = {
    'git-engine': 'e8fe129eb329214d3ebfff420561136440c64998bb41674472bd1fea52523a8b',
    'agents': 'b5620759f53965ff683feae356a11df8f330b7a3eb02083b281157f33de16165',
    'shared-types': 'e256dd54adf192760c1ed2b5a54e5252c06dc5ec85e008b64cf7ed9c7ad26064',
    'gitvane-cli': '514b559387767526695e56f10c913ace4ffc533fb5f58612659a202f9da80199',
    'workspace-runtime': '802ca8f40b9343c7cb1e1066acd0a399e42ecd80661df6f9950de7261875dc83',
    'workspace-runtime+lease-test-support': '11211bedcab3599ee3b0aa22571e2c70818646bc36908405d24ab9adce294b6e',
}
FILTERED_TESTS = {
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 2495),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 1021),
}
REQUIRED_TEST_NAMES = {
    'git-engine': (
        'repository_discovery::git_dir_discovery_does_not_pollute_the_shared_test_process',
        'branches_batch::independent_pairs_stop_at_their_own_shared_history',
        'diff_renames::selected_workdir_rename_retains_edited_hunk_without_listing_first',
        'conflicts::resolve_started_merge_accepts_ours_and_continues',
        'conflicts::resolve_started_merge_accepts_theirs_and_continues',
        'change_token::worktree_lifecycle_invalidates_the_token_while_linked_content_edits_do_not',
        'change_token::registration_removal_preserves_accessible_checkout_with_unreadable_gitlink',
        'worktrees::prune_replays_registration_only_removal_with_inaccessible_checkout',
    ),
}
ADDED_TEST_NAMES = {
    'gitvane-gpui/commit_detail': (
        'the_hash_action_dispatches_copy_hash_with_the_full_sha',
        'the_parent_row_dispatches_navigate_with_the_parent_sha',
        'the_idle_detail_renders_the_clock_notice_without_a_missing_sha',
        'a_missing_commit_renders_the_clock_notice_with_its_sha',
    ),
    'gitvane-gpui/commit_graph': (
        'the_first_page_of_three_branches_fills_the_page_and_carries_head',
        'the_limit_notice_appears_only_when_the_node_bound_is_reached',
    ),
    'gitvane-gpui/appearance_palette': (
        'island_tokens_match_the_vue_values_in_both_themes',
        'surface_variants_carry_distinct_tokens',
        'alpha_tints_composite_over_the_diff_surface',
    ),
    'gitvane-gpui/surface_exclusivity': (
        'three_repository_islands_are_inset_from_the_shell_and_separated_by_the_gap',
    ),
    'gitvane-gpui/remote_worker_view': (
        'the_toolbar_and_the_sidebar_float_as_islands_separated_by_the_gap',
    ),
    'gitvane-gpui/pull_request_card': (
        'updated_ago_picks_the_largest_unit',
        'updated_ago_treats_a_future_timestamp_as_now',
        'every_notice_has_distinct_copy',
        'every_filter_has_distinct_label',
        'filters_select_the_matching_groups',
        'only_http_and_https_urls_are_browsable',
        'connected_row_maps_account_pills_and_age',
        'connected_row_hides_the_login_for_a_single_account',
        'unavailable_account_row_keeps_the_derived_web_url',
        'unavailable_account_row_without_an_origin_has_no_web_url',
        'card_is_hidden_without_provider_accounts',
        'group_views_carry_notices_and_empty_lines',
    ),
    'gitvane-gpui/repository_model': (
        'sections_follow_the_fixed_order',
        'local_branches_list_the_current_branch_first',
        'remote_branches_group_per_remote_without_the_remote_prefix',
        'tags_are_sorted_and_stashes_keep_listing_order',
        'filter_is_case_insensitive_across_every_kind',
        'filter_hides_sections_and_remote_groups_without_matches',
        'row_ids_are_unique_across_kinds',
        'operation_prefers_rebase_then_cherry_pick_then_merge',
        'current_branch_ignores_remote_heads',
        'unavailable_mapping_follows_the_typed_variant',
        'unavailable_lines_are_distinct_per_reason',
        'only_the_latest_load_is_admitted',
        'remote_branches_outside_their_remote_are_not_listed',
    ),
    'gitvane-gpui/shortcuts': (
        'numpad_add_and_subtract_zoom_the_workspace',
    ),
    'gitvane-gpui/context_menu': (
        'set_upstream_without_an_upstream_prompts_empty_and_refuses_submit',
    ),
    'git-engine': (
        'graph_pages::delayed_streamed_graph_render_retains_state_and_resume_reports_expiry',
        'graph_pages::streamed_graph_externalizes_state_at_the_negotiated_cursor_budget',
        'graph_pages::streamed_log_terminal_commit_uses_the_full_response_budget',
        'graph_pages::streamed_wide_graph_externalizes_state_and_renders_across_pages',
    ),
    'store': (
        'sql_pull_request_sync::ingest_page_failure_leaves_rows_and_revision_unchanged',
        'engine_safety::a_commit_from_another_handle_advances_the_subscribed_counter',
        'engine_safety::a_burst_of_foreign_commits_is_published_up_to_the_last_one',
        'closed_store::reads_and_writes_after_close_return_the_closed_variant',
        'legacy_state_notice::an_absent_file_yields_no_notice_and_no_marker',
        'legacy_state_notice::a_present_file_yields_one_notice_then_none',
        'legacy_state_notice::an_existing_marker_yields_no_notice',
        'legacy_state_notice::the_legacy_file_is_left_untouched',
        'legacy_state_notice::racing_takers_produce_exactly_one_notice',
        'settings_file::app_settings_record_migrates_into_the_file_once',
        'settings_file::repository_records_migrate_to_files_and_a_vanished_repository_is_skipped',
        'settings_file::invalid_settings_files_are_rejected_with_the_offending_line',
        'settings_file::put_preserves_user_comments_and_table_order',
        'settings_file::a_failed_repository_migration_opens_the_store_keeps_the_record_and_reports_unavailable',
        'settings_file::a_failed_app_migration_is_retried_and_a_deleted_record_is_not_an_error',
        'settings_file::non_canonical_and_non_repository_identities_are_refused_and_write_nothing',
        'settings_file::a_failing_staging_cleanup_is_reported_with_the_original_failure',
        'settings_file::a_newer_settings_file_is_not_overwritten',
        'settings_file::an_edited_file_wins_over_a_diverging_legacy_record_and_the_record_is_dropped',
        'settings_file_processes::a_held_lock_blocks_a_writing_process',
        'settings_file_processes::two_processes_writing_concurrently_leave_a_valid_file',
        'settings_file_processes::concurrent_openers_migrate_exactly_once',
        'settings_file_processes::two_processes_setting_different_keys_both_persist',
        'durable_workspace::corrupt_legacy_app_settings_record_opens_the_store_and_reports_unavailable',
        'write_set_staging::an_empty_set_stages_nothing',
        'write_set_staging::a_put_is_staged_as_a_put_only',
        'write_set_staging::a_delete_is_staged_as_a_delete_only',
        'write_set_staging::a_delete_after_a_put_wins',
        'write_set_staging::a_put_after_a_delete_wins',
        'write_set_staging::a_prefix_delete_after_a_put_removes_the_staged_put',
        'write_set_staging::a_put_after_a_prefix_delete_is_staged',
        'write_set_staging::a_repository_of_a_recorded_account_stages',
        'write_set_staging::a_repository_of_an_account_deleted_in_the_same_write_set_is_rejected',
    ),
    'providers': (
        'jira::adf_nested_lists_indent_from_their_parent_markers',
        'jira::oversized_issue_lists_keep_issue_and_report_partial',
        'jira::project_short_names_follow_fixture_pages',
        'jira::account_verification_preserves_authentication_failure',
        'jira::adf_link_parentheses_cannot_break_markdown_target',
        'jira::transitions_return_entire_bounded_response',
    ),
    'workspace-runtime': (
        'reads::retained_plain_log_cursor_round_trips_through_admitted_reads',
        'agent_run_io::cli_stderr_tail_masks_evicted_json_escaped_credential_key',
        'agent_run_io::cli_stderr_tail_masks_evicted_fully_escaped_credential_key',
        'agent_run_io::cli_stderr_tail_masks_evicted_escaped_key_with_long_separators',
        'settings_watch::an_external_valid_write_gives_one_changed_within_the_coalesce_window',
        'settings_watch::an_invalid_write_reports_the_line_and_keeps_the_last_good_value',
        'settings_watch::recovering_the_same_valid_content_after_an_invalid_write_emits_changed_again',
        'settings_watch::a_global_only_key_in_a_repository_file_is_rejected_and_the_override_stays_empty',
        'settings_watch::a_repository_override_shadows_global_only_for_repository_scope_keys',
    ),
    'shared-types': (
        'agent_tooling::credential_prefix_decodes_every_production_marker_at_every_escape_split',
        'agent_tooling::credential_prefix_preserves_literal_and_malformed_escape_detection',
        'agent_tooling::credential_prefix_retains_decoded_markers_across_long_ignored_separators',
        'agent_tooling::credential_prefix_resets_only_on_actual_newlines',
        'agent_tooling::credential_prefix_preserves_benign_prefixes',
        'agent_tooling::credential_prefix_marks_every_backslash_prefix_sensitive',
    ),
    'gitvane-cli': (
        'log::emitted_log_cursor_pages_large_history_to_the_unpaged_log',
        'log::long_ref_selection_emits_a_resumable_remote_cursor',
        'log::path_log_cursor_rejects_foreign_repository_and_changed_history',
        'log::remote_log_pages_with_reduced_limit_and_rejects_unresumable_minimum_limit',
        'jira_commands::jira_list_renders_fixture_success_and_next_page',
        'jira_commands::jira_show_renders_fixture_success',
        'jira_commands::jira_search_renders_fixture_success',
        'settings_scopes::settings_show_and_set_round_trip_in_both_scopes_and_path_prints_the_file',
        'settings_scopes::every_repository_scope_descriptor_is_listed_as_a_repository_key',
        'settings_scopes::unset_repository_toggles_show_their_descriptor_default_and_explicit_false_survives',
        'settings_scopes::a_global_only_key_under_repo_is_refused_and_writes_nothing',
    ),
}


def pinned_population(package, target):
    pinned = [count for owner, name, count in ADDITIONAL_TESTS
              if (owner, name) == (package, target)]
    consolidated = CONSOLIDATED_TESTS.get(package)
    if consolidated is not None and consolidated[0] == target:
        pinned.append(consolidated[1])
    if len(pinned) != 1:
        raise ValueError(f'{package}/{target}: no single pinned test population')
    return pinned[0]


def selected_unit_names(arguments):
    names = []
    index = 0
    while index < len(arguments):
        argument = arguments[index]
        if argument == '--':
            break
        if argument in AMBIGUOUS_SELECTORS:
            raise ValueError(f'{argument} selects an unpredictable number of test binaries')
        if argument == LIB_SELECTOR:
            names.append(argument)
        elif argument in NAMED_SELECTORS:
            index += 1
            if index == len(arguments) or arguments[index].startswith('-'):
                raise ValueError(f'{argument} requires a value')
            names.append(f'{argument} {arguments[index]}')
        index += 1
    if not names:
        raise ValueError('lane population requires an explicit test binary selection')
    return names


def selected_units(arguments):
    return len(selected_unit_names(arguments))


def cargo(arguments, launcher=None):
    command = [sys.executable, SNAPSHOT, 'test', *arguments]
    process = (launcher or subprocess.Popen)(
        command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    collected = []
    for line in process.stdout:
        sys.stdout.write(line)
        sys.stdout.flush()
        collected.append(line)
    process.stdout.close()
    status = process.wait()
    if status != 0:
        raise ValueError(f'cargo test exited {status}')
    return ''.join(collected)


def headers(arguments, launcher=None, expected_test_count=None):
    check_populations(
        cargo(arguments, launcher),
        selected_unit_names(arguments),
        expected_test_count,
    )


def check_populations(output, names, expected_test_count=None):
    reported = []
    harness_name = None
    for line in output.splitlines():
        header = HARNESS_HEADER.fullmatch(line)
        if header:
            harness_name = header.group(1)
        population = POPULATION_HEADER.fullmatch(line)
        if population:
            label = harness_name if harness_name is not None else f'harness #{len(reported) + 1} (target header unavailable)'
            reported.append((label, int(population.group(1))))
            harness_name = None
    counts = [count for _, count in reported]
    if len(counts) != len(names):
        raise ValueError(
            f'{len(counts)} test binaries reported a population, {len(names)} were selected'
        )
    empty = [name for name, count in reported if count == 0]
    if empty:
        raise ValueError(f'selected test binaries reported an empty population: {", ".join(empty)}')
    if expected_test_count is not None and sum(counts) != expected_test_count:
        raise ValueError(
            f'{sum(counts)} tests ran, {expected_test_count} were expected'
        )
    print(f'lane population: {sum(counts)} tests across {len(names)} selected binaries')


def clippy_compiler_artifact_paths(arguments, launcher=None):
    command = [sys.executable, SNAPSHOT, 'clippy', *arguments]
    process = (launcher or subprocess.Popen)(
        command, stdout=subprocess.PIPE, stderr=None, text=True,
    )
    paths = []
    for line in process.stdout:
        line = line.strip()
        if not line:
            continue
        message = json.loads(line)
        if message.get('reason') == COMPILER_ARTIFACT:
            paths.append(message['target']['src_path'])
    process.stdout.close()
    status = process.wait()
    if status != 0:
        raise ValueError(f'cargo clippy exited {status}')
    return paths


def source_parser():
    parser_path = Path(__file__).with_name('repin.py')
    spec = importlib.util.spec_from_file_location('repin', parser_path)
    parser = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(parser)
    return parser


def argument_target(arguments):
    targets = [arguments[index + 1] for index, argument in enumerate(arguments[:-1]) if argument == TARGET_ARGUMENT]
    if len(targets) > 1:
        raise ValueError('lane population accepts one --target')
    return targets[0] if targets else None


def declared_test_names(source, features=None):
    return source_parser().source_tests(Path(source), features)


def declared_target_test_names(source, target):
    return source_parser().target_tests(source, target)


def harness_results(output):
    results = {}
    current = None
    for line in output.splitlines():
        harness = HARNESS_PATH.match(line)
        if harness:
            current = harness.group(1)
            results.setdefault(current, set())
            continue
        result = TEST_RESULT.match(line)
        if result and current is not None:
            results[current].add(result.group(1))
    return results


def target_platform(triple, sources, arguments, launcher=None):
    names = selected_unit_names(arguments)
    output = cargo(arguments, launcher)
    check_populations(output, names)
    results = harness_results(output)
    parser = source_parser()
    for source in sources:
        declared = set(parser.target_tests(source, triple))
        if not declared:
            raise ValueError(f'{source} declares no tests for {triple}')
        matches = [path for path in results if source.endswith(path)]
        if len(matches) != 1:
            raise ValueError(f'{source}: {len(matches)} test binaries ran for it, expected exactly one')
        missing = sorted(declared - results[matches[0]])
        if missing:
            raise ValueError(
                f'{source}: {len(missing)} of {len(declared)} tests declared for {triple} did not run: '
                f'{", ".join(missing)}'
            )
        print(f'lane population: all {len(declared)} tests declared in {source} for {triple} ran')


def gated(source, arguments, launcher=None):
    target = argument_target(arguments)
    declared = len(declared_target_test_names(source, target) if target else declared_test_names(source))
    if declared == 0:
        raise ValueError(f'{source} declares no test attributes for this lane to compile')
    target = Path(source).as_posix()
    compiled = [path for path in clippy_compiler_artifact_paths(arguments, launcher) if path.endswith(target)]
    if not compiled:
        raise ValueError(
            f'{source} declares {declared} tests but no clippy compiler-artifact named it: the target never compiled'
        )
    print(f'lane population: {declared} declared tests compiled from {source} ({compiled[0]})')


def assert_restored_commit_row_tests(names):
    restored = {name.rsplit('::', 1)[-1] for name in names if name.startswith('commit_row_actions::')}
    expected = set(RESTORED_COMMIT_ROW_TESTS)
    if restored != expected:
        missing = sorted(expected - restored)
        extra = sorted(restored - expected)
        raise ValueError(f'git-engine: commit row tests differ from approved inventory: missing {missing}, extra {extra}')


def is_aarch64_linux():
    return sys.platform == 'linux' and platform.machine() in AARCH64_MACHINES


def expected_discovered(package, target, expected, features=None, skip=None):
    if sys.platform == 'darwin':
        if features is not None:
            expected = MACOS_FEATURE_TESTS.get((package, features), expected)
        elif package in MACOS_CONSOLIDATED_TESTS:
            expected = MACOS_CONSOLIDATED_TESTS[package]
            if skip is not None:
                unfiltered = CONSOLIDATED_TESTS[package][1]
                filtered = FILTERED_TESTS[package][1]
                expected -= unfiltered - filtered
    elif is_aarch64_linux():
        expected = AARCH64_LINUX_CONSOLIDATED_TESTS.get((package, target), expected)
    return expected


def assert_discovered(package, target, expected, features=None, skip=None, launcher=None):
    arguments = ['--locked', '-p', package]
    if features is not None:
        arguments.extend(['--features', features])
    arguments.extend(['--test', target, '--', '--list'])
    if skip is not None:
        arguments.extend(['--skip', skip])
    expected = expected_discovered(package, target, expected, features, skip)
    check_listing(package, target, expected, cargo(arguments, launcher), features, skip)


def check_listing(package, target, expected, output, features=None, skip=None):
    names = DISCOVERED_TEST.findall(output)
    summaries = DISCOVERED_SUMMARY.findall(output)
    if len(summaries) != 1 or len(names) != expected or int(summaries[0][0]) != expected:
        raise ValueError(
            f'{package}: expected {expected} discovered tests, '
            f'found {len(names)} names and {summaries} summaries'
        )
    if len(set(names)) != expected:
        raise ValueError(f'{package}: discovered test names are not unique')
    consolidated_target = CONSOLIDATED_TESTS.get(package)
    inventory = (
        package
        if consolidated_target is not None and target == consolidated_target[0]
        else f'{package}/{target}'
    )
    missing = set(REQUIRED_TEST_NAMES.get(inventory, ())) - set(names)
    if missing:
        raise ValueError(f'{package}: required tests absent: {", ".join(sorted(missing))}')
    missing_added = set(ADDED_TEST_NAMES.get(inventory, ())) - set(names)
    if missing_added:
        raise ValueError(f'{package}: added tests absent: {", ".join(sorted(missing_added))}')
    if package == 'git-engine':
        assert_restored_commit_row_tests(names)
    if skip is None:
        identity = inventory
        if features is not None:
            identity = f'{identity}+{features}'
        expected_digest = EXPECTED_NAME_DIGESTS.get(identity)
        if sys.platform == 'darwin':
            expected_digest = MACOS_NAME_DIGESTS.get(identity, expected_digest)
        elif is_aarch64_linux():
            expected_digest = AARCH64_LINUX_NAME_DIGESTS.get(identity, expected_digest)
        if expected_digest is None:
            raise ValueError(f'{identity}: no approved test inventory')
        added = set(ADDED_TEST_NAMES.get(package, ())) if inventory == package else set()
        baseline_names = (
            name for name in names
            if name not in added
            and (package != 'git-engine' or not name.startswith('commit_row_actions::'))
        )
        basenames = sorted(name.rsplit('::', 1)[-1] for name in baseline_names)
        actual_digest = hashlib.sha256('\n'.join(basenames).encode()).hexdigest()
        if actual_digest != expected_digest:
            raise ValueError(
                f'{identity}: discovered test names differ from approved inventory; '
                f'expected digest {expected_digest}, actual digest {actual_digest}, '
                f'discovered count {len(names)}'
            )
    print(f'lane population: {package} discovered {expected} tests')


def assert_inventory_targets_exist():
    identities = set(CONSOLIDATED_TESTS) | {f'{package}/{target}' for package, target, _ in ADDITIONAL_TESTS}
    unknown = (set(REQUIRED_TEST_NAMES) | set(ADDED_TEST_NAMES)) - identities
    if unknown:
        raise ValueError(f'test name inventory keys without a discovered target: {sorted(unknown)}')


def listing_sections(output):
    sections = {}
    current = None
    for line in output.splitlines():
        binary = LISTED_BINARY.fullmatch(line)
        if binary:
            current = binary.group(1)
            if current in sections:
                raise ValueError(f'{current}: listed by more than one test binary')
            sections[current] = []
        elif current is not None:
            sections[current].append(line)
    return {target: '\n'.join(lines) for target, lines in sections.items()}


def skipped_listing(listing, skip):
    kept = [
        line for line in listing.splitlines()
        if not DISCOVERED_SUMMARY.fullmatch(line)
        and not ((name := DISCOVERED_TEST.fullmatch(line)) and skip in name.group(1))
    ]
    count = sum(1 for line in kept if DISCOVERED_TEST.fullmatch(line))
    return '\n'.join([*kept, f'{count} tests, 0 benchmarks'])


def listing_groups(requests):
    groups = {}
    for package, target, _, _ in requests:
        targets = groups.setdefault(package, [])
        if target not in targets:
            targets.append(target)
    return groups


def group_listings(package, targets, launcher=None):
    arguments = ['--locked', '-p', package]
    for target in targets:
        arguments.extend(['--test', target])
    arguments.extend(['--', '--list'])
    sections = listing_sections(cargo(arguments, launcher))
    if set(sections) != set(targets):
        raise ValueError(
            f'{package}: listed test binaries differ from the selection: '
            f'missing {sorted(set(targets) - set(sections))}, '
            f'unexpected {sorted(set(sections) - set(targets))}'
        )
    return {(package, target): sections[target] for target in targets}


def consolidated_requests():
    requests = []
    for package, (target, expected) in CONSOLIDATED_TESTS.items():
        requests.append((package, target, expected, None))
        if package in FILTERED_TESTS:
            skip, filtered_expected = FILTERED_TESTS[package]
            requests.append((package, target, filtered_expected, skip))
    requests.extend((package, target, expected, None) for package, target, expected in ADDITIONAL_TESTS)
    return requests


def consolidated(launcher=None):
    assert_inventory_targets_exist()
    requests = consolidated_requests()
    listings = {}
    for package, targets in listing_groups(requests).items():
        listings.update(group_listings(package, targets, launcher))
    for package, target, expected, skip in requests:
        listing = listings[(package, target)]
        if skip is not None:
            listing = skipped_listing(listing, skip)
        check_listing(package, target, expected_discovered(package, target, expected, None, skip), listing, None, skip)
    package, target, features, expected = FEATURE_TESTS
    assert_discovered(package, target, expected, features=features, launcher=launcher)


def main(argv, launcher=None):
    if not argv:
        raise ValueError('lane population requires a mode')
    mode, rest = argv[0], argv[1:]
    if mode == HEADERS:
        headers(rest, launcher)
    elif mode == EXPECTED_TEST_COUNT:
        if len(rest) < 2:
            raise ValueError(f'{EXPECTED_TEST_COUNT} requires a count and test arguments')
        expected_test_count = int(rest[0])
        if expected_test_count < 1:
            raise ValueError(f'{EXPECTED_TEST_COUNT} must be positive')
        headers(rest[1:], launcher, expected_test_count)
    elif mode == GATED:
        if not rest:
            raise ValueError('gated mode requires the cfg-gated source path')
        gated(rest[0], rest[1:], launcher)
    elif mode == PLATFORM:
        if len(rest) < 3:
            raise ValueError('platform mode requires a target triple, comma-separated sources and cargo arguments')
        target_platform(rest[0], rest[1].split(SOURCE_SEPARATOR), rest[2:], launcher)
    elif mode == 'consolidated':
        if rest:
            raise ValueError('consolidated mode takes no arguments')
        consolidated(launcher)
    else:
        raise ValueError(f'unknown lane population mode: {mode}')


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as error:
        print(f'lane population: {error}', file=sys.stderr)
        sys.exit(1)
