#!/usr/bin/env python3
import hashlib
import json
import os
from pathlib import Path
import pwd
import re
import shutil
import subprocess
import sys
import tempfile

import lane_population


WORKSPACE_ARGS = ('--locked', '--workspace', '--no-fail-fast')
LEASE_ARGS = ('--locked', '-p', 'workspace-runtime', '--features',
              'lease-test-support', '--test', 'workspace_runtime_integration',
              '--no-fail-fast')
LEASE_PREFIXES = ('repository_leases::', 'lease_gate::')
SLOW_TARGETS = {
    'store_integration', 'git_engine_integration',
    'gitvane_cli_integration', 'ngg_integration', 'ssh_bootstrap',
    'workspace_runtime_integration',
}
TEST_NAME = re.compile(r'^(.+): (?:test|benchmark)$', re.MULTILINE)
TEST_SUMMARY = re.compile(
    r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; '
    r'(\d+) ignored; (\d+) measured; (\d+) filtered out;', re.MULTILINE,
)
TEST_OUTCOME = re.compile(r'^test (.+?) \.\.\. (ok|FAILED|ignored|bench:)',
                          re.MULTILINE)
TARGET_ROOT = Path('/src/target').resolve()
SOURCE_ROOT = Path('/src').resolve()
WORKSPACE_SELECTED_TESTS = 10255
WORKSPACE_TEST_BINARIES = 158
LEASE_SELECTED_TESTS = 48
LEASE_TEST_BINARIES = 1
ZERO_TEST_BINARIES = frozenset({
    'agent-mcp/agent_mcp',
    'daemon-binding/daemon_binding',
    'dependency-insights/dependency_insights',
    'git-engine/e2e_fixtures',
    'git-engine/gitvane-structural-helper',
    'gitvane-cli/gv',
    'gitvane-core/gitvane_core',
    'gitvane-daemon/gitvane-daemon',
    'gitvane-daemon/gitvane_daemon',
    'gitvane-daemon/ssh_owned_process',
    'gitvane-daemon/verify_daemon_bundle',
    'providers-remote/providers_remote',
    'providers/providers',
    'review-analysis/review_analysis',
    'shared-errors/shared_errors',
})
RUST_TEST_HOME = Path('/home/rust-test')
RUST_TEST_USER = 'rust-test'


def capture(command, cwd=None, env=None):
    result = subprocess.run(command, cwd=cwd, env=env, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            check=False)
    if result.returncode:
        raise ValueError(f'{command[0]} exited {result.returncode}: {result.stderr}')
    return result.stdout


def package_metadata():
    document = json.loads(capture(['cargo', 'metadata', '--locked', '--no-deps',
                                   '--format-version', '1']))
    return {package['id']: package for package in document['packages']}


def test_names(executable, cwd):
    output = capture([executable, '--list'], cwd=cwd)
    names = TEST_NAME.findall(output)
    summaries = lane_population.DISCOVERED_SUMMARY.findall(output)
    if len(summaries) != 1 or sum(map(int, summaries[0])) != len(names):
        raise ValueError(f'{executable}: test list disagrees with its summary')
    if len(names) != len(set(names)):
        raise ValueError(f'{executable}: duplicate test names')
    return names


def selected_names(binary, mode, skips):
    names = binary['names']
    if mode == 'lease':
        return [name for name in names if name.startswith(LEASE_PREFIXES)]
    return [name for name in names if name.rsplit('::', 1)[-1] not in skips]


def matching_binary(binaries, package, target):
    matches = [binary for binary in binaries
               if binary['package'] == package and binary['target'] == target]
    if len(matches) != 1:
        raise ValueError(f'{package}/{target}: expected one test binary, found {len(matches)}')
    return matches[0]


def check_inventory(binary, expected, features=None, skip=None):
    names = binary['names']
    if skip is not None:
        names = [name for name in names
                 if name.rsplit('::', 1)[-1] != skip]
    lane_population.check_discovered_names(
        binary['package'], binary['target'], expected, names,
        [(str(len(names)), '0')], features, skip,
    )


def check_pinned_inventory(ordered, mode, skips):
    expected_binaries = (WORKSPACE_TEST_BINARIES if mode == 'workspace'
                         else LEASE_TEST_BINARIES)
    if len(ordered) != expected_binaries:
        raise ValueError(f'{mode}: expected {expected_binaries} test binaries, '
                         f'found {len(ordered)}')
    if mode == 'workspace':
        zero = {f'{binary["package"]}/{binary["target"]}' for binary in ordered
                if not binary['names']}
        if zero != ZERO_TEST_BINARIES:
            raise ValueError(f'zero-test binaries differ from approved inventory: '
                             f'{sorted(zero ^ ZERO_TEST_BINARIES)}')
    if mode == 'lease':
        feature = lane_population.FEATURE_TESTS
        check_inventory(matching_binary(ordered, feature[0], feature[1]),
                        feature[3], features=feature[2])
        return
    for package, (target, expected) in lane_population.CONSOLIDATED_TESTS.items():
        binary = matching_binary(ordered, package, target)
        feature = lane_population.FEATURE_TESTS
        if (package, target) == feature[:2]:
            check_inventory(binary, feature[3], features=feature[2])
        else:
            check_inventory(binary, expected)
        if package in lane_population.FILTERED_TESTS:
            skip, filtered_expected = lane_population.FILTERED_TESTS[package]
            check_inventory(binary, filtered_expected, skip=skip)
    for package, target, expected in lane_population.ADDITIONAL_TESTS:
        check_inventory(matching_binary(ordered, package, target), expected)
    for skip in skips:
        matches = sum(name.rsplit('::', 1)[-1] == skip
                      for binary in ordered for name in binary['names'])
        if matches != 1:
            raise ValueError(f'{skip}: expected one ownership test, found {matches}')


