import subprocess
import sys
from pathlib import Path

import lane_population


SNAPSHOT = Path(__file__).with_name('cargo_test_targets.py')


def test_command(package, target):
    return [sys.executable, str(SNAPSHOT), 'test', '--locked', '-p', package, '--test', target]


def budget_names(package, target, command):
    pinned = lane_population.SERIAL_BUDGET_TESTS.get(f'{package}/{target}', ())
    if not pinned:
        return ()
    if len(pinned) != len(set(pinned)):
        raise ValueError('duplicate serial budget test names')
    listing = subprocess.run([*command, '--', '--list'], capture_output=True, text=True,
                             check=False)
    if listing.returncode:
        raise ValueError(f'test discovery failed: {listing.stderr}')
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
    failed = subprocess.run(ordinary, check=False).returncode != 0
    for name in pinned:
        failed |= subprocess.run([*command, '--', name, '--exact'], check=False).returncode != 0
    return int(failed)


if __name__ == '__main__':
    if len(sys.argv) < 3:
        raise SystemExit('usage: package_test.py PACKAGE TARGET [ROOT_SKIP ...]')
    try:
        raise SystemExit(run(sys.argv[1], sys.argv[2], sys.argv[3:]))
    except ValueError as error:
        raise SystemExit(f'package tests: {error}') from error
