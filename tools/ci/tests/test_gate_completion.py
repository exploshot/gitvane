import importlib.util
import io
import os
from pathlib import Path
import signal
import sys
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest import mock
from process_bounds import PROCESS_START_SECONDS, startup_proven_silence


SOURCE = Path(__file__).resolve().parents[1] / 'gate.py'
SPEC = importlib.util.spec_from_file_location('gate_completion', SOURCE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)
SILENCE_SECONDS = startup_proven_silence(0.5)
TEST_DEADLINE_SECONDS = PROCESS_START_SECONDS
GROUP_EXIT_POLL_SECONDS = 0.01
UNBOUNDED_SECONDS = 3600
FAKE_CLOCK_STEP_SECONDS = 10
POLL_SECONDS = 0.01
DRAIN_AFTER_SELECTS = 3
CHILD_SECONDS = 30
LATE_WRITE_SECONDS = 0.3
LATE_OUTPUT = b'late holder output'
OUTER_SILENCE_SECONDS = 30
POST_RUN_PROBE_DELAY_SECONDS = 5
DONE = '9 : Ci.packageTests DONE'


class GateCompletionTests(unittest.TestCase):
    def arguments(self, root, script, *values, **options):
        return SimpleNamespace(log=root / 'gate.log', raw=root / 'raw.log',
                               silence_seconds=SILENCE_SECONDS, stream=False,
                               preserve_stderr=True,
                               command=[sys.executable, '-c', script, *map(str, values)],
                               **options)

    def run_gate(self, args, check_group=False):
        def expired(_signum, _frame):
            raise TimeoutError('Regression command exceeded its wall deadline')

        previous = signal.signal(signal.SIGALRM, expired)
        timer = signal.setitimer(signal.ITIMER_REAL, TEST_DEADLINE_SECONDS)
        try:
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                result = gate.run(args)
            self.assertIsNotNone(args.process.poll())
            if check_group:
                self.assertFalse(gate.group_alive(args.process.pid))
            return result
        finally:
            signal.setitimer(signal.ITIMER_REAL, *timer)
            signal.signal(signal.SIGALRM, previous)
            if getattr(args, 'process', None) is not None:
                gate.stop(args.process, deadline=time.monotonic(), red_written=True)

    def pipe_holder(self, detached, busy=False, status=0, late=False):
        holder = ('import os,signal,time\n'
                  'signal.signal(signal.SIGTERM,signal.SIG_IGN)\n')
        if late:
            holder += f'time.sleep({LATE_WRITE_SECONDS}); os.write(1,{LATE_OUTPUT!r})\n'
        if busy:
            holder += 'while True:\n os.write(1,b"holder\\n"); time.sleep(0.01)\n'
        else:
            holder += f'time.sleep({CHILD_SECONDS})\n'
        return (
            'import pathlib,subprocess,sys\n'
            f'child=subprocess.Popen([sys.executable,"-c",{holder!r}],'
            f'start_new_session={detached!r})\n'
            'pathlib.Path(sys.argv[1]).write_text(str(child.pid))\n'
            f'print({DONE!r},flush=True)\n'
            'print("package stderr",file=sys.stderr,flush=True)\n'
            f'sys.exit({status})\n'
        )

    def exited_child(self):
        start_child = gate.start_child

        def started_and_exited(command, **options):
            process = start_child(command, **options)
            process.wait(timeout=PROCESS_START_SECONDS)
            return process

        return mock.patch.object(gate, 'start_child', started_and_exited)

    def stop_detached(self, marker):
        if marker.exists():
            try:
                os.killpg(int(marker.read_text()), signal.SIGKILL)
            except ProcessLookupError:
                pass

    def wait_for_group_exit(self, pgid):
        deadline = time.monotonic() + TEST_DEADLINE_SECONDS
        while gate.group_alive(pgid) and time.monotonic() < deadline:
            time.sleep(GROUP_EXIT_POLL_SECONDS)

    def assert_output(self, args):
        raw = args.raw.read_bytes()
        self.assertGreater(len(raw), 0)
        self.assertIn(DONE.encode(), raw)
        self.assertIn(b'package stderr', raw)
        self.assertFalse(args.timed_out)
        self.assertTrue(args.process.stdout.closed)
        self.assertTrue(args.process.stderr.closed)

    def test_successful_exit_stops_same_group_pipe_holder(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'holder.pid'
            args = self.arguments(root, self.pipe_holder(False), marker)
            with self.exited_child():
                self.assertEqual(self.run_gate(args), 0)
            self.assertTrue(marker.exists())
            self.assert_output(args)
            self.assertFalse(args.log.exists())
            self.wait_for_group_exit(args.process.pid)
            self.assertFalse(gate.group_alive(args.process.pid))

    def test_successful_exit_closes_detached_idle_pipes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'holder.pid'
            args = self.arguments(root, self.pipe_holder(True), marker)
            try:
                with self.exited_child():
                    self.assertEqual(self.run_gate(args), 0)
                self.assertTrue(marker.exists())
                self.assert_output(args)
                self.assertFalse(args.log.exists())
            finally:
                self.stop_detached(marker)

    def test_successful_exit_bounds_continuous_detached_output(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'holder.pid'
            args = self.arguments(root, self.pipe_holder(True, busy=True), marker)
            try:
                self.assertEqual(self.run_gate(args), 0)
                self.assertTrue(marker.exists())
                self.assert_output(args)
                self.assertIn(b'holder\n', args.raw.read_bytes())
                self.assertFalse(args.log.exists())
            finally:
                self.stop_detached(marker)

    @unittest.skipUnless(sys.platform == 'linux', 'pipe holders are found through /proc')
    def test_successful_exit_kills_detached_idle_pipe_holder(self):
        self.assert_detached_holder_killed(False)

    @unittest.skipUnless(sys.platform == 'linux', 'pipe holders are found through /proc')
    def test_successful_exit_kills_detached_busy_pipe_holder(self):
        self.assert_detached_holder_killed(True)

    def assert_detached_holder_killed(self, busy):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'holder.pid'
            args = self.arguments(root, self.pipe_holder(True, busy=busy), marker)
            try:
                self.assertEqual(self.run_gate(args), 0)
                self.wait_for_group_exit(int(marker.read_text()))
                self.assertFalse(gate.group_alive(int(marker.read_text())))
                self.assert_output(args)
            finally:
                self.stop_detached(marker)

    def test_pipe_holders_selects_only_other_processes_holding_the_pipe(self):
        with tempfile.TemporaryDirectory() as temporary:
            proc = Path(temporary)
            held = 'pipe:[777]'
            layout = {str(os.getpid()): held, '123': held, '124': 'pipe:[888]',
                      '125': 'socket:[777]'}
            for name, target in layout.items():
                (proc / name / 'fd').mkdir(parents=True)
                (proc / name / 'fd' / '3').symlink_to(target)
            (proc / 'sys' / 'fd').mkdir(parents=True)
            (proc / 'sys' / 'fd' / '3').symlink_to(held)
            (proc / '126').mkdir()
            self.assertEqual(gate.pipe_holders({777}, proc), {123})
            self.assertEqual(gate.pipe_holders({888}, proc), {124})
            self.assertEqual(gate.pipe_holders({999}, proc), set())

    def test_terminal_write_flushes_pending_text_first(self):
        reader, writer = os.pipe()
        with os.fdopen(reader, 'rb') as sink:
            terminal = io.TextIOWrapper(io.BufferedWriter(io.FileIO(writer, 'wb')),
                                        write_through=False)
            with mock.patch.object(gate.sys, 'stdout', terminal):
                terminal.write('first\n')
                gate.write_terminal(terminal.buffer, b'second\n',
                                    time.monotonic() + UNBOUNDED_SECONDS, [])
            terminal.close()
            self.assertEqual(sink.read(), b'first\nsecond\n')

    def test_terminal_write_restores_blocking_when_interrupted(self):
        reader, writer = os.pipe()
        with os.fdopen(reader, 'rb'), os.fdopen(writer, 'wb') as terminal:
            self.assertTrue(os.get_blocking(terminal.fileno()))
            with mock.patch.object(gate.select, 'select', side_effect=KeyboardInterrupt):
                with self.assertRaises(KeyboardInterrupt):
                    gate.write_terminal(terminal, b'x',
                                        time.monotonic() + UNBOUNDED_SECONDS, [])
            self.assertTrue(os.get_blocking(terminal.fileno()))

    def test_stalled_terminal_within_silence_budget_is_not_fatal(self):
        reader, writer = os.pipe()
        with os.fdopen(reader, 'rb') as unread, os.fdopen(writer, 'wb') as terminal:
            os.set_blocking(terminal.fileno(), False)
            filled = 0
            try:
                while True:
                    filled += os.write(terminal.fileno(), b'x' * gate.OUTPUT_CHUNK_BYTES)
            except BlockingIOError:
                pass
            os.set_blocking(terminal.fileno(), True)
            real_select = gate.select.select
            calls = []
            clock = [0.0]

            def fake_monotonic():
                clock[0] += FAKE_CLOCK_STEP_SECONDS
                return clock[0]

            def draining_select(*values):
                calls.append(values)
                if len(calls) == DRAIN_AFTER_SELECTS:
                    os.set_blocking(unread.fileno(), False)
                    os.read(unread.fileno(), filled)
                return real_select(*values)

            with mock.patch.object(gate, 'POLL_SECONDS', POLL_SECONDS):
                with mock.patch.object(gate.select, 'select', side_effect=draining_select):
                    with mock.patch.object(gate.time, 'monotonic', side_effect=fake_monotonic):
                        gate.write_terminal(terminal, b'tail', UNBOUNDED_SECONDS * 10, [])
            self.assertGreaterEqual(len(calls), DRAIN_AFTER_SELECTS)
            self.assertEqual(os.read(unread.fileno(), filled), b'tail')

    def test_post_exit_drain_preserves_outer_cleanup_deadline(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'holder.pid'
            args = self.arguments(root, self.pipe_holder(True), marker)
            args.silence_seconds = OUTER_SILENCE_SECONDS
            started = time.monotonic()
            token = gate.SILENCE_DEADLINE.set(started + args.silence_seconds)
            try:
                self.assertEqual(self.run_gate(args), 0)
                self.assertGreaterEqual(gate.SILENCE_DEADLINE.get(),
                                        started + args.silence_seconds)
                later = time.monotonic() + POST_RUN_PROBE_DELAY_SECONDS
                with mock.patch.object(gate.time, 'monotonic', return_value=later):
                    self.assertGreater(gate.bounded_seconds(), 0)
                self.assert_output(args)
                self.assertFalse(args.log.exists())
            finally:
                gate.SILENCE_DEADLINE.reset(token)
                self.stop_detached(marker)

    def test_post_exit_drain_does_not_extend_outer_deadline(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'holder.pid'
            args = self.arguments(root, self.pipe_holder(True, late=True), marker)
            token = gate.SILENCE_DEADLINE.set(time.monotonic() + args.silence_seconds)
            drain_start = []
            stop = gate.stop

            def recorded_stop(*values, **options):
                drain_start.append(gate.SILENCE_DEADLINE.get())
                return stop(*values, **options)

            try:
                with mock.patch.object(gate, 'stop', side_effect=recorded_stop):
                    self.assertEqual(self.run_gate(args), 0)
                self.assertGreaterEqual(len(drain_start), 1)
                self.assertEqual(gate.SILENCE_DEADLINE.get(), drain_start[0])
                self.assertIn(LATE_OUTPUT, args.raw.read_bytes())
                self.assert_output(args)
                self.assertFalse(args.log.exists())
            finally:
                gate.SILENCE_DEADLINE.reset(token)
                self.stop_detached(marker)

    def test_done_text_from_live_client_still_times_out(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = f'import time; print({DONE!r},flush=True); time.sleep({CHILD_SECONDS})'
            args = self.arguments(root, script)
            self.assertEqual(self.run_gate(args), 1)
            self.assertTrue(args.timed_out)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertIn('No command output', args.log.read_text())
            self.assertIn(f'command pid={args.process.pid} still running', args.log.read_text())
            self.assertEqual(args.raw.read_text(), DONE + '\n')
            self.assertIsNotNone(args.process.returncode)

    def test_failed_exit_keeps_status_despite_done_text_and_open_pipes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'holder.pid'
            args = self.arguments(root, self.pipe_holder(True, status=7), marker)
            try:
                with self.exited_child():
                    self.assertEqual(self.run_gate(args), 7)
                self.assertTrue(marker.exists())
                self.assert_output(args)
                self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
                self.assertIn('exited 7', args.log.read_text())
            finally:
                self.stop_detached(marker)

    def test_exit_at_silence_expiry_keeps_status(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = self.arguments(root, 'import sys\nsys.exit(7)\n',
                                  activity_path=root / 'exports')
            real_monotonic = time.monotonic
            expiring = []

            def exited_then_silent(_path):
                args.process.wait(timeout=PROCESS_START_SECONDS)
                expiring.append(True)
                return {}

            def monotonic():
                if expiring:
                    expiring.clear()
                    return real_monotonic() + UNBOUNDED_SECONDS
                return real_monotonic()

            with mock.patch.object(gate, 'export_sizes', exited_then_silent), \
                    mock.patch.object(gate.time, 'monotonic', monotonic):
                self.assertEqual(self.run_gate(args), 7)
            self.assertFalse(args.timed_out)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertIn('exited 7', args.log.read_text())
            self.assertNotIn('still running', args.log.read_text())

    def test_success_drains_large_stdout_and_stderr_exactly(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            size = gate.OUTPUT_CHUNK_BYTES * 3 + 17
            script = ('import sys\n'
                      f'sys.stdout.buffer.write(b"o"*{size})\n'
                      f'sys.stderr.buffer.write(b"e"*{size})\n')
            args = self.arguments(root, script)
            args.stream = True
            with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
                with mock.patch.object(gate.sys, 'stdout', SimpleNamespace(buffer=stdout)):
                    with mock.patch.object(gate.sys, 'stderr', SimpleNamespace(buffer=stderr)):
                        self.assertEqual(self.run_gate(args), 0)
                stdout.seek(0)
                stderr.seek(0)
                captured_stdout = stdout.read()
                captured_stderr = stderr.read()
            self.assertGreater(len(captured_stdout), gate.OUTPUT_CHUNK_BYTES)
            self.assertGreater(len(captured_stderr), gate.OUTPUT_CHUNK_BYTES)
            self.assertEqual(captured_stdout, b'o' * size)
            self.assertEqual(captured_stderr, b'e' * size)
            raw = args.raw.read_bytes()
            self.assertEqual(len(raw), size * 2)
            self.assertEqual(raw.count(b'o'), size)
            self.assertEqual(raw.count(b'e'), size)
            self.assertFalse(args.log.exists())

    def test_terminal_copy_failure_cannot_return_success(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = self.arguments(root, 'print("completed",flush=True)')
            args.stream = True
            with mock.patch.object(gate.os, 'write',
                                   side_effect=OSError('terminal copy failed')):
                self.assertEqual(self.run_gate(args), 1)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertIn('terminal copy failed', args.log.read_text())

    def diagnostic_backpressure(self, export_failure):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = f'import time; time.sleep({CHILD_SECONDS})'
            args = self.arguments(root, script)
            if export_failure:
                args.activity_path = root / 'artifact'
            reader, writer = os.pipe()
            with os.fdopen(reader, 'rb') as unread, os.fdopen(writer, 'w') as terminal:
                os.set_blocking(terminal.fileno(), False)
                filled = 0
                try:
                    while True:
                        filled += os.write(terminal.fileno(), b'x' * gate.OUTPUT_CHUNK_BYTES)
                except BlockingIOError:
                    pass
                finally:
                    os.set_blocking(terminal.fileno(), True)
                self.assertGreater(filled, 0)
                try:
                    with mock.patch.object(gate.sys, 'stderr', terminal):
                        with mock.patch.object(gate, 'export_sizes', side_effect=
                                               gate.GateSilenceTimeout('export scan timed out')):
                            self.assertEqual(self.run_gate(args, check_group=True), 1)
                    self.assertTrue(args.timed_out)
                    self.assertTrue(os.get_blocking(terminal.fileno()))
                    verdict = args.log.read_text()
                    self.assertTrue(verdict.startswith(gate.RED))
                    self.assertIn('Gate diagnostic delivery failed', verdict)
                    self.assertIn('export scan timed out' if export_failure else 'No command output',
                                  verdict)
                finally:
                    os.set_blocking(unread.fileno(), False)
                    self.assertEqual(len(os.read(unread.fileno(), filled)), filled)

    def test_silence_diagnostic_backpressure_stops_child(self):
        self.diagnostic_backpressure(False)

    def test_timeout_exception_diagnostic_backpressure_stops_child(self):
        self.diagnostic_backpressure(True)

    def test_live_log_open_failure_cannot_return_success(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = self.arguments(root, 'print("completed",flush=True)', live_log=True)
            original_open = Path.open

            def open_log(path, mode='r', *values, **options):
                if path == args.log and mode == 'ab':
                    raise OSError('live log open failed')
                return original_open(path, mode, *values, **options)

            with mock.patch.object(Path, 'open', open_log):
                self.assertEqual(self.run_gate(args), 1)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertIn('live log open failed', args.log.read_text())

    def terminal_backpressure(self, interrupt):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = ('import os,signal,time\n'
                      'signal.signal(signal.SIGTERM,signal.SIG_IGN)\n'
                      'while True:\n os.write(1,b"x"*65536)\n')
            args = self.arguments(root, script)
            args.stream = True
            reader, writer = os.pipe()
            timer = threading.Timer(SILENCE_SECONDS / 2, os.kill,
                                    args=(os.getpid(), signal.SIGTERM))
            with os.fdopen(reader, 'rb') as unread, os.fdopen(writer, 'wb') as terminal:
                self.assertTrue(os.get_blocking(terminal.fileno()))
                try:
                    if interrupt:
                        timer.start()
                    with mock.patch.object(gate.sys, 'stdout', SimpleNamespace(buffer=terminal)):
                        result = self.run_gate(args, check_group=True)
                    self.assertEqual(result, 128 + signal.SIGTERM if interrupt else 1)
                    self.assertTrue(os.get_blocking(terminal.fileno()))
                    self.assertGreater(args.raw.stat().st_size, 0)
                    self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
                    if not interrupt:
                        self.assertIn('terminal output stalled', args.log.read_text())
                    self.assertIsNotNone(args.process.returncode)
                    self.assertFalse(gate.group_alive(args.process.pid))
                    self.assertFalse(unread.closed)
                finally:
                    timer.cancel()
                    if interrupt:
                        timer.join()

    def test_terminal_backpressure_times_out_and_stops_child(self):
        self.terminal_backpressure(False)

    def test_signal_during_terminal_backpressure_stops_child(self):
        self.terminal_backpressure(True)

    def test_run_restores_existing_signal_wakeup_descriptor(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = self.arguments(root, 'print("completed",flush=True)')
            reader, writer = os.pipe()
            with os.fdopen(reader, 'rb') as unread, os.fdopen(writer, 'wb') as wakeup:
                os.set_blocking(wakeup.fileno(), False)
                previous = signal.set_wakeup_fd(wakeup.fileno())
                try:
                    self.assertEqual(self.run_gate(args), 0)
                    self.assertIsNone(gate.SIGNAL_WAKEUP_FD.get())
                    restored = signal.set_wakeup_fd(previous)
                    self.assertEqual(restored, wakeup.fileno())
                    self.assertFalse(unread.closed)
                finally:
                    signal.set_wakeup_fd(previous)

    def export_backpressure(self, interrupt):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            artifact = root / 'artifact'
            script = ('import pathlib,signal,sys,time\n'
                      'signal.signal(signal.SIGTERM,signal.SIG_IGN)\n'
                      'pathlib.Path(sys.argv[1]).write_bytes(b"exported")\n'
                      f'time.sleep({CHILD_SECONDS})\n')
            args = self.arguments(root, script, artifact, activity_path=artifact)
            reader, writer = os.pipe()
            timer = threading.Timer(SILENCE_SECONDS / 2, os.kill,
                                    args=(os.getpid(), signal.SIGTERM))
            with os.fdopen(reader, 'rb') as unread, os.fdopen(writer, 'w') as terminal:
                os.set_blocking(terminal.fileno(), False)
                filled = 0
                try:
                    while True:
                        filled += os.write(terminal.fileno(), b'x' * gate.OUTPUT_CHUNK_BYTES)
                except BlockingIOError:
                    pass
                finally:
                    os.set_blocking(terminal.fileno(), True)
                self.assertGreater(filled, 0)
                try:
                    if interrupt:
                        timer.start()
                    with mock.patch.object(gate.sys, 'stdout', terminal):
                        result = self.run_gate(args, check_group=True)
                    self.assertEqual(result, 128 + signal.SIGTERM if interrupt else 1)
                    self.assertEqual(artifact.read_bytes(), b'exported')
                    self.assertTrue(os.get_blocking(terminal.fileno()))
                    self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
                    if interrupt:
                        self.assertIn(f'interrupted by signal {signal.SIGTERM}',
                                      args.log.read_text())
                    else:
                        self.assertIn('terminal output stalled', args.log.read_text())
                        self.assertTrue(args.timed_out)
                    self.assertIsNotNone(args.process.returncode)
                    self.assertFalse(gate.group_alive(args.process.pid))
                    self.assertFalse(unread.closed)
                finally:
                    timer.cancel()
                    if interrupt:
                        timer.join()
                    os.set_blocking(unread.fileno(), False)
                    self.assertGreater(len(os.read(unread.fileno(), filled)), 0)

    def test_export_progress_backpressure_times_out_and_stops_child(self):
        self.export_backpressure(False)

    def test_signal_during_export_progress_backpressure_stops_child(self):
        self.export_backpressure(True)