def check_selected_inventory(ordered, mode, skips):
    selected = sum(len(selected_names(binary, mode, skips)) for binary in ordered)
    expected = (WORKSPACE_SELECTED_TESTS if mode == 'workspace'
                else LEASE_SELECTED_TESTS)
    if selected != expected:
        raise ValueError(f'{mode}: expected {expected} selected tests, '
                         f'found {selected}')
    return selected


def prepare(path, mode, skips):
    if mode not in ('workspace', 'lease'):
        raise ValueError(f'unknown test mode: {mode}')
    packages = package_metadata()
    args = WORKSPACE_ARGS if mode == 'workspace' else LEASE_ARGS
    command = ['cargo', 'test', *args, '--no-run', '--message-format=json']
    process = subprocess.Popen(command, stdout=subprocess.PIPE, text=True)
    binaries = {}
    for line in process.stdout:
        try:
            artifact = json.loads(line)
        except json.JSONDecodeError as error:
            raise ValueError(f'cargo emitted invalid artifact JSON: {error}') from error
        if artifact.get('reason') != 'compiler-artifact' or not artifact.get('executable'):
            continue
        if not artifact.get('profile', {}).get('test'):
            continue
        package = packages.get(artifact['package_id'])
        if package is None:
            raise ValueError(f'unknown Cargo package: {artifact["package_id"]}')
        cwd = Path(package['manifest_path']).parent.resolve()
        if not cwd.is_relative_to(SOURCE_ROOT):
            raise ValueError(f'test package is outside the source tree: {cwd}')
        executable = Path(artifact['executable']).resolve()
        if not executable.is_relative_to(TARGET_ROOT) or not executable.is_file():
            raise ValueError(f'test executable is outside the target cache: {executable}')
        binary = {
            'package': package['name'],
            'cwd': str(cwd),
            'target': artifact['target']['name'],
            'executable': str(executable),
            'names': test_names(str(executable), str(cwd)),
        }
        if str(executable) in binaries:
            raise ValueError(f'duplicate test executable: {executable}')
        binaries[str(executable)] = binary
    status = process.wait()
    if status:
        raise ValueError(f'cargo test --no-run exited {status}')
    if not binaries:
        raise ValueError('Cargo compiled no test binaries')
    ordered = sorted(binaries.values(), key=lambda binary:
                     (binary['package'], binary['target'], binary['executable']))
    check_pinned_inventory(ordered, mode, skips)
    selected = check_selected_inventory(ordered, mode, skips)
    Path(path).write_text(json.dumps({'mode': mode, 'skips': skips,
                                      'selected': selected, 'binaries': ordered}))
    print(f'LANE_POPULATION prepared={selected} binaries={len(ordered)} mode={mode}')


def shard_for(binary, name, shard_count):
    key = f'{binary["package"]}/{binary["target"]}'
    if binary['target'] in SLOW_TARGETS:
        key += f'/{name}'
    return int.from_bytes(hashlib.sha256(key.encode()).digest()[:8], 'big') % shard_count


def shard_selections(manifest, shard_count):
    selections = [[] for _ in range(shard_count)]
    for binary in manifest['binaries']:
        names = selected_names(binary, manifest['mode'], manifest['skips'])
        if names:
            for shard in range(shard_count):
                selected = [name for name in names
                            if shard_for(binary, name, shard_count) == shard]
                if selected:
                    selections[shard].append((binary, selected))
        elif manifest['mode'] == 'workspace' and not binary['names']:
            shard = shard_for(binary, '', shard_count)
            selections[shard].append((binary, []))
    return selections


def shard_environment(root, unprivileged):
    home = root / 'home'
    paths = {
        'HOME': home,
        'XDG_CONFIG_HOME': home / '.config',
        'XDG_DATA_HOME': home / '.local/share',
        'XDG_CACHE_HOME': home / '.cache',
        'TMPDIR': root / 'tmp',
        'TMP': root / 'tmp',
        'TEMP': root / 'tmp',
    }
    for path in paths.values():
        path.mkdir(parents=True, exist_ok=True)
    source_home = RUST_TEST_HOME if unprivileged else Path(os.environ['HOME'])
    config = source_home / '.gitconfig'
    if config.is_file():
        shutil.copy2(config, home / '.gitconfig')
    elif unprivileged:
        raise ValueError(f'missing test Git configuration: {config}')
    if unprivileged:
        account = pwd.getpwnam(RUST_TEST_USER)
        for path in (root, home, home / '.local', *paths.values(),
                     home / '.gitconfig'):
            os.chown(path, account.pw_uid, account.pw_gid)
    return {name: str(path) for name, path in paths.items()}


