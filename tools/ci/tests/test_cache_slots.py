import argparse
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock
from gate_lock_probe import gate_lock_run

ROOT = Path(__file__).resolve().parents[3]
GATE_PATH = ROOT / 'tools/ci/gate.py'
ENGINE = 'docker-container://fixture-engine'
DOCKER_HOST = 'ssh://fixture-host'
VALID_SLOTS = ('a', 'b')
INVALID_SLOTS = ('A', '123456789', 'a-b', 'a/b')
SPEC = importlib.util.spec_from_file_location('cache_slot_gate_test', GATE_PATH)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class CacheSlotTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.repository = Path(temporary.name)

    def initialize_repository(self):
        subprocess.run(['git', 'init', '-q', str(self.repository)], check=True)

    def lock_path(self, slot=None):
        return gate_lock_run(GATE_PATH, self.repository, ENGINE, DOCKER_HOST, slot or '')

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
                        gate.gate_lock(ENGINE, DOCKER_HOST, slot)
                    probe.assert_not_called()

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


if __name__ == '__main__':
    unittest.main()
