import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

import lane_population
import lane_targets


BINARY_HEADER = re.compile(r'^\s*Running (.+)$', re.MULTILINE)
BINARY_NAME = re.compile(r'deps/(\w+)-[0-9a-f]+\)')
PASSED_TEST = re.compile(r'^test (\w+)::.* \.\.\. ok$', re.MULTILINE)
PASSED_RESULT = re.compile(r'^test result: ok\. (\d+) passed', re.MULTILINE)
MINIMUM_PASSED_TESTS = 1
SERIAL_THREADS = '--test-threads=1'
SNAPSHOT = Path(__file__).with_name('cargo_test_targets.py')


def test_command(package, targets):
    selectors = [argument for target in targets
                 for argument in (['--lib'] if target == lane_targets.LIB_TARGET
                                  else ['--test', target])]
    return [sys.executable, str(SNAPSHOT), 'test', '--locked', '-p', package, *selectors]


def budget_names(package, target, command):
    pinned = lane_population.SERIAL_BUDGET_TESTS.get(f'{package}/{target}', ())
    if not pinned:
        return ()
    if len(pinned) != len(set(pinned)):
        raise ValueError('duplicate serial budget test names')
    listing = subprocess.run([*command, '--', '--list'], capture_output=True, text=True,
                             check=False)
    if listing.returncode:
        raise ValueError(
            f'test discovery failed: {listing.stderr}{listing.stdout}')
    names = lane_population.DISCOVERED_TEST.findall(listing.stdout)
    summaries = lane_population.DISCOVERED_SUMMARY.findall(listing.stdout)
    if (len(summaries) != 1 or not names or len(names) != len(set(names))
            or sum(map(int, summaries[0])) != len(names)):
        raise ValueError('test discovery inventory is invalid')
    missing = set(pinned) - set(names)
    if missing:
        raise ValueError(f'serial budget tests are missing: {sorted(missing)}')
    return pinned


def run(package, targets, root_skips=()):
    pinned = {target: budget_names(package, target, test_command(package, [target]))
              for target in targets}
    if any(set(names) & set(root_skips) for names in pinned.values()):
        raise ValueError('serial budget tests overlap root-only tests')
    skips = [argument for name in root_skips for argument in ('--skip', name)]
    ordinary = [target for target in targets if not pinned[target]]
    failed = False
    if ordinary:
        failed |= not run_group(package, ordinary, [*test_command(package, ordinary),
                                                     *(['--', *skips] if skips else [])])
    for target in targets:
        if pinned[target]:
            failed |= not run_pinned(package, target, pinned[target], skips)
    return int(failed)


def run_pinned(package, target, pinned, skips):
    command = test_command(package, [target])
    ordinary = [*command, '--', *skips, *(argument for name in pinned
                                           for argument in ('--skip', name))]
    serial = [*command, '--', SERIAL_THREADS, '--exact', *pinned]
    return run_group(package, [target], ordinary, serial)


def run_group(package, targets, command, serial=None):
    sections = Counter()
    modules = Counter()
    failed = False
    for invocation in filter(None, (command, serial)):
        completed = subprocess.run(invocation, check=False, stdout=subprocess.PIPE,
                                   stderr=subprocess.STDOUT, text=True)
        sys.stdout.write(completed.stdout)
        failed |= completed.returncode != 0
        passed_counts(completed.stdout, sections, modules)
    if failed:
        return False
    for target in targets:
        count = sections[target] if target in sections else modules[target]
        if count < MINIMUM_PASSED_TESTS:
            print(f'package tests: {package}/{target} ran {count} tests', file=sys.stderr)
            return False
    return True


def passed_counts(output, sections, modules):
    headers = BINARY_HEADER.findall(output)
    for header, section in zip(headers, BINARY_HEADER.split(output)[2::2]):
        results = PASSED_RESULT.findall(section)
        name = BINARY_NAME.search(header)
        key = lane_targets.LIB_TARGET if 'unittests' in header else name and name.group(1)
        if results and key:
            sections[key] += sum(map(int, results))
        modules.update(PASSED_TEST.findall(section))


if __name__ == '__main__':
    if len(sys.argv) < 3:
        raise SystemExit('usage: package_test.py PACKAGE TARGET [TARGET ...] [-- ROOT_SKIP ...]')
    arguments = sys.argv[2:]
    split = arguments.index('--') if '--' in arguments else len(arguments)
    try:
        raise SystemExit(run(sys.argv[1], arguments[:split], arguments[split + 1:]))
    except ValueError as error:
        raise SystemExit(f'package tests: {error}') from error
