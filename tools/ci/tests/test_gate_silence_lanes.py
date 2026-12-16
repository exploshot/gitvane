import re
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from process_bounds import PROCESS_START_SECONDS

INPUTS = (
    'Makefile',
    'ci/**',
    'flake.nix',
    'nix/**',
    'tools/ci/**',
)


ROOT = Path(__file__).resolve().parents[3]
MAKEFILE = ROOT / 'Makefile'
GATE = ROOT / 'tools/ci/gate.py'
DAGGER_REFERENCE = re.compile(r'\$\((?:DAGGER_RUN|WATCH_DAGGER_CALL|GATE_DAGGER_RUN|DAGGER_CALL)\)')
TARGET = re.compile(r'^([A-Za-z0-9_.-]+):(?!=)')
MIN_DAGGER_TARGETS = 47
OVERRIDE_VALUE = 'printf unwatched'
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
    def test_every_dagger_target_uses_the_watchdog(self):
        source = MAKEFILE.read_text()
        target_recipes = recipes(source)
        dagger_targets = {
            target: '\n'.join(lines)
            for target, lines in target_recipes.items()
            if any(DAGGER_REFERENCE.search(line) or '$(call export-lockfile,' in line
                   or 'dagger call' in line
                   for line in lines)
        }
        self.assertGreaterEqual(len(dagger_targets), MIN_DAGGER_TARGETS)
        guarded = set(source.split('override GATED_TARGETS := ', 1)[1].split('\n', 1)[0].split())
        self.assertEqual(len(guarded), 49)
        self.assertTrue(set(dagger_targets) <= guarded)
        protected = {}
        for name in ('DAGGER_RUN', 'WATCH_DAGGER_CALL', 'GATE_DAGGER_RUN'):
            assignments = re.findall(
                rf'^(override )?{name} := (.+)$', source, re.MULTILINE)
            self.assertEqual(len(assignments), 1, name)
            modifier, value = assignments[0]
            protected[name] = value if modifier else OVERRIDE_VALUE
        for name in ('DAGGER_ENGINE', 'DAGGER_DOCKER_HOST'):
            self.assertRegex(source, rf'(?m)^{name} :=')
        self.assertIn('ifeq ($(origin DAGGER_ENGINE),command line)', source)
        self.assertIn('override DAGGER_ENGINE := docker-image://', source)
        self.assertLess(source.index('GATE_SILENCE_SECONDS ?='),
                        source.index('override DAGGER_RUN :='))
        for name in ('DAGGER_RUN', 'WATCH_DAGGER_CALL'):
            self.assertIn('$(GATE_SCRIPT) lane --managed', protected[name])
            self.assertIn('--silence-seconds "$${GATE_SILENCE_SECONDS}"', protected[name])
            self.assertIn('$(DAGGER_CALL)', protected[name])
        self.assertIn('DAGGER_CALL := dagger call --progress plain', source)
        self.assertEqual(protected['GATE_DAGGER_RUN'],
                         '$(DAGGER_CALL) -m ci$(DAGGER_CACHE_SLOT_ARG)')
        definition = source.split('override define export-lockfile\n', 1)[1].split('\nendef', 1)[0]
        self.assertIn('$(DAGGER_RUN)', definition)
        for target, recipe in dagger_targets.items():
            with self.subTest(target=target):
                if '$(call export-lockfile,' in recipe:
                    recipe += '\n' + definition
                self.assertNotIn('$(DAGGER_CALL)', recipe)
                self.assertNotIn('dagger call', recipe)
                for line in recipe.splitlines():
                    effective = line
                    for name, value in protected.items():
                        effective = effective.replace(f'$({name})', value)
                    effective = effective.replace('$(GATE_SCRIPT)', 'tools/ci/gate.py')
                    effective = effective.replace('$(DAGGER_CALL)', 'dagger call --progress plain')
                    self.assertNotIn(OVERRIDE_VALUE, effective)
                    for name in ('DAGGER_RUN', 'WATCH_DAGGER_CALL'):
                        if f'$({name})' in line:
                            self.assertIn('gate.py lane', effective)
                    if '$(GATE_DAGGER_RUN)' in line:
                        self.assertIn('python3 tools/ci/gate.py', effective)
                        self.assertIn('--managed', effective)
                        self.assertRegex(effective, r'gate\.py (?:verify|run).*-- dagger call --progress plain -m ci')
        self.assertIn('$(DAGGER_RUN) history-index-tests --source=.',
                      dagger_targets['test-history-index'])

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

    def test_managed_lane_bounds_hanging_docker_and_nix(self):
        cases = ('docker', 'nix')
        checked = 0
        for hanging in cases:
            with self.subTest(hanging=hanging), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                binary = root / 'bin'
                binary.mkdir()
                marker = root / 'dagger-started'
                executable = binary / hanging
                executable.write_text(f'#!{sys.executable}\nimport time\ntime.sleep(30)\n')
                executable.chmod(0o700)
                engine = 'docker-image://registry.dagger.io/engine:v0.21.9' if hanging == 'docker' else 'fixture'
                environment = {**os.environ, 'PATH': str(binary) + os.pathsep + os.environ['PATH'],
                               'GATE_PROBE_SECONDS': '0.2'}
                started = time.monotonic()
                result = subprocess.run(
                    [sys.executable, str(GATE), 'lane', '--managed', '--engine', engine,
                     '--docker-host', 'fixture', '--silence-seconds', '1', '--',
                     sys.executable, '-c',
                     'import pathlib,sys;pathlib.Path(sys.argv[1]).touch()', str(marker)],
                    cwd=ROOT, env=environment, capture_output=True, text=True,
                    timeout=PROCESS_START_SECONDS, check=False)
                self.assertLess(time.monotonic() - started, 4)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(marker.exists())
                self.assertIn('Gate command could not start', result.stderr + result.stdout)
                checked += 1
        self.assertGreaterEqual(checked, 1)

    def test_makefile_parses_without_flake_or_git_repository(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(MAKEFILE, root / 'Makefile')
            (root / 'tools/ci').mkdir(parents=True)
            for name in ('gate.py', 'read_dagger_var.py'):
                shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
            binary = root / 'bin'
            binary.mkdir()
            probes = ('git', 'nix', 'docker')
            self.assertEqual(len(probes), 3)
            for name in probes:
                marker = root / f'{name}-called'
                stub = binary / name
                stub.write_text(f'#!{sys.executable}\nimport pathlib\n'
                                f'pathlib.Path({str(marker)!r}).touch()\n'
                                'raise SystemExit(91)\n')
                stub.chmod(0o700)
            result = subprocess.run(
                ['make', '-n', 'print-cli-target',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234'], cwd=root,
                env={**os.environ, 'PATH': str(binary) + os.pathsep + os.environ['PATH']},
                capture_output=True, text=True, timeout=PROCESS_START_SECONDS, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('printf', result.stdout)
            self.assertFalse((root / '.git').exists())
            self.assertFalse((root / 'flake.nix').exists())
            for name in probes:
                self.assertFalse((root / f'{name}-called').exists(), name)


if __name__ == '__main__':
    unittest.main()
