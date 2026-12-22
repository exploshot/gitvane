import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock


sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import soak


class SoakTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        package = self.root / 'crates/sample'
        package.mkdir(parents=True)
        (self.root / 'Cargo.toml').write_text('[workspace]\nmembers = ["crates/sample"]\n')
        (package / 'Cargo.toml').write_text('[package]\nname = "sample"\n')

    def test_second_run_reports_failing_name_and_stops(self):
        artifacts = self.root / 'artifacts.json'
        binaries = [{'executable': '/tmp/first', 'target': 'first'},
                    {'executable': '/tmp/second', 'target': 'second'}]
        artifacts.write_text(json.dumps({
            'package': 'sample', 'cwd': str(self.root / 'crates/sample'),
            'binaries': binaries,
        }))
        passed = 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n'
        failed = ('test suite::first ... FAILED\n'
                  'test result: FAILED. 0 passed; 1 failed; 0 ignored; '
                  '0 measured; 0 filtered out;\n')
        results = [mock.Mock(returncode=0, stdout=passed),
                   mock.Mock(returncode=0, stdout=passed),
                   mock.Mock(returncode=1, stdout=failed)]
        with mock.patch.object(soak, 'ROOT', self.root), \
                mock.patch.object(soak, 'ARTIFACTS', artifacts), \
                mock.patch.object(soak, 'list_tests',
                                  side_effect=[['suite::first'], ['suite::second']]), \
                mock.patch.object(soak, 'run_binary', side_effect=results) as runner, \
                mock.patch('sys.stderr', new_callable=io.StringIO) as stderr:
            self.assertEqual(soak.run('sample', '3', 'suite::', []), 1)
        self.assertEqual(runner.call_count, 3)
        self.assertIn('soak run 2/3 failed: failing test names: suite::first', stderr.getvalue())

    def test_no_matching_tests_fails_before_any_run(self):
        artifacts = self.root / 'artifacts.json'
        artifacts.write_text(json.dumps({
            'package': 'sample', 'cwd': str(self.root / 'crates/sample'),
            'binaries': [{'executable': '/tmp/first', 'target': 'first'}],
        }))
        with mock.patch.object(soak, 'ROOT', self.root), \
                mock.patch.object(soak, 'ARTIFACTS', artifacts), \
                mock.patch.object(soak, 'list_tests', return_value=['other::test']), \
                mock.patch.object(soak, 'run_binary') as runner:
            with self.assertRaisesRegex(ValueError, 'selected no tests'):
                soak.run('sample', '3', 'suite::', [])
        runner.assert_not_called()

    def test_ignored_selected_test_fails_with_its_name(self):
        artifacts = self.root / 'artifacts.json'
        artifacts.write_text(json.dumps({
            'package': 'sample', 'cwd': str(self.root / 'crates/sample'),
            'binaries': [{'executable': '/tmp/sample', 'target': 'sample_tests'}],
        }))
        result = mock.Mock(returncode=0, stdout=(
            'test suite::active ... ok\n'
            'test suite::ignored ... ignored\n'
            'test result: ok. 1 passed; 0 failed; 1 ignored; '
            '0 measured; 0 filtered out;\n'
        ))
        with mock.patch.object(soak, 'ROOT', self.root), \
                mock.patch.object(soak, 'ARTIFACTS', artifacts), \
                mock.patch.object(soak, 'list_tests',
                                  return_value=['suite::active', 'suite::ignored']), \
                mock.patch.object(soak, 'run_binary', return_value=result) as runner, \
                mock.patch('sys.stderr', new_callable=io.StringIO) as stderr:
            self.assertEqual(soak.run('sample', '2', 'suite::', []), 1)
        self.assertEqual(runner.call_count, 1)
        self.assertIn('soak run 1/2 failed: ignored test names: suite::ignored', stderr.getvalue())


if __name__ == '__main__':
    unittest.main()
