import argparse
import errno
import fcntl
import importlib.util
import io
import os
from pathlib import Path
import shlex
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock
from process_bounds import (LOAD_MARGIN_SECONDS, PROCESS_START_SECONDS, ceiling,
                            outlasting)


SOURCE = Path(__file__).resolve().parents[1] / 'gate.py'
ROOT = SOURCE.parents[2]
SPEC = importlib.util.spec_from_file_location('gate_lock_test', SOURCE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)
BUSY_STATUS = 17
WAIT_SECONDS = 1
HOLDER_SECONDS = 10
LOCK_HOLDER_SECONDS = outlasting(WAIT_SECONDS)
KILL_SILENCE_SECONDS = 1
HOLDER_READY_SIGNAL = 'holder-ready'
CHILD_READY_SIGNAL = 'child-ready'
ANCESTORS_READY_SIGNAL = 'ancestors-ready'
READ_CHUNK_BYTES = 65536
EXPECTED_WORKTREES = 3
EXPECTED_LOCK_FILES = 2
WRAPPER_SILENCE_SECONDS = 1.5
STARTUP_HEADROOM_FACTOR = 10
NESTED_LANE_START_DELAY_SECONDS = 0.3


def interpreter_start_seconds():
    started = time.monotonic()
    subprocess.run([sys.executable, '-c', 'pass'], timeout=PROCESS_START_SECONDS, check=True)
    return time.monotonic() - started


def startup_proven_silence(floor_seconds):
    return max(floor_seconds, interpreter_start_seconds() * STARTUP_HEADROOM_FACTOR)


