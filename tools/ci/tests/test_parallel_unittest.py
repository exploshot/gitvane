import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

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
MIXED = '''
import unittest

class Mixed(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        pass

    def test_a_passes(self):
        pass

    def test_b_fails(self):
        self.fail('fixture failure')

    def test_c_errors(self):
        raise RuntimeError('fixture error')
'''
UNEXPECTED = '''
import unittest

class Lucky(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        pass

    def test_a_passes(self):
        pass

    @unittest.expectedFailure
    def test_b_unexpectedly_passes(self):
        pass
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

    def test_a_failed_batch_names_only_the_tests_that_failed(self):
        self.write('test_mixed.py', MIXED)
        completed = self.run_suite()
        self.assertNotEqual(completed.returncode, 0)
        line = next(row for row in completed.stdout.splitlines() if row.startswith('FAILED: '))
        self.assertEqual(line, 'FAILED: test_mixed.Mixed.test_b_fails, test_mixed.Mixed.test_c_errors')

    def test_a_failed_batch_names_an_unexpected_success(self):
        self.write('test_unexpected.py', UNEXPECTED)
        completed = self.run_suite()
        self.assertNotEqual(completed.returncode, 0)
        line = next(row for row in completed.stdout.splitlines() if row.startswith('FAILED: '))
        self.assertEqual(line, 'FAILED: test_unexpected.Lucky.test_b_unexpectedly_passes')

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


def reading(*paths, extra=()):
    reads = ''.join(f'\n        Path({path!r}).exists()' for path in paths) or '\n        pass'
    declared = f'\nINPUTS = {tuple(extra)!r}\n' if extra else ''
    return f'''
import unittest
from pathlib import Path
{declared}
class Case(unittest.TestCase):
    def test_one(self):{reads}

    def test_two(self):
        pass
