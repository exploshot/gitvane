import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

import rust_test_runner


ROOT = Path(__file__).resolve().parents[2]
TARGET_ROOT = ROOT / 'target'
ARTIFACTS = Path('/tmp/gitvane-soak-artifacts.json')
SNAPSHOT = Path(__file__).with_name('cargo_snapshot.py')
PACKAGE_NAME = re.compile(r'[A-Za-z0-9][A-Za-z0-9_-]*\Z')
POSITIVE_INTEGER = re.compile(r'[1-9][0-9]*\Z')
MAX_SOAK_RUNS = 2_147_483_647
SOAK_FEATURES = {'store': 'multiwriter-soak'}
REPORT_PREFIX = 'soak-report: '
CONTROL_CHARACTER = re.compile(r'[\x00-\x1f\x7f]')
TEST_NAME = re.compile(r'^(.+): test$', re.MULTILINE)
BENCHMARK_NAME = re.compile(r'^(.+): benchmark$', re.MULTILINE)
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
TEST_SUMMARY = re.compile(
    r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; '
    r'(\d+) ignored; (\d+) measured; (\d+) filtered out;', re.MULTILINE,
)
FAILED_TEST = re.compile(r'^test (.+?) \.\.\. FAILED(?: <[^>]+>)?$', re.MULTILINE)
IGNORED_TEST = re.compile(r'^test (.+?) \.\.\. ignored(?:,.*)?$', re.MULTILINE)


def package_directory(package, root=None):
    root = ROOT if root is None else root
    if PACKAGE_NAME.fullmatch(package) is None:
        raise ValueError('SOAK_PACKAGE must be a package name')
    workspace = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']
    members = workspace['members']
    if not members:
        raise ValueError('Cargo workspace has no members')
    matches = []
    for member in members:
        path = root / member
        manifest = tomllib.loads((path / 'Cargo.toml').read_text())
        if manifest['package']['name'] == package:
            matches.append(path)
    if len(matches) != 1:
        raise ValueError(f'SOAK_PACKAGE must name one workspace package: {package}')
    return matches[0]


def validate_args(package, runs, filter_text, root=None):
    directory = package_directory(package, root)
    if POSITIVE_INTEGER.fullmatch(runs) is None:
        raise ValueError('SOAK_RUNS must be a positive integer')
    run_count = int(runs)
    if run_count > MAX_SOAK_RUNS:
        raise ValueError(f'SOAK_RUNS must be at most {MAX_SOAK_RUNS}')
    if filter_text.startswith('-') or CONTROL_CHARACTER.search(filter_text):
        raise ValueError('SOAK_FILTER must be a test name substring')
    return directory, run_count


def build(package):
    package_dir = package_directory(package)
    metadata = json.loads(subprocess.check_output([
        'cargo', 'metadata', '--locked', '--no-deps', '--format-version', '1',
    ], text=True))
    workspace_ids = set(metadata['workspace_members'])
    selected = [item['id'] for item in metadata['packages']
                if item['name'] == package and item['id'] in workspace_ids]
    if len(selected) != 1:
        raise ValueError(f'Cargo metadata must identify one workspace package: {package}')
    command = [sys.executable, str(SNAPSHOT), 'test', '--locked', '-p', package]
    if package in SOAK_FEATURES:
        command.extend(['--features', SOAK_FEATURES[package]])
    command.extend(['--no-run', '--message-format=json'])
    result = subprocess.run(command, text=True, stdout=subprocess.PIPE, check=False)
    artifacts = []
    for line in result.stdout.splitlines():
        try:
            artifact = json.loads(line)
        except json.JSONDecodeError:
            print(line, file=sys.stderr)
            continue
        artifacts.append(artifact)
        if artifact.get('reason') == 'compiler-message':
            diagnostic = artifact.get('message', {}).get('rendered')
            if isinstance(diagnostic, str):
                print(diagnostic, end='', file=sys.stderr)
    if result.returncode:
        raise ValueError(f'Cargo test build failed with exit status {result.returncode}')
    binaries = {}
    for artifact in artifacts:
        if artifact.get('reason') != 'compiler-artifact' or not artifact.get('profile', {}).get('test'):
            continue
        if artifact.get('package_id') != selected[0] or not artifact.get('executable'):
            continue
        executable = Path(artifact['executable'])
        if (executable.parent != TARGET_ROOT / 'debug/deps'
                or not executable.is_file()
                or not executable.resolve().is_relative_to(TARGET_ROOT.resolve())):
            raise ValueError(f'invalid test executable: {executable}')
        if str(executable) in binaries:
            raise ValueError(f'duplicate test executable: {executable}')
        binaries[str(executable)] = {
            'executable': str(executable),
            'target': artifact['target']['name'],
        }
    if not binaries:
        raise ValueError(f'{package}: Cargo compiled no test binaries')
    ARTIFACTS.write_text(json.dumps({
        'package': package,
        'cwd': str(package_dir),
        'binaries': sorted(binaries.values(), key=lambda item: (item['target'], item['executable'])),
    }))
    print(f'soak: built {len(binaries)} test binaries for {package}')


def run_binary(binary, cwd, arguments, as_root=False):
    environment = os.environ.copy()
    if environment.get('GITVANE_DATA_DIR') == '':
        environment.pop('GITVANE_DATA_DIR')
    environment['CARGO_MANIFEST_DIR'] = cwd
    environment['CARGO_TARGET_TMPDIR'] = str(TARGET_ROOT / 'tmp')
    environment['LD_LIBRARY_PATH'] = (
        f'{TARGET_ROOT}/debug/deps:{TARGET_ROOT}/debug:'
        f'{environment.get("LD_LIBRARY_PATH", "")}'
    )
    command = [binary['executable'], *arguments]
    if not as_root:
        home = os.environ['RUST_TEST_HOME']
        command = rust_test_runner.unprivileged_command(command, {
            'HOME': home,
            'XDG_CONFIG_HOME': f'{home}/.config',
            'XDG_DATA_HOME': f'{home}/.local/share',
        })
    return subprocess.run(command, cwd=cwd, env=environment, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, check=False)


