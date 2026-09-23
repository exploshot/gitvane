import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
MAKE = shutil.which('make')


class GateLockTests(unittest.TestCase):
    def run_gate_lock(self, lock, wait):
        with tempfile.TemporaryDirectory() as temporary:
            bin_dir = Path(temporary) / 'bin'
            bin_dir.mkdir()
            nix = bin_dir / 'nix'
            nix.touch()
            nix.chmod(0o755)
            environment = os.environ.copy()
            environment['PATH'] = f'{bin_dir}{os.pathsep}{environment["PATH"]}'
            return subprocess.run(
                [
                    MAKE,
                    '--no-print-directory',
                    '-f',
                    str(ROOT / 'Makefile'),
                    'gate-lock-acquire',
                    f'GATE_LOCK={lock}',
                    f'TE_GATE_LOCK_WAIT={wait}',
                ],
                cwd=ROOT,
                env=environment,
                capture_output=True,
                text=True,
                timeout=3,
                check=False,
            )

    def test_mkdir_failure_reports_error_without_waiting(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            lock.write_text('occupied by a file')
            result = self.run_gate_lock(lock, 90)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('File exists', result.stderr)
            self.assertIn(str(lock), result.stderr)
            self.assertNotIn(
                'another build/verification owns the lock', result.stderr)

    def test_existing_lock_directory_keeps_contention_message(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            lock.mkdir()
            result = self.run_gate_lock(lock, 0)
            self.assertEqual(result.returncode, 17)
            self.assertIn(
                f'another build/verification owns the lock at {lock}', result.stderr)
