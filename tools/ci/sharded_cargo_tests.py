#!/usr/bin/env python3
import json
import os
from collections import Counter
from pathlib import Path
import pwd
import re
import shutil
import subprocess
import sys
import tempfile

import lane_population
import rust_test_runner


SNAPSHOT = Path(__file__).with_name('cargo_snapshot.py')
EXCLUDED_PACKAGE = 'ngg'
BINARY_TIMEOUT_SECONDS = 600
WORKSPACE_ARGS = ('--locked', '--workspace', '--exclude', EXCLUDED_PACKAGE, '--no-fail-fast')
LEASE_ARGS = ('--locked', '-p', 'workspace-runtime', '--features',
              'lease-test-support', '--test', 'workspace_runtime_integration',
              '--no-fail-fast')
LEASE_PREFIXES = ('repository_leases::', 'lease_gate::')
TEST_NAME = re.compile(r'^(.+): (?:test|benchmark)$', re.MULTILINE)
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
TEST_SUMMARY = re.compile(
    r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; '
    r'(\d+) ignored; (\d+) measured; (\d+) filtered out;', re.MULTILINE,
)
EXECUTED_LINE = re.compile(r'^LANE_TARGET (\S+) executed=(\d+)$', re.MULTILINE)
EXECUTED_DIRECTORY = Path('/tmp/executed')
EXECUTED_SUFFIX = '.log'
LOG_TIME = re.compile(r' <\d+\.\d{3}s>$')
LOG_BENCH = re.compile(r'\s*\d[\d,]* ns/iter \(\+/- \d[\d,]*\)(?: = \d+ MB/s)?')
TARGET_ROOT = Path('/src/target').resolve()
SOURCE_ROOT = Path('/src').resolve()
COPY_CONFIG = Path(__file__).resolve().parents[2] / 'ci/src/sharded_cargo_paths.json'
COPY_ROOT = Path(json.loads(COPY_CONFIG.read_text())['copyRoot']).resolve()
MIN_SELECTED_TESTS = {'workspace': sum(count for _, count in lane_population.CONSOLIDATED_TESTS.values()), 'lease': 40}
MIN_TEST_BINARIES = {
    'workspace': len(lane_population.CONSOLIDATED_TESTS) + len(lane_population.ADDITIONAL_TESTS),
    'lease': 1,
    'package': 1,
}
OUTPUT_TAIL_LINES = 8
RUNTIME_DIRECTORY_MODE = 0o700
UNBUILT_FEATURE_GATED_TEST_TARGETS = frozenset({('gitvane-gpui', 'qa_bridge_protocol'),
                                                ('store', 'multiwriter_soak')})
SERIAL_TEST_BINARIES = frozenset({('providers-remote', 'ssh_bootstrap')})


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


def test_targets(packages, gated):
    return {(package['name'], target['name'])
            for package in packages.values() if package['name'] != EXCLUDED_PACKAGE
            for target in package['targets']
            if 'test' in target['kind'] and bool(target.get('required-features')) == gated}


def declared_test_targets(packages):
    return test_targets(packages, False)


def test_names(executable, cwd):
    output = capture([executable, '--list'], cwd=cwd)
    names = TEST_NAME.findall(output)
    summaries = DISCOVERED_SUMMARY.findall(output)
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


def serial_names(binary, mode, skips):
    if mode != 'workspace':
        return []
    key = f'{binary["package"]}/{binary["target"]}'
    pinned = lane_population.SERIAL_BUDGET_TESTS.get(key, ())
    return [name for name in selected_names(binary, mode, skips) if name in pinned]


def shard_names(binary, mode, skips):
    serial = set(serial_names(binary, mode, skips))
    return [name for name in selected_names(binary, mode, skips)
            if name not in serial]