def list_tests(binary, cwd):
    result = run_binary(binary, cwd, ['--list'])
    if result.returncode:
        raise ValueError(f'{binary["target"]}: listing failed: {result.stdout}')
    names = TEST_NAME.findall(result.stdout)
    benchmarks = BENCHMARK_NAME.findall(result.stdout)
    summaries = DISCOVERED_SUMMARY.findall(result.stdout)
    if (len(summaries) != 1 or int(summaries[0][0]) != len(names)
            or int(summaries[0][1]) != len(benchmarks)
            or len(names) + len(benchmarks) != len(set(names + benchmarks))):
        raise ValueError(f'{binary["target"]}: test inventory disagrees with its summary')
    return names + benchmarks


def failure_names(output):
    if '\nfailures:\n' in output:
        summary = output.rsplit('\nfailures:\n', 1)[1].split('\ntest result:', 1)[0]
        names = sorted(set(re.findall(r'^    (\S[^\n]*)$', summary, re.MULTILINE)))
        if names:
            return names
    return sorted(set(FAILED_TEST.findall(output)))


def run(package, runs, filter_text, root_only_tests):
    directory, run_count = validate_args(package, runs, filter_text)
    manifest = json.loads(ARTIFACTS.read_text())
    if manifest['package'] != package or manifest['cwd'] != str(directory):
        raise ValueError('soak artifact manifest does not match the selected package')
    root_only_names = {(test['target'], test['name']) for test in root_only_tests
                       if test['package'] == package}
    selected = []
    for binary in manifest['binaries']:
        names = [name for name in list_tests(binary, str(directory)) if filter_text in name]
        if names:
            root_names = [name for name in names if (binary['target'], name) in root_only_names]
            regular_names = [name for name in names if (binary['target'], name) not in root_only_names]
            selected.append((binary, regular_names, root_names))
    if not selected:
        raise ValueError(f'{package}: SOAK_FILTER selected no tests')
    selected_count = sum(len(regular) + len(root) for _, regular, root in selected)
    print(f'soak: selected {selected_count} tests in {len(selected)} binaries; runs={run_count}', flush=True)
    for index in range(1, run_count + 1):
        executed = 0
        for binary, regular_names, root_names in selected:
            batches = []
            if regular_names:
                arguments = [filter_text] if filter_text else []
                arguments.extend(value for name in root_names for value in ('--skip', name))
                batches.append((regular_names, arguments, False))
            batches.extend(([name], [name, '--exact'], True) for name in root_names)
            for names, arguments, as_root in batches:
                try:
                    result = run_binary(binary, str(directory), arguments, as_root)
                except OSError as error:
                    print(f'soak run {index}/{run_count} failed: {binary["target"]} could not start; '
                          f'selected test names: {", ".join(names)}; {error}', file=sys.stderr)
                    return 1
                summaries = TEST_SUMMARY.findall(result.stdout)
                if not summaries:
                    print(f'soak run {index}/{run_count} failed: {binary["target"]} has no test summary; '
                          f'selected test names: {", ".join(names)}\n{result.stdout}', file=sys.stderr)
                    return 1
                passed, failed, ignored, measured, _ = map(int, summaries[-1])
                accounted = passed + failed + ignored + measured
                if accounted != len(names):
                    print(f'soak run {index}/{run_count} failed: {binary["target"]} reported '
                          f'{accounted}/{len(names)} selected tests; '
                          f'selected test names: {", ".join(names)}\n{result.stdout}', file=sys.stderr)
                    return 1
                if result.returncode or failed:
                    failures = failure_names(result.stdout)
                    label = ', '.join(failures) if failures else '<unreported>'
                    print(f'soak run {index}/{run_count} failed: failing test names: {label}; '
                          f'target: {binary["target"]}; exit status: {result.returncode}\n'
                          f'{result.stdout}', file=sys.stderr)
                    return 1
                if ignored:
                    ignored_names = IGNORED_TEST.findall(result.stdout)
                    label = ', '.join(ignored_names) if ignored_names else ', '.join(names)
                    print(f'soak run {index}/{run_count} failed: ignored test names: {label}; '
                          f'target: {binary["target"]}\n{result.stdout}', file=sys.stderr)
                    return 1
                executed += passed + measured
                for line in result.stdout.splitlines():
                    if line.startswith(REPORT_PREFIX):
                        print(line, flush=True)
        if executed != selected_count:
            print(f'soak run {index}/{run_count} failed: executed {executed}/{selected_count} '
                  'selected tests', file=sys.stderr)
            return 1
        print(f'soak run {index}/{run_count} passed: {executed} tests', flush=True)
    return 0


def main(arguments):
    if len(arguments) == 4 and arguments[0] == 'validate':
        package, runs, filter_text = arguments[1:]
        validate_args(package, runs, filter_text)
        return 0
    if len(arguments) == 5 and arguments[0] == 'run':
        package, runs, filter_text, root_only_json = arguments[1:]
        return run(package, runs, filter_text, json.loads(root_only_json))
    if len(arguments) == 2 and arguments[0] == 'build':
        build(arguments[1])
        return 0
    raise ValueError('usage: soak.py validate PACKAGE RUNS FILTER | '
                     'soak.py run PACKAGE RUNS FILTER ROOT_TESTS_JSON | soak.py build PACKAGE')


if __name__ == '__main__':
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        print(f'soak: {error}', file=sys.stderr)
        sys.exit(1)
