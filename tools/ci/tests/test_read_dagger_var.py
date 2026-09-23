import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'read_dagger_var.py'
SPEC = importlib.util.spec_from_file_location('read_dagger_var', SCRIPT)
reader = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(reader)


class ReadDaggerVarTests(unittest.TestCase):
    def test_quoted_unquoted_and_exported_assignments(self):
        cases = [
            ('GATE_CARGO_JOBS=2\n', '2'),
            ('export GATE_CARGO_JOBS="3"\n', '3'),
            ("GATE_CARGO_JOBS='4'\n", '4'),
        ]
        checked = 0
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'env'
            for source, expected in cases:
                path.write_text(source)
                self.assertEqual(reader.read_variable('GATE_CARGO_JOBS', [path]), expected)
                checked += 1
        self.assertGreater(checked, 0)
        self.assertEqual(checked, len(cases))

    def test_invalid_assignment_or_zero_does_not_fall_back_to_auto(self):
        cases = ['GATE_LANES=0\n', 'GATE_LANES = 2 3\n',
                 'export GATE_LANES 2\n', 'GATE_LANES=\n']
        checked = 0
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'env'
            for source in cases:
                path.write_text(source)
                self.assertEqual(reader.read_variable('GATE_LANES', [path]), reader.INVALID)
                checked += 1
        self.assertGreater(checked, 0)
        self.assertEqual(checked, len(cases))

    def test_later_file_overrides_earlier_file(self):
        with tempfile.TemporaryDirectory() as directory:
            first = Path(directory) / 'first'
            second = Path(directory) / 'second'
            first.write_text('export GATE_CARGO_JOBS="2"\n')
            second.write_text('GATE_CARGO_JOBS=3\n')
            self.assertEqual(reader.read_variable('GATE_CARGO_JOBS', [first, second]), '3')

    def test_unbalanced_quote_and_unreadable_file_fail_closed(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'env'
            path.write_text('DOCKER_HOST="ssh://engine\n')
            self.assertEqual(reader.read_variable('DOCKER_HOST', [path]), reader.INVALID)
            path.write_bytes(b'DOCKER_HOST=\xff')
            self.assertEqual(reader.read_variable('DOCKER_HOST', [path]), reader.INVALID)
