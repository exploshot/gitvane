import ast
import importlib.util
import io
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock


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

    def test_invalid_probe_budget_preserves_failed_lane_status(self):
        with mock.patch.dict('os.environ', {'GATE_PROBE_SECONDS': 'invalid'}):
            message = self.lane_stderr(FIXTURE.read_text(), 7)
        self.assertIn('Cannot classify lane failure', message)
        self.assertIn('invalid', message)

    def test_verify_failure_summary_preserves_runner(self):
        with tempfile.TemporaryDirectory() as temporary:
            raw = Path(temporary) / 'raw.log'
            raw.write_text(FIXTURE.read_text())
            log = Path(temporary) / 'gate.log'
            gate.summarize_failure(log, raw, 'ssh-runner-7')
            self.assertIn('via runner ssh-runner-7', log.read_text())
            self.assertFalse(raw.exists())

    def test_engine_cache_probe_passes_engine_directly(self):
        with mock.patch.object(gate, 'probe_command', return_value=SimpleNamespace(stdout=b'')) as probe:
            self.lane_stderr(FIXTURE.read_text(), 1)
        tree = ast.parse(Path(gate.__file__).read_text())
        function = next(node for node in tree.body
                        if isinstance(node, ast.FunctionDef) and node.name == 'explain_engine_cache')
        call = next(node for node in ast.walk(function)
                    if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)
                    and node.func.id == 'probe_command')
        self.assertIsInstance(call.args[0].elts[-1], ast.Name)
        self.assertEqual(call.args[0].elts[-1].id, 'engine')
        self.assertEqual(probe.call_args.args[0][-2:], ['--engine', 'ssh-runner-7'])

    def test_silence_timeout_while_classifying_propagates(self):
        timeout = gate.GateSilenceTimeout('Gate silence bound expired during preflight')
        with mock.patch.object(gate, 'probe_command', side_effect=timeout), \
                self.assertRaises(gate.GateSilenceTimeout):
            self.lane_stderr(FIXTURE.read_text(), 1)

    def test_green_lane_prints_no_engine_cache_message(self):
        self.assertEqual(self.lane_stderr(FIXTURE.read_text(), 0), '')


if __name__ == '__main__':
    unittest.main()
