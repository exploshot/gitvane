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
    'agent-mcp': ('agent_mcp_integration', 77),
    'git-engine': ('git_engine_integration', 2209),
    'agents': ('agents_integration', 325),
    'gitvane-core': ('issue_tracker_origin', 29),
    'store': ('store_integration', 1000),
    'ngg': ('ngg_integration', 616),
    'providers': ('providers_integration', 899),
    'shared-errors': ('shared_errors_integration', 29),
    'shared-types': ('shared_types_integration', 431),
    'workspace-runtime': ('workspace_runtime_integration', 1110),
    'gitvane-cli': ('gitvane_cli_integration', 1266),
}
MACOS_CONSOLIDATED_TESTS = {'git-engine': 2206, 'ngg': 614, 'workspace-runtime': 1113}
ADDITIONAL_TESTS = (
    ('gitvane-core', 'stack_land', 27),
    ('gitvane-core', 'stack_import_binding', 23),
    ('agents', 'process', 40),
    ('agents', 'cli_driver', 37),
    ('agents', 'run_output', 13),
    ('agents', 'run_lifecycle', 25),
    ('daemon-binding', 'worker_binding', 50),
    ('daemon-binding', 'binding_unit', 59),
    ('gitvane-daemon', 'daemon_unit', 31),
    ('gitvane-daemon', 'owned_process', 19),
    ('gitvane-core', 'review_analysis', 15),
    ('review-analysis', 'ordering', 76),
)
TOOLS_CI_TEST_COUNT = 345
TOOLS_CI_TEST_DIGEST = '529c2ec1a44dc203bd0c4874a06827296c822b3b911cb4db596705b5fcd7ad3d'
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
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 1129)
EXPECTED_NAME_DIGESTS = {
    'agent-mcp': '4986aa4154a5862df112f3be6cd4f35c0a54c656bc71716789e5cea694ac718c',
    'git-engine': 'd842f9b35c5309eb4d63c490a3b0e87a6694acf7a498608fae5db165fa33a9c6',
    'agents': 'f036f291c1cc3d24348b98ece602d22292cc54b19675c91227289848fcaf7fab',
    'ngg': '72aeb3d248cd7ba476cbb2ccd6a6ce112e7ac6313ed683b2c2c00c151a64e870',
    'gitvane-core': '58f35c144b2f16db5c42158042cc42f4c474674db17327a4688e95a42ed6e5e1',
    'gitvane-core/review_analysis': '9a9f53c062aa55690e903be28388164a4ecbf8ad82cf1f4cc025d7ea3fc43e32',
    'gitvane-core/stack_land': 'c8b4a542e9a3db9225fc7f6356103f9afdaffa62ed66305bc176240f647a0ec9',
    'gitvane-core/stack_import_binding': '74fbd6048733c71e398f8e9adc448a3b880f6ed85f6a8c93509f71603ef963f7',
    'agents/process': '095103a7346b2d521c5090df5747a7d0e2e0a8adbc686ec058ba620bf8d9963b',
    'agents/cli_driver': '000750ea36bc7cbdec06d0665ec4f837900561801d52129ceb8c7d4fc9431263',
    'agents/run_output': '727298134f42555c1495ec54c89aa8db5a22052ae8760766f81a52b753140cf5',
    'agents/run_lifecycle': '45a05ff5b1f8f8ff2d8b14e5b2b13598d7b024ec3a0245ad0b51c436d125b15c',
    'daemon-binding/worker_binding': '6ca968f0d5e48b6de5db2c8d049fa9079b2f5603e72193d258863f38801f6c65',
    'daemon-binding/binding_unit': 'd66a479bb15f0bea244376adac9cc3caa1b131dccf7d2752dfcf507ebd06e6c5',
    'gitvane-daemon/daemon_unit': 'd254c3c2d9243c23e58831a6a87f00b5ae95dcc4d518314a70db788d12319227',
    'gitvane-daemon/owned_process': '485cf936df71bdffb8741307dcc0e57dafafc119d6ef31bb9f07b0914e6ec393',
    'store': '95b755bd64a2035001ce40dd9ff84f5d446170c0f33a604cea675f75e6095e9e',
    'providers': '3485200a2ddd088b472432cdb732c0f045706203579af1bf068610837738fa95',
    'shared-errors': 'b1c86137d20aa24921b6ead30757a6c7f13774913075242ffeba105f50c4529c',
    'shared-types': 'c4734c072acb1c542a5821e2f735fab51c7c0beae5fae0659ec369fc23ccbe55',
    'workspace-runtime': '8bc629f3fa610d29cd6904d257bdd612c7d390c6132b762c01487563afcc34f7',
    'workspace-runtime+lease-test-support': 'ffa30ca3431f963e00aa2e8a60464b58e3806e092005e5057edc667f0742c362',
    'gitvane-cli': '790ecc82ff9d7d3d25bcb223e514cd96023cba0d0ca4a9e1406f8c6335254710',
    'review-analysis/ordering': 'c61db2883734efc8e5ee8f6a188efcc43efda3dd967524f68830b6888f5881b4',
}
MACOS_NAME_DIGESTS = {'git-engine': '8a74ada6fac5fe35d6d89408ec8a60fdcf85d36afebeeddf66c6910d0d960aa8', 'ngg': 'd3456cc22862322e3c9ac0962e7c6c4281929911ce917a6beb5444f5af77b899', 'workspace-runtime': 'a8ca22e22400d5709591bac7e9a17ea04b20491556c01f44e17159afaf368a00'}
FILTERED_TESTS = {
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 2208),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 999),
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
    if sys.platform == 'darwin' and package in MACOS_CONSOLIDATED_TESTS:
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
