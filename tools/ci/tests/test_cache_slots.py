import argparse
import hashlib
import importlib.util
import io
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
GATE_PATH = ROOT / 'tools/ci/gate.py'
MAKE_PATH = ROOT / 'Makefile'
CARGO_SOURCE_PATH = ROOT / 'ci/src/index.ts'
STRUCTURE_PATH = ROOT / 'tools/ci/tests/cargo_cache_structure.py'
MIN_CARGO_TARGET_NAMES = 12
EXPECTED_WATCH_MODULE_CALLS = 2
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

    def test_makefile_forwards_slot_at_every_dagger_entry_point(self):
        source = MAKE_PATH.read_text()
        self.assertIn('DAGGER_CACHE_SLOT ?=', source)
        self.assertIn('--cache-slot $(call shell-quote,$(DAGGER_CACHE_SLOT))', source)
        self.assertIn('override DAGGER_CACHE_SLOT_ARG = $(if $(DAGGER_CACHE_SLOT),'
                      ' --cache-slot=$(call shell-quote,$(DAGGER_CACHE_SLOT)),)', source)
        for variable in ('DAGGER_RUN', 'GATE_DAGGER_RUN'):
            definition = re.search(rf'^override {variable} := (.*)$', source, re.MULTILINE)
            self.assertIsNotNone(definition)
            self.assertIn('-m ci$(DAGGER_CACHE_SLOT_ARG)', definition.group(1))
        watch_calls = re.findall(r'\$\(WATCH_DAGGER_CALL\) -m "\$\$[^\n]+', source)
        self.assertEqual(len(watch_calls), EXPECTED_WATCH_MODULE_CALLS)
        baseline_call = next(call for call in watch_calls if '-m "$$baseline_source/ci"' in call)
        current_call = next(call for call in watch_calls if '-m "$$workspace/ci"' in call)
        self.assertNotIn('$(DAGGER_CACHE_SLOT_ARG)', baseline_call)
        self.assertIn('" generate-types ', baseline_call)
        self.assertIn('"$(DAGGER_CACHE_SLOT_ARG) ipc-bindings-contract ', current_call)


if __name__ == '__main__':
    unittest.main()
