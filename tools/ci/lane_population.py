#!/usr/bin/env python3
import hashlib
import importlib.util
import json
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
DISCOVERED_TEST = re.compile(r'^([^\s].*): test$', re.MULTILINE)
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
CONSOLIDATED_TESTS = {
    'agent-mcp': ('agent_mcp_integration', 81),
    'git-engine': ('git_engine_integration', 2228),
    'agents': ('agents_integration', 346),
    'gitvane-core': ('issue_tracker_origin', 32),
    'store': ('store_integration', 1036),
    'ngg': ('ngg_integration', 666),
    'providers': ('providers_integration', 949),
    'shared-errors': ('shared_errors_integration', 30),
    'shared-types': ('shared_types_integration', 456),
    'workspace-runtime': ('workspace_runtime_integration', 1183),
    'gitvane-cli': ('gitvane_cli_integration', 1331),
}
MACOS_CONSOLIDATED_TESTS = {'agents': 330, 'git-engine': 2225, 'ngg': 665, 'shared-types': 457, 'workspace-runtime': 1189, 'gitvane-cli': 1333}
MACOS_FEATURE_TESTS = {('workspace-runtime', 'lease-test-support'): 1210}
ADDITIONAL_TESTS = (
    ('gitvane-core', 'remote_consent', 12),
    ('gitvane-core', 'stack_land', 27),
    ('gitvane-core', 'stack_import_binding', 23),
    ('agents', 'process', 40),
    ('agents', 'cli_driver', 37),
    ('agents', 'run_output', 13),
    ('agents', 'run_lifecycle', 25),
    ('daemon-binding', 'worker_binding', 51),
    ('daemon-binding', 'binding_unit', 59),
    ('gitvane-daemon', 'daemon_unit', 31),
    ('gitvane-daemon', 'owned_process', 21),
    ('gitvane-core', 'review_analysis', 15),
    ('review-analysis', 'ordering', 76),
)
TOOLS_CI_TEST_COUNT = 389
TOOLS_CI_TEST_DIGEST = 'b3c8be58109dbf46d5e8e1d3915c2e96c8294535366b599cba638dd9e93398c8'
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
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 1204)
EXPECTED_IGNORED_TESTS = {
    'ngg/ngg': (
        'review_analysis_commands::review_analysis_commands_tests::measures_ipc_card_read_budget_with_ticket_sized_analysis',
    ),
    'ngg/ngg_integration': ('local_clone::local_clone_repository_helper',),
    'workspace-runtime/workspace_runtime_integration': (
        'local_clone::clone_repository_helper',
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
        'overlay::live_guest_installed_package_is_absent_after_restart_and_layers_are_discarded',
        'overlay::live_guest_refuses_writes_beyond_scratch_quota_without_growing_host_file',
        'overlay::killed_native_guest_reconciles_layer_and_inventories_files',
        'session::live_microvm_subscription_reaches_ready',
        'session::live_guest_reads_embedded_manifest_from_base_image',
        'session::live_guest_agent_reads_file_written_by_setup_overlay',
        'session::live_guest_allocation_past_memory_ceiling_is_refused_and_vm_survives',
        'session::live_guest_large_stdout_survives_delayed_reader_in_order',
        'session::live_guest_egress_selected_model_package_and_denials_reach_run_stream',
        'share::live_guest_share_preserves_bytes_mode_and_mtime_and_refuses_escape_after_removal',
        'share::live_guest_share_transfer_times_real_repository_fixture',
    ),
    'agents/advisory_lifecycle': ('advisory_lock_holder',),
    'agents/os_sandbox': (
        'os_sandbox_denies_host_write_ssh_read_and_egress',
        'os_sandbox_descendant_denies_host_write_and_egress',
        'os_sandbox_denies_worktree_symlink_escape',
        'os_sandbox_denies_host_metadata_changes',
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
        'signing::global_signing_configuration_child',
        'stack_restack::representative::measure_project_histories',
        'stack_restack_renames::measure_rename_detection_cost',
        'tags::list_tags_limit_child',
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
}
EXPECTED_NAME_DIGESTS = {
    'agent-mcp': '2f8f52427ee17a29e1f4cfc26fc7de3d2ea6db86b0f7342e4f5b7722ef1b905d',
    'git-engine': 'ab8133eb182577a1afc51707e0e10c53ba0610fcbfbaf383b53c0036a770a526',
    'agents': '31c9b2f604aa1faadadaeda1eaae3e11390b6c70a533b4c7340ad46489f7901f',
    'ngg': 'b969e4dcf3780bb3f132941411e552652180daef2665c8fb89960bd7f09dab04',
    'gitvane-core': 'b414d745436f127d94cdfeb4dce3ac6b50bc9941ce8b3bb726e8574e33079480',
    'gitvane-core/remote_consent': 'aeee09e0d1756c4e0403481fbf27e7d4d109d98ce360b35ce3b8fff59da09ca0',
    'gitvane-core/review_analysis': '9a9f53c062aa55690e903be28388164a4ecbf8ad82cf1f4cc025d7ea3fc43e32',
    'gitvane-core/stack_land': 'c8b4a542e9a3db9225fc7f6356103f9afdaffa62ed66305bc176240f647a0ec9',
    'gitvane-core/stack_import_binding': '74fbd6048733c71e398f8e9adc448a3b880f6ed85f6a8c93509f71603ef963f7',
    'agents/process': '095103a7346b2d521c5090df5747a7d0e2e0a8adbc686ec058ba620bf8d9963b',
    'agents/cli_driver': '000750ea36bc7cbdec06d0665ec4f837900561801d52129ceb8c7d4fc9431263',
    'agents/run_output': '727298134f42555c1495ec54c89aa8db5a22052ae8760766f81a52b753140cf5',
    'agents/run_lifecycle': '45a05ff5b1f8f8ff2d8b14e5b2b13598d7b024ec3a0245ad0b51c436d125b15c',
    'daemon-binding/worker_binding': '1d6030ebc0e9dc7439f52d83bb4292c3cf69f2931fd9b408ef78934fe7477ac5',
    'daemon-binding/binding_unit': 'd66a479bb15f0bea244376adac9cc3caa1b131dccf7d2752dfcf507ebd06e6c5',
    'gitvane-daemon/daemon_unit': 'd254c3c2d9243c23e58831a6a87f00b5ae95dcc4d518314a70db788d12319227',
    'gitvane-daemon/owned_process': 'f4559a7b9205307af1380b46952a52c68912aea5085fa894a31c6304af07e983',
    'store': '41765761b8c65e1e7b97c7eb55ea1789ddd3a873f5fa28f524f3645cb765fedd',
    'providers': 'c38308a9c2c840e53750c9c7a22e055699abeb45e4cec29f96718a478104bf6d',
    'shared-errors': 'eaae959c0dbfc247b946fa560e749262b9862a562713f6fdb005ea8da673ac34',
    'shared-types': '4804bcb43845de35f88d4e13e5cd99d2d56b39dc05e7da343a62bd4bf39c2aef',
    'workspace-runtime': '0065a9cee02276c9d1ed7bff55df9f965bc45fd7fc75ca05f419cb8c0db1f917',
    'workspace-runtime+lease-test-support': '52eae719453608726bf650640f537cbbbb9e1ca55f3e1d65c470e9e71f68d62b',
    'gitvane-cli': 'dbad032eeed10b189f89eeb4df7a0c70378843468ba4abcd090233674be47606',
    'review-analysis/ordering': 'c61db2883734efc8e5ee8f6a188efcc43efda3dd967524f68830b6888f5881b4',
}
MACOS_NAME_DIGESTS = {
    'agents': '5097ae5bf68f94cfe21e913e0bae46e09ea1536213c47716b5ca1b778f39e61d',
    'git-engine': '8f395005347b03ccdda4dac20c1284394af5f7c3c9bf1342eb767eaa779c9631',
    'ngg': '029c2493f6bf891c8ab65e4b72f848047d49f264c04d7718089306286f031b00',
    'shared-types': '7564bad9609c7d9a4ca0f942b2745b3dea57d8885230945d236f724f83f90527',
    'workspace-runtime': 'ed9bccdafc214912266c08f8824215aab1fb13a4595a3529b849cbb07627acac',
    'workspace-runtime+lease-test-support': '2964a7ec2df85e767a9853c62d7cfd1514fa6015d9cf16d27d9aa9c1206d388f',
    'gitvane-cli': 'c29ecb91ecaa35b5dd9701d9ff2a1571554419d6ed8a72c8f5b9dc46ec911b84',
}
FILTERED_TESTS = {
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 2227),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 1035),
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
    'git-engine': (
        'graph_pages::delayed_streamed_graph_render_retains_state_and_resume_reports_expiry',
        'graph_pages::streamed_graph_externalizes_state_at_the_negotiated_cursor_budget',
        'graph_pages::streamed_log_terminal_commit_uses_the_full_response_budget',
        'graph_pages::streamed_wide_graph_externalizes_state_and_renders_across_pages',
    ),
    'store': (
        'sql_migration_jira_tracker_source::jira_source_migration_rewrites_a_legacy_tracker_and_keeps_it_readable',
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
    ),
    'gitvane-cli': (
        'log::emitted_log_cursor_pages_large_history_to_the_unpaged_log',
        'log::long_ref_selection_emits_a_resumable_remote_cursor',
        'log::path_log_cursor_rejects_foreign_repository_and_changed_history',
        'log::remote_log_pages_with_reduced_limit_and_rejects_unresumable_minimum_limit',
        'jira_commands::jira_list_renders_fixture_success_and_next_page',
        'jira_commands::jira_show_renders_fixture_success',
        'jira_commands::jira_search_renders_fixture_success',
    ),
}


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