def check_serial_inventory(binaries, mode, skips):
    if mode != 'workspace':
        return 0
    pinned = lane_population.SERIAL_BUDGET_TESTS
    expected = [(key, name) for key, names in pinned.items() for name in names]
    if not expected or len(expected) != len(set(expected)):
        raise ValueError('serial budget test inventory is empty or duplicated')
    actual = Counter((f'{binary["package"]}/{binary["target"]}', name)
                     for binary in binaries for name in serial_names(binary, mode, skips))
    missing = set(expected) - set(actual)
    if missing or any(count != 1 for count in actual.values()):
        raise ValueError(f'serial budget test identities missing or duplicated: '
                         f'{sorted(missing)}')
    return sum(actual.values())


def binary_identity(binary):
    return (binary['package'], binary['target'], binary['executable'])


def selected_identities(binaries, mode, skips):
    return Counter((binary_identity(binary), name)
                   for binary in binaries
                   for name in selected_names(binary, mode, skips))


def selected_floor(discovered_ids, mode, skips):
    if mode != 'package':
        return MIN_SELECTED_TESTS[mode]
    (package, target, _), = discovered_ids
    return lane_population.pinned_population(package, target) - len(skips)


def check_discovery(built, discovered, mode, skips, root_tests=None):
    built_ids = Counter(binary_identity(binary) for binary in built)
    discovered_ids = Counter(binary_identity(binary) for binary in discovered)
    if built_ids != discovered_ids or any(count != 1 for count in built_ids.values()):
        raise ValueError(f'{mode}: built and discovered binary identities differ: '
                         f'{sorted((built_ids - discovered_ids).elements())} missing, '
                         f'{sorted((discovered_ids - built_ids).elements())} extra')
    if len(discovered_ids) < MIN_TEST_BINARIES[mode]:
        raise ValueError(f'{mode}: discovered {len(discovered_ids)} test binaries; '
                         f'minimum {MIN_TEST_BINARIES[mode]}')
    selected = selected_identities(discovered, mode, skips)
    floor = selected_floor(discovered_ids, mode, skips)
    if sum(selected.values()) < floor:
        raise ValueError(f'{mode}: discovered {sum(selected.values())} selected tests; '
                         f'minimum {floor}')
    required = {(package, name)
                for inventory in (lane_population.REQUIRED_TEST_NAMES,
                                  lane_population.ADDED_TEST_NAMES)
                for identity, names in inventory.items()
                for package in (identity.split('/', 1)[0],)
                for name in names}
    executed = {(identity[0], name) for identity, name in selected}
    missing = required - executed if mode == 'workspace' else set()
    if missing:
        raise ValueError(f'{mode}: required tests absent from execution: {sorted(missing)}')
    for skip in skips:
        matches = sum(name.rsplit('::', 1)[-1] == skip
                      for binary in discovered for name in binary['names'])
        if matches != 1:
            raise ValueError(f'{skip}: expected one ownership test, found {matches}')
    if root_tests is not None:
        roots = Counter(((test['package'], test['target']), test['name'])
                        for test in root_tests)
        excluded = Counter(((binary['package'], binary['target']), name)
                           for binary in discovered for name in binary['names']
                           if name.rsplit('::', 1)[-1] in skips)
        if not roots or roots != excluded or any(count != 1 for count in roots.values()):
            raise ValueError('root-only test identities differ from excluded workspace tests')
    return sum(selected.values())


