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
    'git-engine': ('git_engine_integration', 1892),
    'store': ('store_integration', 560),
    'ngg': ('ngg_integration', 391),
    'providers': ('providers_integration', 582),
    'shared-types': ('shared_types_integration', 287),
    'workspace-runtime': ('workspace_runtime_integration', 272),
    'gitvane-cli': ('gitvane_cli_integration', 537),
}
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
    'preexisting_worktree_admin_directory_is_preserved',
    'preexisting_worktree_target_is_preserved',
)
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 285)
EXPECTED_NAME_DIGESTS = {
    'git-engine': '4fb29213c56d230cf81c9fda964a95fb59aaee6c377f029bb7e3891131ea8338',
    'store': 'b626c9b4181cb449763408063e2a9ef3e9a8cf381efe0c52b3656b0402956156',
    'ngg': '9d489c3f14a446e7e95144b492081a8a7141269c66b0a9973ba198a054eadcf6',
    'providers': 'fa2b1df9cce8f23578e0313576949fa39e6c7e4a42eae4b709c1ed2fd8d7c915',
    'shared-types': '8801a7c7f04ae6cf502dfc3697e0067d9b02e385671adf2d31652b5843416094',
    'workspace-runtime': 'e4651d6a76b7d6dcf8c59b0e477500b2d958ab77524d2c51da704612de4218a0',
    'workspace-runtime+lease-test-support': '98443608601ddfc99a4970c61c0511cda9ae4e5de310878e4773d79456f5ac62',
    'gitvane-cli': '5a63d52c043f12bc2ae2d372348ee2ebbcbe1c34aecb4dac5029c072f8fbe370',
}
FILTERED_TESTS = {
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 1891),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 559),
}
REQUIRED_TEST_NAMES = {
    'git-engine': (
        'repository_discovery::git_dir_discovery_does_not_pollute_the_shared_test_process',
        'branches_batch::independent_pairs_stop_at_their_own_shared_history',
        'diff_renames::selected_workdir_rename_retains_edited_hunk_without_listing_first',
        'branch_hygiene::cleanup_rejects_a_branch_advanced_after_classification',
        'branch_hygiene::reachable_landed_branch_reports_commits_since_its_merge_fork',
        'branch_hygiene::cleanup_removes_patch_equivalent_landed_branch',
    ),
    'workspace-runtime': (
        'branch_hygiene::cleanup_plan_keeps_patch_and_tree_equivalent_landed_branches',
        'mutations::merge_cleanup_and_worktree_remove_preserve_ignored_paths',
    ),
}
NEW_GIT_ENGINE_TEST_NAMES = {
    'branch_hygiene::cleanup_rejects_a_branch_advanced_after_classification',
    'branch_hygiene::reachable_landed_branch_reports_commits_since_its_merge_fork',
    'branch_hygiene::cleanup_removes_patch_equivalent_landed_branch',
}
NEW_WORKSPACE_RUNTIME_TEST_NAMES = {
    'branch_hygiene::cleanup_plan_keeps_patch_and_tree_equivalent_landed_branches',
    'mutations::merge_cleanup_and_worktree_remove_preserve_ignored_paths',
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
        identity = package if features is None else f'{package}+{features}'
        expected_digest = EXPECTED_NAME_DIGESTS.get(identity)
        if expected_digest is None:
            raise ValueError(f'{identity}: no approved test inventory')
        baseline_names = (
            name for name in names
            if (package != 'git-engine' or (
                not name.startswith('commit_row_actions::')
                and name not in NEW_GIT_ENGINE_TEST_NAMES
            ))
            and (package != 'workspace-runtime' or name not in NEW_WORKSPACE_RUNTIME_TEST_NAMES)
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
