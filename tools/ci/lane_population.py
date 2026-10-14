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
    'git-engine': ('git_engine_integration', 2221),
    'agents': ('agents_integration', 333),
    'gitvane-core': ('issue_tracker_origin', 30),
<<<<<<< HEAD
    'store': ('store_integration', 1008),
    'ngg': ('ngg_integration', 623),
    'providers': ('providers_integration', 937),
    'shared-errors': ('shared_errors_integration', 30),
    'shared-types': ('shared_types_integration', 442),
    'workspace-runtime': ('workspace_runtime_integration', 1121),
    'gitvane-cli': ('gitvane_cli_integration', 1317),
||||||| 096fa3b51
    'store': ('store_integration', 1002),
    'ngg': ('ngg_integration', 621),
    'providers': ('providers_integration', 929),
    'shared-errors': ('shared_errors_integration', 29),
    'shared-types': ('shared_types_integration', 431),
    'workspace-runtime': ('workspace_runtime_integration', 1114),
    'gitvane-cli': ('gitvane_cli_integration', 1279),
=======
    'store': ('store_integration', 1003),
    'ngg': ('ngg_integration', 623),
    'providers': ('providers_integration', 929),
    'shared-errors': ('shared_errors_integration', 29),
    'shared-types': ('shared_types_integration', 431),
    'workspace-runtime': ('workspace_runtime_integration', 1116),
    'gitvane-cli': ('gitvane_cli_integration', 1281),
