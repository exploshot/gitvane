import argparse
import hashlib
import importlib.util
import io
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from process_bounds import PROCESS_START_SECONDS

ROOT = Path(__file__).resolve().parents[3]
GATE_PATH = ROOT / 'tools/ci/gate.py'
MAKE_PATH = ROOT / 'Makefile'
CARGO_SOURCE_PATH = ROOT / 'ci/src/index.ts'
STRUCTURE_PATH = ROOT / 'tools/ci/tests/cargo_cache_structure.py'
MODULE_CHECK_SCRIPT = 'tools/ci/module_cache_slot.py'
MODULE_CHECK_PATH = ROOT / MODULE_CHECK_SCRIPT
MODULE_REFUSAL_STATUS = 1
MAKE_FIXTURE_SCRIPTS = ('gate.py', 'read_dagger_var.py')
MAKE_GATE_WRAPPER_CONDITION = 'ifneq ($(filter $(GATED_TARGETS),$(MAKECMDGOALS)),)'
FIXTURE_ENGINE = 'tcp://fixture.invalid:1234'
CAPTURE_GOAL = 'capture-ipc-bindings-contract'
PROBE_GOAL = 'gate-dagger-probe'
PROBE_MAKEFILE = f'{PROBE_GOAL}:\n\t$(GATE_DAGGER_RUN) verify --source=.\n'
DRY_RUN_GOALS = ((CAPTURE_GOAL, ''), ('check-ipc-bindings', ''), (PROBE_GOAL, PROBE_MAKEFILE))
SUPERVISED_DAGGER = ('DAGGER_RUN', 'WATCH_DAGGER_CALL', 'GATE_DAGGER_RUN')
DAGGER_CALL = ['dagger', 'call']
CONTROL_OPERATORS = {';', '&&', '||', '|', '&', ';;'}
SLOT = 'a'
SLOT_OPTION = '--cache-slot'
SLOT_FLAG = f'{SLOT_OPTION}={SLOT}'
MIN_CARGO_TARGET_NAMES = 12
EXPECTED_CARGO_TARGET_MOUNTS = 1
ENGINE = 'docker-container://fixture-engine'
DOCKER_HOST = 'ssh://fixture-host'
VALID_SLOTS = ('a', 'b')
INVALID_SLOTS = ('A', '123456789', 'a-b', 'a/b')
SPEC = importlib.util.spec_from_file_location('cache_slot_gate_test', GATE_PATH)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)
STRUCTURE_SPEC = importlib.util.spec_from_file_location('cargo_cache_structure', STRUCTURE_PATH)
structure = importlib.util.module_from_spec(STRUCTURE_SPEC)
STRUCTURE_SPEC.loader.exec_module(structure)


class CacheSlotTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.repository = Path(temporary.name)

    def initialize_repository(self):
        subprocess.run(['git', 'init', '-q', str(self.repository)], check=True)

    def lock_path(self, slot=None):
        command = [sys.executable, str(GATE_PATH), 'lock-path', '--engine', ENGINE,
                   '--docker-host', DOCKER_HOST]
        if slot is not None:
            command.extend(('--cache-slot', slot))
        return subprocess.run(command, cwd=self.repository, capture_output=True, text=True,
                              check=False)

    def test_empty_slot_preserves_legacy_lock_path(self):
        self.initialize_repository()
        common = subprocess.run(['git', 'rev-parse', '--git-common-dir'], cwd=self.repository,
                                capture_output=True, text=True, check=True)
        key = hashlib.sha256(f'{ENGINE}\0{DOCKER_HOST}'.encode()).hexdigest()
        expected = str((self.repository / common.stdout.strip()).resolve()
                       / f'gate.{key}.lock')
        without_flag = self.lock_path()
        empty_flag = self.lock_path('')
        self.assertEqual(without_flag.returncode, 0, without_flag.stderr)
        self.assertEqual(empty_flag.returncode, 0, empty_flag.stderr)
        self.assertEqual(without_flag.stdout.strip(), expected)
        self.assertEqual(empty_flag.stdout, without_flag.stdout)

    def test_slots_select_distinct_lock_paths(self):
        self.initialize_repository()
        empty = self.lock_path()
        paths = [self.lock_path(slot) for slot in VALID_SLOTS]
        self.assertEqual(empty.returncode, 0, empty.stderr)
        self.assertEqual(len(paths), len(VALID_SLOTS))
        self.assertGreaterEqual(len(paths), 2)
        for result in paths:
            self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len({empty.stdout, *(result.stdout for result in paths)}),
                         len(paths) + 1)

    def test_invalid_slot_is_typed_refusal_before_git_or_dagger(self):
        self.initialize_repository()
        self.assertGreaterEqual(len(INVALID_SLOTS), 4)
        for slot in INVALID_SLOTS:
            with self.subTest(slot=slot):
                with mock.patch.object(gate, 'probe_command') as probe:
                    with self.assertRaisesRegex(ValueError, 'DAGGER_CACHE_SLOT'):
                        gate.lock_path(argparse.Namespace(engine=ENGINE,
                                                          docker_host=DOCKER_HOST,
                                                          cache_slot=slot))
                    probe.assert_not_called()
                result = self.lock_path(slot)
                self.assertEqual(result.returncode, 2)
                self.assertIn('DAGGER_CACHE_SLOT must be empty or match', result.stderr)
                self.assertEqual(result.stdout, '')

    def test_lane_refuses_invalid_slot_before_invocation(self):
        arguments = ['gate.py', 'lane', '--silence-seconds', '1', '--', 'dagger',
                     'call', '-m', 'ci', '--cache-slot=A', 'fmt', '--source=.']
        with mock.patch.object(gate.sys, 'argv', arguments):
            with mock.patch.object(gate, 'lane') as lane:
                with mock.patch.object(gate.sys, 'stderr', new_callable=io.StringIO) as output:
                    with self.assertRaisesRegex(SystemExit, '2'):
                        gate.main()
                self.assertIn('DAGGER_CACHE_SLOT must be empty or match', output.getvalue())
                lane.assert_not_called()

    def test_verify_command_accepts_only_valid_constructor_slot(self):
        base = ['dagger', 'call', '--progress', 'plain', '-m', 'ci']
        for slot in ('', *VALID_SLOTS):
            with self.subTest(slot=slot):
                flag = [f'--cache-slot={slot}'] if slot else []
                command = [*base, *flag, 'verify', '--source=.', '--run-id=fixture']
                gate.validate_verify_command(argparse.Namespace(command=command,
                                                                stamp='.gate.sha'))
                gate.canonical_verify_command(command)
                source = ROOT / 'fixture-source'
                gate.canonical_verify_command(gate.command_with_source(command, source),
                                              source=source)
        invalid = [*base, '--cache-slot=A', 'verify', '--source=.', '--run-id=fixture']
        with self.assertRaisesRegex(ValueError, 'DAGGER_CACHE_SLOT'):
            gate.validate_verify_command(argparse.Namespace(command=invalid,
                                                            stamp='.gate.sha'))
        with self.assertRaisesRegex(ValueError, 'DAGGER_CACHE_SLOT'):
            gate.canonical_verify_command(invalid)

    def test_cargo_target_names_all_use_slot_helper(self):
        source = CARGO_SOURCE_PATH.read_text()
        templates, target_mounts = structure.cargo_volume_templates(source)
        self.assertGreaterEqual(len(templates), MIN_CARGO_TARGET_NAMES)
        self.assertEqual(len(templates), len(set(templates)))
        self.assertEqual(target_mounts, EXPECTED_CARGO_TARGET_MOUNTS)
        self.assertIn('dag.cacheVolume(this.cargoTargetVolume(cacheVolume))', source)
        self.assertIn('return this.cacheSlot ? `${name}-slot-${this.cacheSlot}` : name', source)
        self.assertIn(".withExec(['node', '--test', 'tools/ci/tests/cache_slots.test.mjs'])",
                      source)

    def test_unused_template_does_not_count_as_mounted_volume(self):
        source = CARGO_SOURCE_PATH.read_text()
        templates, mounts = structure.cargo_volume_templates(source)
        unused = source + '\nconst UNUSED_VOLUME = `${CARGO_CACHE_PREFIX}-unused`\n'
        self.assertEqual(structure.cargo_volume_templates(unused), (templates, mounts))
        disconnected = source.replace('this.withCargoTargetCache(container, cacheVolume)',
                                      'container', 1)
        with self.assertRaisesRegex(ValueError, 'must reach the cargo target mount'):
            structure.cargo_volume_templates(disconnected)

    def test_daemon_template_requires_a_mounted_cache_argument(self):
        source = CARGO_SOURCE_PATH.read_text()
        templates, mounts = structure.cargo_volume_templates(source)
        disconnected = source.replace('this.muslContainer(source, nativeTarget, cache,',
                                      'this.muslContainer(source, nativeTarget, CARGO_TARGET_VOLUME,', 1)
        disconnected_templates, disconnected_mounts = structure.cargo_volume_templates(disconnected)
        self.assertEqual(len(templates), MIN_CARGO_TARGET_NAMES)
        self.assertEqual(len(disconnected_templates), len(templates) - 1)
        self.assertEqual(disconnected_mounts, mounts)

    def test_every_dagger_call_receives_the_slot_and_empty_slot_is_unchanged(self):
        checked = 0
        for goal, probe in DRY_RUN_GOALS:
            with self.subTest(goal=goal):
                expected = supervised_references(probe or MAKE_PATH.read_text(), goal)
                empty = simple_commands(dry_run(goal, '', probe))
                slotted = simple_commands(dry_run(goal, SLOT, probe))
                empty_calls = dagger_calls(empty)
                slotted_calls = dagger_calls(slotted)
                self.assertGreater(expected, 0)
                self.assertEqual(len(empty_calls), expected)
                self.assertEqual(len(slotted_calls), expected)
                self.assertFalse(any(token.startswith(SLOT_OPTION)
                                     for command in empty for token in command))
                for (_, empty_call), (_, slotted_call) in zip(empty_calls, slotted_calls):
                    flag = slotted_call.index('-m') + 2
                    self.assertEqual(slotted_call[flag], SLOT_FLAG)
                    self.assertEqual(slotted_call[:flag] + slotted_call[flag + 1:], empty_call)
                    checked += 1
        self.assertGreaterEqual(checked, len(DRY_RUN_GOALS))

    def test_archived_baseline_module_is_checked_before_its_dagger_call(self):
        empty = simple_commands(dry_run(CAPTURE_GOAL, ''))
        slotted = simple_commands(dry_run(CAPTURE_GOAL, SLOT))
        checks = module_checks(slotted)
        calls = dagger_calls(slotted)
        self.assertEqual(module_checks(empty), [])
        self.assertEqual(len(calls), supervised_references(MAKE_PATH.read_text(), CAPTURE_GOAL))
        modules = [call[call.index('-m') + 1] for _, call in calls]
        self.assertEqual(len(checks), 1)
        position, module = checks[0]
        self.assertIn(module, modules)
        baseline = [index for index, call in calls if call[call.index('-m') + 1] == module]
        self.assertEqual(len(baseline), 1)
        self.assertLess(position, baseline[0])
        self.assertEqual(module, '$baseline_source/ci')

    def test_module_check_accepts_only_a_declared_cache_slot(self):
        source = CARGO_SOURCE_PATH.read_text()
        accepted = self.module_check(source)
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        refusals = {
            'constructor': source.replace('constructor(cacheSlot', 'initialize(cacheSlot', 1),
            'parameter': source.replace('constructor(cacheSlot', 'constructor(cacheBucket', 1),
            'class': source.replace('export class Ci ', 'export class Pipeline ', 1),
            'tokens': source + '\nconst UNTERMINATED = `',
        }
        self.assertGreaterEqual(len(refusals), 4)
        for case, refused in refusals.items():
            with self.subTest(case=case):
                self.assertNotEqual(refused, source)
                result = self.module_check(refused)
                self.assertEqual(result.returncode, MODULE_REFUSAL_STATUS)
                self.assertIn('module-cache-slot:', result.stderr)
                self.assertEqual(result.stdout, '')
        missing = subprocess.run([sys.executable, str(MODULE_CHECK_PATH),
                                  str(self.repository / 'absent')],
                                 capture_output=True, text=True, check=False)
        self.assertEqual(missing.returncode, MODULE_REFUSAL_STATUS)
        self.assertIn('module-cache-slot:', missing.stderr)

    def module_check(self, source):
        module = self.repository / 'module'
        (module / 'src').mkdir(parents=True, exist_ok=True)
        (module / 'src/index.ts').write_text(source)
        return subprocess.run([sys.executable, str(MODULE_CHECK_PATH), str(module)],
                              capture_output=True, text=True, check=False)


