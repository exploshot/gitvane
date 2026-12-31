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
LANE_ARGUMENTS = ['--lane-targets=store:cache_roles,lib agents:lease']
REFUSALS = (
    'lane gate runs with --tests=false',
    'lane gate needs test targets',
    'lane target package must be a package name',
    'lane target is not a test target',
    'lane target needs the root-only runner',
    'lane gate names a package twice',
    'lane target must be',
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
    start = source.index('private laneGates(')
    return source[start:source.index('private async withinFastBudget', start)]


class LaneOptionTests(unittest.TestCase):
    def test_fast_verify_accepts_the_lane_targets_option_once(self):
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
            ['--run-id=fixture', *LANE_ARGUMENTS, *LANE_ARGUMENTS],
            ['--run-id=fixture', '--lane-target=cache_roles'],
            ['--run-id=fixture', '--lane-targets'],
            ['--run-id=fixture', '--lane-package=store'],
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

    def test_lane_gates_name_every_refusal_before_they_return(self):
        body = lane_gate_body()
        positions = [body.index(message) for message in REFUSALS]
        self.assertEqual(len(positions), body.count('throw new Error('))
        self.assertLess(positions[-1], body.index('return gates'))

    def test_lane_gates_refuse_bad_packages_and_root_only_targets(self):
        body = lane_gate_body()
        self.assertRegex(body, r'if \(entries\.length === 0\) return \[\]')
        self.assertRegex(body, r'PACKAGE_NAME_PATTERN\.test\(packageName\)')
        self.assertRegex(body, r'LANE_TEST_TARGET_PATTERN\.test\(target\)')
        self.assertRegex(body, r'ROOT_ONLY_TESTS\.some\(')

    def test_package_tests_overlap_clippy_and_each_package_runs_concurrently(self):
        source = INDEX_PATH.read_text()
        verify_body = source[source.index('private async verifyBody('):]
        body = verify_body[verify_body.index('const clippyWithPackageTests'):]
        body = body[:body.index('const runRust')]
        self.assertIn("{ name: 'clippy', run: clippyLane }", body)
        self.assertIn("{ name: 'packageTests', run: () => runPackageTests(() => this.laneGateRun(built, cargoLaneGates, sizePackageTestJobs(capacity), timeoutMs)) }", body)
        self.assertIn("{ name: NIX_LANE_PACKAGE, run: () => nixPackage(source, NIX_LANE_PACKAGE, NIX_CACHE_ARCHITECTURE, nixCache) }", body)
        self.assertIn('maxConcurrent: tasks.length', body)
        self.assertNotIn('built.sync()', body)
        run = source[source.index('private laneGateRun('):source.index('private async verifyBody(')]
        self.assertNotIn('gates.reduce(', run)
        self.assertIn('maxConcurrent: concurrentGates, reportAll: true, timeoutMs', run)
        self.assertIn('CARGO_SHARDED_TEST_VOLUME', body)
        self.assertIn('const lint = gateRust(CARGO_CLIPPY_VOLUME)', verify_body)
        self.assertIn("concurrentRustProcesses = new Map([[RUST_LANE, Number(tests || cargoLaneGates.length > 0)]])", verify_body)
        self.assertNotIn('laneGateSteps', source)
        self.assertNotIn('laneOnlyBody', source)
        self.assertIn('withinFastBudget(gate())', source)
        self.assertIn("FAST_GATE_BUDGET_MINUTES = 15", source)

    def test_package_test_threads_divide_by_the_concurrent_package_gates(self):
        source = INDEX_PATH.read_text()
        run = source[source.index('private laneGateRun('):source.index('private async verifyBody(')]
        concurrency = re.findall(r'const (\w+) = Math\.min\(gates\.length, testJobs, MAX_CONCURRENT_TEST_SHARDS\)', run)
        self.assertEqual(len(concurrency), 1)
        divisors = re.findall(r"withEnvVariable\('RUST_TEST_THREADS', String\(sizeRustTestThreads\(testJobs, (\w+)\)\)\)", run)
        self.assertEqual(divisors, concurrency)
        self.assertEqual(re.findall(r'maxConcurrent: (\w+)', run), concurrency)
        self.assertEqual(run.count('RUST_TEST_THREADS'), 1)
        self.assertIn('right.testTargets.length - left.testTargets.length', run)
        self.assertIn('verifyLanes(largestFirst.map(', run)

    def test_the_build_step_is_one_runner_call_for_every_gated_package(self):
        source = INDEX_PATH.read_text()
        start = source.index('private laneGateBuild(')
        body = source[start:source.index('private laneGateRun(', start)]
        self.assertEqual(body.count('PACKAGE_TEST_BUILD'), 1)
        self.assertIn('...gates.map(gate => gate.packageName)', body)
        self.assertNotIn('gates.reduce((container, gate) => container.withExec([\'python3\', PACKAGE_TEST_RUNNER', body)
        self.assertNotIn('withStructuralHelper', body)
        self.assertIn('STRUCTURAL_HELPER', body)

    def test_the_fast_gate_has_no_separate_production_check_lane(self):
        source = INDEX_PATH.read_text()
        self.assertNotIn('PRODUCTION_CHECK_LANE', source)
        self.assertNotIn('productionCheckRunner', source)
        verify_body = source[source.index('private async verifyBody('):]
        clippy = re.search(r'const clippy = [^\n]*', verify_body).group(0)
        self.assertIn('clippyProduction(', clippy)
        checks = re.search(r'const PRODUCTION_CHECKS = (.*)\n', source).group(1)
        self.assertGreaterEqual(len(re.findall(r"'-p'", checks)), 2)

    def test_package_test_build_is_one_invocation_and_runs_reuse_its_binaries(self):
        source = INDEX_PATH.read_text()
        self.assertNotIn('FEATURE_UNIFICATION', source)
        self.assertNotIn('PACKAGE_TEST_SET', source)
        build = source[source.index('private laneGateBuild('):source.index('private laneGateRun(')]
        self.assertEqual(build.count('PACKAGE_TEST_BUILD'), 1)
        run = source[source.index('private laneGateRun('):source.index('private async verifyBody(')]
        self.assertEqual(re.findall(r"withEnvVariable\('(\w+)'", run), ['RUST_TEST_THREADS'])
        for rebuilt in ('withMountedCache', 'rustToolchainContainer', 'cacheVolume',
                        'CARGO_SNAPSHOT', "'cargo'", "'build'", "'test'", "'--no-run'"):
            self.assertNotIn(rebuilt, run)
        self.assertIn('withoutMount(CARGO_TARGET_PATH)', run)
        self.assertIn('laneGateRun(built, cargoLaneGates, sizePackageTestJobs(capacity), timeoutMs)', source)
        self.assertEqual(source.count('this.laneGateBuild('), 1)

    def test_budget_expiry_fails_with_a_typed_error_not_a_process_exit(self):
        source = INDEX_PATH.read_text()
        body = source[source.index('private async withinFastBudget'):]
        body = body[:body.index('\n  }\n')]
        self.assertIn('reject(new FastGateBudgetExceeded())', body)
        self.assertNotIn('process.exit', source[source.index('class FastGateBudgetExceeded'):])
        self.assertRegex(source, r'class FastGateBudgetExceeded extends Error')
        self.assertNotIn('FAST_GATE_BUDGET_EXIT_CODE', source)

    def test_makefile_computes_the_targets_and_passes_one_option(self):
        makefile = (ROOT / 'Makefile').read_text()
        self.assertIn('tools/ci/touched_lanes.py', makefile)
        self.assertIn('"--lane-targets=$$lanes"', makefile)
        self.assertNotIn('LANE_PACKAGE', makefile)
        self.assertNotIn('LANE_TESTS', makefile)


class LaneRecordTests(unittest.TestCase):
    def record(self, entries):
        args = argparse.Namespace(command=[*BASE, *FAST_VERIFY, f'--lane-targets={entries}'])
        return gate.lane_record(args, 'abc')

    def test_the_record_lists_each_package_with_its_targets(self):
        self.assertEqual(self.record('store:a,b agents:lease').splitlines(),
                         ['abc', 'store a b', 'agents lease'])

    def test_a_malformed_entry_is_refused(self):
        refused = 0
        for entry in ('store', 'store:', '../x:a', 'store:a;b', 'store:a,'):
            with self.subTest(entry=entry), self.assertRaises(ValueError):
                self.record(entry)
            refused += 1
        self.assertEqual(refused, 5)

    def test_the_page_view_lane_counts_as_checked_only_with_a_nix_cache(self):
        lanes = '--lane-targets=webview-wpe:helper,rules store:lib'
        cache = '--nix-cache=http://cache.example.invalid key:QQ=='
        for extra, recorded in (([], ['store lib']), ([cache], ['webview-wpe helper rules', 'store lib'])):
            command = [*BASE, 'verify', '--source=.', '--tests=false', '--run-id=fixture', lanes, *extra]
            gate.canonical_verify_command(command, fast=True)
            self.assertEqual(gate.lane_record(argparse.Namespace(command=command), 'head'),
                             '\n'.join(['head', *recorded]) + '\n')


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

    def test_only_a_lib_with_test_switched_off_counts_as_untested(self):
        workspace = {name: [{'name': name, 'kind': ['lib'], 'test': test, 'src_path': f'/w/{name}/src/lib.rs'},
                            {'name': 'tool', 'kind': ['bin'], 'test': False, 'src_path': '/w/tool.rs'}]
                     for name, test in (('off', False), ('on', True))}
        self.assertEqual(lane_targets.untested_lib_source('off', workspace), Path('/w/off/src/lib.rs'))
        self.assertIsNone(lane_targets.untested_lib_source('on', workspace))

    def test_one_call_checks_every_package_argument(self):
        source = INDEX_PATH.read_text()
        self.assertIn("[...LANE_TARGETS, ...gates.map(gate => `${gate.packageName}:${gate.testTargets.join(',')}`)]", source)


class ZeroTestRefusalTests(unittest.TestCase):
    def run_package(self, outputs):
        children = [FakeChild(output) for output in outputs]
        binaries = {'store/cache_roles': {'executable': '/t/deps/cache_roles-0123abcd',
                                          'source': 'tests/cache_roles.rs', 'directory': '/w'}}
        with mock.patch.object(package_test.subprocess, 'Popen', side_effect=children), \
                mock.patch.object(package_test, 'host_runner', return_value=[]), \
                mock.patch.object(package_test, 'recorded_binaries', return_value=binaries), \
                mock.patch.object(package_test.lane_population, 'SERIAL_BUDGET_TESTS', {}), \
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
