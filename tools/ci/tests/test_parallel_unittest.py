import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

INPUTS = (
    'ci/**',
    'tools/ci/parallel_unittest.py',
)

SCRIPT = Path(__file__).resolve().parents[1] / 'parallel_unittest.py'
INDEX = Path(__file__).resolve().parents[3] / 'ci' / 'src' / 'index.ts'
JOBS = '4'
PASSING = '''
import unittest

class Plain(unittest.TestCase):
    def test_one(self):
        self.assertTrue(True)

    def test_two(self):
        self.assertTrue(True)

    @unittest.skip('fixture')
    def test_skipped(self):
        pass
'''
SHARED = '''
import unittest

class Shared(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.ready = True

    def test_ready(self):
        self.assertTrue(self.ready)

    def test_again(self):
        self.assertTrue(self.ready)
'''
MODULE_FIXTURE = '''
import unittest
STATE = []

def setUpModule():
    STATE.append(1)

class First(unittest.TestCase):
    def test_state(self):
        self.assertEqual(STATE, [1])

class Second(unittest.TestCase):
    def test_state(self):
        self.assertEqual(STATE, [1])
'''
FAILING = '''
import unittest

class Broken(unittest.TestCase):
    def test_fails(self):
        self.fail('fixture failure')
'''
UNIMPORTABLE = 'import module_that_does_not_exist\n'
SUMMARY = re.compile(r'parallel unittest: units=(\d+) jobs=\d+ discovered=(\d+) run=(\d+) '
                     r'failures=(\d+) errors=(\d+) skipped=(\d+)')


class ParallelUnittestTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.start = Path(temporary.name) / 'tests'
        self.start.mkdir()

    def write(self, name, body):
        (self.start / name).write_text(textwrap.dedent(body))

    def run_suite(self, *options):
        return subprocess.run([sys.executable, str(SCRIPT), 'run', '--start', str(self.start),
                               '--jobs', JOBS, *options], capture_output=True, text=True, check=False)

    def summary(self, completed):
        match = SUMMARY.search(completed.stdout)
        self.assertIsNotNone(match, completed.stdout + completed.stderr)
        return tuple(int(value) for value in match.groups())

    def test_runs_every_discovered_test_and_groups_fixtures(self):
        self.write('test_passing.py', PASSING)
        self.write('test_shared.py', SHARED)
        self.write('test_module_fixture.py', MODULE_FIXTURE)
        completed = self.run_suite()
        self.assertEqual(completed.returncode, 0, completed.stdout + completed.stderr)
        self.assertEqual(self.summary(completed), (5, 7, 7, 0, 0, 1))
        self.assertIn('Ran 7 tests', completed.stdout)
        self.assertTrue(completed.stdout.rstrip().endswith('OK'))

    def test_a_failing_test_fails_the_run(self):
        self.write('test_passing.py', PASSING)
        self.write('test_failing.py', FAILING)
        completed = self.run_suite()
        self.assertNotEqual(completed.returncode, 0)
        self.assertEqual(self.summary(completed), (4, 4, 4, 1, 0, 1))
        self.assertIn('fixture failure', completed.stdout + completed.stderr)
        self.assertIn('FAILED: test_failing.Broken.test_fails', completed.stdout)

    def test_a_skipped_test_fails_the_run_only_with_fail_on_skip(self):
        self.write('test_passing.py', PASSING)
        self.assertEqual(self.run_suite().returncode, 0)
        completed = self.run_suite('--fail-on-skip')
        self.assertNotEqual(completed.returncode, 0)
        self.assertIn('FAILED: 1 skipped tests', completed.stdout)

    def test_an_unimportable_module_fails_discovery(self):
        self.write('test_passing.py', PASSING)
        self.write('test_unimportable.py', UNIMPORTABLE)
        completed = self.run_suite()
        self.assertNotEqual(completed.returncode, 0)
        self.assertIn('discovery failed', completed.stderr)
        self.assertIn('module_that_does_not_exist', completed.stderr)

    def test_an_empty_suite_fails(self):
        completed = self.run_suite()
        self.assertNotEqual(completed.returncode, 0)
        self.assertIn('no tests discovered', completed.stderr)

    def test_rejects_non_positive_jobs(self):
        self.write('test_passing.py', PASSING)
        completed = subprocess.run([sys.executable, str(SCRIPT), 'run', '--start', str(self.start),
                                    '--jobs', '0'], capture_output=True, text=True, check=False)
        self.assertNotEqual(completed.returncode, 0)
        self.assertIn('--jobs must be positive', completed.stderr)


