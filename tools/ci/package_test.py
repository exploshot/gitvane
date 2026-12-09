import re
import subprocess
import sys
from pathlib import Path

import lane_population
import lane_targets


PASSED_RESULT = re.compile(r'^test result: ok\. (\d+) passed', re.MULTILINE)
MINIMUM_PASSED_TESTS = 1
SERIAL_THREADS = '--test-threads=1'
SNAPSHOT = Path(__file__).with_name('cargo_test_targets.py')
LIB_TARGET = lane_targets.LIB_TARGET


def test_command(package, target):
    selector = ['--lib'] if target == LIB_TARGET else ['--test', target]
    return [sys.executable, str(SNAPSHOT), 'test', '--locked', '-p', package, *selector]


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


def run(package, target, root_skips=()):
    command = test_command(package, target)
    pinned = budget_names(package, target, command)
    if set(pinned) & set(root_skips):
        raise ValueError('serial budget tests overlap root-only tests')
    skips = [argument for name in (*pinned, *root_skips)
             for argument in ('--skip', name)]
    ordinary = [*command, '--', *skips] if skips else command
    failed = False
    passed = 0
    serial = [*command, '--', SERIAL_THREADS, '--exact', *pinned] if pinned else None
    for invocation in filter(None, (ordinary, serial)):
        completed = subprocess.run(invocation, check=False, stdout=subprocess.PIPE, text=True)
        sys.stdout.write(completed.stdout)
        failed |= completed.returncode != 0
        passed += passed_count(completed.stdout)
    if not failed and passed < MINIMUM_PASSED_TESTS:
        print(f'package tests: {package}/{target} ran {passed} tests', file=sys.stderr)
        return 1
    return int(failed)


def passed_count(output):
    return sum(int(count) for count in PASSED_RESULT.findall(output))


if __name__ == '__main__':
    if len(sys.argv) < 3:
        raise SystemExit('usage: package_test.py PACKAGE TARGET [ROOT_SKIP ...]')
    try:
        raise SystemExit(run(sys.argv[1], sys.argv[2], sys.argv[3:]))
    except ValueError as error:
        raise SystemExit(f'package tests: {error}') from error
