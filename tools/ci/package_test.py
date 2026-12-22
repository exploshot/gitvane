import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

import cargo_snapshot
import cargo_test_targets
import lane_population
import lane_targets


BINARY_HEADER = re.compile(r'^\s*Running (.+)$', re.MULTILINE)
BINARY_NAME = re.compile(r'deps/(\w+)-[0-9a-f]+\)')
PASSED_TEST = re.compile(r'^test (\w+)::.* \.\.\. ok$', re.MULTILINE)
PASSED_NAME = re.compile(r'^test (\S+) \.\.\. ok$', re.MULTILINE)
PASSED_RESULT = re.compile(r'^test result: ok\. (\d+) passed', re.MULTILINE)
MINIMUM_PASSED_TESTS = 1
SERIAL_THREADS = '--test-threads=1'
NO_RUN = '--no-run'
BUILD_MODE = '--build'
SERIAL_TARGETS = frozenset({('providers-remote', 'ssh_bootstrap')})
LIB_HEADER_PREFIX = 'unittests '
FINISHED_MESSAGE = 'package tests: {label} finished in {seconds:.0f}s (exit {code})'
MISSING_MESSAGE = 'package tests: {package} serial budget tests did not pass: {missing}'
UNBUILT_PIN_MESSAGE = 'serial budget tests pinned to {key}, which has no test binary'
UNLISTED_PIN_MESSAGE = 'serial budget tests absent or ambiguous in {key}: {names}'
LIST_FAILED_MESSAGE = '{key} --list failed: {error}'
OVERLAP_MESSAGE = 'serial budget tests overlap root-only tests'
SERIAL_MESSAGE = 'package tests: {package} runs {count} serial budget tests'
LISTED_TEST = re.compile(r'^(.+): test$', re.MULTILINE)
LIST = '--list'
EXACT = '--exact'
SKIP = '--skip'
RAN_MESSAGE = 'package tests: {package}/{target} ran {count} tests'
INNER_CFG = '#![cfg('
CARGO_SNAPSHOT = Path(__file__).with_name('cargo_snapshot.py')
ALL_TESTS = '--tests'
# NGG-4238
MESSAGE_FORMAT = '--message-format=json-render-diagnostics'
TARGET_DIRECTORY_VARIABLE = 'CARGO_TARGET_DIR'
DEFAULT_TARGET_DIRECTORY = 'target'
BINARIES_FILE = '.gitvane-test-binaries.json'
MANIFEST_DIRECTORY_VARIABLE = 'CARGO_MANIFEST_DIR'
PACKAGE_NAME_VARIABLE = 'CARGO_PKG_NAME'
ARTIFACT_REASON = 'compiler-artifact'
RUSTC_VERSION_COMMAND = ['rustc', '-vV']
HOST_PREFIX = 'host: '
RUNNER_VARIABLE = 'CARGO_TARGET_{triple}_RUNNER'
MODULE_FILTER = '{module}::'
BINARY_HEADER_LINE = '     Running {prefix}{source} ({executable})\n'
NO_DUPLICATE_MESSAGE = 'two test binaries recorded for {key}'
NO_PACKAGES_MESSAGE = 'no packages to build'
RUSTC_FAILED_MESSAGE = 'rustc -vV failed: {error}'
NO_HOST_MESSAGE = 'rustc -vV printed no host line'
TRIPLE_TRANSLATION = str.maketrans('-.', '__')
NO_BINARY_MESSAGE = 'no recorded test binary for {key}'
COPY_ROOT_VARIABLE = 'NGG_PACKAGE_TEST_COPY_ROOT'
NO_COPY_ROOT_MESSAGE = f'{COPY_ROOT_VARIABLE} is not set'
OUTSIDE_TARGET_MESSAGE = '{path} is outside {target}'
HELPER_DIRECTORY = 'debug'
KEY_SEPARATOR = '/'
MODULE_SEPARATOR = '::'
LIB_NAME_TRANSLATION = str.maketrans('-', '_')
RUST_SOURCES = '*.rs'
UNIT_TEST_CODE = re.compile(r'\bcfg(?:_attr|!)?\s*\((?:[^"\];]|"[^"]*")*?\btest\b'
                            r'|#\[(?:\w+::)*test\b')
