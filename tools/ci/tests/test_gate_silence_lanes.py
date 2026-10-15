import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
MAKEFILE = ROOT / 'Makefile'
GATE = ROOT / 'tools/ci/gate.py'
DAGGER_REFERENCE = re.compile(r'\$\((?:DAGGER_RUN|WATCH_DAGGER_CALL|GATE_DAGGER_RUN|DAGGER_CALL)\)')
TARGET = re.compile(r'^([A-Za-z0-9_.-]+):(?!=)')
MIN_DAGGER_TARGETS = 61
OVERRIDE_VALUE = 'printf unwatched'


def recipes(source):
    targets = {}
    current = None
    in_definition = False
    for line in source.splitlines():
        if line.startswith('define '):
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
        protected = {}
        for name in ('DAGGER_RUN', 'WATCH_DAGGER_CALL', 'GATE_DAGGER_RUN'):
            assignments = re.findall(
                rf'^(override )?{name} := (.+)$', source, re.MULTILINE)
            self.assertEqual(len(assignments), 1, name)
            modifier, value = assignments[0]
            protected[name] = value if modifier else OVERRIDE_VALUE
        for name in ('DAGGER_ENGINE', 'DAGGER_DOCKER_HOST'):
            self.assertRegex(source, rf'(?m)^{name} := ')
        self.assertLess(source.index('GATE_SILENCE_SECONDS ?='),
                        source.index('override DAGGER_RUN :='))
        self.assertIn('export GATE_SILENCE_SECONDS', source)
        for name in ('DAGGER_RUN', 'WATCH_DAGGER_CALL'):
            self.assertIn('$(GATE_SCRIPT) lane --silence-seconds "$${GATE_SILENCE_SECONDS}"',
                          protected[name])
            self.assertIn('$(DAGGER_CALL)', protected[name])
            self.assertIn('$(DAGGER_DEV_SHELL) python3 $(GATE_SCRIPT) lane',
                          protected[name])
        self.assertIn('override DAGGER_DEV_SHELL := nix develop --command', source)
        self.assertIn('DAGGER_CALL := dagger call --progress plain', source)
        self.assertEqual(protected['GATE_DAGGER_RUN'], '$(DAGGER_CALL) -m ci')
        definition = source.split('define export-lockfile\n', 1)[1].split('\nendef', 1)[0]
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
                    self.assertNotIn(OVERRIDE_VALUE, effective)
                    for name in ('DAGGER_RUN', 'WATCH_DAGGER_CALL'):
                        if f'$({name})' in line:
                            self.assertIn('gate.py lane', effective)
                    if '$(GATE_DAGGER_RUN)' in line:
                        self.assertIn('$(DAGGER_DEV_SHELL) python3 tools/ci/gate.py', effective)
                        self.assertRegex(effective, r'gate\.py (?:verify|run).*-- .*\$\(DAGGER_CALL\)')
        self.assertIn('$(DAGGER_RUN) history-index-tests --source=.',
                      dagger_targets['test-history-index'])

    def test_standalone_history_index_lane_kills_silent_child(self):
        source = MAKEFILE.read_text()
        self.assertIn('$(DAGGER_RUN) history-index-tests --source=.',
                      '\n'.join(recipes(source)['test-history-index']))
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            killed = root / 'child-killed'
            child = (
                'import pathlib,signal,sys,time\n'
                'def stop(*_):\n'
                ' pathlib.Path(sys.argv[1]).write_text("terminated")\n'
                ' sys.exit(0)\n'
                'signal.signal(signal.SIGTERM,stop)\n'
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
                [sys.executable, str(GATE), 'lane', '--silence-seconds', '0.2', '--',
                 sys.executable, '-c', parent, str(killed), child,
                 '-m', 'ci', 'history-index-tests', '--source=.'],
                cwd=ROOT, capture_output=True, text=True, timeout=10, check=False,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('running for over 60 seconds', result.stdout)
            self.assertIn('gate-silence:', result.stderr)
            self.assertTrue(killed.exists(), result.stderr)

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
            killed = root / 'dagger-killed'
            child = (
                'import pathlib,signal,sys,time\n'
                'def stop(*_):\n'
                ' pathlib.Path(sys.argv[1]).write_text("terminated")\n'
                ' sys.exit(0)\n'
                'signal.signal(signal.SIGTERM,stop)\n'
                'time.sleep(30)\n'
            )
            result = subprocess.run(
                [sys.executable, str(wrapper), 'develop', '--command', sys.executable,
                 str(GATE), 'lane', '--silence-seconds', '0.2', '--',
                 sys.executable, '-c', child, str(killed)],
                cwd=ROOT, capture_output=True, text=True, timeout=10, check=False,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertGreaterEqual(result.stdout.count('wrapper keepalive'), 3)
            self.assertIn('gate-silence: GATE STALLED', result.stderr)
            self.assertTrue(killed.exists(), result.stderr)

    def test_invalid_silence_bounds_fail_before_spawning(self):
        invalid = ('nan', 'inf', '-1', '0', 'garbage')
        self.assertEqual(len(invalid), 5)
        for value in invalid:
            with self.subTest(value=value):
                result = subprocess.run(
                    [sys.executable, str(GATE), 'lane', '--silence-seconds', value,
                     '--', sys.executable, '-c', 'print("spawned")'],
                    cwd=ROOT, capture_output=True, text=True, timeout=5, check=False,
                )
                self.assertEqual(result.returncode, 2)
                self.assertIn('GATE_SILENCE_SECONDS must be a finite positive number',
                              result.stderr)
                self.assertNotIn('spawned', result.stdout)


if __name__ == '__main__':
    unittest.main()
