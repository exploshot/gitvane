import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
MAKE = shutil.which('make')
EXPECTED_RETRY_ATTEMPTS = 2
EXPECTED_ABSENT_FAILURE_ATTEMPTS = 2
MAKE_RECIPE_FAILURE_STATUS = 2
GATE_LOCK_TEST_TIMEOUT_SECONDS = 10


class GateLockTests(unittest.TestCase):
    def run_gate_lock(self, lock, wait, mkdir_script=None, extra_environment=None):
        with tempfile.TemporaryDirectory() as temporary:
            bin_dir = Path(temporary) / 'bin'
            bin_dir.mkdir()
            nix = bin_dir / 'nix'
            nix.touch()
            nix.chmod(0o755)
            if mkdir_script is not None:
                mkdir = bin_dir / 'mkdir'
                mkdir.write_text(mkdir_script)
                mkdir.chmod(0o755)
            environment = os.environ.copy()
            environment['PATH'] = f'{bin_dir}{os.pathsep}{environment["PATH"]}'
            if extra_environment is not None:
                environment.update(extra_environment)
            return subprocess.run(
                [
                    MAKE,
                    '--no-print-directory',
                    '-f',
                    str(ROOT / 'Makefile'),
                    'gate-lock-acquire',
                    f'GATE_LOCK={lock}',
                    f'GATE_RAW_LOG={Path(temporary) / "gate.raw.log"}',
                    'DAGGER_ENGINE=gate-lock-test',
                    f'TE_GATE_LOCK_WAIT={wait}',
                ],
                cwd=ROOT,
                env=environment,
                capture_output=True,
                text=True,
                timeout=GATE_LOCK_TEST_TIMEOUT_SECONDS,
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
            self.assertEqual(result.returncode, MAKE_RECIPE_FAILURE_STATUS)
            self.assertIn(
                f'another build/verification owns the lock at {lock}', result.stderr)

    def test_persistent_mkdir_failure_exhausts_absent_lock_retries(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            attempts = Path(temporary) / 'attempts'
            mkdir_script = '\n'.join([
                '#!/bin/sh',
                'printf "attempt\\n" >> "$GATE_LOCK_ATTEMPTS"',
                'printf "Operation not permitted\\n" >&2',
                'exit 1',
                '',
            ])
            result = self.run_gate_lock(
                lock,
                90,
                mkdir_script,
                {'GATE_LOCK_ATTEMPTS': str(attempts)},
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('failed to create lock', result.stderr)
            self.assertIn('Operation not permitted', result.stderr)
            self.assertIn(str(lock), result.stderr)
            self.assertNotIn(
                'another build/verification owns the lock', result.stderr)
            self.assertFalse(lock.exists())
            self.assertEqual(
                len(attempts.read_text().splitlines()),
                EXPECTED_ABSENT_FAILURE_ATTEMPTS,
            )

    def test_missing_lock_after_mkdir_failure_retries(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            lock.mkdir()
            marker = Path(temporary) / 'marker'
            attempts = Path(temporary) / 'attempts'
            mkdir_script = '\n'.join([
                '#!/bin/sh',
                'printf "attempt\\n" >> "$GATE_LOCK_ATTEMPTS"',
                'if [ ! -e "$GATE_LOCK_RACE_MARKER" ]; then',
                '  : > "$GATE_LOCK_RACE_MARKER"',
                '  rmdir "$1"',
                '  printf "File exists\\n" >&2',
                '  exit 1',
                'fi',
                'exec "$REAL_MKDIR" "$@"',
                '',
            ])
            result = self.run_gate_lock(
                lock,
                90,
                mkdir_script,
                {
                    'GATE_LOCK_ATTEMPTS': str(attempts),
                    'GATE_LOCK_RACE_MARKER': str(marker),
                    'REAL_MKDIR': shutil.which('mkdir'),
                },
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(lock.is_dir())
            self.assertEqual(
                len(attempts.read_text().splitlines()), EXPECTED_RETRY_ATTEMPTS)