HIDDEN_UNIT_TESTS_MESSAGE = '{package} sets test = false on its lib, but {paths} hold test code'
UNTESTED_LIB_MESSAGE = 'package tests: {package}/lib has no unit tests'


def binaries_path():
    return target_directory() / BINARIES_FILE


def target_directory():
    return Path(os.environ.get(TARGET_DIRECTORY_VARIABLE, DEFAULT_TARGET_DIRECTORY))


def copy_for_runs(binaries):
    root = os.environ.get(COPY_ROOT_VARIABLE)
    if not root:
        raise ValueError(NO_COPY_ROOT_MESSAGE)
    target = target_directory().resolve()
    helpers = target / HELPER_DIRECTORY
    sources = {Path(record['executable']) for record in binaries.values()}
    sources |= {path for path in helpers.iterdir() if path.is_file()}
    sources.add(binaries_path())
    for source in sorted(path.resolve() for path in sources):
        try:
            relative = source.relative_to(target)
        except ValueError as error:
            raise ValueError(OUTSIDE_TARGET_MESSAGE.format(path=source, target=target)) from error
        destination = Path(root) / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, destination)


def recorded_binaries():
    path = binaries_path()
    if not path.is_file():
        raise ValueError(f'{path} is missing, build the packages first')
    return json.loads(path.read_text())


def host_runner():
    try:
        report = subprocess.run(RUSTC_VERSION_COMMAND, capture_output=True, text=True, check=True)
    except (OSError, subprocess.CalledProcessError) as error:
        raise ValueError(RUSTC_FAILED_MESSAGE.format(error=error)) from error
    host = next((line[len(HOST_PREFIX):] for line in report.stdout.splitlines()
                 if line.startswith(HOST_PREFIX)), None)
    if host is None:
        raise ValueError(NO_HOST_MESSAGE)
    triple = host.upper().translate(TRIPLE_TRANSLATION)
    return shlex.split(os.environ.get(RUNNER_VARIABLE.format(triple=triple), ''))


def package_flags(packages):
    return [argument for package in packages for argument in ('-p', package)]


def required_features(packages):
    return sorted({f'{package}/{feature}' for package in packages
                   if package in cargo_test_targets.PACKAGES
                   for features in cargo_test_targets.declared_test_targets(package).values()
                   for feature in features})


def package_name(package_id):
    location, separator, fragment = package_id.partition('#')
    if not separator:
        return package_id.split(' ', 1)[0]
    name, versioned, _ = fragment.partition('@')
    return name if versioned else location.rstrip('/').rsplit('/', 1)[-1]


def record_binary(binaries, line):
    try:
        message = json.loads(line)
    except ValueError:
        message = None
    if not isinstance(message, dict):
        sys.stdout.write(line)
        return
    artifact = message.get('target', {})
    if message.get('reason') != ARTIFACT_REASON or not message['profile']['test'] \
            or not message.get('executable'):
        return
    kinds = set(artifact['kind'])
    if lane_targets.TEST_KIND in kinds:
        name = artifact['name']
    elif kinds & lane_targets.LIB_KINDS:
        name = lane_targets.LIB_TARGET
    else:
        return
    key = f'{package_name(message["package_id"])}/{name}'
    if key in binaries:
        raise ValueError(NO_DUPLICATE_MESSAGE.format(key=key))
    binaries[key] = {'executable': message['executable'], 'source': artifact['src_path'],
                     'directory': str(Path(message['manifest_path']).parent)}


def target_source(package, target):
    for entry in lane_targets.workspace_targets()[package]:
        if entry['name'] == target and lane_targets.TEST_KIND in entry['kind']:
            return Path(entry['src_path'])
    raise ValueError(f'{package} has no test target {target}')


def without_untested_lib(package, targets):
    if lane_targets.LIB_TARGET not in targets:
        return targets
    source = lane_targets.untested_lib_source(package, lane_targets.workspace_targets())
    if source is None:
        return targets
    hidden = [str(path) for path in sorted(source.parent.rglob(RUST_SOURCES))
              if UNIT_TEST_CODE.search(path.read_text())]
    if hidden:
        raise ValueError(HIDDEN_UNIT_TESTS_MESSAGE.format(package=package, paths=hidden))
    print(UNTESTED_LIB_MESSAGE.format(package=package), flush=True)
    return [target for target in targets if target != lane_targets.LIB_TARGET]


