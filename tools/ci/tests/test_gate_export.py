from contextlib import redirect_stderr
import importlib.util
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest import mock
from process_bounds import PROCESS_START_SECONDS


GATE = Path(__file__).resolve().parents[1] / 'gate.py'
SPEC = importlib.util.spec_from_file_location('gate_export', GATE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)
SILENCE_SECONDS = '0.8'
GROWING_SILENCE_SECONDS = '1.5'
CHUNK_COUNT = 16
CHUNK_BYTES = 4096
GROWTH_STEPS_PER_WINDOW = 10
CHUNK_DELAY_SECONDS = float(GROWING_SILENCE_SECONDS) / GROWTH_STEPS_PER_WINDOW
TRANSFER = (
    'import pathlib,sys,time\n'
    'stage=pathlib.Path(next(arg.split("=",1)[1] for arg in sys.argv '
    'if arg.startswith("--path=")))\n'
    'published=pathlib.Path(sys.argv[1])\n'
    'artifact=stage/"base/rootfs.squashfs"\n'
    'artifact.parent.mkdir(parents=True)\n'
    f'for step in range({CHUNK_COUNT}):\n'
    ' assert (published/"base/rootfs.squashfs").read_bytes()==b"old"\n'
    f' with artifact.open("ab") as output: output.write(b"x"*{CHUNK_BYTES})\n'
    f' time.sleep({CHUNK_DELAY_SECONDS})\n'
)
STALLED = (
    'import pathlib,sys,time\n'
    'stage=pathlib.Path(next(arg.split("=",1)[1] for arg in sys.argv '
    'if arg.startswith("--path=")))\n'
    'artifact=stage/"base/rootfs.squashfs"\n'
    'artifact.parent.mkdir(parents=True)\n'
    'artifact.write_bytes(b"partial")\n'
    'time.sleep(30)\n'
)