def dry_run(goal, slot, probe=''):
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        makefile = MAKE_PATH.read_text()
        if makefile.count(MAKE_GATE_WRAPPER_CONDITION) != 1:
            raise AssertionError('expected one gate wrapper condition')
        (root / 'Makefile').write_text(makefile.replace(MAKE_GATE_WRAPPER_CONDITION,
                                                      'ifneq (,)'))
        makefiles = ('-f', 'Makefile')
        if probe:
            (root / 'probe.mk').write_text(probe)
            makefiles += ('-f', 'probe.mk')
        (root / 'tools/ci').mkdir(parents=True)
        for name in MAKE_FIXTURE_SCRIPTS:
            shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
        subprocess.run(['git', 'init', '-q', str(root)], check=True)
        result = subprocess.run(
            ('make', *makefiles, '-n', goal, f'GATE_LOCK={temporary}/engine.lock',
             f'GATE_EVIDENCE_LOCK={temporary}/evidence.lock',
             f'GATE_RAW_LOG={temporary}/gate.log', f'DAGGER_ENGINE={FIXTURE_ENGINE}',
             f'DAGGER_CACHE_SLOT={slot}'),
            cwd=root, capture_output=True, text=True, check=False,
            timeout=PROCESS_START_SECONDS)
    if result.returncode:
        raise AssertionError(result.stderr)
    return result.stdout


def simple_commands(script):
    lexer = shlex.shlex(script.replace('\\\n', ''), posix=True, punctuation_chars=';&|')
    lexer.whitespace_split = True
    commands = [[]]
    for token in lexer:
        if token in CONTROL_OPERATORS:
            commands.append([])
        else:
            commands[-1].append(token)
    return [command for command in commands if command]


def dagger_calls(commands):
    return [(index, command[start:]) for index, command in enumerate(commands)
            for start in range(len(command) - 1) if command[start:start + 2] == DAGGER_CALL]


def module_checks(commands):
    return [(index, command[command.index(MODULE_CHECK_SCRIPT) + 1])
            for index, command in enumerate(commands) if MODULE_CHECK_SCRIPT in command]


def supervised_references(source, goal):
    lines = f'\n{source}'.split(f'\n{goal}:\n', 1)[1].split('\n')
    recipe = []
    for line in lines:
        if not line.startswith('\t'):
            break
        recipe.append(line)
    return sum('\n'.join(recipe).count(f'$({name})') for name in SUPERVISED_DAGGER)

if __name__ == '__main__':
    unittest.main()
