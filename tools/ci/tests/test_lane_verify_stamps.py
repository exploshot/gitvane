import argparse
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
REVISION = 'a' * 40
TREE = 'b' * 40

spec = importlib.util.spec_from_file_location('gate_lane_stamps', ROOT / 'tools/ci/gate.py')
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


def fake_git(*arguments):
    if arguments[:2] == ('status', '--porcelain'):
        return ''
    return TREE if arguments[-1].endswith('^{tree}') else REVISION


class FastVerifyEvidence(unittest.TestCase):
    def run_verify(self, directory, status, targets):
        command = ['make', 'x']
        if targets:
            command.append(f'{gate.LANE_TARGETS_OPTION}{targets}')
        args = argparse.Namespace(
            stamp=str(Path(directory) / gate.FAST_GATE_STAMP),
            log=str(Path(directory) / gate.FAST_GATE_LOG),
            raw=str(Path(directory) / 'raw.log'),
            command=command, fast=True, managed=False, engine='')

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
        return code, Path(args.stamp), Path(directory) / gate.FAST_LANES_RECORD

    def test_a_red_run_writes_no_stamp_and_no_record(self):
        with tempfile.TemporaryDirectory() as directory:
            code, stamp, record = self.run_verify(directory, 1, 'store:alpha,beta')
            self.assertEqual(code, 1)
            self.assertFalse(stamp.exists())
            self.assertFalse(record.exists())

    def test_a_green_run_writes_the_stamp_and_the_record_of_covered_targets(self):
        with tempfile.TemporaryDirectory() as directory:
            code, stamp, record = self.run_verify(directory, 0, 'store:alpha,beta agents:lease')
            self.assertEqual(code, 0)
            self.assertEqual(stamp.read_text(), REVISION + '\n')
            self.assertEqual(record.read_text().splitlines(), [REVISION, 'store alpha beta', 'agents lease'])

    def test_a_green_run_without_touched_packages_records_only_the_revision(self):
        with tempfile.TemporaryDirectory() as directory:
            code, stamp, record = self.run_verify(directory, 0, '')
            self.assertEqual(code, 0)
            self.assertEqual(stamp.read_text(), REVISION + '\n')
            self.assertEqual(record.read_text().splitlines(), [REVISION])

    def test_a_malformed_target_list_is_refused_and_leaves_no_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            code, _, _ = self.run_verify(directory, 0, '../x:a')
            self.assertEqual(code, 1)
            self.assertFalse((Path(directory) / gate.FAST_GATE_STAMP).exists())
            self.assertFalse((Path(directory) / gate.FAST_LANES_RECORD).exists())


class LeaseStateRecord(unittest.TestCase):
    def test_a_red_fast_run_records_lost_records_and_its_time_limit(self):
        stale = 'engine stale reference: oi7p3wjykun5qo3au0l0jrcwe\n'
        budget = 'Error: fast gate exceeded the 15 minute wall clock budget\n'
        for output, fast, timed_out, recorded in (
                (stale, False, False, 'lost'),
                (budget, True, False, 'time-limit'),
                (stale, True, True, 'time-limit lost'),
                (budget, False, True, '')):
            with self.subTest(output=output, fast=fast), tempfile.TemporaryDirectory() as directory:
                raw, target = Path(directory) / 'raw.log', Path(directory) / 'state'
                raw.write_text(output)
                with mock.patch.dict(gate.os.environ, {gate.CACHE_STATE_FILE_VARIABLE: str(target)}):
                    gate.record_lease_state(raw, 1, '', fast, timed_out)
                self.assertEqual(target.read_text(), recorded)


class FastLogName(unittest.TestCase):
    def test_both_goals_keep_their_own_log(self):
        self.assertEqual(gate.goal_log('verify-fast'), gate.FAST_GATE_LOG)
        self.assertEqual(gate.goal_log('verify'), '.gate.log')


if __name__ == '__main__':
    unittest.main()