class GateExportTests(unittest.TestCase):
    def staged_export(self, root, destination):
        args = SimpleNamespace(command=[sys.executable, 'export', f'--path={destination}'])

        def produce(_args):
            artifact = Path(args.command[-1].partition('=')[2]) / 'base/rootfs.squashfs'
            artifact.parent.mkdir(parents=True)
            artifact.write_bytes(b'new')
            return 0

        return args, produce

    def published_artifact(self, root):
        destination = root / 'dist/guest-images/aarch64-linux'
        artifact = destination / 'base/rootfs.squashfs'
        artifact.parent.mkdir(parents=True)
        artifact.write_bytes(b'old')
        return destination, artifact

    def export_command(self, destination, script, *arguments,
                       silence_seconds=SILENCE_SECONDS):
        return [sys.executable, str(GATE), 'lane', '--silence-seconds', silence_seconds,
                '--', sys.executable, '-c', script, *arguments,
                'export', f'--path={destination}']

    def supervised_export_command(self, root, destination, script, *arguments,
                                  silence_seconds=SILENCE_SECONDS,
                                  supervisor_silence_seconds=SILENCE_SECONDS):
        return [sys.executable, str(GATE), 'run', '--log', str(root / 'gate.log'),
                '--raw', str(root / 'gate.raw.log'), '--silence-seconds',
                supervisor_silence_seconds,
                '--stream', '--', *self.export_command(destination, script, *arguments,
                                                       silence_seconds=silence_seconds)]

    def test_growing_export_keeps_both_watchdogs_alive_and_publishes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination, artifact = self.published_artifact(root)
            command = self.supervised_export_command(root, destination, TRANSFER,
                                                     str(destination),
                                                     silence_seconds=GROWING_SILENCE_SECONDS,
                                                     supervisor_silence_seconds=GROWING_SILENCE_SECONDS)
            started = time.monotonic()
            result = subprocess.run(command, cwd=root, capture_output=True, text=True,
                                    timeout=PROCESS_START_SECONDS, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertGreater(time.monotonic() - started, float(GROWING_SILENCE_SECONDS))
            self.assertEqual(artifact.stat().st_size, CHUNK_COUNT * CHUNK_BYTES)
            heartbeats = [line for line in result.stdout.splitlines()
                          if line.startswith('gate-export: ')]
            self.assertGreaterEqual(len(heartbeats), 1)
            siblings = list(destination.parent.iterdir())
            self.assertGreaterEqual(len(siblings), 1)
            self.assertEqual(siblings, [destination])

    def test_frozen_export_times_out_without_publishing_partial_artifact(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination, artifact = self.published_artifact(root)
            command = self.supervised_export_command(root, destination, STALLED,
                                                     supervisor_silence_seconds=str(PROCESS_START_SECONDS))
            result = subprocess.run(command, cwd=root, capture_output=True, text=True,
                                    timeout=PROCESS_START_SECONDS, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('gate-silence: GATE RED', result.stdout + result.stderr)
            self.assertIn('No command output or export growth', result.stdout + result.stderr)
            self.assertEqual(artifact.read_bytes(), b'old')
            siblings = list(destination.parent.iterdir())
            self.assertGreaterEqual(len(siblings), 1)
            self.assertEqual(siblings, [destination])

    def test_frozen_dist_root_export_preserves_existing_artifact(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination = root / 'dist'
            artifact = destination / 'base/rootfs.squashfs'
            artifact.parent.mkdir(parents=True)
            artifact.write_bytes(b'old')
            result = subprocess.run(self.export_command(destination, STALLED), cwd=root,
                                    capture_output=True, text=True, timeout=PROCESS_START_SECONDS, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('No command output or export growth', result.stderr)
            self.assertEqual(artifact.read_bytes(), b'old')
            self.assertEqual(list(root.iterdir()), [destination])

    def test_growing_dist_root_export_publishes_complete_artifact(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination = root / 'dist'
            artifact = destination / 'base/rootfs.squashfs'
            artifact.parent.mkdir(parents=True)
            artifact.write_bytes(b'old')
            result = subprocess.run(self.export_command(destination, TRANSFER, str(destination),
                                                         silence_seconds=GROWING_SILENCE_SECONDS),
                                    cwd=root, capture_output=True, text=True, timeout=PROCESS_START_SECONDS,
                                    check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(artifact.stat().st_size, CHUNK_COUNT * CHUNK_BYTES)
            self.assertEqual(list(root.iterdir()), [destination])

    def test_existing_destination_stays_present_during_exchange(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination, artifact = self.published_artifact(root)
            args, produce = self.staged_export(root, destination)
            original_exchange = gate.exchange_paths

            def checked_exchange(source, target):
                self.assertEqual(target, destination.resolve())
                self.assertEqual(artifact.read_bytes(), b'old')
                self.assertEqual((source / 'base/rootfs.squashfs').read_bytes(), b'new')
                original_exchange(source, target)

            with mock.patch.object(gate.Path, 'cwd', return_value=root):
                with mock.patch.object(gate, 'run', side_effect=produce):
                    with mock.patch.object(gate, 'exchange_paths',
                                           side_effect=checked_exchange) as exchange:
                        with mock.patch.object(gate.os, 'replace',
                                               side_effect=AssertionError('destination moved')):
                            self.assertEqual(gate.lane(args), 0)
            exchange.assert_called_once()
            self.assertEqual(artifact.read_bytes(), b'new')
            siblings = list(destination.parent.iterdir())
            self.assertEqual(len(siblings), 1)
            self.assertEqual(siblings, [destination])

    def test_failed_exchange_preserves_existing_destination(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination, artifact = self.published_artifact(root)
            args, produce = self.staged_export(root, destination)
            with mock.patch.object(gate.Path, 'cwd', return_value=root):
                with mock.patch.object(gate, 'run', side_effect=produce):
                    with mock.patch.object(gate, 'exchange_paths',
                                           side_effect=OSError('exchange unavailable')) as exchange:
                        with redirect_stderr(io.StringIO()):
                            self.assertEqual(gate.lane(args), 1)
            exchange.assert_called_once()
            self.assertEqual(artifact.read_bytes(), b'old')
            siblings = list(destination.parent.iterdir())
            self.assertEqual(len(siblings), 1)
            self.assertEqual(siblings, [destination])


if __name__ == '__main__':
    unittest.main()
