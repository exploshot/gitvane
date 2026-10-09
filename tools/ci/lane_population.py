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
    'git-engine': ('git_engine_integration', 2141),
    'agents': ('agents_integration', 228),
    'gitvane-core': ('issue_tracker_origin', 22),
    'store': ('store_integration', 913),
    'ngg': ('ngg_integration', 556),
    'providers': ('providers_integration', 851),
    'shared-errors': ('shared_errors_integration', 27),
    'shared-types': ('shared_types_integration', 418),
    'workspace-runtime': ('workspace_runtime_integration', 939),
    'gitvane-cli': ('gitvane_cli_integration', 1133),
}
MACOS_CONSOLIDATED_TESTS = {'ngg': 554}
ADDITIONAL_TESTS = (
    ('gitvane-core', 'stack_land', 27),
    ('gitvane-core', 'stack_import_binding', 23),
    ('agents', 'process', 34),
    ('agents', 'cli_driver', 31),
    ('agents', 'run_output', 12),
    ('agents', 'run_lifecycle', 24),
    ('daemon-binding', 'worker_binding', 32),
    ('gitvane-daemon', 'daemon_unit', 31),
    ('gitvane-daemon', 'owned_process', 19),
    ('gitvane-core', 'review_analysis', 6),
    ('review-analysis', 'ordering', 75),
)
TOOLS_CI_TEST_COUNT = 263
TOOLS_CI_TEST_DIGEST = 'a3840e9fee50e37171ffe1c980cadd316c8ef9e2684fa2bef4e5cd6333fba1ab'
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
FEATURE_TESTS = ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 958)
EXPECTED_NAME_DIGESTS = {
    'agent-mcp': '4986aa4154a5862df112f3be6cd4f35c0a54c656bc71716789e5cea694ac718c',
    'git-engine': 'c739b1ac255814ceacfedaf4ca7665ab17c8d4900ca1a225d9b989b35c77292a',
    'agents': '85aba26efc218342eb398d4dd242844f7264f9e4828cb631fed27ea129cbf28d',
    'ngg': 'b4d89de1b5410dffe48ebe21368a93219166484f9f1f0ebbc9a390177ad8c33a',
    'gitvane-core': '100ac3acaf1d72e4f0fca23b2e1613587165d46db7d2a347fb3438173c78259c',
    'gitvane-core/review_analysis': '50c125e6b43e78ef251fd15041f185d7163c67faacc1d8d217d193f18b42ec72',
    'gitvane-core/stack_land': 'c8b4a542e9a3db9225fc7f6356103f9afdaffa62ed66305bc176240f647a0ec9',
    'gitvane-core/stack_import_binding': '74fbd6048733c71e398f8e9adc448a3b880f6ed85f6a8c93509f71603ef963f7',
    'agents/process': 'a7e668a553c5f84a6820480410a0018341d37c2badc8feb027a09e336fb1af22',
    'agents/cli_driver': '291a43dd211b5fddb7e9feaa1f929c2147b19f63bb6531d03d039ee53203aa58',
    'agents/run_output': '07cb0622233c8a71a276d91e679e289e05f7ba4da981a571262e4d54c2123f6f',
    'agents/run_lifecycle': 'fe94f231f23cf816bd879537659128e7ab25ac6214b6d20dc9fbbd296f807958',
    'daemon-binding/worker_binding': '90c0e7cd96d089424ffef10a1c9811ab1fa1616ba84a4918b48339eb66f52c25',
    'gitvane-daemon/daemon_unit': 'd254c3c2d9243c23e58831a6a87f00b5ae95dcc4d518314a70db788d12319227',
    'gitvane-daemon/owned_process': '485cf936df71bdffb8741307dcc0e57dafafc119d6ef31bb9f07b0914e6ec393',
    'store': '0a4faaff114a54f6afdb2f9be2f1395fcdd956a2799c6b0112705670464acd1c',
    'providers': '92b5314d9b740706773a4002daa665fbe63246c72acf80c50ee8e4052ae0a0aa',
    'shared-errors': 'f0199bc347addc21808be284b6fd099f2b4260a075d232f217c799caabe1cc1d',
    'shared-types': '589803338f01221daee793d691a882a18a258d6d9704c2bb74e49701ab2aaca7',
    'workspace-runtime': 'eaf3fe153798d39b65138a6fd540c4008438992d5d9f59d8fd95718358d1b0c1',
    'workspace-runtime+lease-test-support': '4dcc5ac29c4baec137185617d484eb0ca8f0b5d89ba28c93ca2eefaf5a4991e8',
    'gitvane-cli': '0ce07c397bd7f185366af6deb51ed65718471c8e786304d55809bc62cc8fc02e',
    'review-analysis/ordering': '45e5e941765b495485759f0c9eed369b4c4be07d38bb67a87a33dd01a65d4ae4',
}
MACOS_NAME_DIGESTS = {'ngg': '0de159f409155c512f86eb4ea5fdd1e2cb72840bc9fc363da5238a01f8ceb3c1'}
FILTERED_TESTS = {
    'git-engine': ('stale_hook_gates_are_swept_before_the_next_push', 2140),
    'store': ('an_app_data_directory_owned_by_another_user_is_refused', 912),
}
REQUIRED_TEST_NAMES = {
    'git-engine': (
        'repository_discovery::git_dir_discovery_does_not_pollute_the_shared_test_process',
        'branches_batch::independent_pairs_stop_at_their_own_shared_history',
        'diff_renames::selected_workdir_rename_retains_edited_hunk_without_listing_first',
        'conflicts::resolve_started_merge_accepts_ours_and_continues',
        'conflicts::resolve_started_merge_accepts_theirs_and_continues',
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
        expected = MACOS_CONSOLIDATED_TESTS.get(package, expected)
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
