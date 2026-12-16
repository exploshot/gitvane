import argparse
import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

INPUTS = (
    'ci/src/verify-lanes.ts',
    'tools/ci/gate.py',
)

SPEC = importlib.util.spec_from_file_location('gate', Path(__file__).resolve().parents[1] / 'gate.py')
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)
TS_SOURCE = Path(__file__).resolve().parents[3] / 'ci/src/verify-lanes.ts'
BUDGET_MINUTES = 30
MIN_PREPARATION_GRACE_SECONDS = 600


def verify_command(*options):
    return [*gate.PINNED_DAGGER, 'verify', '--source=.', *options]


class VerifyWallTests(unittest.TestCase):
    def test_wall_is_the_passed_budget_plus_the_grace(self):
        wall = gate.verify_wall_seconds(verify_command(f'--verify-minutes={BUDGET_MINUTES}'))
        self.assertEqual(wall, BUDGET_MINUTES * gate.SECONDS_PER_MINUTE + gate.VERIFY_GRACE_SECONDS)

    def test_default_budget_matches_the_dagger_module(self):
        self.assertIn(f'DEFAULT_VERIFY_MINUTES = {gate.DEFAULT_VERIFY_MINUTES}\n', TS_SOURCE.read_text())
        wall = gate.verify_wall_seconds(verify_command())
        self.assertEqual(wall, gate.DEFAULT_VERIFY_MINUTES * gate.SECONDS_PER_MINUTE + gate.VERIFY_GRACE_SECONDS)

    def test_wall_arms_through_the_rewritten_make_verify_command(self):
        source = Path('/tmp/source')
        command = gate.command_with_source(verify_command(f'--verify-minutes={BUDGET_MINUTES}'), source)
        self.assertNotEqual(command[:len(gate.PINNED_DAGGER)], list(gate.PINNED_DAGGER))
        self.assertEqual(
            gate.verify_wall_seconds(command),
            BUDGET_MINUTES * gate.SECONDS_PER_MINUTE + gate.VERIFY_GRACE_SECONDS)
        slotted = gate.command_with_source(
            [*gate.PINNED_DAGGER, f'{gate.CACHE_SLOT_OPTION}a', 'verify', '--source=.'], source)
        self.assertIsNotNone(gate.verify_wall_seconds(slotted))

    def test_grace_covers_module_load_and_engine_preparation(self):
        self.assertGreaterEqual(gate.VERIFY_GRACE_SECONDS, MIN_PREPARATION_GRACE_SECONDS)

    def test_other_commands_have_no_wall(self):
        self.assertIsNone(gate.verify_wall_seconds(['git', 'status']))
        self.assertIsNone(gate.verify_wall_seconds([*gate.PINNED_DAGGER, 'lint']))

    def test_client_is_stopped_with_a_report_once_the_wall_expires(self):
        with tempfile.TemporaryDirectory() as directory:
            args = argparse.Namespace(
                command=[sys.executable, '-c', 'import time; time.sleep(60)'],
                log=str(Path(directory) / 'log'), raw=str(Path(directory) / 'raw'),
                stream=False, silence_seconds=30.0)
            with mock.patch.object(gate, 'verify_wall_seconds', return_value=1):
                status = gate.run(args)
            self.assertEqual(status, 1)
            self.assertTrue(args.timed_out)
            self.assertIn('outlived its budget', Path(args.log).read_text())


if __name__ == '__main__':
    unittest.main()
