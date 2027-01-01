import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
try:
    import cargo_progress as progress
    import cargo_snapshot as snapshot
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

    def test_peak_memory_is_the_largest_per_package_of_the_running_compilers(self):
        processes = {1: ('rustc', 'gitvane-cli', 2048), 2: ('rustc', 'gitvane-cli', 4096),
                     3: ('rustc', 'gitvane-daemon', 1024), 4: ('ld', 'gitvane-daemon', 8192),
                     5: ('rustc', None, 8192)}
        for pid, (name, package, peak) in processes.items():
            entry = self.proc / str(pid)
            entry.mkdir()
            (entry / 'status').write_text(f'Name:\t{name}\nVmHWM:\t{peak} kB\n')
            (entry / 'environ').write_bytes(
                b'HOME=/root\0' + (f'CARGO_PKG_NAME={package}\0'.encode() if package else b''))
        self.assertEqual(progress.rustc_peaks([(pid, pid) for pid in [*processes, 6]], self.proc),
                         {'gitvane-cli': 4096 * 1024, 'gitvane-daemon': 1024 * 1024})

    def test_a_compiler_that_may_not_be_read_is_left_out(self):
        entry = self.proc / '1'
        entry.mkdir()
        (entry / 'status').write_text('Name:\trustc\nVmHWM:\t2048 kB\n')
        with patch.object(Path, 'read_bytes', side_effect=PermissionError):
            self.assertEqual(progress.rustc_peaks([(1, 1)], self.proc), {})

    def test_failure_status_is_preserved(self):
        events, emitted = self.monitor([{(100, 100): 1}] * 2, [{'cached': 20}] * 2, status=17)
        self.assertEqual((events, emitted), ([], []))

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
