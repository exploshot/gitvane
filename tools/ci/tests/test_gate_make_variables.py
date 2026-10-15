import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
ALLOW_OVERRIDES = frozenset({
    'DAGGER_ENGINE', 'DAGGER_DOCKER_HOST', 'DOCKER_HOST',
    '_EXPERIMENTAL_DAGGER_RUNNER_HOST', 'GATE_SILENCE_SECONDS',
    'TE_GATE_LOCK_WAIT',
})
RECIPE_TARGETS = frozenset({'verify', 'verify-fast', 'gate-wrapped'})
LANE_VARIABLES = frozenset({'DAGGER_RUN', 'WATCH_DAGGER_CALL'})
ASSIGNMENT = re.compile(r'^(override )?([A-Za-z_.-][A-Za-z0-9_.-]*)\s*[:?+]?=')
REFERENCE = re.compile(r'(?<!\$)\$\(([A-Za-z_.-][A-Za-z0-9_.-]*)\)')
CALL = re.compile(r'(?<!\$)\$\(call ([A-Za-z_.-][A-Za-z0-9_.-]*),')


def references(value):
    return set(REFERENCE.findall(value)) | set(CALL.findall(value))


def make_structure(source):
    assignments = {}
    recipes = {}
    target = None
    for line in source.splitlines():
        match = ASSIGNMENT.match(line)
        if match:
            assignments.setdefault(match.group(2), []).append((bool(match.group(1)), line))
            target = None
        elif line.endswith(':') and not line.startswith((' ', '\t', '#')):
            target = line[:-1]
            recipes.setdefault(target, [])
        elif line.startswith('\t') and target is not None:
            recipes[target].append(line)
        elif not line.startswith('\t'):
            target = None
    return assignments, recipes


class GateMakeVariableTests(unittest.TestCase):
    def test_gate_recipe_variables_are_protected(self):
        assignments, recipes = make_structure((ROOT / 'Makefile').read_text())
        self.assertEqual(len(RECIPE_TARGETS), 3)
        self.assertTrue(RECIPE_TARGETS <= recipes.keys())
        self.assertTrue(LANE_VARIABLES <= assignments.keys())
        pending = set(LANE_VARIABLES) | {'GATED_TARGETS'}
        for target in RECIPE_TARGETS:
            pending.update(references('\n'.join(recipes[target])))
        found = set()
        while pending:
            variable = pending.pop()
            if variable in found:
                continue
            found.add(variable)
            for _, line in assignments.get(variable, []):
                pending.update(references(line) - found)
        floor = len(RECIPE_TARGETS) * len(ALLOW_OVERRIDES)
        self.assertGreaterEqual(len(found), floor)
        missing = sorted(variable for variable in found if variable not in ALLOW_OVERRIDES
                         and (variable not in assignments
                              or not all(protected for protected, _ in assignments[variable])))
        self.assertEqual(missing, [])

    def test_command_line_dagger_override_cannot_make_green_evidence(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
            (root / 'tools/ci').mkdir(parents=True)
            for name in ('gate.py', 'read_dagger_var.py'):
                shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            result = subprocess.run(
                ['make', '-n', 'verify', 'DAGGER_CALL=true',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                cwd=root, env=os.environ.copy(), capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('-- dagger call --progress plain -m ci verify', result.stdout)
            self.assertNotIn('-- true -m ci verify', result.stdout)
            self.assertFalse((root / '.gate.log').exists())
            self.assertFalse((root / '.gate.sha').exists())
            bypass = subprocess.run(
                ['make', '-n', 'verify', 'MAKECMDGOALS=fmt',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                cwd=root, env=os.environ.copy(), capture_output=True, text=True, check=False)
            self.assertNotEqual(bypass.returncode, 0)
            self.assertIn('MAKECMDGOALS cannot be overridden', bypass.stderr)
