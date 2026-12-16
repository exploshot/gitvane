from pathlib import Path
import importlib.util
import re
import sys
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'
PACKAGE_RUNNER = ROOT / 'tools/ci/package_test.py'
sys.path.insert(0, str(PACKAGE_RUNNER.parent))
SPEC = importlib.util.spec_from_file_location('package_test', PACKAGE_RUNNER)
package_test = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(package_test)


class PackageTestsLane(unittest.TestCase):
    def test_root_only_prepare_is_scoped_to_the_selected_package_target(self):
        source = CI_SOURCE.read_text()
        bodies = re.findall(r'private async packageTestsBody\(.*?\n  \}', source,
                            re.DOTALL)
        self.assertEqual(len(bodies), 1)
        body = bodies[0]
        self.assertIn("ROOT_ONLY_TESTS.filter(test => test.package === packageName && selects(test.target))", source)
        self.assertIn("rootOnlyTests(packageName, target => target === testTarget)", source)
        self.assertIn("SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'package', packageName, testTarget, JSON.stringify(invocation.rootTests)", body)
        self.assertNotIn("SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'workspace'", body)
        self.assertIn("SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST", body)

    def test_builds_structural_helper_before_selected_package_tests(self):
        source = CI_SOURCE.read_text()
        bodies = re.findall(
            r'private async packageTestsBody\(.*?\n  \}',
            source,
            re.DOTALL,
        )
        self.assertEqual(len(bodies), 1)
        body = bodies[0]
        helper = re.search(r'private withStructuralHelper\(container: Container\): Container \{.*?\n  \}', source, re.DOTALL)
        self.assertIsNotNone(helper)
        helper_build = ".withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', 'git-engine', '--bin', STRUCTURAL_HELPER])"
        helper_present = ".withExec(['test', '-x', `target/debug/${STRUCTURAL_HELPER}`])"
        self.assertLess(helper.group().index(helper_build), helper.group().index(helper_present))
        invocation = re.search(r'private packageTestInvocation\(.*?\n  \}', source, re.DOTALL)
        self.assertIsNotNone(invocation)
        self.assertIn("['python3', PACKAGE_TEST_RUNNER, packageName, testTarget, ...(rootSkips.length === 0 ? [] : ['--', ...rootSkips])]", invocation.group())
        self.assertIn("[...CARGO_SNAPSHOT, 'test', '--locked', '-p', packageName, '--test', testTarget, ...filterArgs]", invocation.group())
        self.assertLess(body.index('this.withStructuralHelper('), body.index('.withExec(invocation.command)'))

    def test_package_runner_isolates_budget_tests_and_preserves_failures(self):
        key = 'agents/agents_integration'
        pinned = ('backend::preview_forwarding_releases_idle_stream_slots_and_stops_promptly',
                  'session::native_handshake_reader_rejects_silent_guest_within_deadline')
        listing = ('ordinary::case: test\n' + ''.join(f'{name}: test\n' for name in pinned)
                   + '\n3 tests, 0 benchmarks\n')
        completed = [mock.Mock(returncode=0, stdout=listing),
                     mock.Mock(returncode=0, stdout=''),
                     mock.Mock(returncode=1, stdout='')]
        with mock.patch.dict(package_test.lane_population.SERIAL_BUDGET_TESTS,
                             {key: pinned}, clear=True), \
                mock.patch.object(package_test.subprocess, 'run', side_effect=completed) as run:
            self.assertEqual(package_test.run('agents', ['agents_integration']), 1)
        command = package_test.test_command('agents', ['agents_integration'])
        self.assertEqual([call.args[0] for call in run.call_args_list], [
            [*command, '--', '--list'],
            [*command, '--', '--skip', pinned[0], '--skip', pinned[1]],
            [*command, '--', '--test-threads=1', '--exact', *pinned],
        ])

    def test_package_runner_rejects_missing_budget_test(self):
        key = 'workspace-runtime/workspace_runtime_integration'
        pinned = ('interactive_reads::interactive_status_and_diff_reads_meet_budget_with_saturated_background_lane',)
        listing = 'ordinary::case: test\n\n1 test, 0 benchmarks\n'
        with mock.patch.dict(package_test.lane_population.SERIAL_BUDGET_TESTS,
                             {key: pinned}, clear=True), \
                mock.patch.object(package_test.subprocess, 'run',
                                  return_value=mock.Mock(returncode=0, stdout=listing)) as run:
            with self.assertRaisesRegex(ValueError, 'serial budget tests are missing'):
                package_test.run('workspace-runtime', ['workspace_runtime_integration'])
        self.assertEqual(run.call_count, 1)


if __name__ == '__main__':
    unittest.main()
