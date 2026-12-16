import importlib.util
import io
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

INPUTS = (
    'ci/src/index.ts',
    'tools/ci/gate.py',
    'tools/ci/gate_summary.py',
)


MODULE_PATH = Path(__file__).resolve().parents[1] / 'gate_summary.py'
ROOT = Path(__file__).resolve().parents[3]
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
    def test_classifier_is_in_the_rust_gate_source_filter(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        rust_source = source.split('const RUST_SOURCE = [', 1)[1].split(']', 1)[0]

        self.assertIn("'tools/ci/gate_summary.py'", rust_source)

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

    def test_failed_lane_names_lost_engine_cache_records(self):
        text = FIXTURE.read_text()
        records = {line.split()[-3].rstrip(':') for line in text.splitlines()
                   if line.endswith(': not found')}
        self.assertGreaterEqual(len(records), 1)
        message = self.lane_stderr(text, 1)
        self.assertIn('on Dagger engine b56d9e4a1707', message)
        self.assertIn('via runner ssh-runner-7', message)
        for record in records:
            self.assertIn(record, message)

    def test_silence_timeout_while_classifying_propagates(self):
        timeout = gate.GateSilenceTimeout('Gate silence bound expired during preflight')
        with mock.patch.object(gate, 'probe_command', side_effect=timeout), \
                self.assertRaises(gate.GateSilenceTimeout):
            self.lane_stderr(FIXTURE.read_text(), 1)

    def test_green_lane_prints_no_engine_cache_message(self):
        self.assertEqual(self.lane_stderr(FIXTURE.read_text(), 0), '')


if __name__ == '__main__':
    unittest.main()