def assert_discovered(package, target, expected, features=None, skip=None, launcher=None):
    arguments = ['--locked', '-p', package]
    if features is not None:
        arguments.extend(['--features', features])
    arguments.extend(['--test', target, '--', '--list'])
    if skip is not None:
        arguments.extend(['--skip', skip])
    output = cargo(arguments, launcher)
    names = DISCOVERED_TEST.findall(output)
    summaries = DISCOVERED_SUMMARY.findall(output)
    check_discovered_names(package, target, expected, names, summaries, features, skip)


def check_discovered_names(package, target, expected, names, summaries, features=None, skip=None):
    if sys.platform == 'darwin':
        if features is not None:
            expected = MACOS_FEATURE_TESTS.get((package, features), expected)
        elif package in MACOS_CONSOLIDATED_TESTS:
            expected = MACOS_CONSOLIDATED_TESTS[package]
            if skip is not None:
                unfiltered = CONSOLIDATED_TESTS[package][1]
                filtered = FILTERED_TESTS[package][1]
                expected -= unfiltered - filtered
    if len(summaries) != 1 or len(names) != expected or int(summaries[0][0]) != expected:
        raise ValueError(
            f'{package}: expected {expected} discovered tests, '
            f'found {len(names)} names and {summaries} summaries'
        )
    if len(set(names)) != expected:
        raise ValueError(f'{package}: discovered test names are not unique')
    missing = set(REQUIRED_TEST_NAMES.get(package, ())) - set(names)
    if missing:
        raise ValueError(f'{package}: required tests absent: {", ".join(sorted(missing))}')
    missing_added = set(ADDED_TEST_NAMES.get(package, ())) - set(names)
    if missing_added:
        raise ValueError(f'{package}: added tests absent: {", ".join(sorted(missing_added))}')
    if package == 'git-engine':
        assert_restored_commit_row_tests(names)
    if skip is None:
        consolidated_target = CONSOLIDATED_TESTS.get(package)
        identity = (
            package
            if consolidated_target is not None and target == consolidated_target[0]
            else f'{package}/{target}'
        )
        if features is not None:
            identity = f'{identity}+{features}'
        expected_digest = EXPECTED_NAME_DIGESTS.get(identity)
        if sys.platform == 'darwin':
            expected_digest = MACOS_NAME_DIGESTS.get(identity, expected_digest)
        if expected_digest is None:
            raise ValueError(f'{identity}: no approved test inventory')
        added = set(ADDED_TEST_NAMES.get(package, ()))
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


def consolidated(launcher=None):
    for package, (target, expected) in CONSOLIDATED_TESTS.items():
        assert_discovered(package, target, expected, launcher=launcher)
        if package in FILTERED_TESTS:
            skip, filtered_expected = FILTERED_TESTS[package]
            assert_discovered(package, target, filtered_expected, skip=skip, launcher=launcher)
    for package, target, expected in ADDITIONAL_TESTS:
        assert_discovered(package, target, expected, launcher=launcher)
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