class GateLockTests(unittest.TestCase):
    def test_lock_open_failure_reports_error_without_waiting(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            lock.mkdir()
            result = subprocess.run(self.command(lock, evidence, 90, 'true'),
                                    capture_output=True, text=True, timeout=PROCESS_START_SECONDS,
                                    check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(str(lock), result.stderr)
            self.assertNotIn('another build/verification owns the lock', result.stderr)

    def test_existing_advisory_lock_keeps_contention_message(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            holder = self.holder(lock, evidence)
            try:
                result = subprocess.run(self.command(lock, evidence, 0, 'true'),
                                        capture_output=True, text=True,
                                        timeout=PROCESS_START_SECONDS, check=False)
                self.assertEqual(result.returncode, BUSY_STATUS, result.stderr)
                self.assertIn(f'another build/verification owns the lock at {evidence}',
                              result.stderr)
            finally:
                self.finish(holder)

    def test_persistent_lock_open_failure_does_not_retry(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            args = argparse.Namespace(lock=str(lock), evidence_lock=str(evidence), wait=90,
                                      goal='verify-fast', command=['--', '-c', 'true'])
            original_open = gate.os.open
            attempted = []
            def deny(path, *options, **keywords):
                if path == str(lock):
                    attempted.append(path)
                    raise PermissionError(errno.EPERM, 'fixture denied', path)
                return original_open(path, *options, **keywords)
            with mock.patch.object(gate.os, 'open', side_effect=deny):
                with mock.patch.object(gate.sys, 'stderr', new_callable=io.StringIO) as output:
                    self.assertEqual(gate.locked_shell(args), 1)
            self.assertEqual(attempted, [str(lock)])
            self.assertIn('fixture denied', output.getvalue())
            self.assertFalse(lock.exists())

    def test_missing_advisory_lock_is_created_atomically(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            self.assertFalse(lock.exists())
            result = subprocess.run(self.command(lock, evidence, 0, 'true'),
                                    capture_output=True, text=True,
                                    timeout=PROCESS_START_SECONDS, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(lock.is_file())
            self.assertTrue(evidence.is_file())

    def make_fixture(self, root):
        shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
        (root / 'tools/ci').mkdir(parents=True)
        for name in ('gate.py', 'read_dagger_var.py'):
            shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
        subprocess.run(['git', 'init', '-q', str(root)], check=True)

    def command(self, lock, evidence, wait, script, goal='verify-fast', silence_seconds=None,
                log=None):
        silence = (['--silence-seconds', str(silence_seconds)]
                   if silence_seconds is not None else [])
        selected_log = ['--log', str(log)] if log is not None else []
        return [sys.executable, str(SOURCE), 'locked-shell', '--lock', str(lock),
                '--evidence-lock', str(evidence), '--wait', str(wait), '--goal', goal,
                *silence, *selected_log, '--', '-eu', '-o', 'pipefail', '-c', script]

    def test_silent_locked_shell_kills_group_marks_red_and_releases_locks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            marker = root / 'child.pid'
            silence = startup_proven_silence(KILL_SILENCE_SECONDS)
            child = ('import os,pathlib,signal,sys,time; '
                     'pathlib.Path(sys.argv[1]).write_text(str(os.getpid())); '
                     'signal.signal(signal.SIGTERM, lambda *_: sys.exit(0)); '
                     f'time.sleep({outlasting(silence)})')
            script = shlex.join([sys.executable, '-c', child, str(marker)])
            started = time.monotonic()
            result = subprocess.run(self.command(lock, evidence, 0, script,
                                                 silence_seconds=silence),
                                    cwd=root, capture_output=True, text=True,
                                    timeout=PROCESS_START_SECONDS, check=False)
            elapsed = time.monotonic() - started
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertLess(elapsed, ceiling(silence))
            self.assertTrue(marker.exists())
            self.assertFalse(gate.group_alive(int(marker.read_text())))
            self.assertEqual((root / f'{lock.name}.verdict.log').read_text().splitlines()[0],
                             gate.RED)
            self.assertIn('No command output', result.stderr)
            self.assertEqual(result.stderr.count('gate-silence: GATE RED:'), 1)
            self.assertEqual(len((root / f'{lock.name}.verdict.log').read_text().splitlines()), 2)
            acquired = subprocess.run(self.command(lock, evidence, 0, 'true'),
                                      cwd=root, capture_output=True, text=True,
                                      timeout=PROCESS_START_SECONDS, check=False)
            self.assertEqual(acquired.returncode, 0, acquired.stderr)

    def test_wrapper_timeout_stops_nested_lane_session_and_releases_both_locks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            marker = root / 'lane-child.pid'
            wrapper_silence = startup_proven_silence(WRAPPER_SILENCE_SECONDS)
            child = (
                'import os,pathlib,signal,sys,time; '
                'paths=[pathlib.Path(value) for value in sys.argv[2:]]; '
                'locks={(path.stat().st_dev,path.stat().st_ino) for path in paths}; '
                'fds=[int(value) for value in os.environ["GATE_INHERITED_FDS"].split(",")]; '
                'found=sum((os.fstat(fd).st_dev,os.fstat(fd).st_ino) in locks '
                'for fd in fds if os.path.exists(f"/dev/fd/{fd}")); '
                'pathlib.Path(sys.argv[1]).write_text(f"{os.getpid()} {found}"); '
                'signal.signal(signal.SIGTERM, signal.SIG_IGN); '
                'time.sleep(30)'
            )
            lane = [sys.executable, str(SOURCE), 'lane', '--silence-seconds',
                    str(wrapper_silence + LOAD_MARGIN_SECONDS),
                    '--', sys.executable, '-c', child, str(marker), str(lock), str(evidence)]
            script = f'sleep {NESTED_LANE_START_DELAY_SECONDS}; {shlex.join(lane)}'
            result = subprocess.run(self.command(lock, evidence, 0, script,
                                                 silence_seconds=wrapper_silence),
                                    cwd=root, capture_output=True, text=True,
                                    timeout=PROCESS_START_SECONDS, check=False)
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertTrue(marker.exists())
            child_pid, inherited_locks = map(int, marker.read_text().split())
            self.assertEqual(inherited_locks, 0)
            self.assertFalse(gate.group_alive(child_pid))
            self.assertIn('No command output', result.stderr)
            self.assertEqual(result.stderr.count('gate-silence: GATE RED:'), 1)
            verdict_lines = (root / f'{lock.name}.verdict.log').read_text().splitlines()
            self.assertEqual(verdict_lines[0], gate.RED)
            self.assertEqual(len(verdict_lines), 2)
            for path in (evidence, lock):
                with path.open('rb') as stream:
                    fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_closed_session_registry_prevents_late_child_exec(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sessions = root / 'sessions'
            sessions.touch()
            marker = root / 'child-ran'
            child = ['session-exec', '--sessions', str(sessions), '--', sys.executable,
                     '-c', 'import pathlib,sys; pathlib.Path(sys.argv[1]).touch()',
                     str(marker)]
            blocked = subprocess.run([sys.executable, str(SOURCE), *child],
                                     capture_output=True, text=True, check=False)
            self.assertEqual(blocked.returncode, 0, blocked.stderr)
            self.assertTrue(marker.exists())
            registered = sessions.read_text().splitlines()
            self.assertEqual(len(registered), 1)
            self.assertGreater(int(registered[0]), 0)
            marker.unlink()
            gate.stop_registered_sessions(sessions, close=True)
            late = subprocess.run([sys.executable, str(SOURCE), *child],
                                  capture_output=True, text=True, check=False)
            self.assertEqual(late.returncode, 1, late.stderr)
            self.assertFalse(marker.exists())
            self.assertEqual(sessions.read_text().splitlines()[-1], 'closed')
            racing = root / 'racing'
            racing.touch()
            descriptor = os.open(racing, os.O_RDWR)
            process = None
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX)
                racing_child = [sys.executable, str(SOURCE), 'session-exec',
                                '--sessions', str(racing), '--', sys.executable,
                                '-c', 'import pathlib,sys; pathlib.Path(sys.argv[1]).touch()',
                                str(marker)]
                process = subprocess.Popen(racing_child, stdout=subprocess.PIPE,
                                           stderr=subprocess.PIPE, text=True)
                os.write(descriptor, b'closed\n')
                fcntl.flock(descriptor, fcntl.LOCK_UN)
                _, stderr = process.communicate(timeout=PROCESS_START_SECONDS)
                self.assertEqual(process.returncode, 1, stderr)
                self.assertFalse(marker.exists())
                self.assertEqual(racing.read_text().splitlines(), ['closed'])
            finally:
                os.close(descriptor)
                if process is not None and process.poll() is None:
                    process.kill()
                    process.wait(timeout=PROCESS_START_SECONDS)

    def holder(self, lock, evidence, cwd=None):
        script = f'echo {HOLDER_READY_SIGNAL}; sleep {LOCK_HOLDER_SECONDS}'
        process, _ = self.launch(self.command(lock, evidence, 0, script), (HOLDER_READY_SIGNAL,),
                                 cwd=cwd)
        return process

    def launch(self, command, expected, cwd=None):
        process = subprocess.Popen(command, cwd=cwd, stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE)
        seen = {}
        output = b''
        errors = b''
        deadline = time.monotonic() + PROCESS_START_SECONDS
        with selectors.DefaultSelector() as selector:
            selector.register(process.stdout, selectors.EVENT_READ, 'stdout')
            selector.register(process.stderr, selectors.EVENT_READ, 'stderr')
            while len(seen) < len(expected) and selector.get_map():
                remaining = deadline - time.monotonic()
                events = selector.select(timeout=remaining) if remaining > 0 else []
                if not events:
                    break
                for key, _ in events:
                    chunk = os.read(key.fileobj.fileno(), READ_CHUNK_BYTES)
                    if not chunk:
                        selector.unregister(key.fileobj)
                    elif key.data == 'stdout':
                        output += chunk
                    else:
                        errors += chunk
                for line in output.decode(errors='replace').split('\n')[:-1]:
                    prefix, _, rest = line.partition(' ')
                    if prefix in expected:
                        seen[prefix] = rest
        if len(seen) < len(expected):
            still_running = process.poll() is None
            if still_running:
                process.kill()
            returncode = process.wait(timeout=PROCESS_START_SECONDS)
            try:
                errors += self.available(process.stderr)
            finally:
                self.close(process)
            self.fail(f'holder never signalled readiness: returncode={returncode} '
                      f'still_running={still_running} stdout={output!r} stderr={errors!r}')
        return process, seen

    def available(self, stream):
        os.set_blocking(stream.fileno(), False)
        return stream.read() or b''

    def close(self, process):
        for stream in (process.stdout, process.stderr):
            if stream is not None:
                stream.close()

    def finish(self, process):
        if process.poll() is None:
            process.kill()
        process.wait(timeout=PROCESS_START_SECONDS)
        self.close(process)

    def test_two_processes_wait_then_refuse_within_deadline(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            log = root / 'gate.log'
            holder = self.holder(lock, evidence, cwd=root)
            try:
                selected = list(root.glob('*.lock'))
                self.assertEqual(len(selected), EXPECTED_LOCK_FILES)
                start = time.monotonic()
                blocked = subprocess.run(self.command(lock, evidence, WAIT_SECONDS, 'true',
                                                      silence_seconds=0.1, log=log),
                                         cwd=root, capture_output=True, text=True,
                                         check=False)
                elapsed = time.monotonic() - start
                self.assertEqual(blocked.returncode, BUSY_STATUS, blocked.stderr)
                self.assertGreaterEqual(elapsed, WAIT_SECONDS)
                self.assertLess(elapsed, ceiling(WAIT_SECONDS))
                self.assertIn('busy after 1s', blocked.stderr)
                self.assertFalse(log.exists())
                self.assertFalse((root / '.gate.fast.sha').exists())
                self.assertEqual(len(list(root.glob('*.lock'))), EXPECTED_LOCK_FILES)
            finally:
                self.finish(holder)

    def test_sigkill_releases_both_locks_despite_surviving_lane_child(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            command = [sys.executable, str(SOURCE), 'run', '--log', str(root / 'gate.log'),
                       '--raw', str(root / 'raw.log'), '--silence-seconds',
                       str(HOLDER_SECONDS * 2), '--stream', '--', sys.executable, '-c',
                       f'import os, time; '
                       f'print("{CHILD_READY_SIGNAL}", os.getpid(), flush=True); '
                       f'time.sleep({HOLDER_SECONDS})']
            script = (f'{shlex.join(command)} & supervisor=$!; '
                      f'echo {ANCESTORS_READY_SIGNAL} "$$" "$supervisor"; wait')
            holder, ready = self.launch(self.command(lock, evidence, 0, script),
                                        (CHILD_READY_SIGNAL, ANCESTORS_READY_SIGNAL))
            child_pid = None
            try:
                child_pid = int(ready[CHILD_READY_SIGNAL])
                shell_pid, supervisor_pid = map(int, ready[ANCESTORS_READY_SIGNAL].split())
                self.assertEqual(len({shell_pid, supervisor_pid, holder.pid}), 3)
                selected = list(root.glob('*.lock'))
                self.assertEqual(len(selected), EXPECTED_LOCK_FILES)
                identities = {path: path.stat().st_ino for path in selected}
                holder.send_signal(signal.SIGKILL)
                holder.wait(timeout=PROCESS_START_SECONDS)
                os.kill(shell_pid, signal.SIGKILL)
                os.kill(supervisor_pid, signal.SIGKILL)
                self.assertTrue(gate.alive(child_pid))
                acquired = subprocess.run(self.command(lock, evidence, 0, 'true'),
                                          capture_output=True, text=True, check=False)
                self.assertEqual(acquired.returncode, 0, acquired.stderr)
                self.assertEqual({path: path.stat().st_ino for path in selected}, identities)
            finally:
                if child_pid is not None:
                    try:
                        os.kill(child_pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                self.finish(holder)

    def test_sigkill_keeps_both_locks_until_child_exits(self):
        self.test_sigkill_releases_both_locks_despite_surviving_lane_child()

    def test_child_process_cannot_keep_lock_after_holder_exits(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            started = subprocess.run(self.command(lock, evidence, 0,
                                                 'sleep 2 </dev/null >/dev/null 2>&1 &'),
                                     capture_output=True, text=True, check=False)
            self.assertEqual(started.returncode, 0, started.stderr)
            self.assertEqual(len(list(root.glob('*.lock'))), EXPECTED_LOCK_FILES)
            acquired = subprocess.run(self.command(lock, evidence, 0, 'true'),
                                      capture_output=True, text=True, check=False)
            self.assertEqual(acquired.returncode, 0, acquired.stderr)

    def test_reaped_leader_permission_error_counts_as_stopped(self):
        denied = PermissionError(errno.EPERM, 'zombie process group')
        cases = ((denied, None), (None, denied))
        self.assertEqual(len(cases), 2)
        for signals in cases:
            with self.subTest(signals=signals):
                group = mock.Mock(pid=123)
                group.poll.return_value = 0
                group.wait.return_value = 0
                with mock.patch.object(gate.os, 'killpg', side_effect=signals) as kill:
                    gate.stop(group)
                self.assertEqual(kill.call_count, 2)
                group.wait.assert_called()

    def test_active_group_permission_error_fails_and_releases_locks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            lock = root / 'engine.lock'
            evidence = root / 'evidence.lock'
            args = argparse.Namespace(lock=str(lock), evidence_lock=str(evidence), wait=0,
                                      goal='verify-fast', silence_seconds=0.1,
                                      command=['--', '-c', 'sleep 30'])
            denied = PermissionError(errno.EPERM, 'active process group')
            groups = []

            def denied_stop(group, **_kwargs):
                groups.append(group.pid)
                try:
                    os.killpg(group.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                group.wait(timeout=PROCESS_START_SECONDS)
                raise denied

            with mock.patch.object(gate, 'stop', side_effect=denied_stop):
                with mock.patch.object(gate.sys, 'stderr', new_callable=io.StringIO) as output:
                    self.assertEqual(gate.locked_shell(args), 1)
            self.assertTrue(groups)
            self.assertEqual(set(groups), {groups[0]})
            self.assertIn(f'gate-lock: failed to stop process group {groups[0]}:',
                          output.getvalue())
            self.assertNotIn('Traceback', output.getvalue())
            self.assertEqual(len(list(root.glob('*.lock'))), EXPECTED_LOCK_FILES)
            for path in (evidence, lock):
                with path.open('rb') as stream:
                    fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_make_override_cannot_select_another_engine_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_fixture(root)
            probe = root / 'probe.mk'
            probe.write_text('print-gate-lock:\n\t@printf "%s\\n" "$(GATE_LOCK)"\n')
            engine = 'tcp://fixture.invalid:1234'
            expected = subprocess.run([sys.executable, str(SOURCE), 'lock-path',
                                       '--engine', engine, '--docker-host', ''], cwd=root,
                                      capture_output=True, text=True, check=True).stdout.strip()
            override = str(root / 'other.lock')
            cases = (
                ({'GATE_LOCK': override}, ()),
                ({}, (f'GATE_LOCK={override}',)),
            )
            self.assertEqual(len(cases), 2)
            for environment_override, variables in cases:
                with self.subTest(variables=variables):
                    result = subprocess.run(['make', '--silent', '-e', '-f', 'Makefile',
                                             '-f', str(probe), 'print-gate-lock',
                                             f'DAGGER_ENGINE={engine}', 'DAGGER_DOCKER_HOST=',
                                             *variables],
                                            cwd=root, env={**os.environ, **environment_override},
                                            capture_output=True, text=True, check=False)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout.strip(), expected)
                    self.assertNotEqual(result.stdout.strip(), override)

    def test_make_override_cannot_select_another_evidence_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_fixture(root)
            probe = root / 'probe.mk'
            probe.write_text('print-evidence-lock:\n\t@printf "%s\\n" "$(GATE_EVIDENCE_LOCK)"\n')
            expected = subprocess.run(['git', 'rev-parse', '--git-path', 'gate.evidence.lock'],
                                      cwd=root, capture_output=True, text=True,
                                      check=True).stdout.strip()
            override = str(root / 'other.lock')
            cases = (
                ({'GATE_EVIDENCE_LOCK': override}, ()),
                ({}, (f'GATE_EVIDENCE_LOCK={override}',)),
            )
            self.assertEqual(len(cases), 2)
            for environment_override, variables in cases:
                with self.subTest(variables=variables):
                    result = subprocess.run(['make', '--silent', '-e', '-f', 'Makefile',
                                             '-f', str(probe), 'print-evidence-lock',
                                             'DAGGER_ENGINE=tcp://fixture.invalid:1234',
                                             *variables], cwd=root,
                                            env={**os.environ, **environment_override},
                                            capture_output=True, text=True, check=False)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout.strip(), expected)
                    self.assertNotEqual(result.stdout.strip(), override)

    def test_linked_worktrees_contend_on_shared_engine_lock(self):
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
            worktrees = {Path(line.removeprefix('worktree ')).resolve()
                         for line in listing.stdout.splitlines() if line.startswith('worktree ')}
            self.assertEqual(len(worktrees), EXPECTED_WORKTREES)
            self.assertEqual(worktrees, {repository.resolve(), first.resolve(), second.resolve()})

            def path(cwd, engine):
                result = subprocess.run([sys.executable, str(SOURCE), 'lock-path', '--engine', engine,
                                         '--docker-host', 'ssh://host'], cwd=cwd,
                                        capture_output=True, text=True, check=True)
                return Path(result.stdout.strip())

            shared = path(first, 'docker-container://engine')
            self.assertEqual(shared, path(second, 'docker-container://engine'))
            self.assertEqual(shared.parent, (repository / '.git').resolve())
            other = path(second, 'docker-container://other-engine')
            self.assertNotEqual(shared, other)
            evidence_paths = []
            for worktree in (first, second):
                result = subprocess.run(['git', 'rev-parse', '--git-path', 'gate.evidence.lock'],
                                        cwd=worktree, capture_output=True, text=True, check=True)
                evidence_paths.append(Path(result.stdout.strip()).resolve())
            self.assertEqual(len(evidence_paths), 2)
            self.assertEqual(len(set(evidence_paths)), 2)
            holder = self.holder(shared, evidence_paths[0], cwd=first)
            try:
                blocked = subprocess.run(self.command(shared, evidence_paths[1], WAIT_SECONDS,
                                                      'true'), cwd=second, capture_output=True,
                                         text=True, check=False)
                self.assertEqual(blocked.returncode, BUSY_STATUS, blocked.stderr)
                separate = subprocess.run(self.command(other, evidence_paths[1], 0, 'true'),
                                          cwd=second, capture_output=True, text=True, check=False)
                self.assertEqual(separate.returncode, 0, separate.stderr)
            finally:
                self.finish(holder)

    def test_makefile_guards_each_gate_recipe(self):
        makefile = (ROOT / 'Makefile').read_text()
        guarded = makefile.split('GATED_TARGETS := ', 1)[1].split('\n', 1)[0].split()
        self.assertGreater(len(guarded), 0)
        self.assertEqual(len(guarded), len(set(guarded)))
        self.assertIn('gate-wrapped:\n\t@python3 $(GATE_SCRIPT) locked-shell', makefile)
        self.assertNotIn('GATE_LOCK_HELD', makefile)
        self.assertIn('$(GATE_SCRIPT) lock-held --lock', makefile)

    def test_environment_flag_does_not_bypass_make_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            environment = os.environ.copy()
            environment['GATE_LOCK_HELD'] = '1'
            result = subprocess.run([sys.executable, str(SOURCE), 'lock-held',
                                     '--lock', str(root / 'engine.lock'),
                                     '--evidence-lock', str(root / 'evidence.lock')],
                                    env=environment, capture_output=True, text=True,
                                    check=False)
            self.assertNotEqual(result.returncode, 0)

    def test_inherited_descriptors_validate_both_locks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            evidence = root / 'evidence.lock'
            lock = root / 'engine.lock'
            descriptors = [os.open(path, os.O_RDWR | os.O_CREAT, 0o600)
                           for path in (evidence, lock)]
            try:
                identity = f'{os.getpid()}:fixture'
                for descriptor in descriptors:
                    fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    os.write(descriptor, f'owner={identity}\n'.encode())
                environment = os.environ.copy()
                environment['GATE_LOCK_OWNER'] = identity
                environment.pop('GATE_INHERITED_FDS', None)
                result = subprocess.run([sys.executable, str(SOURCE), 'lock-held',
                                         '--lock', str(lock), '--evidence-lock', str(evidence)],
                                        env=environment,
                                        capture_output=True, text=True, check=False)
                self.assertEqual(result.returncode, 0, result.stderr)
                fd_cases = ('999999,999998', '1,2')
                checked = 0
                for inherited in fd_cases:
                    with self.subTest(inherited=inherited):
                        environment['GATE_INHERITED_FDS'] = inherited
                        result = subprocess.run([sys.executable, str(SOURCE), 'lock-held',
                                                 '--lock', str(lock),
                                                 '--evidence-lock', str(evidence)],
                                                env=environment,
                                                capture_output=True, text=True, check=False)
                        self.assertEqual(result.returncode, 0, result.stderr)
                        checked += 1
                self.assertGreater(checked, 1)
            finally:
                for descriptor in descriptors:
                    os.close(descriptor)

    def test_unlocked_inherited_descriptor_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            paths = (root / 'evidence.lock', root / 'engine.lock')
            self.assertEqual(len(paths), EXPECTED_LOCK_FILES)
            descriptors = [os.open(path, os.O_RDWR | os.O_CREAT, 0o600) for path in paths]
            try:
                identity = f'{os.getpid()}:fixture'
                for descriptor in descriptors:
                    os.write(descriptor, f'owner={identity}\n'.encode())
                environment = os.environ.copy()
                environment['GATE_LOCK_OWNER'] = identity
                environment['GATE_INHERITED_FDS'] = ','.join(map(str, descriptors))
                for unlocked_index in range(len(descriptors)):
                    with self.subTest(unlocked_index=unlocked_index):
                        held_index = 1 - unlocked_index
                        fcntl.flock(descriptors[held_index], fcntl.LOCK_EX | fcntl.LOCK_NB)
                        result = subprocess.run([sys.executable, str(SOURCE), 'lock-held',
                                                 '--lock', str(paths[1]),
                                                 '--evidence-lock', str(paths[0])],
                                                env=environment,
                                                capture_output=True, text=True, check=False)
                        self.assertEqual(result.returncode, 1, result.stderr)
                        self.assertIn(f'owner does not hold {paths[unlocked_index]}',
                                      result.stderr)
                        with paths[unlocked_index].open('r+b') as independent:
                            fcntl.flock(independent, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        fcntl.flock(descriptors[held_index], fcntl.LOCK_UN)
                with paths[0].open('r+b') as external:
                    fcntl.flock(external, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    environment['GATE_LOCK_OWNER'] = f'{os.getpid()}:wrong'
                    result = subprocess.run([sys.executable, str(SOURCE), 'lock-held',
                                             '--lock', str(paths[1]),
                                             '--evidence-lock', str(paths[0])],
                                            env=environment,
                                            capture_output=True, text=True, check=False)
                    self.assertEqual(result.returncode, 1, result.stderr)
                    self.assertIn(f'owner identity does not match {paths[0]}', result.stderr)
            finally:
                for descriptor in descriptors:
                    os.close(descriptor)


if __name__ == '__main__':
    unittest.main()
