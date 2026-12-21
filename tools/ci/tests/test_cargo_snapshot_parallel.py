from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import importlib.util
import os
import subprocess
import threading
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[1] / 'acceptance' / 'run_parallel.py'
SPEC = importlib.util.spec_from_file_location('run_parallel', SCRIPT)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError('Cargo snapshot parallel runner is unavailable')
RUNNER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RUNNER)


class CargoSnapshotParallelTests(unittest.TestCase):
    def test_discovery_runs_every_real_acceptance_case(self):
        names = RUNNER.test_names()
        self.assertGreater(len(names), 0)
        self.assertEqual(len(set(names)), len(names))
        self.assertTrue(all(name.startswith('cargo_snapshot_real.') and '.test_' in name
                            for name in names))

    def test_independent_acceptance_cases_start_concurrently(self):
        names = [f'case_{index}' for index in range(RUNNER.ACCEPTANCE_WORKERS)]
        self.assertGreater(len(names), 1)
        barrier = threading.Barrier(len(names), timeout=5)

        def invoke(name):
            barrier.wait()
            return name

        with patch.dict(os.environ, CARGO_BUILD_JOBS=str(RUNNER.ACCEPTANCE_WORKERS)):
            self.assertEqual(RUNNER.run_names(names, invoke), names)

    def test_one_job_lease_queues_acceptance_compiles(self):
        with patch.dict(os.environ, CARGO_BUILD_JOBS='1'), \
                patch.object(RUNNER, 'ThreadPoolExecutor') as executor:
            executor.return_value.__enter__.return_value.map.return_value = ['case']
            self.assertEqual(RUNNER.run_names(['case'], str), ['case'])
        executor.assert_called_once_with(max_workers=1)

    def test_a_failed_case_fails_the_combined_result(self):
        names = ['first', 'second']
        self.assertGreater(len(names), 0)
        results = [
            subprocess.CompletedProcess([], 0, 'first passed\n', ''),
            subprocess.CompletedProcess([], 1, '', 'second failed\n'),
        ]
        output = StringIO()
        errors = StringIO()
        with patch.object(RUNNER, 'test_names', return_value=names), \
             patch.object(RUNNER, 'run_names', return_value=results), \
             redirect_stdout(output), redirect_stderr(errors):
            self.assertEqual(RUNNER.main(), 1)
        self.assertIn('first passed', output.getvalue())
        self.assertIn('second failed', errors.getvalue())


if __name__ == '__main__':
    unittest.main()
