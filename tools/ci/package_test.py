import os
import re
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
RAN_MESSAGE = 'package tests: {package}/{target} ran {count} tests'
INNER_CFG = '#![cfg('
SNAPSHOT = Path(__file__).with_name('cargo_test_targets.py')
CARGO_SNAPSHOT = Path(__file__).with_name('cargo_snapshot.py')
ALL_TESTS = '--tests'
# NGG-4238
PACKAGE_SET_VARIABLE = 'NGG_PACKAGE_TEST_SET'
PACKAGE_SET_SEPARATOR = ','


def package_flags(packages):
    return [argument for package in packages for argument in ('-p', package)]


def selected_packages(package):
    configured = os.environ.get(PACKAGE_SET_VARIABLE, '')
    others = [name for name in configured.split(PACKAGE_SET_SEPARATOR)
              if name and name != package]
    return [package, *others]


def test_command(package, targets, flags=()):
    selectors = [argument for target in targets
                 for argument in (['--lib'] if target == lane_targets.LIB_TARGET
                                  else ['--test', target])]
    return [sys.executable, str(SNAPSHOT), 'test', '--locked',
            *package_flags(selected_packages(package)), *flags, *selectors]


def pinned_names(package, target):
    pinned = lane_population.SERIAL_BUDGET_TESTS.get(f'{package}/{target}', ())
    if len(pinned) != len(set(pinned)):
        raise ValueError('duplicate serial budget test names')
    return pinned


def declared_targets(package):
    if package not in cargo_test_targets.PACKAGES:
        return None
    return cargo_test_targets.declared_test_targets(package)


def target_source(package, target):
    for entry in lane_targets.workspace_targets()[package]:
        if entry['name'] == target and lane_targets.TEST_KIND in entry['kind']:
            return Path(entry['src_path'])
    raise ValueError(f'{package} has no test target {target}')


def gated_by_inner_cfg(package, target):
    return target_source(package, target).read_text().lstrip().startswith(INNER_CFG)


def build(packages):
    compiled = [[sys.executable, str(CARGO_SNAPSHOT), 'test', '--locked',
                 *package_flags(packages), NO_RUN, ALL_TESTS]]
    compiled.append([sys.executable, str(CARGO_SNAPSHOT), 'build', '--locked',
                     '-p', cargo_snapshot.STRUCTURAL_HELPER_PACKAGE,
                     '--bin', cargo_snapshot.STRUCTURAL_HELPER_BINARY])
    for command in compiled:
        status = subprocess.call(command)
        if status:
            return status
    return 0


def run(package, targets, root_skips=()):
    pinned = {target: pinned_names(package, target) for target in targets}
    budget = [name for names in pinned.values() for name in names]
    if set(budget) & set(root_skips):
        raise ValueError('serial budget tests overlap root-only tests')
    declared = declared_targets(package)
    bounded = [target for target in targets if pinned[target]]
    serial = [target for target in targets
              if not pinned[target] and (package, target) in SERIAL_TARGETS]
    parallel = [target for target in targets if target not in serial and target not in bounded]
    failed = False
    groups = [(parallel, [], root_skips, False), (serial, [SERIAL_THREADS], root_skips, False),
              *(([target], [], [*root_skips, *pinned[target]], True) for target in bounded)]
    for group, threads, names, covered in groups:
        arguments = [*threads, *(argument for name in names for argument in ('--skip', name))]
        if group:
            failed |= not run_group(package, group, [*test_command(package, group),
                                                      *(['--', *arguments] if arguments else [])],
                                    declared=declared, covered=covered)
    if bounded:
        exact = [*test_command(package, bounded), '--', SERIAL_THREADS, '--exact', *budget]
        failed |= not run_group(package, bounded, exact, declared=declared, expected=budget)
    return int(failed)


def stream(invocation, label):
    started = time.monotonic()
    child = subprocess.Popen(invocation, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True)
    lines = []
    for line in child.stdout:
        sys.stdout.write(line)
        sys.stdout.flush()
        lines.append(line)
    child.wait()
    print(FINISHED_MESSAGE.format(label=label, seconds=time.monotonic() - started,
                                  code=child.returncode), flush=True)
    return child.returncode, ''.join(lines)


def run_group(package, targets, command, declared=None, expected=(), covered=False):
    sections = Counter()
    modules = Counter()
    label = f'{package}/{",".join(targets)}'
    code, output = stream(command, label)
    passed_counts(output, sections, modules)
    if code:
        return False
    passed = set(PASSED_NAME.findall(output))
    missing = sorted(set(expected) - passed)
    if missing:
        print(MISSING_MESSAGE.format(package=package, missing=missing), file=sys.stderr)
        return False
    for target in targets:
        is_module = declared is not None and target != lane_targets.LIB_TARGET \
            and target not in declared
        count = modules[target] if is_module else sections[target]
        if target == lane_targets.LIB_TARGET and target in sections:
            continue
        if count < MINIMUM_PASSED_TESTS and not covered \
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
    if sys.argv[1] == BUILD_MODE:
        raise SystemExit(build(sys.argv[2:]))
    arguments = sys.argv[2:]
    split = arguments.index('--') if '--' in arguments else len(arguments)
    try:
        raise SystemExit(run(sys.argv[1], arguments[:split], arguments[split + 1:]))
    except ValueError as error:
        raise SystemExit(f'package tests: {error}') from error
