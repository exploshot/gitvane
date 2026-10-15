import contextlib
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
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
            gate.owner_file(lock).write_text(f'{os.getpid()} first\n')
            output = io.StringIO()
            with contextlib.redirect_stderr(output):
                status = gate.acquire(self.arguments(lock, token='second'))
            self.assertEqual(status, BUSY_STATUS)
            self.assertIn(f'another build/verification owns the lock at {lock}', output.getvalue())

    def test_recent_ownerless_lock_remains_busy(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            lock.mkdir()
            output = io.StringIO()
            with contextlib.redirect_stderr(output):
                self.assertEqual(gate.acquire(self.arguments(lock)), BUSY_STATUS)
            self.assertTrue(lock.is_dir())
            self.assertIn(f'another build/verification owns the lock at {lock}', output.getvalue())

    def test_old_ownerless_evidence_lock_remains_busy(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            evidence = root / 'evidence.lock'
            evidence.mkdir()
            old = gate.time.time() - 60
            os.utime(evidence, (old, old))
            arguments = self.arguments(root / 'engine.lock')
            arguments.evidence_lock = evidence
            output = io.StringIO()
            with contextlib.redirect_stderr(output):
                self.assertEqual(gate.acquire(arguments), BUSY_STATUS)
            self.assertTrue(evidence.is_dir())
            self.assertFalse(Path(arguments.lock).exists())
            self.assertIn(f'another build/verification owns the lock at {evidence}', output.getvalue())

    def test_persistent_mkdir_failure_exhausts_absent_lock_retries(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            output = io.StringIO()
            with mock.patch.object(gate, 'rename_no_replace', side_effect=PermissionError('Operation not permitted')) as rename:
                with contextlib.redirect_stderr(output):
                    status = gate.acquire(self.arguments(lock, wait=90))
            self.assertEqual(status, 1)
            self.assertEqual(rename.call_count, MAX_ABSENT_FAILURES)
            self.assertIn('failed to create lock', output.getvalue())
            self.assertIn('Operation not permitted', output.getvalue())
            self.assertFalse(lock.exists())

    def test_missing_lock_after_publish_failure_retries(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            attempts = []
            real_rename = gate.rename_no_replace

            def rename(source, target):
                attempts.append(target)
                if len(attempts) == 1:
                    raise FileExistsError('File exists')
                return real_rename(source, target)

            with mock.patch.object(gate, 'rename_no_replace', side_effect=rename):
                self.assertEqual(gate.acquire(self.arguments(lock, wait=90)), 0)
            self.assertEqual(len(attempts), MAX_ABSENT_FAILURES)
            self.assertTrue(lock.is_dir())
            self.assertEqual(gate.release(self.arguments(lock)), 0)

    def test_paused_acquirer_cannot_overwrite_successor_owner(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'lock'
            paused = threading.Event()
            resume = threading.Event()
            real_rename = gate.rename_no_replace
            first = self.arguments(lock, token='first')
            second = self.arguments(lock, token='second')
            outcomes = []

            def rename(source, target):
                if gate.owner_file(source).read_text().split()[1] == 'first':
                    paused.set()
                    if not resume.wait(5):
                        raise TimeoutError('paused acquirer was not resumed')
                return real_rename(source, target)

            def acquire_first():
                with contextlib.redirect_stderr(io.StringIO()):
                    outcomes.append(gate.acquire(first))

            with mock.patch.object(gate, 'rename_no_replace', side_effect=rename):
                thread = threading.Thread(target=acquire_first)
                thread.start()
                try:
                    self.assertTrue(paused.wait(5))
                    self.assertEqual(gate.acquire(second), 0)
                    resume.set()
                    thread.join(5)
                    self.assertFalse(thread.is_alive())
                    self.assertEqual(outcomes, [BUSY_STATUS])
                    self.assertEqual(gate.owner_file(lock).read_text(), f'{second.pid} second\n')
                    self.assertEqual(gate.release(second), 0)
                finally:
                    resume.set()
                    thread.join(5)

    def test_evidence_lock_blocks_other_engine_in_same_worktree(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            evidence = root / 'evidence.lock'
            first = self.arguments(root / 'engine-one.lock', token='first')
            first.evidence_lock = evidence
            second = self.arguments(root / 'engine-two.lock', token='second')
            second.evidence_lock = evidence
            self.assertEqual(gate.acquire(first), 0)
            try:
                output = io.StringIO()
                with contextlib.redirect_stderr(output):
                    self.assertEqual(gate.acquire(second), BUSY_STATUS)
                self.assertIn(str(evidence), output.getvalue())
                self.assertFalse(Path(second.lock).exists())
            finally:
                self.assertEqual(gate.release(first), 0)
            self.assertEqual(gate.acquire(second), 0)
            self.assertTrue(Path(second.lock).is_dir())
            self.assertTrue(evidence.is_dir())
            self.assertEqual(gate.release(second), 0)
            self.assertFalse(evidence.exists())

    def test_engine_contention_releases_other_worktree_evidence_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            first = self.arguments(root / 'engine.lock', token='first')
            first.evidence_lock = root / 'first-evidence.lock'
            second = self.arguments(root / 'engine.lock', token='second')
            second.evidence_lock = root / 'second-evidence.lock'
            self.assertEqual(gate.acquire(first), 0)
            try:
                self.assertEqual(gate.acquire(second), BUSY_STATUS)
                self.assertFalse(second.evidence_lock.exists())
            finally:
                self.assertEqual(gate.release(first), 0)

    def test_supervised_process_is_recorded_on_both_locks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            arguments = self.arguments(root / 'engine.lock')
            arguments.evidence_lock = root / 'evidence.lock'
            arguments.log = root / 'gate.log'
            arguments.raw = root / 'gate.raw.log'
            arguments.silence_seconds = 5
            arguments.stream = False
            arguments.command = [sys.executable, '-c', 'print("fixture", flush=True)']
            self.assertEqual(gate.acquire(arguments), 0)
            try:
                self.assertEqual(gate.run(arguments), 0)
                selected_locks = sorted(root.glob('*.lock'))
                self.assertEqual(len(selected_locks), 2)
                groups = [gate.group_file(lock).read_text() for lock in selected_locks]
                self.assertEqual(len(set(groups)), 1)
            finally:
                self.assertEqual(gate.release(arguments), 0)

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
            self.assertIn('GATE_LOCK = $(shell python3 tools/ci/gate.py lock-path', makefile)
            self.assertIn('GATE_EVIDENCE_LOCK = $(shell git rev-parse --git-path gate.evidence.lock)', makefile)
            self.assertIn('gate.py acquire --lock "$(GATE_LOCK)"', makefile)
            self.assertIn('gate.py acquire --lock "$(GATE_LOCK)" --evidence-lock "$(GATE_EVIDENCE_LOCK)"', makefile)
            self.assertIn('gate.py release --lock "$(GATE_LOCK)" --evidence-lock "$(GATE_EVIDENCE_LOCK)"', makefile)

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
            evidence_paths = []
            for worktree in (first, second):
                result = subprocess.run(['git', 'rev-parse', '--git-path', 'gate.evidence.lock'],
                                        cwd=worktree, capture_output=True, text=True, check=True)
                evidence_paths.append(Path(result.stdout.strip()).resolve())
            self.assertEqual(len(evidence_paths), EXPECTED_WORKTREES)
            self.assertEqual(len(set(evidence_paths)), EXPECTED_WORKTREES)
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
