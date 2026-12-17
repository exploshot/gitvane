import argparse
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
REVISION = 'a' * 40
TREE = 'b' * 40
PACKAGE = 'store'

spec = importlib.util.spec_from_file_location('gate_lane_stamps', ROOT / 'tools/ci/gate.py')
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


def fake_git(*arguments):
    if arguments[:2] == ('status', '--porcelain'):
        return ''
    return TREE if arguments[-1].endswith('^{tree}') else REVISION


class LaneVerifyStamps(unittest.TestCase):
    def run_verify(self, directory, status, lane):
        command = ['make', 'x']
        if lane:
            command += [f'{gate.LANE_PACKAGE_OPTION}{PACKAGE}', f'{gate.LANE_TESTS_OPTION}alpha,beta']
        args = argparse.Namespace(
            stamp=str(Path(directory) / gate.FAST_GATE_STAMP),
            log=str(Path(directory) / (gate.LANE_LOG.format(package=PACKAGE) if lane else gate.FAST_GATE_LOG)),
            raw=str(Path(directory) / 'raw.log'),
            command=command, fast=True, managed=False)

        def fake_run(gated):
            Path(args.raw).write_text('output\n')
            return status

        with mock.patch.object(gate, 'git', fake_git), \
                mock.patch.object(gate, 'export_revision'), \
                mock.patch.object(gate, 'command_with_source', lambda command, source: command), \
                mock.patch.object(gate, 'canonical_verify_command'), \
                mock.patch.object(gate, 'summarize_failure'), \
                mock.patch.object(gate, 'run', fake_run), \
                mock.patch.object(gate, 'print', create=True):
            code = gate.verify_revision(args, lambda: None)
        return code, Path(args.stamp), Path(directory) / gate.LANE_STAMP.format(package=PACKAGE)

    def test_a_red_lane_run_writes_no_fast_stamp_and_no_lane_stamp(self):
        with tempfile.TemporaryDirectory() as directory:
            code, fast, lane = self.run_verify(directory, 1, True)
            self.assertEqual(code, 1)
            self.assertFalse(fast.exists())
            self.assertFalse(lane.exists())

    def test_a_green_lane_run_writes_only_the_lane_stamp(self):
        with tempfile.TemporaryDirectory() as directory:
            code, fast, lane = self.run_verify(directory, 0, True)
            self.assertEqual(code, 0)
            self.assertFalse(fast.exists())
            self.assertEqual(lane.read_text().splitlines(), [REVISION, 'alpha', 'beta'])

    def test_a_green_plain_run_writes_the_fast_stamp_and_no_lane_stamp(self):
        with tempfile.TemporaryDirectory() as directory:
            code, fast, lane = self.run_verify(directory, 0, False)
            self.assertEqual(code, 0)
            self.assertEqual(fast.read_text(), REVISION + '\n')
            self.assertFalse(lane.exists())


class LanePackageValidation(unittest.TestCase):
    def test_hostile_lane_package_names_are_refused_before_any_path_is_built(self):
        hostile = ['../x', 'a/b', '$(id)', '..', 'a b', 'a;b']
        refused = 0
        for name in hostile:
            with self.subTest(name=name), mock.patch.dict(
                    os.environ, {gate.LANE_PACKAGE_ENVIRONMENT: name}):
                with self.assertRaises(ValueError):
                    gate.goal_log('verify-fast')
                refused += 1
        self.assertEqual(refused, len(hostile))

    def test_a_workspace_package_name_is_accepted(self):
        with mock.patch.dict(os.environ, {gate.LANE_PACKAGE_ENVIRONMENT: 'gitvane-gpui'}):
            self.assertEqual(gate.goal_log('verify-fast'), '.gate.lane.gitvane-gpui.log')


if __name__ == '__main__':
    unittest.main()