def run_binary(binary, names, unprivileged, shard_env=None):
    if unprivileged and shard_env is None:
        raise ValueError('unprivileged test binary requires a shard environment')
    environment = os.environ.copy()
    if shard_env is not None:
        environment.update(shard_env)
    environment['CARGO_MANIFEST_DIR'] = binary['cwd']
    environment['LD_LIBRARY_PATH'] = (
        f'{TARGET_ROOT}/debug/deps:{TARGET_ROOT}/debug:'
        f'{environment.get("LD_LIBRARY_PATH", "")}'
    )
    command = [binary['executable'], *names]
    if names:
        command.append('--exact')
    command.append('--test-threads=1')
    if unprivileged:
        command = ['runuser', '-u', 'rust-test', '--', 'env',
                   *(f'{name}={value}' for name, value in shard_env.items()),
                   *command]
    result = subprocess.run(command, cwd=binary['cwd'], env=environment,
                            text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, check=False)
    print(f'Running {binary["package"]}/{binary["target"]}', flush=True)
    print(result.stdout, end='', flush=True)
    summaries = TEST_SUMMARY.findall(result.stdout)
    if len(summaries) != 1:
        return False, 0, 0, 0
    passed, failed, ignored, measured, filtered = map(int, summaries[0])
    accounted = passed + failed + ignored + measured
    outcomes = TEST_OUTCOME.findall(result.stdout)
    expected = names if names else binary['names']
    outcome_names = [name for name, _ in outcomes]
    outcome_counts = tuple(sum(status == outcome for _, outcome in outcomes)
                           for status in ('ok', 'FAILED', 'ignored', 'bench:'))
    if (accounted != len(expected)
            or filtered != len(binary['names']) - len(expected)
            or len(outcomes) != accounted
            or sorted(outcome_names) != sorted(expected)
            or outcome_counts != (passed, failed, ignored, measured)):
        print(f'{binary["package"]}/{binary["target"]}: expected '
              f'{len(expected)} selected names, found {accounted} summary '
              f'and {len(outcomes)} outcomes', flush=True)
        return False, passed, ignored, accounted
    key = f'{binary["package"]}/{binary["target"]}'
    pinned = lane_population.EXPECTED_IGNORED_TESTS.get(key, ())
    expected_ignored = sorted(name for name in expected if name in pinned)
    actual_ignored = sorted(name for name, status in outcomes if status == 'ignored')
    if actual_ignored != expected_ignored:
        print(f'{key}: expected ignored tests {expected_ignored}, '
              f'found {actual_ignored}', flush=True)
        return False, passed, ignored, accounted
    return result.returncode == 0 and failed == 0, passed, ignored, accounted


def run(path, shard, shard_count):
    if shard_count < 1 or shard < 0 or shard >= shard_count:
        raise ValueError('invalid shard index or count')
    manifest = json.loads(Path(path).read_text())
    if manifest['mode'] not in ('workspace', 'lease'):
        raise ValueError('unknown test mode in shard manifest')
    selections = shard_selections(manifest, shard_count)
    selected_total = sum(len(names) for selection in selections
                         for _, names in selection)
    if selected_total != manifest['selected']:
        raise ValueError(f'{selected_total} partitioned tests; expected {manifest["selected"]}')
    chosen = selections[shard]
    if not any(names for _, names in chosen):
        raise ValueError(f'shard {shard} has no selected tests')
    accounted = 0
    passed = 0
    ignored = 0
    failures = 0
    with tempfile.TemporaryDirectory(prefix=f'ngg-rust-shard-{shard}-') as directory:
        environment = shard_environment(Path(directory),
                                        manifest['mode'] == 'workspace')
        for binary, names in chosen:
            ok, passed_count, ignored_count, count = run_binary(
                binary, names, manifest['mode'] == 'workspace', environment)
            passed += passed_count
            ignored += ignored_count
            accounted += count
            failures += not ok
    selected = sum(len(names) for _, names in chosen)
    print(f'LANE_POPULATION shard={shard} selected={selected} '
          f'accounted={accounted} passed={passed} ignored={ignored} '
          f'binaries={len(chosen)}', flush=True)
    if accounted != selected or failures:
        raise ValueError(f'shard {shard}: {accounted} tests accounted, '
                         f'expected {selected}; {failures} binaries failed')


def main(arguments):
    if len(arguments) >= 3 and arguments[0] == 'prepare':
        prepare(arguments[1], arguments[2], arguments[3:])
    elif len(arguments) == 4 and arguments[0] == 'run':
        run(arguments[1], int(arguments[2]), int(arguments[3]))
    else:
        raise ValueError('usage: sharded_cargo_tests.py prepare PATH MODE [SKIP...] | run PATH INDEX COUNT')


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as error:
        print(f'sharded cargo tests: {error}', file=sys.stderr)
        sys.exit(1)
