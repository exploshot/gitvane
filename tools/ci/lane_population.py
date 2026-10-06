#!/usr/bin/env python3
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

SNAPSHOT = 'tools/ci/cargo_test_targets.py'
HEADERS = 'headers'
GATED = 'gated'
LIB_SELECTOR = '--lib'
NAMED_SELECTORS = ('--test', '--bin', '--bench', '--example')
AMBIGUOUS_SELECTORS = ('--tests', '--bins', '--benches', '--examples', '--all-targets')
HARNESS_HEADER = re.compile(r'^\s*Running (.+)$')
POPULATION_HEADER = re.compile(r'^running (\d+) tests?$', re.MULTILINE)
DECLARED_TEST = re.compile(r'^\s*#\[(?:[a-z_][\w:]*::)?test(?:\([^)]*\))?\]\s*$', re.MULTILINE)
COMPILER_ARTIFACT = 'compiler-artifact'
DISCOVERED_TEST = re.compile(r'^([^\s].*): test$', re.MULTILINE)
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
CONSOLIDATED_TESTS = {
    'agent-mcp': ('agent_mcp_integration', 68),
    'git-engine': ('git_engine_integration', 1956),
    'agents': ('agents_integration', 153),
    'gitvane-core': ('issue_tracker_origin', 22),
    'store': ('store_integration', 746),
    'ngg': ('ngg_integration', 453),
    'providers': ('providers_integration', 762),
    'shared-errors': ('shared_errors_integration', 21),
    'shared-types': ('shared_types_integration', 372),
    'workspace-runtime': ('workspace_runtime_integration', 454),
    'gitvane-cli': ('gitvane_cli_integration', 607),
}
ADDITIONAL_TESTS = (
    ('gitvane-core', 'stack_land', 27),
    ('gitvane-core', 'stack_import_binding', 23),
    ('agents', 'process', 33),
    ('agents', 'cli_driver', 25),
    ('agents', 'run_output', 8),
    ('daemon-binding', 'worker_binding', 30),
    ('gitvane-daemon', 'daemon_unit', 29),
    ('gitvane-daemon', 'owned_process', 17),
)
TOOLS_CI_TEST_COUNT = 200
TOOLS_CI_TEST_DIGEST = 'f88c1076dbf20f7f368895804b3d493df5cb34e62cb0cc6f73be0cf8b88c1114'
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
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 472)
EXPECTED_NAME_DIGESTS = {
    'agent-mcp': '033d02f3fa1d3d53f96d60a83b379b799323814fe6a50c71aa82ff43a69fb809',
    'git-engine': '6a19c1bae1787b1637869c17e1570ea70745ca17e19b002413e07762fabb3ec4',
    'agents': '1b5fe1af04c9c212d495fa994e920369924f8aecd4c8b18182f5efed7f7be0aa',
    'ngg': '917c7cd571ec394a1ad0e94479b1850b8a94afd9fae67090fb2149a1f9f9613d',
    'gitvane-core': '100ac3acaf1d72e4f0fca23b2e1613587165d46db7d2a347fb3438173c78259c',
    'gitvane-core/stack_land': 'c8b4a542e9a3db9225fc7f6356103f9afdaffa62ed66305bc176240f647a0ec9',
    'gitvane-core/stack_import_binding': '022ab0248f38d144ca8cd56b20ac07af84194c498726d6c03ff2082182678a05',
    'agents/process': '0b3defbb1cef5fb453833d134ff3fe9649283067e3a14d7affe42a12b94732aa',
    'agents/cli_driver': '5f634963873442841444c3c89a37f859af3d57b37b18ccbbcd853476673adaa2',
    'agents/run_output': '1ecd2f12ff2eab8e91645e38d544ef9073385d2052eecdcafc829ed21fb2738c',
    'daemon-binding/worker_binding': '3a54256b466997cd52ec417c8005435d340c4ecf24cb9f0fd188e1540b8f82cb',
    'gitvane-daemon/daemon_unit': '4f682ad7b013016918ca03c331ea6faaa192b7faa6043a26d6653cf1a4416c6c',
    'gitvane-daemon/owned_process': '6de7abf104108415b8a2c14115d2095900353cccae96269e733541439212d8d1',
    'store': '1bf8cf065fc9d5fb31bc432cfe202f9d199df8f4c120e69aa87109c9c28a2070',
    'providers': 'c1ac96df93bbd0dd59248eefdf449b0910de6e4bb179ec21fa4b0726d00c376b',
    'shared-errors': '921fe0ae6688aac6567a6eb75af3eb1603d5792b67f2805e58ec3988702e0093',
    'shared-types': 'd0ac0000219ff185769e59e30fab7e3523bbeca91ab8f1be93fbe30383a9fd8c',
    'workspace-runtime': '14020443f9474c469667bf6fd761e4122f70d572badf72250b66144baa64a921',
    'workspace-runtime+lease-test-support': '6d492abbaa92b75c9dce2955d116b5ff8e1aa53a7e2dc0637954c6c2162c8a87',
    'gitvane-cli': 'c5019c43a3ee914f067c600ab252ba1dc56e0cdc2e919ca1d9d6b5b3f9b8154e',
}
FILTERED_TESTS = {
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 1955),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 745),
}
REQUIRED_TEST_NAMES = {
    'git-engine': (
        'repository_discovery::git_dir_discovery_does_not_pollute_the_shared_test_process',
        'branches_batch::independent_pairs_stop_at_their_own_shared_history',
        'diff_renames::selected_workdir_rename_retains_edited_hunk_without_listing_first',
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
    names = selected_unit_names(arguments)
    reported = []
    harness_name = None
    for line in cargo(arguments, launcher).splitlines():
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


def gated(source, arguments, launcher=None):
    declared = len(DECLARED_TEST.findall(Path(source).read_text()))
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
        if expected_digest is None:
            raise ValueError(f'{identity}: no approved test inventory')
        baseline_names = (name for name in names if package != 'git-engine' or not name.startswith('commit_row_actions::'))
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