def copy_runtime_snapshot(binaries, runtime_executables, out_dirs, mode):
    if not COPY_ROOT.is_absolute() or COPY_ROOT.is_relative_to(TARGET_ROOT):
        raise ValueError(f'test copy directory overlaps target cache: {COPY_ROOT}')
    destination = COPY_ROOT / mode
    if destination.exists():
        shutil.rmtree(destination)
    destination.mkdir(parents=True)
    debug = TARGET_ROOT / 'debug'
    test_executables = {Path(binary['executable']) for binary in binaries}
    for source in sorted(test_executables | runtime_executables):
        if (not source.is_relative_to(TARGET_ROOT)
                or not source.resolve().is_relative_to(TARGET_ROOT)
                or not source.is_file() or not os.access(source, os.X_OK)
                or (source not in test_executables and source.parent != debug)):
            raise ValueError(f'invalid Cargo runtime executable: {source}')
        target = destination / source.relative_to(TARGET_ROOT)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
    for source in sorted(out_dirs):
        relative = source.relative_to(debug / 'build') if source.is_relative_to(debug / 'build') else Path()
        if (len(relative.parts) != 2 or relative.name != 'out'
                or not source.resolve().is_relative_to(TARGET_ROOT)
                or not source.is_dir()):
            raise ValueError(f'invalid Cargo build output directory: {source}')
        shutil.copytree(source, destination / source.relative_to(TARGET_ROOT))
    (destination / 'tmp').mkdir()


def validate_manifest_executables(manifest):
    root = COPY_ROOT / manifest['mode']
    for binary in (*manifest['built'], *manifest['binaries']):
        path = Path(binary['executable'])
        if (not path.is_absolute() or not path.is_relative_to(TARGET_ROOT)
                or not path.resolve().is_relative_to(TARGET_ROOT)):
            raise ValueError(f'test executable is outside the target directory: {path}')
        snapshot = root / path.relative_to(TARGET_ROOT)
        if (not snapshot.resolve().is_relative_to(root)
                or not snapshot.is_file() or not os.access(snapshot, os.X_OK)
                or not path.is_file() or not os.access(path, os.X_OK)):
            raise ValueError(f'missing test executable from target snapshot: {path}')


