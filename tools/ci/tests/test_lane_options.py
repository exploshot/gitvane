import argparse
import importlib.util
from pathlib import Path
import re
import subprocess
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
GATE_PATH = ROOT / 'tools/ci/gate.py'
INDEX_PATH = ROOT / 'ci/src/index.ts'
FAST_STAMP = '.gate.fast.sha'
BASE = ['dagger', 'call', '--progress', 'plain', '-m', 'ci']
FAST_VERIFY = ['verify', '--source=.', '--tests=false', '--run-id=fixture']
LANE_ARGUMENTS = ['--lane-package=store', '--lane-tests=cache_roles']
REFUSALS = (
    'lane gate runs with --tests=false',
    'lane gate needs LANE_TESTS',
    'LANE_PACKAGE must be a package name',
    'LANE_TESTS entry is not a test target',
    'LANE_TESTS entry needs the root-only runner',
)

sys.path.insert(0, str(ROOT / 'tools/ci'))
import package_test

spec = importlib.util.spec_from_file_location('gate_lane_options', GATE_PATH)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


def validate(arguments):
    command = [*BASE, *FAST_VERIFY[:3], *arguments]
    gate.validate_verify_command(argparse.Namespace(command=command, stamp=FAST_STAMP))


def lane_gate_body():
    source = INDEX_PATH.read_text()
    start = source.index('private laneGate(')
    return source[start:source.index('private async withinLaneBudget', start)]


class LaneOptionTests(unittest.TestCase):
    def test_fast_verify_accepts_both_lane_options_once(self):
        validate(['--run-id=fixture', *LANE_ARGUMENTS])
        canonical = [*BASE, 'verify', '--source=.', '--tests=false',
                     '--run-id=fixture', *LANE_ARGUMENTS]
        gate.canonical_verify_command(canonical, fast=True)

    def test_verify_refuses_repeated_unknown_and_misplaced_lane_options(self):
        refused = (
            ['--run-id=fixture', *LANE_ARGUMENTS, '--lane-package=agents'],
            ['--run-id=fixture', '--lane-target=cache_roles'],
            ['--run-id=fixture', '--lane-tests'],
        )
        for arguments in refused:
            with self.subTest(arguments=arguments):
                with self.assertRaisesRegex(ValueError, 'verification argument'):
                    validate(arguments)
        misplaced = [*BASE, 'verify', '--source=.', '--tests=false',
                     *LANE_ARGUMENTS, '--run-id=fixture']
        with self.assertRaises(ValueError):
            gate.canonical_verify_command(misplaced, fast=True)

    def test_lane_gate_names_every_refusal_before_it_returns_a_lane(self):
        body = lane_gate_body()
        positions = [body.index(message) for message in REFUSALS]
        self.assertEqual(len(positions), body.count('throw new Error('))
        self.assertEqual(positions, sorted(positions))
        self.assertLess(positions[-1], body.index('return { packageName, testTargets }'))

    def test_lane_gate_refuses_tests_without_package_and_root_only_targets(self):
        body = lane_gate_body()
        self.assertRegex(body, r'if \(packageName\.length === 0 && laneTests\.length === 0\) return undefined')
        self.assertRegex(body, r'PACKAGE_NAME_PATTERN\.test\(packageName\)')
        self.assertRegex(body, r'LANE_TEST_TARGET_PATTERN\.test\(target\)')
        self.assertRegex(body, r'ROOT_ONLY_TESTS\.some\(')

    def test_makefile_forwards_both_lane_options_when_either_is_set(self):
        makefile = (ROOT / 'Makefile').read_text()
        forwarded = re.search(r'override GATE_LANE_ARGS = (.*)', makefile).group(1)
        self.assertIn('$(or $(LANE_PACKAGE),$(LANE_TESTS))', forwarded)
        self.assertIn('--lane-package="$(LANE_PACKAGE)"', forwarded)
        self.assertIn('--lane-tests="$(LANE_TESTS)"', forwarded)
        self.assertGreaterEqual(makefile.count('$(GATE_LANE_ARGS)'), 2)


class ZeroTestRefusalTests(unittest.TestCase):
    def run_package(self, outputs):
        completed = [subprocess.CompletedProcess([], 0, stdout=output) for output in outputs]
        with mock.patch.object(package_test.subprocess, 'run', side_effect=completed):
            return package_test.run('store', 'cache_roles')

    def test_a_target_that_ran_no_tests_is_refused(self):
        self.assertEqual(self.run_package(['test result: ok. 0 passed; 0 failed\n']), 1)

    def test_a_target_that_passed_tests_is_accepted(self):
        output = 'test result: ok. 3 passed; 0 failed\n'
        self.assertEqual(package_passed(output), 3)
        self.assertEqual(self.run_package([output]), 0)


class DiscoveryFailureTests(unittest.TestCase):
    def test_a_discovery_failure_reports_stdout_and_stderr(self):
        listing = subprocess.CompletedProcess([], 101, stdout='error[E0432]: unresolved import\n',
                                              stderr='cargo snapshot: lock_wait\n')
        with mock.patch.object(package_test.subprocess, 'run', return_value=listing):
            with self.assertRaises(ValueError) as raised:
                package_test.budget_names('daemon-binding', 'watch_binding', ['cargo'])
        self.assertIn('error[E0432]: unresolved import', str(raised.exception))
        self.assertIn('cargo snapshot: lock_wait', str(raised.exception))


def package_passed(output):
    return package_test.passed_count(output)


if __name__ == '__main__':
    unittest.main()
