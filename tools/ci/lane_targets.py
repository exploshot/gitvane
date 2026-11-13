import json
import subprocess
import sys

import cargo_test_targets


LIB_TARGET = 'lib'
LIB_KINDS = {'lib', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro'}
TEST_KIND = 'test'
METADATA = ['cargo', 'metadata', '--no-deps', '--format-version', '1', '--offline']


def workspace_targets():
    completed = subprocess.run(METADATA, capture_output=True, text=True, check=False)
    if completed.returncode:
        raise ValueError(f'cargo metadata failed: {completed.stderr}{completed.stdout}')
    return {entry['name']: entry['targets'] for entry in json.loads(completed.stdout)['packages']}


def valid_targets(package, workspace):
    if package not in workspace:
        raise ValueError(f'LANE_PACKAGE {package} is not a workspace package; packages: '
                         f'{", ".join(sorted(workspace))}')
    targets = workspace[package]
    valid = {target['name'] for target in targets if TEST_KIND in target['kind']}
    if any(LIB_KINDS & set(target['kind']) for target in targets):
        valid.add(LIB_TARGET)
    if package in cargo_test_targets.PACKAGES:
        valid.update(cargo_test_targets.consolidated_modules(package))
    if not valid:
        raise ValueError(f'LANE_PACKAGE {package} has no test targets')
    return valid


def check(package, tests, workspace):
    valid = valid_targets(package, workspace)
    for test in tests:
        if test not in valid:
            raise ValueError(f'LANE_TESTS entry {test} is not a test target of {package}; '
                             f'valid targets: {", ".join(sorted(valid))}')


if __name__ == '__main__':
    if len(sys.argv) < 3:
        raise SystemExit('usage: lane_targets.py PACKAGE TARGET [TARGET ...]')
    try:
        check(sys.argv[1], sys.argv[2:], workspace_targets())
    except (OSError, ValueError, KeyError) as error:
        raise SystemExit(f'lane targets: {error}') from error
