import importlib.util
import io
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'gate_summary.py'
SPEC = importlib.util.spec_from_file_location('gate_summary', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)
GATE_SPEC = importlib.util.spec_from_file_location('gate', Path(__file__).resolve().parents[1] / 'gate.py')
gate = importlib.util.module_from_spec(GATE_SPEC)
GATE_SPEC.loader.exec_module(gate)
FIXTURE = Path(__file__).resolve().parent / 'fixtures/gate/engine-cache-miss.log'


class GateSummaryTests(unittest.TestCase):
    def lane_stderr(self, raw_text, status):
        with tempfile.TemporaryDirectory() as temporary:
            raw = Path(temporary) / 'raw.log'
            raw.write_text(raw_text)
            args = SimpleNamespace(raw=raw, timed_out=False, engine='ssh-runner-7')
            stderr = SimpleNamespace(buffer=io.BytesIO())
            with mock.patch.object(gate, 'run', return_value=status), \
                    mock.patch.object(sys, 'stderr', stderr):
                self.assertEqual(gate.lane_run(args), status)
            return stderr.buffer.getvalue().decode()

    def test_invalid_probe_budget_preserves_failed_lane_status(self):
        with mock.patch.dict('os.environ', {'GATE_PROBE_SECONDS': 'invalid'}):
            message = self.lane_stderr(FIXTURE.read_text(), 7)
        self.assertIn('Cannot classify lane failure', message)
        self.assertIn('invalid', message)

    def test_silence_timeout_while_classifying_propagates(self):
        timeout = gate.GateSilenceTimeout('Gate silence bound expired during preflight')
        with mock.patch.object(gate, 'probe_command', side_effect=timeout), \
                self.assertRaises(gate.GateSilenceTimeout):
            self.lane_stderr(FIXTURE.read_text(), 1)


if __name__ == '__main__':
    unittest.main()