def declaring(inputs):
    return PASSING.replace('@unittest.skip(\'fixture\')\n    def test_skipped(self):\n        pass\n', '') + f'\nINPUTS = {inputs!r}\n'


class SelectionTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        (self.root / 'tests').mkdir()
        self.write('test_first.py', declaring(('src/first.py',)))
        self.write('test_second.py', declaring(('src/second/**',)))

    def write(self, name, body):
        (self.root / 'tests' / name).write_text(textwrap.dedent(body))

    def run_changed(self, *changed):
        paths = self.root / 'changed.txt'
        paths.write_text('\n'.join(changed))
        return subprocess.run([sys.executable, str(SCRIPT), 'run', '--start', 'tests', '--jobs', JOBS,
                               '--changed-paths', str(paths)], capture_output=True, text=True,
                              check=False, cwd=self.root)

    def discovered(self, completed):
        self.assertEqual(completed.returncode, 0, completed.stdout + completed.stderr)
        return int(SUMMARY.search(completed.stdout).group(2))

    def test_selects_only_the_module_whose_inputs_changed(self):
        self.assertEqual(self.discovered(self.run_changed('src/first.py')), 2)
        self.assertEqual(self.discovered(self.run_changed('src/second/deep/file.rs')), 2)
        self.assertEqual(self.discovered(self.run_changed('src/first.py', 'src/second/x')), 4)

    def test_a_changed_test_module_selects_itself(self):
        self.assertEqual(self.discovered(self.run_changed('tests/test_second.py')), 2)

    def test_no_changed_paths_runs_everything(self):
        self.assertEqual(self.discovered(self.run_changed()), 4)

    def test_paths_outside_every_input_fail_closed_to_everything(self):
        self.assertEqual(self.discovered(self.run_changed('unrelated/file.txt')), 4)

    def test_runner_index_and_helper_changes_run_everything(self):
        self.write('helper.py', 'VALUE = 1\n')
        for path in ('tools/ci/parallel_unittest.py', 'ci/src/index.ts', 'tests/helper.py'):
            with self.subTest(path=path):
                self.assertEqual(self.discovered(self.run_changed('src/first.py', path)), 4)

    def test_a_module_without_inputs_runs_everything(self):
        self.write('test_undeclared.py', PASSING.replace("    @unittest.skip('fixture')\n    def test_skipped(self):\n        pass\n", ''))
        self.assertEqual(self.discovered(self.run_changed('src/first.py')), 6)


class RustLaneWiringTests(unittest.TestCase):
    def setUp(self):
        self.source = INDEX.read_text()

    def test_ci_tool_tests_run_in_parallel_beside_cargo(self):
        self.assertIn("const PARALLEL_UNITTEST = 'tools/ci/parallel_unittest.py'", self.source)
        self.assertRegex(self.source, r"const ciToolTests = [^\n]*\n\s*\.withExec\(\['python3', "
                                      r"PARALLEL_UNITTEST, 'run', '--start', CI_TOOL_TESTS, "
                                      r"'--jobs', String\(sizing\.cargoJobs\)\]\)")
        lanes = re.search(r'const rustSubLanes = \[(.*?)\n\s*\]', self.source, re.S)
        self.assertIsNotNone(lanes)
        names = re.findall(r"name: '(\w+)'", lanes.group(1))
        self.assertEqual(names, ['ciToolTests', 'cargo'])
        self.assertIn('rust: () => verifyLanes(rustSubLanes, '
                      '{ maxConcurrent: rustSubLanes.length, reportAll: true, timeoutMs })', self.source)

    def test_rust_chain_no_longer_runs_tool_tests_serially(self):
        self.assertNotIn("'unittest', 'discover', '-s', 'tools/ci/tests'", self.source)
        self.assertEqual(self.source.count('PARALLEL_UNITTEST'), 3)


if __name__ == '__main__':
    unittest.main()
