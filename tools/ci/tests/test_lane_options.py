import argparse
from contextlib import chdir
import importlib.util
from pathlib import Path
import re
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
import lane_targets
import package_test
from fake_child import FakeChild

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

    def test_verify_accepts_the_verify_minutes_budget_after_the_sizing_options(self):
        sizing = ['--cargo-jobs=4', '--lane-concurrency=2', '--verify-minutes=30']
        validate(['--run-id=fixture', *sizing])
        canonical = [*BASE, 'verify', '--source=.', '--run-id=fixture', *sizing]
        gate.canonical_verify_command(canonical)

    def test_verify_refuses_a_budget_above_the_maximum(self):
        with self.assertRaisesRegex(ValueError, 'exceeds'):
            validate(['--run-id=fixture', f'--verify-minutes={gate.MAX_VERIFY_MINUTES + 1}'])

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

    def test_fast_verify_accepts_changed_paths_as_the_final_argument(self):
        changed = '--changed-paths=/x/list'
        arguments = ['--run-id=fixture', '--cargo-jobs=4', *LANE_ARGUMENTS, '--macos-sdk=/sdk', changed]
        validate(arguments)
        gate.canonical_verify_command([*BASE, 'verify', '--source=.', '--tests=false', *arguments], fast=True)
        validate(['--run-id=fixture', changed])

    def test_verify_refuses_duplicate_empty_and_misplaced_changed_paths(self):
        changed = '--changed-paths=/x/list'
        refused = (
            ['--run-id=fixture', changed, changed],
            ['--run-id=fixture', '--changed-paths='],
            [changed, '--run-id=fixture'],
            ['--run-id=fixture', changed, '--macos-sdk=/sdk'],
        )
        for arguments in refused:
            with self.subTest(arguments=arguments):
                with self.assertRaises(ValueError):
                    validate(arguments)
                with self.assertRaises(ValueError):
                    gate.canonical_verify_command(
                        [*BASE, 'verify', '--source=.', '--tests=false', *arguments], fast=True)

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
        self.assertIn('--lane-package=$(call shell-quote,$(LANE_PACKAGE))', forwarded)
        self.assertIn('--lane-tests=$(call shell-quote,$(LANE_TESTS))', forwarded)
        self.assertGreaterEqual(makefile.count('$(GATE_LANE_ARGS)'), 2)


class LaneStampTests(unittest.TestCase):
    def arguments(self, command):
        return argparse.Namespace(command=command, stamp=FAST_STAMP)

    def test_the_stamp_is_keyed_by_package_and_records_the_invocation_targets(self):
        args = self.arguments([*BASE, *FAST_VERIFY, '--lane-package=store',
                               '--lane-tests=b a,c'])
        self.assertEqual(gate.lane_stamp_path(args), Path('.gate.lane.store'))
        self.assertEqual(gate.lane_stamp_body(args, 'abc').split(), ['abc', 'a', 'b', 'c'])

    def test_a_stamp_of_the_same_revision_merges_its_targets(self):
        args = self.arguments([*BASE, *FAST_VERIFY, '--lane-package=store',
                               '--lane-tests=c b'])
        body = gate.lane_stamp_body(args, 'abc', 'abc\na\nb\n')
        self.assertEqual(body.split(), ['abc', 'a', 'b', 'c'])

    def test_a_stamp_of_another_revision_is_replaced(self):
        args = self.arguments([*BASE, *FAST_VERIFY, '--lane-package=store',
                               '--lane-tests=c b'])
        body = gate.lane_stamp_body(args, 'def', 'abc\na\nb\n')
        self.assertEqual(body.split(), ['def', 'b', 'c'])

    def test_a_red_rerun_drops_its_targets_from_the_same_revision_stamp(self):
        green = self.arguments([*BASE, *FAST_VERIFY, '--lane-package=store',
                                '--lane-tests=a b'])
        red = self.arguments([*BASE, *FAST_VERIFY, '--lane-package=store', '--lane-tests=b'])
        stamped = gate.lane_stamp_body(green, 'abc')
        self.assertEqual(gate.lane_stamp_without_run(red, 'abc', stamped).split(), ['abc', 'a'])

    def test_a_red_rerun_of_every_target_leaves_no_stamp(self):
        green = self.arguments([*BASE, *FAST_VERIFY, '--lane-package=store', '--lane-tests=a'])
        stamped = gate.lane_stamp_body(green, 'abc')
        self.assertEqual(gate.lane_stamp_without_run(green, 'abc', stamped), '')
        self.assertEqual(gate.lane_stamp_without_run(green, 'def', stamped), '')

    def test_a_run_without_lane_options_writes_no_lane_stamp(self):
        self.assertIsNone(gate.lane_stamp_path(self.arguments([*BASE, *FAST_VERIFY])))


class LaneTargetTests(unittest.TestCase):
    WORKSPACE = {
        'gitvane-cli': [{'name': 'gitvane_cli_integration', 'kind': ['test']}, {'name': 'gitvane_cli', 'kind': ['lib']}],
        'bare': [{'name': 'bare', 'kind': ['bin']}],
    }

    def refusal(self, package, tests):
        with chdir(ROOT), self.assertRaises(ValueError) as raised:
            lane_targets.check(package, tests, self.WORKSPACE)
        return str(raised.exception)

    def test_unknown_package_is_refused_naming_the_workspace_packages(self):
        message = self.refusal('missing', ['lib'])
        for package in self.WORKSPACE:
            self.assertIn(package, message)

    def test_unknown_target_is_refused_listing_the_valid_targets(self):
        with chdir(ROOT):
            valid = lane_targets.valid_targets('gitvane-cli', self.WORKSPACE)
        self.assertGreater(len(valid), len(self.WORKSPACE['gitvane-cli']))
        message = self.refusal('gitvane-cli', ['no_such_target'])
        self.assertIn('no_such_target is not a test target of gitvane-cli', message)
        for target in valid:
            self.assertIn(target, message)

    def test_lib_and_consolidated_integration_targets_are_accepted(self):
        with chdir(ROOT):
            lane_targets.check('gitvane-cli', ['lib', 'gitvane_cli_integration'], self.WORKSPACE)
        self.assertIn('no test targets', self.refusal('bare', ['lib']))


class ZeroTestRefusalTests(unittest.TestCase):
    def run_package(self, outputs):
        children = [FakeChild(output) for output in outputs]
        declared = {'cache_roles': []}
        with mock.patch.object(package_test.subprocess, 'Popen', side_effect=children), \
                mock.patch.object(package_test, 'declared_targets', return_value=declared), \
                mock.patch.object(package_test, 'gated_by_inner_cfg', return_value=False):
            return package_test.run('store', ['cache_roles'])

    def test_a_target_that_ran_no_tests_is_refused(self):
        self.assertEqual(self.run_package([section('cache_roles', 0)]), 1)

    def test_a_target_that_passed_tests_is_accepted(self):
        self.assertEqual(self.run_package([section('cache_roles', 3)]), 0)

    def test_output_streams_line_by_line_with_an_elapsed_line_per_group(self):
        with mock.patch.object(package_test.sys.stdout, 'write') as write:
            self.run_package([section('cache_roles', 3)])
        written = ''.join(call.args[0] for call in write.call_args_list)
        self.assertIn('test result: ok. 3 passed', written)
        self.assertIn('store/cache_roles finished in', written)


def section(name, passed):
    return (f'     Running tests/{name}.rs (target/debug/deps/{name}-0123abcd)\n'
            f'test result: ok. {passed} passed; 0 failed\n')


if __name__ == '__main__':
    unittest.main()
