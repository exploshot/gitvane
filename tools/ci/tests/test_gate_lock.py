import contextlib
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock


SOURCE = Path(__file__).resolve().parents[1] / 'gate.py'
SPEC = importlib.util.spec_from_file_location('gate_lock', SOURCE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)
MAX_ABSENT_FAILURES = 2
EXPECTED_WORKTREES = 2
BUSY_STATUS = 17


class Arguments:
    def __init__(self, **values):
        self.__dict__.update(values)


class GateLockTests(unittest.TestCase):
    def arguments(self, lock, wait=0, token='first'):
        return Arguments(lock=lock, pid=os.getpid(), token=token, wait=wait, goal='verify-fast')

    def test_file_at_lock_path_reports_error_without_waiting(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            lock.write_text('occupied by a file')
            output = io.StringIO()
            with contextlib.redirect_stderr(output):
                status = gate.acquire(self.arguments(lock, wait=90))
            self.assertEqual(status, 1)
            self.assertIn('File exists', output.getvalue())
            self.assertIn(str(lock), output.getvalue())
            self.assertNotIn('another build/verification owns the lock', output.getvalue())

    def test_existing_lock_directory_keeps_contention_message(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            lock.mkdir()
            gate.owner(self.arguments(lock))
            output = io.StringIO()
            with contextlib.redirect_stderr(output):
                status = gate.acquire(self.arguments(lock, token='second'))
            self.assertEqual(status, BUSY_STATUS)
            self.assertIn(f'another build/verification owns the lock at {lock}', output.getvalue())

    def test_persistent_mkdir_failure_exhausts_absent_lock_retries(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            output = io.StringIO()
            with mock.patch.object(gate.Path, 'mkdir', side_effect=PermissionError('Operation not permitted')) as mkdir:
                with contextlib.redirect_stderr(output):
                    status = gate.acquire(self.arguments(lock, wait=90))
            self.assertEqual(status, 1)
            self.assertEqual(mkdir.call_count, MAX_ABSENT_FAILURES)
            self.assertIn('failed to create lock', output.getvalue())
            self.assertIn('Operation not permitted', output.getvalue())
            self.assertFalse(lock.exists())

    def test_missing_lock_after_mkdir_failure_retries(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            lock.mkdir()
            attempts = []
            real_mkdir = Path.mkdir

            def mkdir(path):
                attempts.append(path)
                if len(attempts) == 1:
                    lock.rmdir()
                    raise FileExistsError('File exists')
                return real_mkdir(path)

            with mock.patch.object(gate.Path, 'mkdir', autospec=True, side_effect=mkdir):
                self.assertEqual(gate.acquire(self.arguments(lock, wait=90)), 0)
            self.assertEqual(len(attempts), MAX_ABSENT_FAILURES)
            self.assertTrue(lock.is_dir())
            self.assertEqual(gate.release(self.arguments(lock)), 0)

    def test_linked_worktrees_share_engine_lock_and_other_engine_proceeds(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            repository = root / 'repository'
            first = root / 'first'
            second = root / 'second'
            subprocess.run(['git', 'init', '-q', str(repository)], check=True)
            subprocess.run(['git', '-C', str(repository), '-c', 'user.name=Gate Test',
                            '-c', 'user.email=gate@example.invalid', 'commit', '--allow-empty',
                            '-qm', 'initial'], check=True)
            for worktree in (first, second):
                subprocess.run(['git', '-C', str(repository), 'worktree', 'add', '--detach',
                                '-q', str(worktree)], check=True)
            listing = subprocess.run(['git', '-C', str(repository), 'worktree', 'list',
                                      '--porcelain'], capture_output=True, text=True, check=True)
            worktrees = {Path(line.removeprefix('worktree ')).resolve() for line in listing.stdout.splitlines()
                         if line.startswith('worktree ')}
            self.assertEqual(len(worktrees), EXPECTED_WORKTREES + 1)
            self.assertEqual(worktrees, {repository.resolve(), first.resolve(), second.resolve()})

            makefile = (SOURCE.parents[2] / 'Makefile').read_text()
            self.assertIn('GATE_LOCK := $(shell python3 tools/ci/gate.py lock-path', makefile)
            self.assertIn('gate.py acquire --lock "$(GATE_LOCK)"', makefile)

            def run(cwd, *arguments):
                return subprocess.run([sys.executable, str(SOURCE), *arguments], cwd=cwd,
                                      capture_output=True, text=True, check=False)

            def path(cwd, engine, docker_host=''):
                result = run(cwd, 'lock-path', '--engine', engine, '--docker-host', docker_host)
                self.assertEqual(result.returncode, 0, result.stderr)
                return Path(result.stdout.strip())

            shared = path(first, 'docker-container://engine', 'ssh://host')
            self.assertEqual(shared, path(second, 'docker-container://engine', 'ssh://host'))
            self.assertEqual(shared, path(repository, 'docker-container://engine', 'ssh://host'))
            self.assertEqual(shared.parent, (repository / '.git').resolve())
            other = path(second, 'docker-container://other-engine', 'ssh://host')
            self.assertNotEqual(shared, other)
            self.assertNotEqual(shared, path(second, 'docker-container://engine', 'ssh://other-host'))

            first_acquire = run(first, 'acquire', '--lock', str(shared), '--pid',
                                str(os.getpid()), '--token', 'first', '--wait', '0', '--goal', 'verify-fast')
            self.assertEqual(first_acquire.returncode, 0, first_acquire.stderr)
            try:
                blocked = run(second, 'acquire', '--lock', str(shared), '--pid',
                              str(os.getpid()), '--token', 'second', '--wait', '1', '--goal', 'verify-fast')
                self.assertEqual(blocked.returncode, BUSY_STATUS, blocked.stderr)
                self.assertIn('busy after 1s', blocked.stderr)
                separate = run(second, 'acquire', '--lock', str(other), '--pid',
                               str(os.getpid()), '--token', 'other', '--wait', '0', '--goal', 'verify-fast')
                self.assertEqual(separate.returncode, 0, separate.stderr)
                self.assertEqual(run(second, 'release', '--lock', str(other),
                                     '--token', 'other').returncode, 0)
            finally:
                self.assertEqual(run(first, 'release', '--lock', str(shared),
                                     '--token', 'first').returncode, 0)