def prepare(path, mode, root_tests=(), package=None, target=None):
    if mode not in ('workspace', 'lease', 'package'):
        raise ValueError(f'unknown test mode: {mode}')
    if mode == 'package' and (not package or not target):
        raise ValueError('package test mode requires a package and target')
    skips = [test['name'].rsplit('::', 1)[-1] for test in root_tests]
    packages = package_metadata()
    if mode == 'workspace':
        args = WORKSPACE_ARGS
    elif mode == 'lease':
        args = LEASE_ARGS
    else:
        args = ('--locked', '-p', package, '--test', target)
    command = [sys.executable, str(SNAPSHOT), 'test', *args,
               '--no-run', '--message-format=json']
    process = subprocess.Popen(command, stdout=subprocess.PIPE, text=True)
    built = {}
    built_test_targets = set()
    runtime_executables = set()
    out_dirs = set()
    for line in process.stdout:
        try:
            artifact = json.loads(line)
        except json.JSONDecodeError as error:
            raise ValueError(f'cargo emitted invalid artifact JSON: {error}') from error
        if artifact.get('reason') == 'compiler-message':
            sys.stderr.write(artifact['message']['rendered'])
            sys.stderr.flush()
            continue
        if artifact.get('reason') == 'build-script-executed':
            out_dirs.add(Path(artifact['out_dir']))
            continue
        if artifact.get('reason') != 'compiler-artifact' or not artifact.get('executable'):
            continue
        executable = Path(artifact['executable'])
        if executable.parent == TARGET_ROOT / 'debug' and 'bin' in artifact['target']['kind']:
            runtime_executables.add(executable)
        if not artifact.get('profile', {}).get('test'):
            continue
        package = packages.get(artifact['package_id'])
        if package is None:
            raise ValueError(f'unknown Cargo package: {artifact["package_id"]}')
        cwd = Path(package['manifest_path']).parent.resolve()
        if not cwd.is_relative_to(SOURCE_ROOT):
            raise ValueError(f'test package is outside the source tree: {cwd}')
        if (not executable.is_relative_to(TARGET_ROOT)
                or not executable.resolve().is_relative_to(TARGET_ROOT)
                or executable.parent != TARGET_ROOT / 'debug/deps'
                or not executable.is_file()):
            raise ValueError(f'test executable is outside the target cache: {executable}')
        binary = {
            'package': package['name'],
            'cwd': str(cwd),
            'target': artifact['target']['name'],
            'executable': str(executable),
        }
        if str(executable) in built:
            raise ValueError(f'duplicate test executable: {executable}')
        built[str(executable)] = binary
        if 'test' in artifact['target']['kind']:
            built_test_targets.add((binary['package'], binary['target']))
    status = process.wait()
    if status:
        raise ValueError(f'cargo test --no-run exited {status}')
    if not built:
        raise ValueError('Cargo compiled no test binaries')
    if mode == 'workspace':
        declared = declared_test_targets(packages)
        if not declared:
            raise ValueError(f'{mode}: cargo metadata declared no integration test targets')
        unbuilt = test_targets(packages, True) - built_test_targets
        if unbuilt != UNBUILT_FEATURE_GATED_TEST_TARGETS:
            raise ValueError(f'{mode}: unbuilt feature-gated test targets {sorted(unbuilt)} '
                             f'differ from {sorted(UNBUILT_FEATURE_GATED_TEST_TARGETS)}')
        lost = declared - built_test_targets
        if lost:
            raise ValueError(f'{mode}: declared integration test targets not built: '
                             f'{sorted(lost)}')
    binaries = []
    for binary in built.values():
        discovered = dict(binary)
        discovered['names'] = test_names(binary['executable'], binary['cwd'])
        binaries.append(discovered)
    ordered = sorted(binaries, key=lambda binary:
                     (binary['package'], binary['target'], binary['executable']))
    selected = check_discovery(list(built.values()), ordered, mode, skips,
                               root_tests if mode in ('workspace', 'package') else None)
    serial_selected = check_serial_inventory(ordered, mode, skips)
    selected_binaries = sum(bool(shard_names(binary, mode, skips))
                            for binary in ordered)
    copy_runtime_snapshot(ordered, runtime_executables, out_dirs, mode)
    copied_built = [{key: value for key, value in binary.items() if key != 'names'}
                    for binary in ordered]
    Path(path).write_text(json.dumps({'mode': mode, 'skips': skips,
                                      'rootTests': root_tests,
                                      'selected': selected, 'built': copied_built,
                                      'serialSelected': serial_selected,
                                      'selectedBinaries': selected_binaries,
                                      'binaries': ordered}))
    print(f'LANE_POPULATION prepared={selected} binaries={len(ordered)} mode={mode}')


def shard_selections(manifest, shard_count):
    if shard_count < 1:
        raise ValueError('invalid shard count')
    entries = [(binary, shard_names(binary, manifest['mode'], manifest['skips']))
               for binary in manifest['binaries']]
    active = [(binary, names) for binary, names in entries if names]
    if not active:
        raise ValueError('no binaries with selected tests')
    count = min(shard_count, len(active))
    selections = [[] for _ in range(count)]
    loads = [0] * count
    for binary, names in sorted(active, key=lambda entry:
                                (-len(entry[1]), binary_identity(entry[0]))):
        shard = min(range(count), key=lambda index: (loads[index], index))
        selections[shard].append((binary, names))
        loads[shard] += len(names)
    for binary, names in entries:
        if not names:
            selections[0].append((binary, names))
    return selections


