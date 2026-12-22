import contextlib
import io
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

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
                     *recorded, 'drain every slot', 'NGG-2096'):
            self.assertIn(part, message)
        self.assertNotIn('fails the same way', message)
        self.assertNotIn('<', message)

    def test_unnamed_engine_header_retains_server_version(self):
        text = self.fixture('engine-cache-miss.log')
        self.assertIn('connected name=b56d9e4a1707 ', text)
        result = gate.classify_failure(text.replace('name=b56d9e4a1707 ', ''))
        self.assertEqual(result['engine_cache']['engine'], 'v0.21.12')
        self.assertIn('on Dagger engine v0.21.12', gate.engine_cache_message(result))

    def test_lost_reference_without_engine_header_names_only_what_was_read(self):
        result = gate.classify_failure(self.fixture('lost-reference.log'))
        self.assertEqual(result['engine_cache']['missing_records'], ['r6i1g52jjkw9lgcsz8zy11chb'])
        message = gate.engine_cache_message(result)
        self.assertIn('lost cache records r6i1g52jjkw9lgcsz8zy11chb;', message)
        for absent in ('not recorded', 'Dagger engine', 'cache slot', 'via runner', 'fails the same way'):
            self.assertNotIn(absent, message)

    def test_shell_not_found_beside_failed_test_is_no_engine_cache_miss(self):
        text = ('12  : ┆ sh: 1: abcdefghijklmnopqrstuvwxy: not found\n'
                '12  : ┆ test store::opens ... FAILED\n')
        result = gate.classify_failure(text)
        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertGreaterEqual(len(result['failures']), 1)
        self.assertNotIn('engine_cache', result)
        self.assertIsNone(gate.engine_cache_message(result))

    def test_lost_cache_record_beside_failed_test_stays_red(self):
        text = (self.fixture('engine-cache-miss.log')
                + '12  : ┆ test store::opens ... FAILED\n')
        result = gate.classify_failure(text)
        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertIsNone(gate.engine_cache_message(result))

    def test_named_failure_has_no_engine_cache_message(self):
        result = gate.classify_failure(self.fixture('rust-failure.log'))
        self.assertNotIn('engine_cache', result)
        self.assertIsNone(gate.engine_cache_message(result))

    def test_recorded_restarted_engine_without_version_skew(self):
        result = gate.classify_failure(self.fixture('restarted-engine.log'))
        self.assertEqual(result['engine_cache']['missing_records'], ['5j0ytbcvsma5rfjnpobllgvgv'])
        self.assertEqual(result['failure_class'], 'gate_unavailable')
        self.assertEqual(result['last_step'], 'withExec cargo test --workspace')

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

    def test_generic_nonzero_failed_and_lock_do_not_name_source(self):
        messages = ['GATE RED', 'FAILED', 'Error: exit code: 1',
                    'make: *** [verify] Error 1', 'gate-lock: busy',
                    'error: could not compile package due to previous errors',
                    'connection refused', 'Container.withExec ERROR [0.0s]']
        self.assertGreater(len(messages), 0)
        for message in messages:
            with self.subTest(message=message):
                self.assertEqual(gate.classify_failure(message)['failure_class'],
                                 'gate_unavailable')

    def test_named_source_diagnostics(self):
        diagnostics = [
            'FAIL: test_gate (test_delivery.DeliveryTests)\n',
            'ERROR: test_gate (test_delivery.DeliveryTests)\n',
            ' FAIL  src/stores/providers.spec.ts > profiles > restores\n',
            'FAILED tests/test_gate.py::test_retry - AssertionError\n',
            'error[E0432]: unresolved import shared_types::WorkingFileVersion\n',
            'src/views/GcRepositoryView.vue(42,3): error TS2339: missing property\n',
            'Diff in /src/crates/providers/src/oauth/session.rs:42:\n',
            'error: this function has too many arguments\n  --> crates/store/src/lib.rs:9:1\n',
            '/src/src/stores/providers.ts\n  9:3  error  unused value  no-unused-vars\n',
        ]
        self.assertGreater(len(diagnostics), 0)
        for diagnostic in diagnostics:
            with self.subTest(diagnostic=diagnostic):
                result = gate.classify_failure(diagnostic)
                self.assertEqual(result['failure_class'], 'gate_red')
                self.assertEqual(len(result['failures']), 1)

    def test_prettier_warning_requires_failed_style_verdict(self):
        warning = '[warn] src/stores/providers.ts\n'
        self.assertEqual(gate.classify_failure(warning)['failure_class'], 'gate_unavailable')
        result = gate.classify_failure(warning + '[warn] Code style issues found in the above file.\n')
        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertEqual(result['failures'], [warning.strip()])

    def test_compiler_context_does_not_leak_between_files(self):
        result = gate.classify_failure('error: connection failed\n', '--> src/file.rs:1:1\n')
        self.assertEqual(result['failure_class'], 'gate_unavailable')

    def test_interleaved_lane_contexts_cannot_invent_source_failure(self):
        text = '\n'.join([
            '1 : ┆ [1s] | error: connection failed',
            '2 : ┆ [1s] | --> src/file.rs:1:1',
            '3 : ┆ [1s] | /src/file.ts',
            '4 : ┆ [1s] | 1:1 error unused name no-unused-vars',
            '5 : ┆ [1s] | [warn] src/file.ts',
            '6 : ┆ [1s] | [warn] Code style issues found in the above file.',
        ])
        result = gate.classify_failure(text)
        self.assertEqual(result['failure_class'], 'gate_unavailable')
        self.assertEqual(result['failures'], [])

    def test_same_lane_diagnostics_survive_other_lane_interleaving(self):
        text = '\n'.join([
            '1 : ┆ [1s] | error: this function has too many arguments',
            '2 : ┆ [1s] | connection failed',
            '1 : ┆ [1s] | --> src/file.rs:1:1',
            '3 : ┆ [1s] | /src/file.ts',
            '2 : ┆ [1s] | connection failed',
            '3 : ┆ [1s] | 1:1 error unused name no-unused-vars',
            '5 : ┆ [1s] | [warn] src/file.ts',
            '2 : ┆ [1s] | connection failed',
            '5 : ┆ [1s] | [warn] Code style issues found in the above file.',
        ])
        result = gate.classify_failure(text)
        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertEqual(len(result['failures']), 3)

    def test_ansi_dagger_wrapped_failure(self):
        result = gate.classify_failure('42 : ┆ [1.3s] | \x1b[31mtest retry ... FAILED\x1b[0m\n')
        self.assertEqual(result['failures'], ['test retry ... FAILED'])

    def test_complete_stream_keeps_middle_failure_and_last_step(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'gate.log'
            with path.open('w') as stream:
                for _ in range(20000):
                    stream.write('ordinary build progress\n')
                stream.write('test middle_failure ... FAILED\n')
                for _ in range(20000):
                    stream.write('ordinary build progress\n')
                stream.write('99 : ┆ withExec cargo clippy --workspace\n')
            result = gate.classify_files(path)
        self.assertEqual(result['failures'], ['test middle_failure ... FAILED'])
        self.assertEqual(result['last_step'], 'withExec cargo clippy --workspace')

    def test_stream_reads_bounded_fragments_even_for_huge_line(self):
        class BoundedReader(io.StringIO):
            def read(self, size=-1):
                raise AssertionError('whole file read forbidden')

            def readline(self, size=-1):
                if size <= 0 or size > gate.MAX_LINE:
                    raise AssertionError('unbounded line read forbidden')
                return super().readline(size)

        text = 'x' * (gate.MAX_LINE * 20) + '\ntest after_huge_line ... FAILED\n'
        with patch.object(Path, 'open', return_value=BoundedReader(text)):
            result = gate.classify_files('fixture')
        self.assertEqual(result['failures'], ['test after_huge_line ... FAILED'])

    def test_retained_evidence_is_bounded_and_deduplicated(self):
        text = ''.join(f'test named_{number} ... FAILED\n' for number in range(100))
        result = gate.classify_failure(text, text)
        self.assertEqual(len(result['failures']), gate.MAX_FAILURES)
        self.assertEqual(len(set(result['failures'])), gate.MAX_FAILURES)
        self.assertTrue(all(len(item) <= gate.MAX_DIAGNOSTIC for item in result['failures']))

    def test_missing_log_is_visible_and_other_output_still_classified(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'output.log'
            output.write_text('test output_failure ... FAILED\n')
            result = gate.classify_files(Path(directory) / 'missing', output)
        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertEqual(result['failures'], ['test output_failure ... FAILED'])
        self.assertEqual(len(result['read_errors']), 1)
        self.assertIn('missing', result['read_errors'][0])

    def test_unreadable_log_reports_read_error(self):
        with patch.object(Path, 'open', side_effect=PermissionError('permission denied')):
            result = gate.classify_files('blocked.log')
        self.assertEqual(result['failure_class'], 'gate_unavailable')
        self.assertEqual(result['read_errors'], ['blocked.log: permission denied'])

    def test_typed_stale_reference_stays_unavailable(self):
        result = gate.classify_failure(
            '[rust] FAILED\nengine stale reference: oi7p3wjykun5qo3au0l0jrcwe\n')
        self.assertEqual(result['failure_class'], 'gate_unavailable')
        self.assertEqual(result['failures'], [])

    def test_named_failure_wins_over_stale_reference(self):
        result = gate.classify_failure(
            'engine stale reference: oi7p3wjykun5qo3au0l0jrcwe\n'
            'test fast_forward ... FAILED\n')
        self.assertEqual(result['failure_class'], 'gate_red')

    def test_skew_warning_does_not_invent_source_verdict(self):
        result = gate.classify_failure('WARN client-version=v0.21.9 server-version=v0.21.8\n')
        self.assertEqual(result['failures'], [])

    def test_cli_summary_does_not_claim_failing_tests_without_names(self):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            gate.main(['summary', str(FIXTURES / 'lost-reference.log')])
        summary = output.getvalue()
        self.assertIn('gate did not produce a test/code verdict', summary)
        self.assertIn('last executed step: withExec cargo test --workspace', summary)
        self.assertNotIn('failing tests:', summary)

    def test_cli_summary_names_actual_failure(self):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            gate.main(['summary', str(FIXTURES / 'rust-failure.log')])
        self.assertIn('failure class: gate_red', output.getvalue())
        self.assertIn('fast_forward_preserves_unrelated_ignored_files', output.getvalue())
