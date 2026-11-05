import io
from pathlib import Path
import resource
import sys
import tempfile
import unittest
from unittest import mock


SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import rust_test_runner
import sharded_cargo_tests
import soak


class RustTestExecWiringTests(unittest.TestCase):
    def test_shard_captures_parent_limit_before_runuser_and_preserves_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            item = {'package': 'sample', 'target': 'integration', 'names': ['one'],
                    'executable': '/tmp/test binary', 'cwd': directory}
            environment = {'TMPDIR': directory, 'HOME': directory, 'XDG_DATA_HOME': directory}

            def execute(command, **options):
                logfile = Path(command[command.index('--logfile') + 1])
                logfile.write_text('ok one\n')
                return mock.Mock(returncode=0, stdout=(
                    'test result: ok. 1 passed; 0 failed; 0 ignored; '
                    '0 measured; 0 filtered out; finished in 0.00s\n'))

            with mock.patch.dict(sharded_cargo_tests.os.environ, {'RUST_TEST_USER': 'test-user', 'RUST_TEST_THREADS': '4'}), \
                    mock.patch.object(resource, 'getrlimit', return_value=(4096, 8192)), \
                    mock.patch.object(sharded_cargo_tests.pwd, 'getpwnam'), \
                    mock.patch.object(sharded_cargo_tests.os, 'chown'), \
                    mock.patch.object(sharded_cargo_tests.subprocess, 'run',
                                      side_effect=execute) as launch, \
                    mock.patch('sys.stdout', new_callable=io.StringIO):
                self.assertEqual(sharded_cargo_tests.run_binary(item, ['one'], True, environment),
                                 (True, 1, 0, 1))
            self.assertEqual(launch.call_count, 1)
            command = launch.call_args.args[0]
            self.assertEqual(command[:-2], [
                'runuser', '-u', 'test-user', '--', 'env',
                f'TMPDIR={directory}', f'HOME={directory}', f'XDG_DATA_HOME={directory}',
                sys.executable, str(rust_test_runner.SCRIPT),
                rust_test_runner.RESTORE_NOFILE, '4096',
                '/tmp/test binary', 'one', '--exact'])
            self.assertEqual(command[-2], '--logfile')
            self.assertEqual(launch.call_args.kwargs['cwd'], directory)
            self.assertEqual(launch.call_args.kwargs['env']['RUST_TEST_THREADS'], '4')

    def test_soak_captures_parent_limit_before_runuser_and_preserves_arguments(self):
        item = {'executable': '/tmp/test binary', 'target': 'integration'}
        with mock.patch.dict(soak.os.environ,
                             {'RUST_TEST_USER': 'test-user', 'RUST_TEST_HOME': '/tmp/test home',
                              'RUST_TEST_THREADS': '4'}), \
                mock.patch.object(resource, 'getrlimit', return_value=(4096, 8192)), \
                mock.patch.object(soak.subprocess, 'run') as launch:
            soak.run_binary(item, '/tmp', ['suite::test', '--exact'])
        self.assertEqual(launch.call_count, 1)
        self.assertEqual(launch.call_args.args[0], [
            'runuser', '-u', 'test-user', '--', 'env',
            'HOME=/tmp/test home', 'XDG_CONFIG_HOME=/tmp/test home/.config',
            'XDG_DATA_HOME=/tmp/test home/.local/share',
            sys.executable, str(rust_test_runner.SCRIPT),
            rust_test_runner.RESTORE_NOFILE, '4096', '/tmp/test binary',
            'suite::test', '--exact'])
        self.assertEqual(launch.call_args.kwargs['cwd'], '/tmp')
        self.assertEqual(launch.call_args.kwargs['env']['RUST_TEST_THREADS'], '4')


if __name__ == '__main__':
    unittest.main()