def check_partition(manifest, selections):
    built = Counter(binary_identity(binary) for binary in manifest['built'])
    discovered = Counter(binary_identity(binary) for binary in manifest['binaries'])
    assigned = Counter(binary_identity(binary) for selection in selections
                       for binary, _ in selection)
    expected = selected_identities(manifest['binaries'], manifest['mode'],
                                   manifest['skips'])
    actual = Counter((binary_identity(binary), name)
                     for selection in selections for binary, names in selection
                     for name in names)
    serial = Counter((binary_identity(binary), name)
                     for binary in manifest['binaries']
                     for name in serial_names(binary, manifest['mode'], manifest['skips']))
    actual.update(serial)
    if expected != actual or any(count != 1 for count in actual.values()):
        raise ValueError('discovered and assigned test identities differ')
    if (built != discovered or discovered != assigned
            or any(count != 1 for count in built.values())):
        raise ValueError('built, discovered, and assigned binary identities differ')
    if sum(actual.values()) != manifest['selected']:
        raise ValueError(f'{sum(actual.values())} partitioned tests; '
                         f'expected {manifest["selected"]}')
    if sum(serial.values()) != manifest.get('serialSelected', 0):
        raise ValueError(f'{sum(serial.values())} serial tests; '
                         f'expected {manifest.get("serialSelected", 0)}')


def shard_environment(root, unprivileged):
    home = root / 'home'
    paths = {
        'HOME': home,
        'XDG_CONFIG_HOME': home / '.config',
        'XDG_DATA_HOME': home / '.local/share',
        'XDG_CACHE_HOME': home / '.cache',
        'XDG_STATE_HOME': home / '.local/state',
        'XDG_RUNTIME_DIR': root / 'run',
        'GITVANE_DATA_DIR': root / 'data',
        'GITVANE_DAEMON_RUNTIME_BASE': root / 'daemon-runtime',
        'TMPDIR': root / 'tmp',
        'TMP': root / 'tmp',
        'TEMP': root / 'tmp',
    }
    for path in paths.values():
        path.mkdir(parents=True, exist_ok=True)
    paths['XDG_RUNTIME_DIR'].chmod(RUNTIME_DIRECTORY_MODE)
    paths['GITVANE_DAEMON_RUNTIME_BASE'].chmod(RUNTIME_DIRECTORY_MODE)
    source_home = (Path(os.environ['RUST_TEST_HOME'])
                   if unprivileged else Path(os.environ['HOME']))
    config = source_home / '.gitconfig'
    if config.is_file():
        shutil.copy2(config, home / '.gitconfig')
    elif unprivileged:
        raise ValueError(f'missing test Git configuration: {config}')
    if unprivileged:
        account = pwd.getpwnam(os.environ['RUST_TEST_USER'])
        for path in (root, home, home / '.local', *paths.values(),
                     home / '.gitconfig'):
            os.chown(path, account.pw_uid, account.pw_gid)
    return {name: str(path) for name, path in paths.items()}


def logfile_status(prefix):
    if prefix == 'ok':
        return 'ok'
    if prefix == 'failed' or prefix == 'failed (time limit exceeded)' or prefix.startswith('failed: '):
        return 'failed'
    if prefix == 'ignored' or prefix.startswith('ignored: '):
        return 'ignored'
    if LOG_BENCH.fullmatch(prefix):
        return 'bench'
    return None


def logfile_outcomes(path, expected):
    if not path.is_file():
        raise ValueError(f'missing libtest logfile: {path}')
    outcomes = []
    ordered = sorted(expected, key=len, reverse=True)
    for line in path.read_text().splitlines():
        record = LOG_TIME.sub('', line)
        matches = [(name, logfile_status(record[:-(len(name) + 1)]))
                   for name in ordered if record.endswith(f' {name}')]
        valid = [(name, status) for name, status in matches if status is not None]
        if len(valid) != 1:
            raise ValueError(f'unparseable libtest logfile line: {line!r}')
        outcomes.append(valid[0])
    return outcomes


def report_binary_failure(key, returncode, summaries, output, reason):
    status = (f'signal {-returncode}' if returncode < 0
              else f'exit status {returncode}')
    tail = '\n'.join(output.splitlines()[-OUTPUT_TAIL_LINES:]) or '<none>'
    print(f'{key}: {reason}; {status}; summary count {len(summaries)}; '
          f'last output lines:\n{tail}', flush=True)


