import importlib.util
import os
from pathlib import Path
import re
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
INDEX_PATH = ROOT / 'ci/src/index.ts'
MAKEFILE_PATH = ROOT / 'Makefile'
LANE_RUNNER_KEY = re.compile(r'^      (\w+): \(\) =>', re.MULTILINE)
GENERIC_STEP_EXTRAS = ('productionCheck', 'macosClippy', 'clippy')

spec = importlib.util.spec_from_file_location('gate_lane_only', ROOT / 'tools/ci/gate.py')
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


def workspace_packages():
    return sorted(path.parent.name for path in (ROOT / 'crates').glob('*/Cargo.toml'))


def generic_lane_steps():
    source = INDEX_PATH.read_text()
    verify_body = source[source.index('private async verifyBody('):]
    runners = verify_body[verify_body.index('const laneRunners'):verify_body.index('const macosClippyRunner')]
    keys = set(LANE_RUNNER_KEY.findall(runners)) - {'rust'}
    return sorted(keys | set(GENERIC_STEP_EXTRAS))


def lane_only_body():
    source = INDEX_PATH.read_text()
    start = source.index('private async laneOnlyBody(')
    return source[start:source.index('private laneGateSteps(', start)]


class LaneOnlyEvidenceTests(unittest.TestCase):
    def test_a_lane_run_logs_to_its_own_package_log(self):
        packages = workspace_packages()
        self.assertTrue(packages)
        logs = {gate.LANE_LOG.format(package=package) for package in packages}
        self.assertEqual(len(logs), len(packages))
        self.assertNotIn(gate.FAST_GATE_LOG, logs)

    def test_a_lane_invalidation_keeps_the_fast_stamp_and_rewrites_only_its_log(self):
        with tempfile.TemporaryDirectory() as directory, mock.patch.dict(
                os.environ, {gate.LANE_PACKAGE_ENVIRONMENT: 'store'}):
            previous = os.getcwd()
            os.chdir(directory)
            try:
                Path(gate.FAST_GATE_STAMP).write_text('abc\n')
                Path(gate.FAST_GATE_LOG).write_text('GATE GREEN\n')
                log = gate.goal_log('verify-fast')
                gate.invalidate_verification('verify-fast', log, 'not completed')
                self.assertEqual(log, '.gate.lane.store.log')
                self.assertTrue(Path(gate.FAST_GATE_STAMP).exists())
                self.assertEqual(Path(gate.FAST_GATE_LOG).read_text(), 'GATE GREEN\n')
                self.assertTrue(Path(log).read_text().startswith('GATE RED'))
            finally:
                os.chdir(previous)

    def test_a_plain_run_invalidates_the_fast_stamp_and_log(self):
        with tempfile.TemporaryDirectory() as directory, mock.patch.dict(os.environ):
            os.environ.pop(gate.LANE_PACKAGE_ENVIRONMENT, None)
            previous = os.getcwd()
            os.chdir(directory)
            try:
                Path(gate.FAST_GATE_STAMP).write_text('abc\n')
                log = gate.goal_log('verify-fast')
                gate.invalidate_verification('verify-fast', log, 'not completed')
                self.assertEqual(log, gate.FAST_GATE_LOG)
                self.assertFalse(Path(gate.FAST_GATE_STAMP).exists())
                self.assertTrue(Path(log).read_text().startswith('GATE RED'))
            finally:
                os.chdir(previous)

    def test_the_makefile_keeps_the_fast_evidence_out_of_lane_runs(self):
        makefile = MAKEFILE_PATH.read_text()
        self.assertIn('.gate.lane.$(LANE_PACKAGE).log', makefile)
        removal = [line for line in makefile.splitlines() if 'rm -f "$(GATE_VERIFY_FAST_LOG)"' in line]
        self.assertEqual(len(removal), 1)
        self.assertIn('$(if $(LANE_PACKAGE),,"$(GATE_FAST_SHA)")', removal[0])
        self.assertGreaterEqual(makefile.count('$(GATE_VERIFY_FAST_LOG)'), 3)


class LaneOnlyPipelineTests(unittest.TestCase):
    def test_a_lane_run_returns_the_lane_only_body_before_any_generic_lane(self):
        source = INDEX_PATH.read_text()
        verify_body = source[source.index('private async verifyBody('):]
        dispatch = verify_body.index('if (lane !== undefined) return this.laneOnlyBody(')
        generic = verify_body.index('verifyLanes(')
        self.assertLess(dispatch, generic)

    def test_the_lane_only_body_runs_no_generic_verification_step(self):
        body = lane_only_body()
        steps = generic_lane_steps()
        self.assertGreater(len(steps), len(GENERIC_STEP_EXTRAS))
        present = [step for step in steps if re.search(rf'\b{step}\b', body)]
        self.assertEqual(present, [])
        self.assertIn('laneGateSteps(', body)
        self.assertIn('LANE_ONLY_LANE_NAMES', body)


if __name__ == '__main__':
    unittest.main()