'''


class SelectionTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        (self.root / 'tests').mkdir()
        for path in ('src/first.py', 'src/second/deep/file.rs', 'other.txt', 'unrelated.txt'):
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_text('x')
        self.write('test_first.py', reading('src/first.py'))
        self.write('test_second.py', reading('src/second'))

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

    def test_selects_only_the_module_whose_derived_inputs_changed(self):
        self.assertEqual(self.discovered(self.run_changed('src/first.py')), 2)
        self.assertEqual(self.discovered(self.run_changed('src/second/deep/file.rs')), 2)
        self.assertEqual(self.discovered(self.run_changed('src/first.py', 'src/second/deep/file.rs')), 4)

    def test_a_changed_test_module_selects_itself(self):
        self.assertEqual(self.discovered(self.run_changed('tests/test_second.py')), 2)

    def test_declared_inputs_extend_the_derived_ones(self):
        self.write('test_extra.py', reading('src/first.py', extra=('other.txt',)))
        self.assertEqual(self.discovered(self.run_changed('other.txt')), 2)
        self.assertEqual(self.discovered(self.run_changed('src/first.py')), 4)

    def test_no_changed_paths_runs_everything(self):
        self.assertEqual(self.discovered(self.run_changed()), 4)

    def test_paths_outside_every_input_fail_closed_to_everything(self):
        self.assertEqual(self.discovered(self.run_changed('unrelated.txt')), 4)

    def test_runner_deriver_index_and_helper_changes_run_everything(self):
        self.write('helper.py', 'VALUE = 1\n')
        for path in ('tools/ci/parallel_unittest.py', 'tools/ci/declared_inputs.py', 'ci/src/index.ts', 'tests/helper.py'):
            with self.subTest(path=path):
                self.assertEqual(self.discovered(self.run_changed('src/first.py', path)), 4)

    def test_imports_are_followed_transitively(self):
        (self.root / 'chain_a.py').write_text('import chain_b\n')
        (self.root / 'chain_b.py').write_text('from pathlib import Path\nPath("src/second")\n')
        self.write('test_chain.py', 'import unittest\nimport chain_a\n\nclass Case(unittest.TestCase):\n    def test_one(self):\n        pass\n')
        self.assertEqual(self.discovered(self.run_changed('src/second/deep/file.rs')), 3)

    def test_deleted_and_renamed_away_paths_fail_closed(self):
        self.assertEqual(self.discovered(self.run_changed('src/first.py', 'src/gone.py')), 4)
        self.assertEqual(self.discovered(self.run_changed('src/second/gone.rs')), 4)

    def test_a_module_deriving_no_inputs_always_runs(self):
        self.write('test_blind.py', reading())
        self.assertEqual(self.discovered(self.run_changed('src/first.py')), 4)

    def test_a_module_whose_derivation_raises_always_runs(self):
        self.write('test_broken.py', reading('src/first.py') + '\nINPUTS = 1\n')
        self.assertEqual(self.discovered(self.run_changed('src/second/deep/file.rs')), 4)


class ChangedPathsWiringTests(unittest.TestCase):
    def test_only_verify_fast_passes_the_changed_paths(self):
        make = (INDEX.parents[2] / 'Makefile').read_text()
        fast = make.split('\nverify-fast:', 1)[1].split('\nverify:', 1)[0]
        full = make.split('\nverify:', 1)[1].split('\n.PHONY', 1)[0]
        self.assertIn('--changed-paths=$$list', fast)
        self.assertNotIn('--changed-paths', full)

    def test_changed_paths_are_computed_on_every_tree_and_never_fall_back(self):
        make = (INDEX.parents[2] / 'Makefile').read_text()
        fast = make.split('\nverify-fast:', 1)[1].split('\nverify:', 1)[0]
        before_branch = fast.split('if [ -z "$$status" ]', 1)[0]
        self.assertIn('--changed-paths=$$list', before_branch)
        self.assertIn('git ls-files --others --exclude-standard', before_branch)
        self.assertNotIn(': > "$$list"', fast)
        self.assertEqual(before_branch.split('label git-status', 1)[1].count('exit 1; }'), 3)
        self.assertNotIn('2>/dev/null', before_branch)

    def test_one_exit_trap_removes_the_verdict_and_the_path_list(self):
        make = (INDEX.parents[2] / 'Makefile').read_text()
        fast = make.split('\nverify-fast:', 1)[1].split('\nverify:', 1)[0]
        self.assertEqual(fast.count("' EXIT;"), 1)
        trap = fast.split("trap '", 1)[1].split("' EXIT", 1)[0]
        self.assertIn('.fast.verdict', trap)
        self.assertIn('"$$list"', trap)
        self.assertIn('exit "$$status"', trap)
        self.assertEqual(fast.count('list=$$('), 1)
        self.assertLess(fast.index('list=$$('), fast.index("trap '"))

    def test_both_python_test_lanes_receive_the_changed_paths(self):
        source = INDEX.read_text()
        self.assertEqual(source.count("'--changed-paths', CHANGED_PATHS_FILE"), 2)
        self.assertIn('this.ciTests(source, runId, sizing.cargoJobs, changedPaths)', source)


class RustLaneWiringTests(unittest.TestCase):
    def setUp(self):
        self.source = INDEX.read_text()

    def test_ci_tool_tests_run_in_parallel_beside_cargo(self):
        self.assertIn("const PARALLEL_UNITTEST = 'tools/ci/parallel_unittest.py'", self.source)
        self.assertRegex(self.source, r"private async ciToolTestsBody\([^\n]*\n[^\n]*\n\s*\.withFile\(CHANGED_PATHS_FILE, changedPaths \?\? emptyChangedPaths\(\)\)\n\s*\.withExec\(\['python3', "
                                      r"PARALLEL_UNITTEST, 'run', '--start', CI_TOOL_TESTS, "
                                      r"'--jobs', String\(CI_TOOL_TEST_WORKERS\), '--changed-paths', CHANGED_PATHS_FILE\]\)")
        lanes = re.search(r'const rustSubLanes = \[(.*?)\n\s*\]', self.source, re.S)
        self.assertIsNotNone(lanes)
        names = re.findall(r"name: '(\w+)'", lanes.group(1))
        self.assertEqual(names, ['fmt', 'ciToolTests', 'cargo'])
        self.assertIn('rust: () => verifyLanes(rustSubLanes, '
                      '{ maxConcurrent: rustSubLanes.length, reportAll: true, timeoutMs })', self.source)

    def test_rust_chain_no_longer_runs_tool_tests_serially(self):
        self.assertNotIn("'unittest', 'discover', '-s', 'tools/ci/tests'", self.source)
        self.assertEqual(self.source.count('PARALLEL_UNITTEST'), 3)


if __name__ == '__main__':
    unittest.main()