def run_binary(binary, names, unprivileged, shard_env=None):
    if unprivileged and shard_env is None:
        raise ValueError('unprivileged test binary requires a shard environment')
    environment = os.environ.copy()
    if environment.get('GITVANE_DATA_DIR') == '':
        environment.pop('GITVANE_DATA_DIR')
    if shard_env is not None:
        environment.update(shard_env)
    environment['CARGO_MANIFEST_DIR'] = binary['cwd']
    environment['LD_LIBRARY_PATH'] = (
        f'{TARGET_ROOT}/debug/deps:{TARGET_ROOT}/debug:'
        f'{environment.get("LD_LIBRARY_PATH", "")}'
    )
    with tempfile.TemporaryDirectory(prefix='libtest-',
                                     dir=shard_env['TMPDIR'] if shard_env else None) as directory:
        if unprivileged:
            account = pwd.getpwnam(os.environ['RUST_TEST_USER'])
            os.chown(directory, account.pw_uid, account.pw_gid)
        logfile = Path(directory) / 'outcomes.log'
        command = [binary['executable'], *names]
        if names:
            command.append('--exact')
        if (binary['package'], binary['target']) in SERIAL_TEST_BINARIES:
            command.append('--test-threads=1')
        command.extend(('--logfile', str(logfile)))
        if unprivileged:
            command = rust_test_runner.unprivileged_command(command, shard_env)
        key = f'{binary["package"]}/{binary["target"]}'
        try:
            result = subprocess.run(command, cwd=binary['cwd'], env=environment,
                                    text=True, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, check=False,
                                    timeout=BINARY_TIMEOUT_SECONDS)
        except subprocess.TimeoutExpired as error:
            output = error.stdout or b''
            if isinstance(output, bytes):
                output = output.decode(errors='replace')
            report_binary_failure(key, -9, [], output,
                                  f'timed out after {BINARY_TIMEOUT_SECONDS}s')
            return False, 0, 0, 0
        except OSError as error:
            print(f'{key}: failed to start: {error}; summary count 0; '
                  'last output lines:\n<none>', flush=True)
            return False, 0, 0, 0
        expected = names if names else binary['names']
        try:
            outcomes = logfile_outcomes(logfile, expected)
        except (OSError, ValueError) as error:
            outcome_error = str(error)
            outcomes = None
    print(f'Running {binary["package"]}/{binary["target"]}', flush=True)
    print(result.stdout, end='', flush=True)
    summaries = TEST_SUMMARY.findall(result.stdout)
    if not summaries:
        report_binary_failure(key, result.returncode, summaries,
                              result.stdout, 'missing final test summary')
        return False, 0, 0, 0
    passed, failed, ignored, measured, filtered = map(int, summaries[-1])
    print(f'LANE_TARGET {key} executed={passed + ignored}', flush=True)
    accounted = passed + failed + ignored + measured
    if outcomes is None:
        report_binary_failure(key, result.returncode, summaries,
                              result.stdout, outcome_error)
        return False, passed, ignored, accounted
    outcome_names = [name for name, _ in outcomes]
    outcome_counts = tuple(sum(status == outcome for _, status in outcomes)
                           for outcome in ('ok', 'failed', 'ignored', 'bench'))
    if (accounted != len(expected)
            or filtered != len(binary['names']) - len(expected)
            or len(outcomes) != accounted
            or sorted(outcome_names) != sorted(expected)
            or outcome_counts != (passed, failed, ignored, measured)):
        report_binary_failure(key, result.returncode, summaries, result.stdout,
                              f'expected {len(expected)} selected names, found '
                              f'{accounted} summary and {len(outcomes)} outcomes')
        return False, passed, ignored, accounted
    pinned = lane_population.EXPECTED_IGNORED_TESTS.get(key, ())
    expected_ignored = sorted(name for name in expected if name in pinned)
    actual_ignored = sorted(name for name, status in outcomes if status == 'ignored')
    if actual_ignored != expected_ignored:
        report_binary_failure(key, result.returncode, summaries, result.stdout,
                              f'expected ignored tests {expected_ignored}, '
                              f'found {actual_ignored}')
        return False, passed, ignored, accounted
    if result.returncode or failed:
        report_binary_failure(key, result.returncode, summaries,
                              result.stdout, f'{failed} tests failed')
        return False, passed, ignored, accounted
    return True, passed, ignored, accounted


