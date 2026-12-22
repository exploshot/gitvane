import re
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from process_bounds import PROCESS_START_SECONDS


ROOT = Path(__file__).resolve().parents[3]
MAKEFILE = ROOT / 'Makefile'
GATE = ROOT / 'tools/ci/gate.py'
TARGET = re.compile(r'^([A-Za-z0-9_.-]+):(?!=)')
STANDALONE_SILENCE_SECONDS = '1'


def recipes(source):
    targets = {}
    current = None
    in_definition = False
    for line in source.splitlines():
        if line.startswith(('define ', 'override define ')):
            in_definition = True
            current = None
        elif line == 'endef':
            in_definition = False
        elif in_definition:
            continue
        elif line.startswith('\t'):
            if current is not None:
                targets[current].append(line)
        else:
            match = TARGET.match(line)
            current = match.group(1) if match else None
            if current is not None:
                targets.setdefault(current, [])
    return targets


class GateSilenceLaneTests(unittest.TestCase):
    def test_standalone_history_index_lane_kills_silent_child(self):
        source = MAKEFILE.read_text()
        self.assertIn('$(DAGGER_RUN) history-index-tests --source=.',
                      '\n'.join(recipes(source)['test-history-index']))
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            child_pid = root / 'child-pid'
            child = (
                'import os,pathlib,sys,time\n'
                'pathlib.Path(sys.argv[1]).write_text(str(os.getpid()))\n'
                'print("running for over 60 seconds",flush=True)\n'
                'time.sleep(30)\n'
            )
            parent = (
                'import signal,subprocess,sys\n'
                'signal.signal(signal.SIGTERM,signal.SIG_IGN)\n'
                'child=subprocess.Popen([sys.executable,"-c",sys.argv[2],sys.argv[1]],stdout=subprocess.PIPE)\n'
                'for line in child.stdout:\n'
                ' sys.stdout.buffer.write(line)\n'
                ' sys.stdout.buffer.flush()\n'
                'child.wait()\n'
            )
            result = subprocess.run(
                [sys.executable, str(GATE), 'lane', '--silence-seconds',
                 STANDALONE_SILENCE_SECONDS, '--',
                 sys.executable, '-c', parent, str(child_pid), child,
                 '-m', 'ci', 'history-index-tests', '--source=.'],
                cwd=ROOT, capture_output=True, text=True, timeout=PROCESS_START_SECONDS, check=False,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('running for over 60 seconds', result.stdout)
            self.assertIn('gate-silence:', result.stderr)
            self.assertTrue(child_pid.exists(), result.stderr)
            pid = int(child_pid.read_text())
            deadline = time.monotonic() + PROCESS_START_SECONDS
            while time.monotonic() < deadline:
                if sys.platform == 'linux':
                    status = Path('/proc') / str(pid) / 'stat'
                    try:
                        state = status.read_text().rsplit(') ', 1)[1]
                    except FileNotFoundError:
                        break
                    if state.startswith('Z'):
                        break
                else:
                    try:
                        os.kill(pid, 0)
                    except ProcessLookupError:
                        break
                time.sleep(0.01)
            else:
                self.fail(f'Silent child {pid} remained live after gate timeout')

    def test_wrapper_keepalives_do_not_hide_silent_dagger(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            wrapper = root / 'nix-wrapper.py'
            wrapper.write_text(
                'import subprocess,sys,time\n'
                'assert sys.argv[1:3] == ["develop", "--command"]\n'
                'child=subprocess.Popen(sys.argv[3:])\n'
                'while child.poll() is None:\n'
                ' print("wrapper keepalive",flush=True)\n'
                ' time.sleep(0.05)\n'
                'sys.exit(child.wait())\n'
            )
            group = root / 'dagger-group'
            child = (
                'import os,pathlib,sys,time\n'
                'pathlib.Path(sys.argv[1]).write_text(str(os.getpgrp()))\n'
                'print("dagger ready",flush=True)\n'
                'time.sleep(30)\n'
            )
            result = subprocess.run(
                [sys.executable, str(wrapper), 'develop', '--command', sys.executable,
                 str(GATE), 'lane', '--silence-seconds', '1', '--',
                 sys.executable, '-c', child, str(group)],
                cwd=ROOT, capture_output=True, text=True, timeout=PROCESS_START_SECONDS, check=False,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertGreaterEqual(result.stdout.count('wrapper keepalive'), 3)
            self.assertIn('dagger ready', result.stdout)
            self.assertIn('gate-silence: GATE RED', result.stderr)
            self.assertTrue(group.exists(), result.stderr)
            with self.assertRaises(ProcessLookupError):
                os.killpg(int(group.read_text()), 0)

    def test_invalid_silence_bounds_fail_before_spawning(self):
        invalid = ('nan', 'inf', '-1', '0', 'garbage')
        checked = 0
        for value in invalid:
            with self.subTest(value=value):
                result = subprocess.run(
                    [sys.executable, str(GATE), 'lane', '--silence-seconds', value,
                     '--', sys.executable, '-c', 'print("spawned")'],
                    cwd=ROOT, capture_output=True, text=True, timeout=PROCESS_START_SECONDS, check=False,
                )
                self.assertEqual(result.returncode, 2)
                self.assertIn('GATE_SILENCE_SECONDS must be a finite positive number',
                              result.stderr)
                self.assertNotIn('spawned', result.stdout)
                checked += 1
        self.assertGreaterEqual(checked, 1)


if __name__ == '__main__':
    unittest.main()
