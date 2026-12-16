import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

INPUTS = (
    'Cargo.toml',
    'Makefile',
    'ci/src/index.ts',
    'tools/ci/soak.py',
)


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

    def test_argument_validation_rejects_missing_or_zero_runs_and_empty_package(self):
        cases = (
            ('', '3', '', 'SOAK_PACKAGE'),
            ('unknown', '3', '', 'SOAK_PACKAGE'),
            ('sample', '', '', 'SOAK_RUNS'),
            ('sample', '0', '', 'SOAK_RUNS'),
            ('sample', '-1', '', 'SOAK_RUNS'),
            ('sample', 'abc', '', 'SOAK_RUNS'),
            ('sample', '2147483648', '', 'SOAK_RUNS'),
            ('sample', '3', '--list', 'SOAK_FILTER'),
        )
        self.assertGreater(len(cases), 0)
        for package, runs, filter_text, message in cases:
            with self.subTest(package=package, runs=runs, filter=filter_text):
                with self.assertRaisesRegex(ValueError, message):
                    soak.validate_args(package, runs, filter_text, self.root)
        self.assertEqual(soak.validate_args('sample', '50', 'suite::', self.root),
                         (self.root / 'crates/sample', 50))

    def test_make_soak_validates_before_dagger_under_the_gate_lock(self):
        source = (Path(__file__).resolve().parents[3] / 'Makefile').read_text()
        targets = source.split('override GATED_TARGETS := ', 1)[1].split('\n', 1)[0].split()
        self.assertGreater(len(targets), 0)
        self.assertEqual(targets.count('soak'), 1)
        recipes = source.split('\nsoak:\n', 1)
        self.assertEqual(len(recipes), 2)
        recipe = recipes[1].split('\n\n', 1)[0]
        self.assertLess(recipe.index('soak.py validate'), recipe.index('$(DAGGER_RUN) soak'))
        self.assertIn('--progress plain', source)
        self.assertIn('--engine "$(DAGGER_ENGINE)"', source)

    def test_ci_soak_passes_root_only_inventory(self):
        source = (Path(__file__).resolve().parents[3] / 'ci/src/index.ts').read_text()
        soak_lane = source.split('async soak(', 1)[1].split('  @func()', 1)[0]
        self.assertIn("'run', packageName, String(runs), filter, JSON.stringify(ROOT_ONLY_TESTS)",
                      soak_lane)

    def test_build_invokes_one_no_run_compile_and_records_selected_artifact(self):
        executable = self.root / 'target/debug/deps/sample-test'
        executable.parent.mkdir(parents=True)
        executable.write_bytes(b'test')
        artifacts = self.root / 'artifacts.json'
        metadata = {'workspace_members': ['sample-id'],
                    'packages': [{'id': 'sample-id', 'name': 'sample'}]}
        artifact = {'reason': 'compiler-artifact', 'package_id': 'sample-id',
                    'profile': {'test': True}, 'target': {'name': 'sample_tests'},
                    'executable': str(executable)}
        completed = mock.Mock(returncode=0, stdout=json.dumps(artifact) + '\n')
        with mock.patch.object(soak, 'ROOT', self.root), \
                mock.patch.object(soak, 'TARGET_ROOT', self.root / 'target'), \
                mock.patch.object(soak, 'ARTIFACTS', artifacts), \
                mock.patch.object(soak.subprocess, 'check_output',
                                  return_value=json.dumps(metadata)), \
                mock.patch.object(soak.subprocess, 'run', return_value=completed) as runner:
            soak.build('sample')
        self.assertEqual(runner.call_count, 1)
        self.assertEqual(runner.call_args.args[0][2:],
                         ['test', '--locked', '-p', 'sample', '--no-run',
                          '--message-format=json'])
        self.assertEqual(json.loads(artifacts.read_text())['binaries'],
                         [{'executable': str(executable), 'target': 'sample_tests'}])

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

    def test_root_only_selection_runs_as_root_and_regular_selection_skips_it(self):
        artifacts = self.root / 'artifacts.json'
        artifacts.write_text(json.dumps({
            'package': 'sample', 'cwd': str(self.root / 'crates/sample'),
            'binaries': [{'executable': '/tmp/sample', 'target': 'sample_tests'}],
        }))
        result = mock.Mock(returncode=0, stdout=(
            'test result: ok. 1 passed; 0 failed; 0 ignored; '
            '0 measured; 1 filtered out;\n'
        ))
        root_only = [{'package': 'sample', 'target': 'sample_tests', 'name': 'suite::root'}]
        with mock.patch.object(soak, 'ROOT', self.root), \
                mock.patch.object(soak, 'ARTIFACTS', artifacts), \
                mock.patch.object(soak, 'list_tests',
                                  return_value=['suite::regular', 'suite::root']), \
                mock.patch.object(soak, 'run_binary', return_value=result) as runner:
            self.assertEqual(soak.run('sample', '2', 'suite::', root_only), 0)
        self.assertEqual(runner.call_count, 4)
        self.assertEqual(runner.call_args_list[0].args[2:],
                         (['suite::', '--skip', 'suite::root'], False))
        self.assertEqual(runner.call_args_list[1].args[2:],
                         (['suite::root', '--exact'], True))

    def test_root_binary_bypasses_runuser(self):
        binary = {'executable': '/tmp/sample', 'target': 'sample_tests'}
        with mock.patch.object(soak, 'TARGET_ROOT', self.root / 'target'), \
                mock.patch.object(soak.subprocess, 'run', return_value=mock.Mock()) as runner:
            soak.run_binary(binary, '/tmp', ['suite::root', '--exact'], True)
        self.assertEqual(runner.call_args.args[0],
                         ['/tmp/sample', 'suite::root', '--exact'])

    def test_unprivileged_binary_uses_limit_preserving_runner(self):
        binary = {'executable': '/tmp/sample', 'target': 'sample_tests'}
        with mock.patch.dict(soak.os.environ, {'RUST_TEST_HOME': '/home/test-user'}), \
                mock.patch.object(soak.rust_test_runner, 'unprivileged_command',
                                  return_value=['limit-preserving-runner']) as build, \
                mock.patch.object(soak.subprocess, 'run', return_value=mock.Mock()) as launch:
            soak.run_binary(binary, '/tmp', ['suite::regular', '--exact'])
        build.assert_called_once_with(['/tmp/sample', 'suite::regular', '--exact'], {
            'HOME': '/home/test-user',
            'XDG_CONFIG_HOME': '/home/test-user/.config',
            'XDG_DATA_HOME': '/home/test-user/.local/share',
        })
        self.assertEqual(launch.call_args.args[0], ['limit-preserving-runner'])


if __name__ == '__main__':
    unittest.main()
