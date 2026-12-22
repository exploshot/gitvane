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
LIST_ARGUMENT = '--list'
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
    'gitvane-gpui/gitvane_gpui_integration': (
        'managed_settings::every_managed_page_loads_child',
        'managed_settings::signing_edits_child',
    ),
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
        'subtrees::mutation::fetch_tests::stalled_http_checks_total_deadline_and_closes_socket',
        'subtrees::mutation::fetch_tests::stalled_http_observes_cancellation_without_transfer_progress',
        'subtrees::mutation::fetch_tests::trickled_http_headers_do_not_restart_the_total_deadline',
        'subtrees::mutation::fetch_tests::dns::cancellation_interrupts_an_active_dns_lookup',
    ),
    'git-engine/git_engine_integration': (
        'clone_process::clone_process_cancel_terminates_the_child_and_removes_the_partial_destination',
        'clone_process::clone_process_cancel_observed_after_a_successful_exit_keeps_the_clone',
        'clone_process::clone_process_cancel_racing_a_fast_exit_never_hangs_or_deletes_a_finished_clone',
        'ssh_transport::stalled_ssh_fetch_times_out_and_kills_its_process_group',
        'ssh_transport::ssh_pull_cancellation_stops_an_active_transfer',
        'ssh_transport::stopped_ssh_group_returns_without_hanging',
        'merge_recovery::lane_merge_recovery_refuses_in_place_merge_head_aba',
    ),
    'gitvane-gpui/gitvane_gpui_integration': (
        'ref_reveal::revealing_a_tip_a_mid_history_commit_and_the_root_over_a_warm_index_lands_on_the_selected_row',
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
        'accounts_issues::oauth_start_failure_reports_a_typed_cause_without_polling',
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
        'records_authoritative_diff_for_bounded_review_inventory',
        'bounded_authoritative_diff_stays_within_recorded_ceiling',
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
        'linux_backend::child_exit_wait_keeps_deadline_and_can_be_retried',
        'backend::preview_forwarding_releases_idle_stream_slots_and_stops_promptly',
        'session::native_handshake_reader_rejects_silent_guest_within_deadline',
        'session::native_task_close_still_requires_peer_eof_before_deadline',
        'session::guest_mcp_exchange_times_out_and_closes_session',
        'session::stop_during_worktree_scan_confirms_teardown_and_ends_checks',
        'preview_poll::hangup_releases_wait_and_shutdown_interrupts_idle_accept',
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
    'gitvane-core/browser': (
        'browser_returns_while_opener_is_still_running',
    ),
    'agents/child_io': (
        'child_exit_wakes_while_a_grandchild_keeps_stdout_open',
        'pipe_wait_obeys_deadline_without_a_process_event',
        'capture_times_out_even_after_both_output_pipes_close',
        'cancellation_interrupts_blocked_input_and_keeps_child_unreaped',
        'capture_truncates_open_descendant_pipes_at_the_drain_deadline',
        'capture_rejects_oversized_output_without_waiting_for_exit',
    ),
    'agents/agents': (
        'child_io::tests::missing_process_descriptor_bounds_exit_probes',
        'child_io::tests::native_exit_descriptors_close_on_exec',
    ),
    'workspace-runtime/workspace_runtime': (
        'history_index::tests::admission_notifications_do_not_extend_the_deadline',
        'history_index::tests::current_hotspots_report_building_when_index_entries_are_at_capacity',
    ),
}
DISCOVERED_TEST = re.compile(r'^([^\s].*): test$', re.MULTILINE)
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
CONSOLIDATED_TESTS = {
    'agent-mcp': ('agent_mcp_integration', 95),
    'git-engine': ('git_engine_integration', 2601),
    'agents': ('agents_integration', 628),
    'gitvane-core': ('issue_tracker_origin', 32),
    'store': ('store_integration', 1046),
    'providers': ('providers_integration', 1144),
    'shared-errors': ('shared_errors_integration', 67),
    'shared-types': ('shared_types_integration', 542),
    'workspace-runtime': ('workspace_runtime_integration', 1936),
    'gitvane-cli': ('gitvane_cli_integration', 1604),
    'gitvane-gpui': ('gitvane_gpui_integration', 1252),
}
AARCH64_MACHINES = ('aarch64', 'arm64')
AARCH64_LINUX_CONSOLIDATED_TESTS = {
    ('agents', 'agents_integration', None, None): 608,
}
MACOS_CONSOLIDATED_TESTS = {'agents': 621, 'git-engine': 2596, 'shared-types': 543, 'workspace-runtime': 1939, 'gitvane-cli': 1604, 'providers': 1143}
MACOS_FEATURE_TESTS = {('workspace-runtime', 'lease-test-support'): 1962}
ADDITIONAL_TESTS = (
    ('gitvane-core', 'team_document_replica_iroh', 8),
    ('gitvane-core', 'remote_consent', 20),
    ('gitvane-core', 'issue_intake', 5),
    ('gitvane-core', 'remote_integrations', 2),
    ('gitvane-core', 'remote_reopen', 23),
    ('gitvane-core', 'remote_session_workers', 4),
    ('gitvane-core', 'stack_land', 27),
    ('gitvane-core', 'stack_import_binding', 23),
    ('agents', 'process', 42),
    ('agents', 'cli_driver', 59),
    ('agents', 'run_output', 18),
    ('agents', 'run_lifecycle', 29),
    ('daemon-binding', 'worker_binding', 51),
    ('daemon-binding', 'binding_unit', 76),
    ('gitvane-daemon', 'daemon_unit', 31),
    ('gitvane-daemon', 'owned_process', 25),
    ('gitvane-core', 'review_analysis', 16),
    ('review-analysis', 'ordering', 76),
    ('agents', 'conflict_delivery', 11),
    ('gitvane-core', 'repository_pull_requests', 4),
    ('workspace-runtime', 'dashboard_status_memo', 2),
    ('workspace-runtime', 'hotspot_memo', 1),
    ('gitvane-core', 'dependency_diff_summary', 2),
    ('gitvane-core', 'jira_triage', 2),
    ('store', 'owned_remote_data', 11),
)
TOOLS_CI_TEST_COUNT = 1075
TOOLS_CI_TEST_DIGEST = 'abc30facd385f2abceebd7529d236d5f8f656bc29961dd479b87d9f59e98b687'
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
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 1959)
EXPECTED_NAME_DIGESTS = {
    'gitvane-core/team_document_replica_iroh': '804eec2c0da043698170d0bb355f5a3dd41d061a8d720069da5e2262805a65d0',
    'gitvane-core/remote_reopen': 'a41588c16aabc0ec3cd143a45c752eb7d53676f253a314ebf19c71099b9df8ad',
    'gitvane-core/remote_session_workers': '2be8d158ec06769b8ff7666a34a41fc47ed1417fb745c77571c0f614c5a51974',
    'agent-mcp': '3fb8af562c4680ab89007b7be57e6fc24871fabf18dd5f5e34b4ca41301917e0',
    'git-engine': 'e988ff3a1e1124c0003eb616f3391b85a3df8200f5ff94aa1a1a9e70c19edb1a',
    'agents': '0bf663957abfc5eeeb0d82402b84dee0913ad5006ec738eff2f968cc394cdbc3',
    'gitvane-core': 'b414d745436f127d94cdfeb4dce3ac6b50bc9941ce8b3bb726e8574e33079480',
    'gitvane-core/remote_integrations': 'd7e35922b4edd0bcce70f88a56cdd859eae2d6499ea99e2326c661b49c71080d',
    'gitvane-core/repository_pull_requests': '07a69c03f4c36cadcd9d46f111b72112964606abd8aceaee90ef617c16586c45',
    'gitvane-core/remote_consent': '0b8a640fce436a56122b3cafdf0b9a21fc9a095c5b0299f1a217c114744937cb',
    'gitvane-core/review_analysis': 'bc701a9bc15819ba90a6dcb12943b0c7e50e81c77a9cb9d7b7ae9deb411926e7',
    'gitvane-core/dependency_diff_summary': 'efdbe85aaccc6dbf60df83ad1cb4fb959f2ee07089531f1957d56c8f2ffbbb79',
    'gitvane-core/issue_intake': 'b49ff62a06cd972df72fa78ae851db651380c9385dc3dfe93110df05d1d609da',
    'gitvane-core/stack_land': 'c8b4a542e9a3db9225fc7f6356103f9afdaffa62ed66305bc176240f647a0ec9',
    'gitvane-core/stack_import_binding': '74fbd6048733c71e398f8e9adc448a3b880f6ed85f6a8c93509f71603ef963f7',
    'agents/process': '70e87ecdae42c10b7518cc526ce58f0009bb4056e3ef7e69750efa40262dbe8b',
    'agents/cli_driver': '857926bea4bec1c32d8f0a04d7e001ae58beabb52a1d4767b806b99278d666b5',
    'agents/run_output': '186ce590d3a8f2961e66cbfacf03e0ab8068f9d99e15667f9828aec4e780f587',
    'agents/run_lifecycle': '2230fc9384765bc28b856d079bfaaf6fa026fdafc0337f806d0027d121e941c7',
    'daemon-binding/worker_binding': '1d6030ebc0e9dc7439f52d83bb4292c3cf69f2931fd9b408ef78934fe7477ac5',
    'daemon-binding/binding_unit': '9f086eaf75ffc9d1fe0f0c26a8f594a70e05b0ec1145e1a0cfbdb2e95818c865',
    'gitvane-daemon/daemon_unit': 'd254c3c2d9243c23e58831a6a87f00b5ae95dcc4d518314a70db788d12319227',
    'gitvane-daemon/owned_process': 'ac8fe2a9cf7e84636ea1e6e6b7ce08015da88fcecefac9e5cc43fc94bd1ba3ae',
    'store': 'baa84d4b12bb96a6df168fb05a67f1a8899b4bc342dd100d21b3a2c63637b05c',
    'providers': '9da83898864ecb3325de11f6b82dd52b698cf64804ad1d6d92ba41352a9c2d62',
    'shared-errors': '293eedb71fd27f8f15cd4abd29df5559c62020cb8cd94832b77a391df4297bbe',
    'shared-types': '18dfb3f5812a0cd7f517677526dac43056f33d94e01b199ae500a5f4a46c1411',
    'gitvane-cli': '46c1ef62223615693e65da774ccb087ed7e0d174fb5dc964fb66f448bc82601f',
    'gitvane-gpui': '135a9ce592e6a1b76c6f40424cb089c051488046f2dcdff80eb533a8637bc628',
    'workspace-runtime': 'fe6fc1a994bb9f8af85a1b15e9391a1ece78e8135819d10784579ace7b6983e8',
    'workspace-runtime+lease-test-support': '356d8deefd67620fad273247ef5bae7b902a6833136ed0869e24282e14451059',
    'review-analysis/ordering': 'c61db2883734efc8e5ee8f6a188efcc43efda3dd967524f68830b6888f5881b4',
    'agents/conflict_delivery': '3ff798f3579c3ab55eb297edce6cb5e6ae7e221c50e67a6bc7086310b75925c8',
    'workspace-runtime/dashboard_status_memo': 'eb2fdc821e7c7a3684c33091615d7e70aedee1009a649532ccae276f5e6f1735',
    'workspace-runtime/hotspot_memo': '47f6336aaa7d6375709760bb8a878abd960ef5a41881da264988950a4e4c733d',
    'gitvane-core/jira_triage': '8a130439cb17b5192d0f873a6894817feab27de552b866b421e3ab4fbefecd8d',
    'store/owned_remote_data': 'caa994bc9961cff09e4fcbe032e48d10c709fec920edd32c98670e2901203616',
}
AARCH64_LINUX_NAME_DIGESTS = {
    'agents': 'f85c696e12668cf0bbddc5f09e112deaeee23146f78585bbe4225fd7f2cee081',
}
MACOS_NAME_DIGESTS = {
    'providers': '4db319cc3a52daafc9340e827f54feb7b184e8af3077e2e3791780231156d5b0',
    'git-engine': '1b88b3acab052f049c59b85b8d09484ee7ea41d854d23d50284d1cc3cc211dd8',
    'agents': '349bf8af28b7227aa5eb9a5c44821c7c113bea7a9ddc1c02a52b16877882a0de',
    'shared-types': 'e6e3292346c09865aeff38d51bcab372eb605f89769516b58dcadb768ad9c4c0',
    'gitvane-cli': '4fb718643f7d3b9b117c58b8fbd902649020dd391cd80af9b13b8aee9e1c1354',
    'workspace-runtime': 'd84cc9c3f0dbc2b2697d755fa57824d156e21e550c7bba9dfbdbacb107fb3e7b',
    'workspace-runtime+lease-test-support': '0cb5e951cccd297cfb325d1277c6c7690ea3e143155e3bd31164f761bf68c2b3',
}
FILTERED_TESTS = {
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 1045),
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
        'transport_tls::per_remote_ca_locations_preserve_verification',
        'transport_tls::invalid_ca_locations_are_explicit_errors',
    ),
}
ADDED_TEST_NAMES = {
    'gitvane-gpui': (
        'scrollable::both_axis_wheel_scroll_preserves_natural_content_size',
        'commit_detail::the_hash_action_dispatches_copy_hash_with_the_full_sha',
        'commit_detail::the_parent_row_dispatches_navigate_with_the_parent_sha',
        'commit_detail::the_idle_detail_renders_the_clock_notice_without_a_missing_sha',
        'commit_detail::a_missing_commit_renders_the_clock_notice_with_its_sha',
        'commit_graph::the_first_page_of_three_branches_fills_the_page_and_carries_head',
        'commit_graph::the_limit_notice_appears_only_when_the_node_bound_is_reached',
        'appearance_palette::island_tokens_match_the_vue_values_in_both_themes',
        'appearance_palette::surface_variants_carry_distinct_tokens',
        'appearance_palette::alpha_tints_composite_over_the_diff_surface',
        'surface_exclusivity::three_repository_islands_are_inset_from_the_shell_and_separated_by_the_gap',
        'remote_worker_view::the_toolbar_and_the_sidebar_float_as_islands_separated_by_the_gap',
        'pull_request_card::updated_ago_picks_the_largest_unit',
        'pull_request_card::updated_ago_treats_a_future_timestamp_as_now',
        'pull_request_card::every_notice_has_distinct_copy',
        'pull_request_card::every_filter_has_distinct_label',
        'pull_request_card::filters_select_the_matching_groups',
        'pull_request_card::only_http_and_https_urls_are_browsable',
        'pull_request_card::connected_row_maps_account_pills_and_age',
        'pull_request_card::connected_row_hides_the_login_for_a_single_account',
        'pull_request_card::unavailable_account_row_keeps_the_derived_web_url',
        'pull_request_card::unavailable_account_row_without_an_origin_has_no_web_url',
        'pull_request_card::card_is_hidden_without_provider_accounts',
        'pull_request_card::group_views_carry_notices_and_empty_lines',
        'pull_request_card::branch_and_label_values_keep_their_case',
        'repository_model::sections_follow_the_fixed_order',
        'repository_model::local_branches_list_the_current_branch_first',
        'repository_model::remote_branches_group_per_remote_without_the_remote_prefix',
        'repository_model::tags_are_sorted_and_stashes_keep_listing_order',
        'repository_model::filter_is_case_insensitive_across_every_kind',
        'repository_model::filter_hides_sections_and_remote_groups_without_matches',
        'repository_model::row_ids_are_unique_across_kinds',
        'repository_model::operation_prefers_rebase_then_cherry_pick_then_merge',
        'repository_model::current_branch_ignores_remote_heads',
        'repository_model::unavailable_mapping_follows_the_typed_variant',
        'repository_model::unavailable_lines_are_distinct_per_reason',
        'repository_model::only_the_latest_load_is_admitted',
        'repository_model::remote_branches_outside_their_remote_are_not_listed',
        'shortcuts::numpad_add_and_subtract_zoom_the_workspace',
        'context_menu::set_upstream_without_an_upstream_prompts_empty_and_refuses_submit',
    ),
    'git-engine': (
        'graph_pages::delayed_streamed_graph_render_retains_state_and_resume_reports_expiry',
        'graph_pages::streamed_graph_externalizes_state_at_the_negotiated_cursor_budget',
        'graph_pages::streamed_log_terminal_commit_uses_the_full_response_budget',
        'graph_pages::streamed_wide_graph_externalizes_state_and_renders_across_pages',
        'worktree_lock_and_removal::remove_worktree_refuses_unaccounted_module_gitdir_whose_core_worktree_escapes_the_checkout',
    ),
    'store': (
        'sql_saved_view_filter::unknown_data_never_matches_a_predicate_so_its_negation_includes_it',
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
        'pr_query::qualifier_variants_round_trip_and_ranges_are_validated',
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


def assert_discovered(package, target, expected, listing, features=None, skip=None):
    if skip is not None:
        listing = skipped_listing(listing, skip)
    expected = expected_discovered(package, target, expected, features, skip)
    check_listing(package, target, expected, listing, features, skip)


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


def skipped_listing(listing, skip):
    kept = [
        line for line in listing.splitlines()
        if not DISCOVERED_SUMMARY.fullmatch(line)
        and not ((name := DISCOVERED_TEST.fullmatch(line)) and skip in name.group(1))
    ]
    count = sum(1 for line in kept if DISCOVERED_TEST.fullmatch(line))
    return '\n'.join([*kept, f'{count} tests, 0 benchmarks'])


def prepared_listing(manifest, package, target):
    matches = [binary for binary in manifest['binaries']
               if (binary['package'], binary['target']) == (package, target)]
    if len(matches) != 1:
        raise ValueError(f'{package}/{target}: {len(matches)} prepared test executables')
    binary = matches[0]
    result = subprocess.run([binary['executable'], LIST_ARGUMENT], cwd=binary['cwd'],
                            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            check=False)
    if result.returncode:
        raise ValueError(f'{binary["executable"]} exited {result.returncode}: {result.stderr}')
    return result.stdout


def consolidated_requests():
    requests = []
    for package, (target, expected) in CONSOLIDATED_TESTS.items():
        requests.append((package, target, expected, None))
        if package in FILTERED_TESTS:
            skip, filtered_expected = FILTERED_TESTS[package]
            requests.append((package, target, filtered_expected, skip))
    requests.extend((package, target, expected, None) for package, target, expected in ADDITIONAL_TESTS)
    return requests


def consolidated(workspace_manifest):
    assert_inventory_targets_exist()
    workspace = json.loads(Path(workspace_manifest).read_text())
    requests = consolidated_requests()
    if not requests:
        raise ValueError('no consolidated test population requested')
    unified_package, unified_target, unified_features, unified_expected = FEATURE_TESTS
    for package, target, expected, skip in requests:
        features = None
        if (package, target) == (unified_package, unified_target):
            features, expected = unified_features, unified_expected
        assert_discovered(package, target, expected, prepared_listing(workspace, package, target), features, skip)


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
        if len(rest) != 1:
            raise ValueError('consolidated mode requires the workspace manifest')
        consolidated(*rest)
    else:
        raise ValueError(f'unknown lane population mode: {mode}')


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as error:
        print(f'lane population: {error}', file=sys.stderr)
        sys.exit(1)