def gated_by_inner_cfg(package, target):
    return target_source(package, target).read_text().lstrip().startswith(INNER_CFG)


def build(packages):
    packages = list(dict.fromkeys(packages))
    if not packages:
        raise ValueError(NO_PACKAGES_MESSAGE)
    features = required_features(packages)
    command = [sys.executable, str(CARGO_SNAPSHOT), 'test', '--locked', *package_flags(packages),
               *(['--features', ','.join(features)] if features else []), NO_RUN, ALL_TESTS,
               MESSAGE_FORMAT]
    binaries = {}
    child = subprocess.Popen(command, stdout=subprocess.PIPE, text=True)
    for line in child.stdout:
        record_binary(binaries, line)
    if child.wait():
        return child.returncode
    path = binaries_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(binaries))
    # Cargo builds the binaries of a package with its integration tests, NGG-4143
    if cargo_snapshot.STRUCTURAL_HELPER_PACKAGE not in packages:
        helper = subprocess.call([sys.executable, str(CARGO_SNAPSHOT), 'build', '--locked',
                                  '-p', cargo_snapshot.STRUCTURAL_HELPER_PACKAGE,
                                  '--bin', cargo_snapshot.STRUCTURAL_HELPER_BINARY])
        if helper:
            return helper
    copy_for_runs(binaries)
    return 0


def binary_filters(binaries, package, targets):
    invocations = {}
    for target in targets:
        key = f'{package}/{target}'
        if key in binaries:
            invocations.setdefault(key, [])
            continue
        consolidated = f'{package}/{cargo_test_targets.PACKAGES[package][2]}' \
            if package in cargo_test_targets.PACKAGES else None
        if consolidated not in binaries:
            raise ValueError(NO_BINARY_MESSAGE.format(key=key))
        cargo_test_targets.module_exists(package, target)
        invocations.setdefault(consolidated, []).append(MODULE_FILTER.format(module=target))
    return invocations


def test_environment(record, package):
    return {**os.environ, MANIFEST_DIRECTORY_VARIABLE: record['directory'],
            PACKAGE_NAME_VARIABLE: package}


def listed_names(key, record, package, runner):
    try:
        listing = subprocess.run([*runner, record['executable'], LIST], capture_output=True,
                                 text=True, check=True, cwd=record['directory'],
                                 env=test_environment(record, package))
    except (OSError, subprocess.CalledProcessError) as error:
        raise ValueError(LIST_FAILED_MESSAGE.format(key=key, error=error)) from error
    return LISTED_TEST.findall(listing.stdout)


def resolved_pin_key(key, package, binaries):
    lib_key = f'{package}{KEY_SEPARATOR}{package.translate(LIB_NAME_TRANSLATION)}'
    if key == lib_key and key not in binaries:
        return f'{package}{KEY_SEPARATOR}{lane_targets.LIB_TARGET}'
    return key


def serial_budget(binaries, package, invocations, runner):
    pins = {resolved_pin_key(key, package, binaries): names
            for key, names in lane_population.SERIAL_BUDGET_TESTS.items()
            if key.split(KEY_SEPARATOR, 1)[0] == package}
    for key, names in pins.items():
        if key not in binaries:
            raise ValueError(UNBUILT_PIN_MESSAGE.format(key=key))
        listed = listed_names(key, binaries[key], package, runner)
        offenders = [name for name in names if name not in listed
                     or sum(name in test for test in listed) != 1]
        if offenders or len(names) != len(set(names)):
            raise ValueError(UNLISTED_PIN_MESSAGE.format(key=key, names=offenders))
    return {key: [name for name in pins.get(key, ())
                  if not filters or name.startswith(tuple(filters))]
            for key, filters in invocations.items()}


def skip_arguments(names):
    return [argument for name in names for argument in (SKIP, name)]


