from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest


GATE = Path(__file__).resolve().parents[1] / 'gate.py'
SILENCE_SECONDS = '0.8'
CHUNK_COUNT = 12
CHUNK_BYTES = 4096
CHUNK_DELAY_SECONDS = 0.15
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
    def published_artifact(self, root):
        destination = root / 'dist/guest-images/aarch64-linux'
        artifact = destination / 'base/rootfs.squashfs'
        artifact.parent.mkdir(parents=True)
        artifact.write_bytes(b'old')
        return destination, artifact

    def export_command(self, destination, script, *arguments):
        return [sys.executable, str(GATE), 'lane', '--silence-seconds', SILENCE_SECONDS,
                '--', sys.executable, '-c', script, *arguments,
                'export', f'--path={destination}']

    def supervised_export_command(self, root, destination, script, *arguments):
        return [sys.executable, str(GATE), 'run', '--log', str(root / 'gate.log'),
                '--raw', str(root / 'gate.raw.log'), '--silence-seconds', SILENCE_SECONDS,
                '--stream', '--', *self.export_command(destination, script, *arguments)]

    def test_growing_export_keeps_both_watchdogs_alive_and_publishes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination, artifact = self.published_artifact(root)
            command = self.supervised_export_command(root, destination, TRANSFER,
                                                     str(destination))
            started = time.monotonic()
            result = subprocess.run(command, cwd=root, capture_output=True, text=True,
                                    timeout=10, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertGreater(time.monotonic() - started, float(SILENCE_SECONDS))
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
            started = time.monotonic()
            command = self.supervised_export_command(root, destination, STALLED)
            result = subprocess.run(command, cwd=root, capture_output=True, text=True,
                                    timeout=10, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertLess(time.monotonic() - started, 5)
            self.assertIn('gate-silence: GATE RED', result.stdout + result.stderr)
            self.assertIn('No command output or export growth', result.stdout + result.stderr)
            self.assertEqual(artifact.read_bytes(), b'old')
            siblings = list(destination.parent.iterdir())
            self.assertGreaterEqual(len(siblings), 1)
            self.assertEqual(siblings, [destination])

    def test_frozen_export_does_not_create_new_destination(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination = root / 'dist/guest-images/aarch64-linux'
            marker = destination.parent / '.marker'
            marker.parent.mkdir(parents=True)
            marker.write_text('keep')
            result = subprocess.run(self.export_command(destination, STALLED), cwd=root,
                                    capture_output=True, text=True, timeout=10, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('gate-silence: GATE RED', result.stderr)
            self.assertIn('No command output or export growth', result.stderr)
            self.assertFalse(destination.exists())
            siblings = list(destination.parent.iterdir())
            self.assertGreaterEqual(len(siblings), 1)
            self.assertEqual(siblings, [marker])


if __name__ == '__main__':
    unittest.main()
