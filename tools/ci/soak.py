import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib


ROOT = Path(__file__).resolve().parents[2]
TARGET_ROOT = ROOT / 'target'
ARTIFACTS = Path('/tmp/gitvane-soak-artifacts.json')
SNAPSHOT = Path(__file__).with_name('cargo_snapshot.py')
PACKAGE_NAME = re.compile(r'[A-Za-z0-9][A-Za-z0-9_-]*\Z')
POSITIVE_INTEGER = re.compile(r'[1-9][0-9]*\Z')
MAX_SOAK_RUNS = 2_147_483_647
CONTROL_CHARACTER = re.compile(r'[\x00-\x1f\x7f]')
TEST_NAME = re.compile(r'^(.+): test$', re.MULTILINE)
BENCHMARK_NAME = re.compile(r'^(.+): benchmark$', re.MULTILINE)
DISCOVERED_SUMMARY = re.compile(r'^(\d+) tests?, (\d+) benchmarks?$', re.MULTILINE)
TEST_SUMMARY = re.compile(
    r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; '
    r'(\d+) ignored; (\d+) measured; (\d+) filtered out;', re.MULTILINE,
)
FAILED_TEST = re.compile(r'^test (.+?) \.\.\. FAILED(?: <[^>]+>)?$', re.MULTILINE)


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
    command = [sys.executable, str(SNAPSHOT), 'test', '--locked', '-p', package,
               '--no-run', '--message-format=json']
    result = subprocess.run(command, text=True, stdout=subprocess.PIPE, check=False)
    if result.returncode:
        raise ValueError(f'Cargo test build failed with exit status {result.returncode}')
    binaries = {}
    for line in result.stdout.splitlines():
        artifact = json.loads(line)
        if artifact.get('reason') == 'compiler-message':
            diagnostic = artifact.get('message', {}).get('rendered')
            if isinstance(diagnostic, str):
                print(diagnostic, end='', file=sys.stderr)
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


def run_binary(binary, cwd, arguments):
    user = os.environ['RUST_TEST_USER']
    home = os.environ['RUST_TEST_HOME']
    environment = os.environ.copy()
    if environment.get('GITVANE_DATA_DIR') == '':
        environment.pop('GITVANE_DATA_DIR')
    environment['CARGO_MANIFEST_DIR'] = cwd
    environment['CARGO_TARGET_TMPDIR'] = str(TARGET_ROOT / 'tmp')
    environment['LD_LIBRARY_PATH'] = (
        f'{TARGET_ROOT}/debug/deps:{TARGET_ROOT}/debug:'
        f'{environment.get("LD_LIBRARY_PATH", "")}'
    )
    command = ['runuser', '-u', user, '--', 'env',
               f'HOME={home}', f'XDG_CONFIG_HOME={home}/.config',
               f'XDG_DATA_HOME={home}/.local/share',
               binary['executable'], *arguments]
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


def run(package, runs, filter_text):
    directory, run_count = validate_args(package, runs, filter_text)
    manifest = json.loads(ARTIFACTS.read_text())
    if manifest['package'] != package or manifest['cwd'] != str(directory):
        raise ValueError('soak artifact manifest does not match the selected package')
    selected = []
    for binary in manifest['binaries']:
        names = [name for name in list_tests(binary, str(directory)) if filter_text in name]
        if names:
            selected.append((binary, names))
    if not selected:
        raise ValueError(f'{package}: SOAK_FILTER selected no tests')
    selected_count = sum(len(names) for _, names in selected)
    print(f'soak: selected {selected_count} tests in {len(selected)} binaries; runs={run_count}', flush=True)
    for index in range(1, run_count + 1):
        executed = 0
        for binary, names in selected:
            try:
                result = run_binary(binary, str(directory), [filter_text] if filter_text else [])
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
            if passed + failed + ignored + measured != len(names):
                print(f'soak run {index}/{run_count} failed: {binary["target"]} reported '
                      f'{passed + failed + ignored + measured}/{len(names)} selected tests; '
                      f'selected test names: {", ".join(names)}\n{result.stdout}', file=sys.stderr)
                return 1
            executed += passed + failed + measured
            if result.returncode or failed:
                failures = failure_names(result.stdout)
                label = ', '.join(failures) if failures else '<unreported>'
                print(f'soak run {index}/{run_count} failed: failing test names: {label}; '
                      f'target: {binary["target"]}; exit status: {result.returncode}\n'
                      f'{result.stdout}', file=sys.stderr)
                return 1
        if executed == 0:
            print(f'soak run {index}/{run_count} failed: no selected tests executed', file=sys.stderr)
            return 1
        print(f'soak run {index}/{run_count} passed: {executed} tests', flush=True)
    return 0


def main(arguments):
    if len(arguments) == 4 and arguments[0] in ('validate', 'run'):
        package, runs, filter_text = arguments[1:]
        validate_args(package, runs, filter_text)
        if arguments[0] == 'validate':
            return 0
        return run(package, runs, filter_text)
    if len(arguments) == 2 and arguments[0] == 'build':
        build(arguments[1])
        return 0
    raise ValueError('usage: soak.py validate|run PACKAGE RUNS FILTER or soak.py build PACKAGE')


if __name__ == '__main__':
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        print(f'soak: {error}', file=sys.stderr)
        sys.exit(1)