def record_executed(record, binary, passed, ignored):
    with record.open('a') as handle:
        handle.write(f'LANE_TARGET {binary["package"]}/{binary["target"]} '
                     f'executed={passed + ignored}\n')


def run(path, shard, shard_count):
    manifest = json.loads(Path(path).read_text())
    if manifest['mode'] not in ('workspace', 'lease'):
        raise ValueError('unknown test mode in shard manifest')
    selections = shard_selections(manifest, shard_count)
    if shard < 0 or shard >= len(selections):
        raise ValueError('invalid shard index')
    validate_manifest_executables(manifest)
    check_partition(manifest, selections)
    chosen = selections[shard]
    if not any(names for _, names in chosen):
        raise ValueError(f'shard {shard} has no selected tests')
    accounted = 0
    passed = 0
    ignored = 0
    failures = 0
    EXECUTED_DIRECTORY.mkdir(parents=True, exist_ok=True)
    record = EXECUTED_DIRECTORY / f'shard-{shard}{EXECUTED_SUFFIX}'
    record.write_text('')
    with tempfile.TemporaryDirectory(prefix=f'ngg-rust-shard-{shard}-') as directory:
        environment = shard_environment(Path(directory),
                                        manifest['mode'] == 'workspace')
        for binary, names in chosen:
            if not names and binary['names']:
                continue
            ok, passed_count, ignored_count, count = run_binary(
                binary, names, manifest['mode'] == 'workspace', environment)
            record_executed(record, binary, passed_count, ignored_count)
            passed += passed_count
            ignored += ignored_count
            accounted += count
            failures += not ok
    selected = sum(len(names) for _, names in chosen)
    print(f'LANE_POPULATION shard={shard} selected={selected} '
          f'accounted={accounted} passed={passed} ignored={ignored} '
          f'binaries={len(chosen)}', flush=True)
    if accounted < 1 or accounted != selected or failures:
        raise ValueError(f'shard {shard}: {accounted} tests accounted, '
                         f'expected {selected}; {failures} binaries failed')


def run_root(path):
    manifest = json.loads(Path(path).read_text())
    if manifest['mode'] not in ('workspace', 'package'):
        raise ValueError('root-only tests require a workspace or package manifest')
    root_tests = manifest['rootTests']
    if not root_tests:
        raise ValueError('root-only test inventory is empty')
    validate_manifest_executables(manifest)
    check_discovery(manifest['built'], manifest['binaries'], manifest['mode'],
                    manifest['skips'], root_tests)
    passed = 0
    for test in root_tests:
        matches = [binary for binary in manifest['binaries']
                   if binary['package'] == test['package']
                   and binary['target'] == test['target']
                   and test['name'] in binary['names']]
        if len(matches) != 1:
            raise ValueError(f'root-only test identity missing: {test}')
        ok, passed_count, ignored, accounted = run_binary(
            matches[0], [test['name']], False)
        if not ok or passed_count != 1 or ignored != 0 or accounted != 1:
            raise ValueError(f'root-only test did not pass: {test}')
        passed += passed_count
    if passed != len(root_tests):
        raise ValueError(f'{passed} root-only tests passed, expected {len(root_tests)}')
    print(f'LANE_POPULATION root-only={len(root_tests)} passed={passed}')


