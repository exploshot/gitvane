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
    'git-engine/git_engine_integration': (
        'caller_config::overlay_child',
        'clone_process::clone_process_repository_helper',
        'commit_identity::identity_fixture_child',
        'commit_timezone::author_time_child',
        'signing::global_signing_configuration_child',
    ),
    'providers-remote/live_remote': (
        'production_connect_path_reaches_typed_rpc_and_matches_independent_ssh_ground_truth',
    ),
    'providers-remote/ssh_launcher': ('ssh_launcher_process_helper',),
    'providers-remote/ssh_bootstrap': ('bootstrap_process_helper',),
    'providers-remote/ssh_tunnel': ('ssh_process_helper',),
    'providers-remote/ssh_probe': ('ssh_probe_helper',),
    'providers-remote/ssh_connect': ('connect_process_helper',),
}
SERIAL_BUDGET_TESTS = {
    'daemon-binding/watch_binding': (
        'native_commit_pushes_bound_metadata_and_revocation_stops_the_watch',
    ),
    'gitvane-daemon/probe': (
        'probe_is_config_free_exits_and_prints_only_one_bounded_identity_line',
        'probe_requires_exactly_one_argument_and_invalid_config_still_refuses_startup',
    ),
    'git-engine/git_engine': (
        'subtrees::mutation::fetch_tests::stalled_http_observes_cancellation_without_transfer_progress',
    ),
    'git-engine/git_engine_integration': (
        'clone_process::clone_process_cancel_terminates_the_child_and_removes_the_partial_destination',
        'clone_process::clone_process_cancel_observed_after_a_successful_exit_keeps_the_clone',
        'ssh_transport::stalled_ssh_fetch_times_out_and_kills_its_process_group',
        'ssh_transport::ssh_pull_cancellation_stops_an_active_transfer',
    ),
    'providers/providers_integration': (
        'credential_store::keyring_call_slower_than_the_deadline_is_slow_not_a_prompt',
    ),
    'providers-remote/daemon_artifact': (
        'artifact_verification_rejects_missing_links_directories_and_fifos_without_blocking',
    ),
    'providers-remote/ssh_destination': (
        'hanging_ssh_configuration_is_stopped',
    ),
    'providers-remote/ssh_directory': (
        'a_stalled_session_times_out_within_its_deadline',
    ),
    'review-analysis/analysis_scale': (
        'records_authoritative_diff_for_bounded_review_inventory',
    ),
    'store/store_integration': (
        'engine::relaxed_writes_coalesce_and_a_synced_write_flushes_them',
    ),
    'workspace-runtime/workspace_runtime_integration': (
        'lease_gate::idle_runtime_admission_does_not_block_a_second_runtime_mutation',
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
        'bus_receipts::peer_process_receipts_wake_the_subscribed_gui_recipient_within_the_bound',
        'profile_writers::child_processes_commit_every_profile_write_beside_the_daemon_without_busy',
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
}
DISCOVERED_TEST = re.compile(r'^([^\s].*): test$', re.MULTILINE)
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
CONSOLIDATED_TESTS = {
    'agent-mcp': ('agent_mcp_integration', 45),
    'git-engine': ('git_engine_integration', 1078),
    'agents': ('agents_integration', 251),
    'gitvane-core': ('issue_tracker_origin', 10),
    'store': ('store_integration', 424),
    'providers': ('providers_integration', 453),
    'shared-errors': ('shared_errors_integration', 15),
    'shared-types': ('shared_types_integration', 214),
    'workspace-runtime': ('workspace_runtime_integration', 733),
    'gitvane-cli': ('gitvane_cli_integration', 613),
    'gitvane-gpui': ('gitvane_gpui_integration', 407),
}
AARCH64_MACHINES = ('aarch64', 'arm64')
AARCH64_LINUX_CONSOLIDATED_TESTS = {
    ('agents', 'agents_integration', None, None): 250,
}
MACOS_CONSOLIDATED_TESTS = {'agents': 239, 'git-engine': 1075, 'shared-types': 215, 'workspace-runtime': 734, 'gitvane-cli': 611, 'providers': 452}
MACOS_FEATURE_TESTS = {('workspace-runtime', 'lease-test-support'): 741}
ADDITIONAL_TESTS = (
    ('gitvane-core', 'team_document_replica_iroh', 9),
    ('gitvane-core', 'remote_consent', 8),
    ('gitvane-core', 'issue_intake', 2),
    ('gitvane-core', 'remote_integrations', 1),
    ('gitvane-core', 'remote_reopen', 9),
    ('gitvane-core', 'remote_session_workers', 2),
    ('gitvane-core', 'stack_land', 16),
    ('gitvane-core', 'stack_import_binding', 7),
    ('agents', 'process', 17),
    ('agents', 'cli_driver', 23),
    ('agents', 'run_output', 1),
    ('agents', 'run_lifecycle', 14),
    ('daemon-binding', 'worker_binding', 19),
    ('daemon-binding', 'binding_unit', 31),
    ('gitvane-daemon', 'daemon_unit', 17),
    ('gitvane-daemon', 'owned_process', 12),
    ('gitvane-core', 'review_analysis', 5),
    ('review-analysis', 'ordering', 20),
    ('agents', 'conflict_delivery', 3),
    ('gitvane-core', 'repository_pull_requests', 2),
    ('gitvane-core', 'dependency_diff_summary', 2),
    ('gitvane-core', 'jira_triage', 2),
    ('store', 'owned_remote_data', 6),
    ('companion-client', 'host_session', 5),
)
TOOLS_CI_TEST_COUNT = 596
TOOLS_CI_TEST_DIGEST = 'ff7c637e5ca4bb5ad9fe7cd23567e8db88d5b04b8fd1c5baef2c9faee98ef9c7'
RESTORED_COMMIT_ROW_TESTS = (
    'arbitrary_commit_worktree_is_detached_and_creates_no_branch',
    'checkout_commit_ignores_a_branch_named_like_the_oid',
    'checkout_commit_runs_configured_post_checkout_hook_after_detaching_head',
    'dirty_checkout_refuses_without_changing_head_or_bytes',
    'failed_partial_worktree_add_removes_filter_created_content',
    'failed_worktree_checkout_removes_directory_registration_and_branch',
    'generated_commit_patch_contains_a_real_diff',
    'preexisting_worktree_admin_directory_is_preserved',
    'preexisting_worktree_target_is_preserved',
)
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 740)
EXPECTED_NAME_DIGESTS = {
    'gitvane-core/team_document_replica_iroh': '3a7353ee80fac428ff30f96fda7ca22eacaad5e0fbcd249e444bffd873e163b0',
    'gitvane-core/remote_reopen': '637530fd8d15f8683fb2954d0a60749fb5247dd1a517056bf5e0cf059afb4bb1',
    'gitvane-core/remote_session_workers': 'ce30b9f43550d51e3f3e97445664e313299d1ea3b413deca91b2ef28aa334002',
    'agent-mcp': '890d2495604b919ebc14e5db557c9a9ff62e451312423be96cb3503f157d6206',
    'git-engine': 'ff4a5ea092939324a346093974ec3e0952a9bc4a1124eac4aa9ae36c44799856',
    'agents': '45fe57ace464ffe9f06b4028208fc7cded3240684d06b22237f83b65b9e8eeb7',
    'gitvane-core': '15beb86dc1526eadf4c42ade2aa8c74804d6d28845d66c142ac91f7327c72fee',
    'gitvane-core/remote_integrations': '11ba2ec06ce6b18ef5c35bfa6051d660d773f802a4bd10a9c8e5a21938dfaf54',
    'gitvane-core/repository_pull_requests': '22abf5e1bbc15badffe33d6653d8f9c725918c28d7e74072ccc5cabd2b28d783',
    'gitvane-core/remote_consent': '0babe9bb5bf6bc8778a64d089f2d744b7a4fe3cd23ebcd9f7465460b272d3b96',
    'gitvane-core/review_analysis': '18478b81c2337288d4f00f0f2be8c945eec3e76a1bacb568ebd4224b0e28d7ed',
    'gitvane-core/dependency_diff_summary': 'eaae6a659a623ff028aecd6328471d99c5687a1735473b49bf030400336dc98f',
    'gitvane-core/issue_intake': 'de2f02273d45bee499d9cb6973c542ed3248be38b0162e2e5aca9445215320f8',
    'gitvane-core/stack_land': 'bf8c8f51c5cf16be60a0ce862b29be21b00b4b3d1ee6135ee69d5dd07ba2339b',
    'gitvane-core/stack_import_binding': 'ec5be11609d76f4209ea2db1a8cc13865db0d77f1d49408b2cddddee0169a0a9',
    'agents/process': '67f8b4ac9ea7605e34840f50dd252f4c5ef7b30231cc8afdd173d757c3aa0027',
    'agents/cli_driver': 'ec71bad9a4d6c6ca6b803daf24a217dad3d77ddfcac644dbaba907e120418b9c',
    'agents/run_output': 'e60b3202b151928897f186b4fc3ea99a980d538d3ca04d0f9c6f5606785b21c8',
    'agents/run_lifecycle': '370db26862a1cf67ad77966b73909b29b040ddcc86764733fefefecaf74898b2',
    'daemon-binding/worker_binding': 'c1e0f150ce37cc8dbf83e4a5880cc04d1da930dfadf1727fd1049a448195fb38',
    'daemon-binding/binding_unit': '03a8b7353be97bbc56c3b0a0cf8dcb7ed8f785b29c5dd5eed6e7d84d3c924bcd',
    'gitvane-daemon/daemon_unit': '3356e4e609db3aec52e933c3ba9eb2093ee8f5c95b73dc88bbaed48951880606',
    'gitvane-daemon/owned_process': 'c339df8a305dcb9dd0342a987d1e803a3a77549d162252d11bba63dac2ff052a',
    'store': '0dd8c4a9da541f210d05647a131da733a3287a3df4f5e44defd9873438cc4b17',
    'providers': '854b96f7e92d66b70773d6d3fca407ce866471066f5badd102fbc813d33e0ddb',
    'shared-errors': '5f9425d82c163ee366a7051b28ddf4b00bd4928acb0ead41fd811a5671a7fcd0',
    'shared-types': 'b938d56fcce27df2e8352b75edb32e2c0dcf4d8210716ea2b8894da3b44167f8',
    'gitvane-cli': 'c15e29c8203362810ae935598b56bc6352793db691da210565ce11018d7e2b65',
    'gitvane-gpui': '2209b3fa1e4cc5759af0bd35783f4c08698e8be5b98189216c7582269295499d',
    'workspace-runtime': 'c982b67c56b3e6e60d58a5c1d7b9e15676821ddeb061406f14d71a5e09ed3de6',
    'workspace-runtime+lease-test-support': '993c51ba153119490a78137f39980247e1af003dd667a452dc7bbf9a421fda62',
    'review-analysis/ordering': 'd1cfc3f57a5512297f6905e27183942d9511c95f99aaff4d84eace6da2b67dfe',
    'agents/conflict_delivery': '1bdba0c07a94429a6b951393df5f57567ce835ea0f72c50c23ea295e857b3474',
    'gitvane-core/jira_triage': '8a130439cb17b5192d0f873a6894817feab27de552b866b421e3ab4fbefecd8d',
    'store/owned_remote_data': '39af403ebf9faa6cc73eb47f5801758622c4291927a8cbdea1a84230b9799bf9',
    'companion-client/host_session': '0a361f01098bf0432ea2e406d645941f3be56fb82fac0f317e0af684585eecf9',
}
AARCH64_LINUX_NAME_DIGESTS = {
    'agents': '7bce87bbba82ca94fd0a74b2bebcfb150211e162908bfe66d6f9f9f33913da5b',
}
MACOS_NAME_DIGESTS = {
    'providers': '0b17a14bfe96fc127f71496903603ded2574549f11c114e20c78bf9bba9dee4f',
    'git-engine': '69bfecf6e51f1791ef7d0ef71be78fe9789309e23cd53fdc7609d1f5b9452cf0',
    'agents': '9f83e953615dd8e8e4c3d36765b469ecc1c20fa5633a3a30ac59fbee5ae92d3a',
    'shared-types': '491567334c64785cee3232721bbbd28dedc1ce079f5dc30e78795b2d06de7dc0',
    'gitvane-cli': '70ed75e7473ae1c1c7894a99865aa26b98d1504b01fb290592eeabb2bc6a2661',
    'workspace-runtime': 'c2dca76e036c1ab1f2ba845f70087380deee09e0b0b3ad9edcba3ad311c4d18d',
    'workspace-runtime+lease-test-support': '81d66d781f59d6ca7be272e26e41b6f2b21447d7344bd86af9b851be18007406',
}
FILTERED_TESTS = {
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 423),
}
REQUIRED_TEST_NAMES = {
    'git-engine': (
        'repository_discovery::git_dir_discovery_does_not_pollute_the_shared_test_process',
        'conflicts::resolve_started_merge_accepts_ours_and_continues',
        'conflicts::resolve_started_merge_accepts_theirs_and_continues',
        'change_token::registration_removal_preserves_accessible_checkout_with_unreadable_gitlink',
        'worktrees::prune_replays_registration_only_removal_with_inaccessible_checkout',
        'transport_tls::per_remote_ca_locations_preserve_verification',
        'transport_tls::invalid_ca_locations_are_explicit_errors',
    ),
}
ADDED_TEST_NAMES = {
    'gitvane-gpui': (
        'scrollable::both_axis_wheel_scroll_preserves_natural_content_size',
        'pull_request_card::filters_select_the_matching_groups',
        'pull_request_card::only_http_and_https_urls_are_browsable',
        'pull_request_card::unavailable_account_row_keeps_the_derived_web_url',
        'repository_model::filter_is_case_insensitive_across_every_kind',
        'repository_model::operation_prefers_rebase_then_cherry_pick_then_merge',
        'repository_model::unavailable_mapping_follows_the_typed_variant',
        'repository_model::only_the_latest_load_is_admitted',
    ),
    'git-engine': (
        'worktree_lock_and_removal::remove_worktree_refuses_unaccounted_module_gitdir_whose_core_worktree_escapes_the_checkout',
    ),
    'store': (
        'sql_saved_view_filter::unknown_data_never_matches_a_predicate_so_its_negation_includes_it',
        'sql_pull_request_sync::ingest_page_failure_leaves_rows_and_revision_unchanged',
        'engine_safety::a_commit_from_another_handle_advances_the_subscribed_counter',
        'legacy_state_notice::a_present_file_yields_one_notice_then_none',
        'legacy_state_notice::the_legacy_file_is_left_untouched',
        'settings_file::app_settings_record_migrates_into_the_file_once',
        'settings_file::repository_records_migrate_to_files_and_a_vanished_repository_is_skipped',
        'settings_file::invalid_settings_files_are_rejected_with_the_offending_line',
        'settings_file::put_preserves_user_comments_and_table_order',
        'settings_file::a_failed_repository_migration_opens_the_store_keeps_the_record_and_reports_unavailable',
        'settings_file::non_canonical_and_non_repository_identities_are_refused_and_write_nothing',
        'settings_file::a_newer_settings_file_is_not_overwritten',
        'settings_file::an_edited_file_wins_over_a_diverging_legacy_record_and_the_record_is_dropped',
        'settings_file_processes::concurrent_openers_migrate_exactly_once',
        'settings_file_processes::two_processes_setting_different_keys_both_persist',
        'durable_workspace::corrupt_legacy_app_settings_record_opens_the_store_and_reports_unavailable',
        'write_set_staging::a_delete_after_a_put_wins',
        'write_set_staging::a_prefix_delete_after_a_put_removes_the_staged_put',
        'write_set_staging::a_put_after_a_prefix_delete_is_staged',
        'write_set_staging::a_repository_of_an_account_deleted_in_the_same_write_set_is_rejected',
    ),
    'providers': (
        'jira::adf_link_parentheses_cannot_break_markdown_target',
    ),
    'workspace-runtime': (
        'settings_watch::an_invalid_write_reports_the_line_and_keeps_the_last_good_value',
        'settings_watch::a_global_only_key_in_a_repository_file_is_rejected_and_the_override_stays_empty',
    ),
    'shared-types': (
        'pr_query::qualifier_variants_round_trip_and_ranges_are_validated',
        'agent_tooling::credential_prefix_decodes_every_production_marker_at_every_escape_split',
        'agent_tooling::credential_prefix_retains_decoded_markers_across_long_ignored_separators',
    ),
    'gitvane-cli': (
        'log::path_log_cursor_rejects_foreign_repository_and_changed_history',
        'jira_commands::jira_list_renders_fixture_success_and_next_page',
        'jira_commands::jira_show_renders_fixture_success',
        'settings_scopes::settings_show_and_set_round_trip_in_both_scopes_and_path_prints_the_file',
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
