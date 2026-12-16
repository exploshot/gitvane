import ast
import contextlib
import importlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

INPUTS = (
    'tools/ci/cargo_snapshot.py',
)

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
try:
    progress = importlib.import_module('cargo_progress')
    snapshot = importlib.import_module('cargo_snapshot')
finally:
    sys.path.pop(0)


class TimedProcess:
    pid = 100

    def __init__(self, intervals, clock, status=0):
        self.intervals = intervals
        self.clock = clock
        self.status = status
        self.returncode = None

    def __enter__(self):
        return self

    def __exit__(self, *arguments):
        return False

    def poll(self):
        return self.returncode

    def wait(self, timeout=None):
        if self.returncode is None and self.intervals:
            self.clock[0] += timeout
            self.intervals -= 1
            raise subprocess.TimeoutExpired('fixture', timeout)
        self.returncode = self.status
        return self.returncode


class CargoProgressTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.proc = self.root / 'proc'
        self.proc.mkdir()
        self.target = self.root / 'target'
        self.target.mkdir()

    def write_process(self, pid, parent, user=0, system=0, started=100, state='S'):
        directory = self.proc / str(pid)
        directory.mkdir(exist_ok=True)
        fields = [state, str(parent)] + ['0'] * 18
        fields[11] = str(user)
        fields[12] = str(system)
        fields[19] = str(started)
        (directory / 'stat').write_text(f'{pid} (linker (worker) name) ' + ' '.join(fields))

    def monitor(self, cpu, files, status=0):
        self.assertGreaterEqual(len(cpu), 2)
        self.assertEqual(len(cpu), len(files))
        clock = [0]
        process = TimedProcess(len(cpu) - 1, clock, status)
        output = io.StringIO()
        emissions = []

        def capture(*arguments, **keywords):
            emissions.append(clock[0])
            print(*arguments, **keywords)

        with patch.object(progress.subprocess, 'Popen', return_value=process) as popen, \
                patch.object(progress, 'process_ticks', side_effect=cpu), \
                patch.object(progress, 'export_sizes', side_effect=files), \
                patch.object(progress.time, 'monotonic', side_effect=lambda: clock[0]), \
                patch.object(progress, 'print', side_effect=capture), \
                contextlib.redirect_stderr(output):
            if status:
                with self.assertRaises(subprocess.CalledProcessError) as raised:
                    progress.run_build(['fixture'], self.target)
                self.assertEqual(raised.exception.returncode, status)
            else:
                progress.run_build(['fixture'], self.target)
            popen.assert_called_once_with(['fixture'], stdout=None, stderr=None)
        events = [json.loads(line.removeprefix('cargo snapshot: '))
                  for line in output.getvalue().splitlines()]
        return events, emissions

    def test_only_cargo_and_live_descendants_contribute_cpu(self):
        self.write_process(100, 1, user=2, system=3)
        self.write_process(101, 100, user=4)
        self.write_process(102, 101, user=5)
        self.write_process(103, 1, user=900)
        self.write_process(104, 100, user=900, state='Z')
        previous = progress.process_ticks(100, self.proc)
        self.assertEqual(previous, {(100, 100): 5, (101, 100): 4, (102, 100): 5})
        self.write_process(102, 101, user=5, system=7)
        self.write_process(103, 1, user=1800)
        current = progress.process_ticks(100, self.proc)
        self.assertEqual(len(current), 3)
        self.assertEqual(progress.progress_delta(previous, current, {}, {}), (7, 0))
        self.write_process(100, 1, user=2, state='Z')
        self.assertEqual(progress.process_ticks(100, self.proc), {})

    def test_unrelated_cpu_and_reused_pid_do_not_count(self):
        self.write_process(100, 1)
        self.write_process(101, 100, user=3)
        self.write_process(102, 1, user=1)
        previous = progress.process_ticks(100, self.proc)
        self.assertEqual(len(previous), 2)
        self.write_process(101, 100, user=900, started=200)
        self.write_process(102, 1, user=900)
        current = progress.process_ticks(100, self.proc)
        self.assertEqual(len(current), 2)
        self.assertEqual(progress.progress_delta(previous, current, {}, {}), (0, 0))
        (self.proc / '101' / 'stat').unlink()
        self.assertEqual(progress.process_ticks(100, self.proc), {(100, 100): 0})

    def test_missing_proc_target_and_exited_root_are_not_progress(self):
        self.write_process(100, 1)
        self.assertEqual(len(progress.process_ticks(100, self.proc)), 1)
        self.assertEqual(progress.process_ticks(100, self.root / 'missing'), {})
        self.assertEqual(progress.export_sizes(self.root / 'missing'), {})
        (self.proc / '100' / 'stat').unlink()
        self.assertEqual(progress.process_ticks(100, self.proc), {})

    def test_malformed_process_stat_fails(self):
        self.write_process(100, 1)
        (self.proc / '100' / 'stat').write_text('100 (truncated) S 1')
        with self.assertRaisesRegex(ValueError, 'Invalid process stat'):
            progress.process_ticks(100, self.proc)

    def test_growth_excludes_symlinks_timestamps_and_deletions(self):
        artifact = self.target / 'link.o'
        artifact.write_bytes(b'old')
        removed = self.target / 'removed.o'
        removed.write_bytes(b'x' * 100)
        outside = self.root / 'outside'
        outside.mkdir()
        (outside / 'unrelated').write_bytes(b'unrelated')
        (self.target / 'linked-directory').symlink_to(outside, target_is_directory=True)
        (self.target / 'linked-file').symlink_to(outside / 'unrelated')
        before = progress.export_sizes(self.target)
        self.assertEqual(len(before), 2)
        os.utime(artifact, None)
        self.assertEqual(progress.progress_delta({}, {}, before, progress.export_sizes(self.target)), (0, 0))
        removed.unlink()
        artifact.write_bytes(b'new')
        self.assertEqual(progress.progress_delta({}, {}, before, progress.export_sizes(self.target)), (0, 0))
        artifact.write_bytes(b'new bytes')
        after = progress.export_sizes(self.target)
        self.assertEqual(after, {artifact: 9})
        self.assertEqual(progress.progress_delta({}, {}, before, after), (0, 6))

    def test_cpu_heartbeat_is_bounded_and_stops_when_stalled(self):
        identity = (100, 100)
        events, emitted = self.monitor(
            [{identity: 10}, {identity: 11}, {identity: 11}, {identity: 13}],
            [{'link.o': 10}] * 4)
        self.assertEqual(events, [
            {'event': 'build_progress', 'cpu_ticks': 1, 'target_bytes': 0},
            {'event': 'build_progress', 'cpu_ticks': 2, 'target_bytes': 0},
        ])
        self.assertEqual(emitted, [progress.HEARTBEAT_SECONDS, 3 * progress.HEARTBEAT_SECONDS])
        self.assertGreater(progress.HEARTBEAT_SECONDS, 0)
        self.assertLess(2 * progress.HEARTBEAT_SECONDS, 1000)

    def test_file_growth_can_report_without_cpu_observations(self):
        events, emitted = self.monitor([{}, {}, {}], [{'old': 100}, {'new': 4}, {'new': 4}])
        self.assertEqual(events, [{'event': 'build_progress', 'cpu_ticks': 0, 'target_bytes': 4}])
        self.assertEqual(emitted, [progress.HEARTBEAT_SECONDS])

    def test_idle_nonempty_cache_and_cpu_remain_silent(self):
        events, emitted = self.monitor([{(100, 100): 900}] * 4, [{'cached': 900}] * 4)
        self.assertEqual((events, emitted), ([], []))

    def test_failure_status_is_preserved(self):
        events, emitted = self.monitor([{(100, 100): 1}] * 2, [{'cached': 20}] * 2, status=17)
        self.assertEqual((events, emitted), ([], []))

    def test_exit_during_sampling_suppresses_heartbeat(self):
        clock = [0]
        process = TimedProcess(1, clock)

        def sample_files(target):
            self.assertEqual(target, self.target)
            if clock[0]:
                process.returncode = 0
                return {'link': 100}
            return {}

        with patch.object(progress.subprocess, 'Popen', return_value=process), \
                patch.object(progress, 'process_ticks', return_value={(100, 100): 1}), \
                patch.object(progress, 'export_sizes', side_effect=sample_files), \
                patch.object(progress.time, 'monotonic', side_effect=lambda: clock[0]), \
                contextlib.redirect_stderr(io.StringIO()) as output:
            progress.run_build(['fixture'], self.target)
        self.assertEqual(clock[0], progress.HEARTBEAT_SECONDS)
        self.assertEqual(output.getvalue(), '')

    def test_target_baseline_precedes_process_launch(self):
        process = TimedProcess(0, [0])
        with patch.object(progress.subprocess, 'Popen', return_value=process) as popen:
            def baseline(target):
                self.assertEqual(target, self.target)
                popen.assert_not_called()
                return {'cached': 100}

            with patch.object(progress, 'export_sizes', side_effect=baseline) as sizes, \
                    patch.object(progress, 'process_ticks', return_value={}):
                progress.run_build(['fixture'], self.target)
            sizes.assert_called_once_with(self.target)
            popen.assert_called_once()

    def test_real_pipe_preserves_partial_output_and_failure(self):
        for status in (0, 17):
            with self.subTest(status=status):
                chunks = []
                command = [sys.executable, '-c',
                           f'import os, sys; os.write(1, b"first\\n"); os.write(2, b"last"); sys.exit({status})']
                if status:
                    with self.assertRaises(subprocess.CalledProcessError) as raised:
                        progress.run_build(command, self.target, chunks.append)
                    self.assertEqual(raised.exception.returncode, status)
                else:
                    progress.run_build(command, self.target, chunks.append)
                self.assertGreaterEqual(len(chunks), 1)
                self.assertEqual(b''.join(chunks), b'first\nlast')

    def test_silent_pipe_and_closed_pipe_report_only_observed_progress(self):
        for close_pipe, active in ((False, True), (True, True), (False, False)):
            with self.subTest(close_pipe=close_pipe, active=active):
                ticks = [0]
                samples = [0]
                stop = self.root / f'complete-{close_pipe}-{active}'

                def sample_cpu(pid):
                    samples[0] += 1
                    ticks[0] += int(active)
                    if not active and samples[0] >= 2:
                        stop.touch()
                    return {(pid, 100): ticks[0]}

                def report(*arguments, **keywords):
                    print(*arguments, **keywords)
                    stop.touch()

                command = [sys.executable, '-c', 'import os, pathlib, sys, time; '
                           + ('os.close(1); os.close(2); ' if close_pipe else '')
                           + 'stop = pathlib.Path(sys.argv[1]); deadline = time.monotonic() + 10\n'
                           + 'while not stop.exists() and time.monotonic() < deadline: time.sleep(0.01)\n'
                           + 'sys.exit(0 if stop.exists() else 17)', str(stop)]
                chunks = []
                with patch.object(progress, 'HEARTBEAT_SECONDS', 0.01), \
                        patch.object(progress, 'process_ticks', side_effect=sample_cpu) as cpu, \
                        patch.object(progress, 'print', side_effect=report), \
                        contextlib.redirect_stderr(io.StringIO()) as output:
                    progress.run_build(command, self.target, chunks.append)
                self.assertGreaterEqual(cpu.call_count, 2)
                self.assertEqual(chunks, [])
                events = output.getvalue().splitlines()
                if active:
                    self.assertGreaterEqual(len(events), 1)
                    self.assertTrue(all(json.loads(line.removeprefix('cargo snapshot: ')) == {
                        'event': 'build_progress', 'cpu_ticks': 1, 'target_bytes': 0,
                    } for line in events))
                else:
                    self.assertEqual(events, [])

    def test_slow_sampling_keeps_heartbeats_spaced(self):
        clock = [0]
        process = TimedProcess(2, clock)
        emission_times = []

        def sample_cpu(pid):
            self.assertEqual(pid, process.pid)
            if clock[0] == progress.HEARTBEAT_SECONDS:
                clock[0] += progress.HEARTBEAT_SECONDS / 2
            return {(pid, 100): clock[0]}

        with patch.object(progress.subprocess, 'Popen', return_value=process), \
                patch.object(progress, 'process_ticks', side_effect=sample_cpu), \
                patch.object(progress, 'export_sizes', return_value={}), \
                patch.object(progress.time, 'monotonic', side_effect=lambda: clock[0]), \
                patch.object(progress, 'print', side_effect=lambda *args, **kwargs: emission_times.append(clock[0])):
            progress.run_build(['fixture'], self.target)
        self.assertEqual(len(emission_times), 2)
        self.assertGreaterEqual(emission_times[1] - emission_times[0], progress.HEARTBEAT_SECONDS)

    def test_artifact_reporting_preserves_split_json_and_unterminated_diagnostic(self):
        message = json.dumps({'reason': 'compiler-artifact', 'target': {'name': 'desktop'}}).encode()
        for status in (0, 17):
            with self.subTest(status=status):
                def run(command, target, output):
                    self.assertEqual((command, target), (['fixture'], self.target))
                    output(message[:10])
                    output(message[10:] + b'\nlinker failed')
                    if status:
                        raise subprocess.CalledProcessError(status, command)

                with patch.object(snapshot, 'run_build', side_effect=run) as run_build, \
                        contextlib.redirect_stderr(io.StringIO()) as output:
                    if status:
                        with self.assertRaises(subprocess.CalledProcessError):
                            snapshot.report_artifacts(['fixture'], self.target)
                    else:
                        snapshot.report_artifacts(['fixture'], self.target)
                run_build.assert_called_once()
                self.assertEqual(output.getvalue(), 'cargo snapshot: artifact desktop\nlinker failed')

    def test_build_passes_are_monitored_and_test_execution_is_not(self):
        self.assertIsNone(snapshot.artifact_command(['test', '--workspace']))
        self.assertIsNone(snapshot.artifact_command(['test', '--no-run']))
        tree = ast.parse((SCRIPTS / 'cargo_snapshot.py').read_text())
        functions = {node.name: node for node in tree.body if isinstance(node, ast.FunctionDef)}
        self.assertGreaterEqual(len(functions), 1)
        compile_calls = [node for node in ast.walk(functions['compile_snapshot'])
                         if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
        self.assertGreaterEqual(len(compile_calls), 1)
        monitored = [node for node in compile_calls if node.func.id in ('report_artifacts', 'run_build')]
        self.assertEqual(len(monitored), 2)
        self.assertEqual({node.func.id for node in monitored}, {'report_artifacts', 'run_build'})
        self.assertTrue(all(isinstance(node.args[1], ast.Name) and node.args[1].id == 'target'
                            for node in monitored))
        test_calls = [node for node in ast.walk(functions['run_test_command'])
                      if isinstance(node, ast.Call)]
        self.assertGreaterEqual(len(test_calls), 1)
        self.assertFalse(any(isinstance(node.func, ast.Name) and node.func.id == 'run_build'
                             for node in test_calls))