def run_serial(path):
    manifest = json.loads(Path(path).read_text())
    if manifest['mode'] != 'workspace':
        raise ValueError('serial budget tests require a workspace manifest')
    validate_manifest_executables(manifest)
    selected = check_serial_inventory(manifest['binaries'], manifest['mode'],
                                      manifest['skips'])
    if selected != manifest['serialSelected']:
        raise ValueError(f'{selected} serial tests; expected {manifest["serialSelected"]}')
    passed = 0
    ignored = 0
    accounted = 0
    failures = 0
    EXECUTED_DIRECTORY.mkdir(parents=True, exist_ok=True)
    record = EXECUTED_DIRECTORY / f'serial{EXECUTED_SUFFIX}'
    record.write_text('')
    with tempfile.TemporaryDirectory(prefix='ngg-rust-serial-') as directory:
        environment = shard_environment(Path(directory), True)
        for binary in manifest['binaries']:
            for name in serial_names(binary, manifest['mode'], manifest['skips']):
                ok, passed_count, ignored_count, count = run_binary(
                    binary, [name], True, environment)
                record_executed(record, binary, passed_count, ignored_count)
                passed += passed_count
                ignored += ignored_count
                accounted += count
                failures += not ok
    print(f'LANE_POPULATION serial selected={selected} accounted={accounted} '
          f'passed={passed} ignored={ignored}', flush=True)
    if accounted != selected or failures:
        raise ValueError(f'serial: {accounted} tests accounted, '
                         f'expected {selected}; {failures} binaries failed')


def check_executed(path, records):
    manifest = json.loads(Path(path).read_text())
    if manifest['mode'] != 'workspace' or not manifest['binaries']:
        raise ValueError('executed-count check requires a populated workspace manifest')
    executed = Counter()
    logs = sorted(Path(records).glob(f'*{EXECUTED_SUFFIX}'))
    if not logs:
        raise ValueError(f'no executed-test records in {records}')
    for log in logs:
        for key, count in EXECUTED_LINE.findall(log.read_text()):
            executed[key] += int(count)
    executed.update(f'{test["package"]}/{test["target"]}' for test in manifest['rootTests'])
    expected = Counter()
    for binary in manifest['binaries']:
        expected[f'{binary["package"]}/{binary["target"]}'] += len(binary['names'])
    offenders = [f'{key}: expected {count}, executed {executed[key]}'
                 for key, count in expected.items() if executed[key] != count]
    print(f'LANE_POPULATION executed targets={len(manifest["binaries"])} '
          f'offenders={len(offenders)} excluded={sorted(UNBUILT_FEATURE_GATED_TEST_TARGETS)}')
    if offenders:
        raise ValueError('declared test targets ran fewer tests than listed:\n'
                         + '\n'.join(offenders))


def main(arguments):
    if len(arguments) >= 3 and arguments[0] == 'prepare':
        if arguments[2] == 'workspace' and len(arguments) == 4:
            prepare(arguments[1], arguments[2], json.loads(arguments[3]))
        elif arguments[2] == 'lease' and len(arguments) == 3:
            prepare(arguments[1], arguments[2])
        elif arguments[2] == 'package' and len(arguments) == 6:
            prepare(arguments[1], arguments[2], json.loads(arguments[5]),
                    arguments[3], arguments[4])
        else:
            raise ValueError('invalid prepare arguments')
    elif len(arguments) == 4 and arguments[0] == 'run':
        run(arguments[1], int(arguments[2]), int(arguments[3]))
    elif len(arguments) == 2 and arguments[0] == 'run-root':
        run_root(arguments[1])
    elif len(arguments) == 2 and arguments[0] == 'run-serial':
        run_serial(arguments[1])
    elif len(arguments) == 3 and arguments[0] == 'check-executed':
        check_executed(arguments[1], arguments[2])
    else:
        raise ValueError('usage: sharded_cargo_tests.py prepare PATH MODE [ROOT_TESTS_JSON] | run PATH INDEX COUNT | run-root PATH | run-serial PATH | check-executed PATH RECORD_DIRECTORY')


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as error:
        print(f'sharded cargo tests: {error}', file=sys.stderr)
        sys.exit(1)
