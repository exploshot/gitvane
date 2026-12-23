import contextlib
import io
import importlib.util
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location('gate_summary', Path(__file__).resolve().parents[1] / 'gate_summary.py')
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


FIXTURES = Path(__file__).parent / 'fixtures' / 'gate'


class GateOutcomeTests(unittest.TestCase):
    def fixture(self, name):
        text = (FIXTURES / name).read_text()
        self.assertGreater(len(text), 0)
        return text

    def test_recorded_lost_reference_has_no_test_verdict(self):
        result = gate.classify_failure(self.fixture('lost-reference.log'))
        self.assertEqual(result['failure_class'], 'gate_unavailable')
        self.assertEqual(result['failures'], [])
        self.assertEqual(result['last_step'], 'withExec cargo test --workspace')

    def test_recorded_engine_cache_miss_names_engine_slot_and_records(self):
        text = self.fixture('engine-cache-miss.log')
        recorded = {line.rpartition(': not found')[0].split()[-1]
                    for line in text.splitlines() if line.endswith(': not found')}
        self.assertGreaterEqual(len(recorded), 1)
        result = gate.classify_failure(text)
        self.assertEqual(result['failure_class'], 'gate_unavailable')
        self.assertEqual(result['failures'], [])
        self.assertEqual(set(result['engine_cache']['missing_records']), recorded)
        self.assertEqual(result['engine_cache']['engine'], 'b56d9e4a1707 v0.21.12')
        self.assertEqual(result['engine_cache']['cache_slot'], 'b')
        message = gate.engine_cache_message(result, 'ssh-runner-7')
        for part in ('on Dagger engine b56d9e4a1707', 'cache slot b', 'via runner ssh-runner-7',
                     *recorded, 'drain every slot', 'prune its local cache'):
            self.assertIn(part, message)
        self.assertNotIn('fails the same way', message)
        self.assertNotIn('<', message)

    def test_lost_cache_record_beside_failed_test_stays_red(self):
        text = (self.fixture('engine-cache-miss.log')
                + '12  : ┆ test store::opens ... FAILED\n')
        result = gate.classify_failure(text)
        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertIsNone(gate.engine_cache_message(result))

    def test_recorded_rust_test_failure_names_test(self):
        result = gate.classify_failure(self.fixture('rust-failure.log'))
        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertEqual(result['failures'], [
            'test fast_forward_preserves_unrelated_ignored_files ... FAILED'])

    def test_named_failure_wins_mixed_independent_lanes(self):
        source = self.fixture('rust-failure.log')
        infra = self.fixture('lost-reference.log')
        for log, output in ((source, infra), (infra, source)):
            with self.subTest(first=log):
                result = gate.classify_failure(log, output)
                self.assertEqual(result['failure_class'], 'gate_red')
                self.assertEqual(len(result['failures']), 1)

    def test_missing_log_is_visible_and_other_output_still_classified(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'output.log'
            output.write_text('test output_failure ... FAILED\n')
            result = gate.classify_files(Path(directory) / 'missing', output)
        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertEqual(result['failures'], ['test output_failure ... FAILED'])
        self.assertEqual(len(result['read_errors']), 1)
        self.assertIn('missing', result['read_errors'][0])

    def test_named_failure_wins_over_stale_reference(self):
        result = gate.classify_failure(
            'engine stale reference: oi7p3wjykun5qo3au0l0jrcwe\n'
            'test fast_forward ... FAILED\n')
        self.assertEqual(result['failure_class'], 'gate_red')

    def test_cli_summary_does_not_claim_failing_tests_without_names(self):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            gate.main(['summary', str(FIXTURES / 'lost-reference.log')])
        summary = output.getvalue()
        self.assertIn('gate did not produce a test/code verdict', summary)
        self.assertIn('last executed step: withExec cargo test --workspace', summary)
        self.assertNotIn('failing tests:', summary)