>>>>>>> p4/ngg-1835
}
<<<<<<< HEAD
MACOS_CONSOLIDATED_TESTS = {'agents': 317, 'git-engine': 2218, 'ngg': 621, 'workspace-runtime': 1124, 'gitvane-cli': 1317}
MACOS_FEATURE_TESTS = {('workspace-runtime', 'lease-test-support'): 1145}
||||||| 096fa3b51
MACOS_CONSOLIDATED_TESTS = {'git-engine': 2211, 'ngg': 619, 'workspace-runtime': 1117, 'gitvane-cli': 1278}
MACOS_FEATURE_TESTS = {('workspace-runtime', 'lease-test-support'): 1138}
=======
MACOS_CONSOLIDATED_TESTS = {'git-engine': 2211, 'ngg': 622, 'shared-types': 432, 'workspace-runtime': 1123, 'gitvane-cli': 1282}
MACOS_FEATURE_TESTS = {('workspace-runtime', 'lease-test-support'): 1144}
>>>>>>> p4/ngg-1835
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
TOOLS_CI_TEST_COUNT = 353
TOOLS_CI_TEST_DIGEST = '31daf53ab51f1d827d76e88fbbdf9fa24b584f49750daa3c0bd12d38058b0d2a'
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
<<<<<<< HEAD
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 1142)
||||||| 096fa3b51
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 1135)
=======
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 1137)
>>>>>>> p4/ngg-1835
EXPECTED_NAME_DIGESTS = {
<<<<<<< HEAD
    'agent-mcp': '2f8f52427ee17a29e1f4cfc26fc7de3d2ea6db86b0f7342e4f5b7722ef1b905d',
    'git-engine': '80d99306222a63b68d46b0ea7ac21aa81f925bf650e0554f3cad015583775572',
    'agents': '6bff52933f3060c0c0b12808ffc7e8cc0aa8a3783bb9c7ea357e1036f5c34b30',
    'ngg': '29d1e88df13a2768b2ad6fd2e898beb5779a0232eaf1e60894ee396fd91220a2',
||||||| 096fa3b51
    'agent-mcp': '4986aa4154a5862df112f3be6cd4f35c0a54c656bc71716789e5cea694ac718c',
    'git-engine': 'a3111ad1f380e3dab5d157bce08029f343b7d2b1c04fe636c074015c18012cad',
    'agents': 'f036f291c1cc3d24348b98ece602d22292cc54b19675c91227289848fcaf7fab',
    'ngg': 'bc78ca152d5231e9e7e37d4dab5f7e8b5bd3f347e094990a8df2afc2f1252b22',
=======
    'agent-mcp': '4986aa4154a5862df112f3be6cd4f35c0a54c656bc71716789e5cea694ac718c',
    'git-engine': 'a3111ad1f380e3dab5d157bce08029f343b7d2b1c04fe636c074015c18012cad',
    'agents': 'f036f291c1cc3d24348b98ece602d22292cc54b19675c91227289848fcaf7fab',
    'ngg': '5609aed6dfd9adacb87f96478b7bd1d7960be21c449532bc85f1d1177a87adee',
>>>>>>> p4/ngg-1835
    'gitvane-core': '899848e23208343b8cb3057f7d21f5467a55e551ff03ca8b314286c684e81329',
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
<<<<<<< HEAD
    'store': '542eccf1b9e17e03f105610018ab750b2b18047e15a42b7a9a6fb7f6cd521ac6',
    'providers': 'fb8e02074c768f087c1fcdc848895fc97f0a575c5e2139eb1152bbd8fffd303f',
    'shared-errors': 'eaae959c0dbfc247b946fa560e749262b9862a562713f6fdb005ea8da673ac34',
    'shared-types': '618e95dfa9b22c3fb88d632d060b3820347661177171fe3c7656b07a60d8ec77',
    'workspace-runtime': '4ae988a1a1232b14328443de93557d0d93a5700f48505afb8ef133ec770feb16',
    'workspace-runtime+lease-test-support': 'f685892a3486931a46a1bfd96a4a1833468bba31cc06867545787b586bf84842',
    'gitvane-cli': 'a0af9b3a4ee825f0494064bc4a1b1e68c46abb89e797092666eee78488249266',
||||||| 096fa3b51
    'store': 'cd62ae0060cffa2f1ff9cf198b3b0393d324ee56b2fafbc322ef062a1060e022',
    'providers': '22b89c3175e1d5b7e7f794842f1112856b6a8fd5ff66c004b6cb4d4e8eb76e1b',
    'shared-errors': 'b1c86137d20aa24921b6ead30757a6c7f13774913075242ffeba105f50c4529c',
    'shared-types': 'c4734c072acb1c542a5821e2f735fab51c7c0beae5fae0659ec369fc23ccbe55',
    'workspace-runtime': 'f343e29c33ad321de5b5482f38435508a158508ebcb0f294c61cc0c24247875f',
    'workspace-runtime+lease-test-support': 'aabe274bd2cbd349dc3af1e5c4d17311c38482f1ea8194808d51a3cbca6e72b9',
    'gitvane-cli': 'd7fde5fd31a05eefcc1bdcf98082eaa294eea39982dc23b34f00685b30a817a1',
=======
    'store': '746a616e68d29372b8f197ddf78e4ef79d57054410797be4b6ee0d104d117d7b',
    'providers': '22b89c3175e1d5b7e7f794842f1112856b6a8fd5ff66c004b6cb4d4e8eb76e1b',
    'shared-errors': 'b1c86137d20aa24921b6ead30757a6c7f13774913075242ffeba105f50c4529c',
    'shared-types': 'c4734c072acb1c542a5821e2f735fab51c7c0beae5fae0659ec369fc23ccbe55',
    'workspace-runtime': '36acfc678c192e4366dee517b394bc2a605ed8110b695d77a039814b334570a1',
    'workspace-runtime+lease-test-support': 'cd89fa391ce47d2f3af0c48467664c99f31e8be0d81620fc3400adc8af7686c8',
    'gitvane-cli': 'd41e01e79ca02edca26721519dd7d8dc04a9737421f47aac94fe71d451d04c38',
>>>>>>> p4/ngg-1835
    'review-analysis/ordering': 'c61db2883734efc8e5ee8f6a188efcc43efda3dd967524f68830b6888f5881b4',
}
MACOS_NAME_DIGESTS = {
<<<<<<< HEAD
    'agents': 'ec2efc1d3ee5f94e9b3574ae17ba64057b5054cf8bd39083de0ddc30ead5b83e',
    'git-engine': '70126905f75eb870b5a380e82e3eee7c7377a5e304de3bbd110323971d26ba71',
    'ngg': 'b3b37a60cdd716775cb57ea5eaaa737ddabb2ea34243a3d427fe929483199fb3',
    'workspace-runtime': 'baeefb7e558ba50084676b07097a6abba48208fd50235495ac04eed756a50ca4',
    'workspace-runtime+lease-test-support': 'b6a9e4445093a598de7683fb5624441e8a959b214c6677612289ae47cd2b499c',
    'gitvane-cli': 'c56004eb83cb8c62528413767664bc8e24e9a3a01dc70eec6d6266957322c449',
||||||| 096fa3b51
    'git-engine': '4a62c903ecd6a8b234cde74c4b65c177ca48df20fd94f41984ce85e01a758974',
    'ngg': '3c047b70716e0fbc0d7a6cacfd87036cf59e6907160dd6c1059b73edfbad54c2',
    'workspace-runtime': 'db053b6676f5da744e85387b2a9f5c56f6e3e1e0092dd2719e52513a9316a84c',
    'workspace-runtime+lease-test-support': '81581c63d35eea93043259c4ce60bf5eecd2b7ffa30ee506eaf644f0e010fbfd',
    'gitvane-cli': '8b80e950b157d0191e4232565b0c466d3c80ff19ea7a9c5fe698e23fd513b892',
=======
    'git-engine': '4a62c903ecd6a8b234cde74c4b65c177ca48df20fd94f41984ce85e01a758974',
    'ngg': 'ad19786ad0c5cc2d19856159dae2cd555cb7cb720da44802459acfdcc4acd9e8',
    'shared-types': '62580c304f714adb733d268facb8b21cfc739eaf8c9c9247811da3c54dcedcad',
    'workspace-runtime': '444c9144659f7356847c83346636e037108139105fcc4ccef864a2527d0f2f02',
    'workspace-runtime+lease-test-support': 'd43e3f900db8642440643d85e1190e3d668b1aa21bd262d53d4d1f00bacc9d30',
    'gitvane-cli': '455031415d2463c8f044f16741bc75ca7b6806f43b4b2d2f62c02ea5c4625ba4',
>>>>>>> p4/ngg-1835
}
FILTERED_TESTS = {
<<<<<<< HEAD
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 2220),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 1007),
||||||| 096fa3b51
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 2213),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 1001),
=======
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 2213),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 1002),
>>>>>>> p4/ngg-1835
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
        'jira::cloud_v3_custom_field_shapes_preserve_every_value',
        'jira::oversized_custom_field_array_keeps_issue_and_reports_partial',
        'jira::oversized_custom_field_string_keeps_issue_and_reports_partial',
        'jira::oversized_issue_lists_keep_issue_and_report_partial',
        'jira::project_short_names_follow_fixture_pages',
        'jira::account_verification_preserves_authentication_failure',
        'jira::adf_link_parentheses_cannot_break_markdown_target',
        'jira::field_definition_cap_marks_issue_partial',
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


def headers(arguments, launcher=None):
    check_populations(cargo(arguments, launcher), selected_unit_names(arguments))


def check_populations(output, names):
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
    if sys.platform == 'darwin':
        if features is not None:
            expected = MACOS_FEATURE_TESTS.get((package, features), expected)
        elif package in MACOS_CONSOLIDATED_TESTS:
            expected = MACOS_CONSOLIDATED_TESTS[package]
            if skip is not None:
                unfiltered = CONSOLIDATED_TESTS[package][1]
                filtered = FILTERED_TESTS[package][1]
                expected -= unfiltered - filtered
    output = cargo(arguments, launcher)
    names = DISCOVERED_TEST.findall(output)
    summaries = DISCOVERED_SUMMARY.findall(output)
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
