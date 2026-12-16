from contextlib import redirect_stderr
import importlib.util
import io
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest import mock
from process_bounds import PROCESS_START_SECONDS

INPUTS = (
    'tools/ci/gate.py',
)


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
PENDING_INNER_SILENCE_SECONDS = '30'
LANE_CLEANUP_GRACE_SECONDS = 30
POLL_SECONDS = 0.02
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
            command = self.supervised_export_command(root, destination, STALLED)
            result = subprocess.run(command, cwd=root, capture_output=True, text=True,
                                    timeout=PROCESS_START_SECONDS, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('gate-silence: GATE RED', result.stdout + result.stderr)
            self.assertIn('No command output or export growth', result.stdout + result.stderr)
            self.assertEqual(artifact.read_bytes(), b'old')
            siblings = list(destination.parent.iterdir())
            self.assertGreaterEqual(len(siblings), 1)
            self.assertEqual(siblings, [destination])

    def test_outer_timeout_cleans_export_with_inner_watchdog_pending(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination, artifact = self.published_artifact(root)
            marker = root / 'exporter.pid'
            script = ('import os,pathlib,sys\n'
                      'pathlib.Path(sys.argv[1]).write_text(str(os.getpid()))\n' + STALLED)
            args = SimpleNamespace(
                log=root / 'gate.log', raw=root / 'gate.raw.log',
                silence_seconds=float(SILENCE_SECONDS), stream=True, preserve_stderr=True,
                nested_gate=True, cwd=root,
                command=self.export_command(destination, script, str(marker),
                                            silence_seconds=PENDING_INNER_SILENCE_SECONDS))
            try:
                with tempfile.TemporaryFile(mode='w+') as stderr:
                    with redirect_stderr(stderr):
                        with mock.patch.object(gate, 'POLL_SECONDS', POLL_SECONDS):
                            with mock.patch.object(gate, 'POST_VERDICT_TERM_SECONDS',
                                                   LANE_CLEANUP_GRACE_SECONDS):
                                result = gate.run(args)
                    stderr.seek(0)
                    diagnostic = stderr.read()
                self.assertNotEqual(result, 0)
                self.assertIn('gate-silence: GATE RED: No command output', diagnostic)
                self.assertTrue(args.log.read_text().startswith(gate.RED))
                self.assertEqual(artifact.read_bytes(), b'old')
                siblings = list(destination.parent.iterdir())
                self.assertGreaterEqual(len(siblings), 1)
                self.assertEqual(siblings, [destination])
                self.assertTrue(marker.exists())
                self.assertFalse(gate.group_alive(int(marker.read_text())))
            finally:
                if marker.exists():
                    try:
                        os.killpg(int(marker.read_text()), signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_supervisor_of_a_lane_outlasts_the_lane_silence_bound(self):
        lane = [sys.executable, str(GATE), 'lane']
        self.assertTrue(gate.nests_lane(lane))
        self.assertFalse(gate.nests_lane([sys.executable, '-c', 'pass']))
        self.assertFalse(gate.nests_lane(['dagger', 'call']))
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = SimpleNamespace(log=root / 'gate.log', raw=root / 'raw.log',
                                   silence_seconds=float(SILENCE_SECONDS), stream=False,
                                   nested_gate=True, command=[sys.executable, '-c', 'pass'])
            with mock.patch.object(gate.time, 'monotonic', return_value=0.0):
                with mock.patch.object(gate, 'SILENCE_DEADLINE') as deadline:
                    deadline.get.return_value = None
                    gate.run(args)
            expected = float(SILENCE_SECONDS) + gate.NESTED_CLEANUP_SECONDS
            self.assertIn(expected, [call.args[0] for call in deadline.set.call_args_list])

    def test_frozen_export_reports_timeout_before_stopping_child(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination, artifact = self.published_artifact(root)
            args = SimpleNamespace(
                command=[sys.executable, '-c', STALLED, 'export', f'--path={destination}'],
                silence_seconds=float(SILENCE_SECONDS))
            observations = []
            original_stop = gate.stop

            def checked_stop(process, **options):
                try:
                    stderr.seek(0)
                    observations.append((stderr.read(),
                                         Path(args.log).read_text(), options['red_written']))
                finally:
                    original_stop(process, **options)

            with tempfile.TemporaryFile(mode='w+') as stderr:
                with mock.patch.object(gate.Path, 'cwd', return_value=root), redirect_stderr(stderr):
                    with mock.patch.object(gate, 'stop', side_effect=checked_stop):
                        result = gate.lane(args)
                stderr.seek(0)
                diagnostic = stderr.read()

            self.assertNotEqual(result, 0)
            self.assertTrue(args.timed_out)
            self.assertIsNotNone(args.process.poll())
            self.assertEqual(len(observations), 1)
            early_diagnostic, verdict, red_written = observations[0]
            self.assertIn('gate-silence: GATE RED: No command output or export growth',
                          early_diagnostic)
            self.assertTrue(verdict.startswith('GATE RED\n'))
            self.assertIn('No command output or export growth', verdict)
            self.assertTrue(red_written)
            self.assertEqual(diagnostic.count('gate-silence: GATE RED'), 1)
            self.assertEqual(artifact.read_bytes(), b'old')
            siblings = list(destination.parent.iterdir())
            self.assertEqual(len(siblings), 1)
            self.assertEqual(siblings, [destination])

    def test_frozen_export_does_not_create_new_destination(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination = root / 'dist/guest-images/aarch64-linux'
            marker = destination.parent / '.marker'
            marker.parent.mkdir(parents=True)
            marker.write_text('keep')
            result = subprocess.run(self.export_command(destination, STALLED), cwd=root,
                                    capture_output=True, text=True, timeout=PROCESS_START_SECONDS, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('gate-silence: GATE RED', result.stderr)
            self.assertIn('No command output or export growth', result.stderr)
            self.assertFalse(destination.exists())
            siblings = list(destination.parent.iterdir())
            self.assertGreaterEqual(len(siblings), 1)
            self.assertEqual(siblings, [marker])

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

    def test_frozen_dist_root_export_does_not_create_destination(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination = root / 'dist'
            result = subprocess.run(self.export_command(Path('dist'), STALLED), cwd=root,
                                    capture_output=True, text=True, timeout=PROCESS_START_SECONDS, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('No command output or export growth', result.stderr)
            self.assertFalse(destination.exists())
            self.assertEqual(list(root.iterdir()), [])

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

    def test_symlinked_working_directory_stages_dist_root_export(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            destination = root / 'dist'
            artifact = destination / 'base/rootfs.squashfs'
            artifact.parent.mkdir(parents=True)
            artifact.write_bytes(b'old')
            alias = root / 'worktree-link'
            alias.symlink_to(root, target_is_directory=True)
            args, produce = self.staged_export(root, destination)

            def checked_produce(command_args):
                export_path = Path(command_args.command[-1].partition('=')[2])
                self.assertNotEqual(export_path, destination)
                self.assertEqual(artifact.read_bytes(), b'old')
                return produce(command_args)

            with mock.patch.object(gate.Path, 'cwd', return_value=alias):
                with mock.patch.object(gate, 'run', side_effect=checked_produce):
                    self.assertEqual(gate.lane(args), 0)
            self.assertEqual(artifact.read_bytes(), b'new')
            siblings = list(root.iterdir())
            self.assertEqual(len(siblings), 2)
            self.assertCountEqual(siblings, [destination, alias])

    def test_symlinked_dist_root_stages_export(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            published = root / 'published'
            old_artifact = published / 'base/rootfs.squashfs'
            old_artifact.parent.mkdir(parents=True)
            old_artifact.write_bytes(b'old')
            destination = root / 'dist'
            destination.symlink_to(published, target_is_directory=True)
            args, produce = self.staged_export(root, destination)

            def checked_produce(command_args):
                export_path = Path(command_args.command[-1].partition('=')[2])
                self.assertNotEqual(export_path, destination)
                self.assertEqual(old_artifact.read_bytes(), b'old')
                return produce(command_args)

            with mock.patch.object(gate.Path, 'cwd', return_value=root):
                with mock.patch.object(gate, 'run', side_effect=checked_produce):
                    self.assertEqual(gate.lane(args), 0)
            self.assertEqual((destination / 'base/rootfs.squashfs').read_bytes(), b'new')
            self.assertEqual(old_artifact.read_bytes(), b'old')
            self.assertFalse(destination.is_symlink())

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
