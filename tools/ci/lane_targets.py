import json
import subprocess
import sys
from pathlib import Path

import cargo_test_targets


LIB_TARGET = 'lib'
LIB_KINDS = {'lib', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro'}
TEST_KIND = 'test'
PACKAGE_SEPARATOR = ':'
TARGET_SEPARATOR = ','
METADATA = ['cargo', 'metadata', '--no-deps', '--format-version', '1', '--offline']


def workspace_targets():
    completed = subprocess.run(METADATA, capture_output=True, text=True, check=False)
    if completed.returncode:
        raise ValueError(f'cargo metadata failed: {completed.stderr}{completed.stdout}')
    return {entry['name']: entry['targets'] for entry in json.loads(completed.stdout)['packages']}


def untested_lib_source(package, workspace):
    return next((Path(target['src_path']) for target in workspace[package]
                 if LIB_KINDS & set(target['kind']) and not target['test']), None)


def valid_targets(package, workspace):
    if package not in workspace:
        raise ValueError(f'lane package {package} is not a workspace package; packages: '
                         f'{", ".join(sorted(workspace))}')
    targets = workspace[package]
    valid = {target['name'] for target in targets if TEST_KIND in target['kind']}
    if any(LIB_KINDS & set(target['kind']) for target in targets):
        valid.add(LIB_TARGET)
    if package in cargo_test_targets.PACKAGES:
        valid.update(cargo_test_targets.consolidated_modules(package))
    if not valid:
        raise ValueError(f'lane package {package} has no test targets')
    return valid


def check(package, tests, workspace):
    valid = valid_targets(package, workspace)
    for test in tests:
        if test not in valid:
            raise ValueError(f'lane target {test} is not a test target of {package}; '
                             f'valid targets: {", ".join(sorted(valid))}')


if __name__ == '__main__':
    if len(sys.argv) < 2:
        raise SystemExit('usage: lane_targets.py PACKAGE:TARGET[,TARGET ...] [PACKAGE:TARGET ...]')
    try:
        workspace = workspace_targets()
        for entry in sys.argv[1:]:
            package, _, tests = entry.partition(PACKAGE_SEPARATOR)
            check(package, tests.split(TARGET_SEPARATOR), workspace)
    except (OSError, ValueError, KeyError) as error:
        raise SystemExit(f'lane targets: {error}') from error