def run(package, targets, root_skips=()):
    binaries = recorded_binaries()
    targets = without_untested_lib(package, targets)
    runner = host_runner()
    budget = serial_budget(binaries, package, binary_filters(binaries, package, targets), runner)
    pinned = [name for names in budget.values() for name in names]
    if {name.rsplit(MODULE_SEPARATOR, 1)[-1] for name in pinned} & set(root_skips):
        raise ValueError(OVERLAP_MESSAGE)
    covered = {target for target in targets for key, names in budget.items() if names
               and (key == f'{package}/{target}'
                    or any(name.startswith(MODULE_FILTER.format(module=target)) for name in names))}
    serial = [target for target in targets if (package, target) in SERIAL_TARGETS]
    parallel = [target for target in targets if target not in serial]
    failed = False
    for group, threads in ((parallel, []), (serial, [SERIAL_THREADS])):
        if group:
            invocations = {key: [*filters, *threads, *skip_arguments([*root_skips, *budget[key]])]
                           for key, filters in binary_filters(binaries, package, group).items()}
            failed |= not run_group(package, group, invocations, binaries, runner, covered=covered)
    print(SERIAL_MESSAGE.format(package=package, count=len(pinned)), flush=True)
    bounded = {key: [*names, SERIAL_THREADS, EXACT] for key, names in budget.items() if names}
    if bounded:
        failed |= not run_group(package, [], bounded, binaries, runner, expected=pinned)
    return int(failed)


def stream(invocation, label, record, package):
    started = time.monotonic()
    child = subprocess.Popen(invocation, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True, cwd=record['directory'],
                             env=test_environment(record, package))
    lines = []
    for line in child.stdout:
        sys.stdout.write(line)
        sys.stdout.flush()
        lines.append(line)
    child.wait()
    print(FINISHED_MESSAGE.format(label=label, seconds=time.monotonic() - started,
                                  code=child.returncode), flush=True)
    return child.returncode, ''.join(lines)


def run_group(package, targets, invocations, binaries, runner, expected=(), covered=frozenset()):
    sections = Counter()
    modules = Counter()
    output = ''
    for key, arguments in invocations.items():
        record = binaries[key]
        prefix = LIB_HEADER_PREFIX if key == f'{package}/{lane_targets.LIB_TARGET}' else ''
        header = BINARY_HEADER_LINE.format(prefix=prefix, source=record['source'],
                                           executable=record['executable'])
        sys.stdout.write(header)
        code, text = stream([*runner, record['executable'], *arguments], key, record, package)
        output += header + text
        if code:
            passed_counts(output, sections, modules)
            return False
    passed_counts(output, sections, modules)
    passed = set(PASSED_NAME.findall(output))
    missing = sorted(set(expected) - passed)
    if missing:
        print(MISSING_MESSAGE.format(package=package, missing=missing), file=sys.stderr)
        return False
    for target in targets:
        is_module = f'{package}/{target}' not in binaries
        count = modules[target] if is_module else sections[target]
        if target == lane_targets.LIB_TARGET and target in sections:
            continue
        if count < MINIMUM_PASSED_TESTS and target not in covered \
                and not gated_by_inner_cfg(package, target):
            print(RAN_MESSAGE.format(package=package, target=target, count=count),
                  file=sys.stderr)
            return False
    return True


def passed_counts(output, sections, modules):
    headers = BINARY_HEADER.findall(output)
    for header, section in zip(headers, BINARY_HEADER.split(output)[2::2]):
        results = PASSED_RESULT.findall(section)
        name = BINARY_NAME.search(header)
        is_lib = header.startswith(LIB_HEADER_PREFIX)
        key = lane_targets.LIB_TARGET if is_lib else name and name.group(1)
        if results and key:
            sections[key] += sum(map(int, results))
        modules.update(PASSED_TEST.findall(section))


if __name__ == '__main__':
    if len(sys.argv) < 3:
        raise SystemExit('usage: package_test.py --build PACKAGE [PACKAGE ...] | PACKAGE TARGET [TARGET ...] [-- ROOT_SKIP ...]')
    arguments = sys.argv[2:]
    split = arguments.index('--') if '--' in arguments else len(arguments)
    try:
        if sys.argv[1] == BUILD_MODE:
            raise SystemExit(build(arguments))
        raise SystemExit(run(sys.argv[1], arguments[:split], arguments[split + 1:]))
    except ValueError as error:
        raise SystemExit(f'package tests: {error}') from error
