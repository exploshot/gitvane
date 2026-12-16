import importlib.util
import io
import json
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

INPUTS = (
    'tools/ci/rust_test_runner.py',
    'tools/ci/sharded_cargo_tests.py',
    'tools/ci/soak.py',
)


SCRIPT = Path(__file__).resolve().parents[1] / 'rust_test_runner.py'
sys.path.insert(0, str(SCRIPT.parent))
import sharded_cargo_tests
import soak

SPEC = importlib.util.spec_from_file_location('rust_test_runner', SCRIPT)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)
RESET_NOFILE = 32
INHERITED_NOFILE = 128
DESCRIPTOR_POPULATION = 64
UNPRIVILEGED_UID = 1000
CHILD_EXIT_STATUS = 17
TEST_THREAD_BUDGET = '4'
TEST_HOME = '/tmp/test home'


class RustTestRunnerTests(unittest.TestCase):
    def test_unprivileged_command_transfers_original_limit_environment_and_arguments(self):
        arguments = ['/tmp/test executable', 'suite::case', '--exact', '--test-threads=3']
        environment = {'HOME': '/tmp/shard home', 'TMPDIR': '/tmp/shard tmp'}
        with mock.patch.object(runner.resource, 'getrlimit', return_value=(4096, 8192)), \
                mock.patch.dict(runner.os.environ, {'RUST_TEST_USER': 'test-user'}):
            command = runner.unprivileged_command(arguments, environment)
        self.assertEqual(command, [
            'runuser', '-u', 'test-user', '--', 'env',
            'HOME=/tmp/shard home', 'TMPDIR=/tmp/shard tmp',
            sys.executable, str(SCRIPT), runner.RESTORE_NOFILE, '4096', *arguments,
        ])

    def test_cargo_entrypoint_preserves_isolated_home(self):
        arguments = ['/tmp/test', '--list']
        with mock.patch.dict(runner.os.environ, {'RUST_TEST_HOME': '/home/test-user'}), \
                mock.patch.object(runner, 'unprivileged_command', return_value=['runuser']) as build, \
                mock.patch.object(runner.os, 'execvp') as execute:
            runner.main(arguments)
        build.assert_called_once_with(arguments, {
            'HOME': '/home/test-user',
            'XDG_CONFIG_HOME': '/home/test-user/.config',
            'XDG_DATA_HOME': '/home/test-user/.local/share',
        })
        execute.assert_called_once_with('runuser', ['runuser'])

    def test_nonpositive_and_unlimited_inherited_limits_are_refused(self):
        values = [0, -2, resource.RLIM_INFINITY]
        with mock.patch.object(runner, 'unprivileged_command',
                               wraps=runner.unprivileged_command) as attempts:
            for value in values:
                with self.subTest(value=value), \
                        mock.patch.object(runner.resource, 'getrlimit', return_value=(value, 8192)):
                    with self.assertRaisesRegex(ValueError, 'positive finite inherited'):
                        runner.unprivileged_command(['/tmp/test'], {})
        self.assertGreater(attempts.call_count, 0)

    def test_invalid_transferred_limits_refuse_before_execution(self):
        values = ['', '0', '-1', '+128', ' 128', '128\n', '1.5', 'infinity']
        with mock.patch.object(runner, 'restore_nofile', wraps=runner.restore_nofile) as attempts:
            for value in values:
                with self.subTest(value=value), mock.patch.object(runner.os, 'execvp') as execute:
                    with self.assertRaisesRegex(ValueError, 'positive finite integer'):
                        runner.main([runner.RESTORE_NOFILE, value, '/tmp/test'])
                    execute.assert_not_called()
        self.assertGreater(attempts.call_count, 0)

    def test_root_identity_is_refused_before_changing_limits(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=0), \
                mock.patch.object(runner.resource, 'setrlimit') as change:
            with self.assertRaisesRegex(ValueError, 'unprivileged user'):
                runner.restore_nofile('4096')
        change.assert_not_called()

    def test_restoration_preserves_hard_limit_and_checks_effective_values(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=UNPRIVILEGED_UID), \
                mock.patch.object(runner.resource, 'getrlimit',
                                  side_effect=[(1024, 8192), (4096, 8192)]) as read, \
                mock.patch.object(runner.resource, 'setrlimit') as change, \
                mock.patch('sys.stderr', new_callable=io.StringIO) as output:
            runner.restore_nofile('4096')
        self.assertEqual(read.call_count, 2)
        change.assert_called_once_with(resource.RLIMIT_NOFILE, (4096, 8192))
        self.assertIn('inherited=4096 after-runuser=1024 effective=4096 hard=8192',
                      output.getvalue())

    def test_insufficient_hard_limit_refuses_before_execution(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=UNPRIVILEGED_UID), \
                mock.patch.object(runner.resource, 'getrlimit', return_value=(1024, 2048)), \
                mock.patch.object(runner.resource, 'setrlimit') as change, \
                mock.patch.object(runner.os, 'execvp') as execute:
            with self.assertRaisesRegex(ValueError, 'exceeds.*hard limit'):
                runner.main([runner.RESTORE_NOFILE, '4096', '/tmp/test'])
        change.assert_not_called()
        execute.assert_not_called()

    def test_failed_restoration_or_readback_never_executes(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=UNPRIVILEGED_UID), \
                mock.patch.object(runner.resource, 'getrlimit', return_value=(1024, 8192)), \
                mock.patch.object(runner.resource, 'setrlimit') as change, \
                mock.patch.object(runner.os, 'execvp') as execute:
            with self.assertRaisesRegex(ValueError, 'did not restore'):
                runner.main([runner.RESTORE_NOFILE, '4096', '/tmp/test'])
            change.side_effect = PermissionError('denied')
            with self.assertRaisesRegex(PermissionError, 'denied'):
                runner.main([runner.RESTORE_NOFILE, '4096', '/tmp/test'])
        self.assertEqual(change.call_count, 2)
        execute.assert_not_called()

    def test_real_descriptor_reset_is_restored_before_exec_and_exit_is_preserved(self):
        original = resource.getrlimit(resource.RLIMIT_NOFILE)
        child = '''
import json, os, resource, sys
count = int(sys.argv[1])
files = [open(os.devnull, 'rb') for _ in range(count)]
print(json.dumps({'opened': len(files), 'limit': resource.getrlimit(resource.RLIMIT_NOFILE),
                  'arguments': sys.argv[3:], 'home': os.environ['HOME'],
                  'marker': os.environ['NGG_TEST_MARKER'],
                  'test_threads': os.environ['RUST_TEST_THREADS']}))
sys.exit(int(sys.argv[2]))
'''
        launcher = '''
import errno, importlib.util, os, resource, sys
from unittest import mock
script, reset, inherited, count, child, uid, exit_status = sys.argv[1:]
reset, inherited = int(reset), int(inherited)
spec = importlib.util.spec_from_file_location('runner', script)
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
resource.setrlimit(resource.RLIMIT_NOFILE, (reset, inherited))
files = []
try:
    for _ in range(int(count)):
        files.append(open(os.devnull, 'rb'))
except OSError as error:
    assert error.errno == errno.EMFILE, error
else:
    raise AssertionError('reset did not reproduce descriptor exhaustion')
assert len(files) > 0
for file in files:
    file.close()
with mock.patch.object(runner.os, 'geteuid', return_value=int(uid)):
    runner.main([runner.RESTORE_NOFILE, str(inherited), sys.executable, '-c', child,
                 count, exit_status, 'suite::literal;$(false)', '--test-threads=3'])
'''
        environment = dict(os.environ, HOME=TEST_HOME, NGG_TEST_MARKER='preserved',
                           RUST_TEST_THREADS=TEST_THREAD_BUDGET)
        result = subprocess.run([
            sys.executable, '-c', launcher, str(SCRIPT), str(RESET_NOFILE),
            str(INHERITED_NOFILE), str(DESCRIPTOR_POPULATION), child,
            str(UNPRIVILEGED_UID), str(CHILD_EXIT_STATUS),
        ], env=environment, capture_output=True, text=True, check=False)
        self.assertEqual(result.returncode, CHILD_EXIT_STATUS, result.stderr)
        output = json.loads(result.stdout)
        self.assertGreater(output['opened'], RESET_NOFILE)
        self.assertEqual(output['opened'], DESCRIPTOR_POPULATION)
        self.assertEqual(output['home'], TEST_HOME)
        self.assertEqual(output['marker'], 'preserved')
        self.assertEqual(output['test_threads'], TEST_THREAD_BUDGET)
        self.assertEqual(output['limit'], [INHERITED_NOFILE, INHERITED_NOFILE])
        self.assertEqual(output['arguments'], ['suite::literal;$(false)', '--test-threads=3'])
        self.assertEqual(resource.getrlimit(resource.RLIMIT_NOFILE), original)

    def test_changed_hard_limit_readback_never_executes(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=UNPRIVILEGED_UID), \
                mock.patch.object(runner.resource, 'getrlimit', side_effect=[
                    (RESET_NOFILE, INHERITED_NOFILE),
                    (INHERITED_NOFILE, resource.RLIM_INFINITY),
                ]), \
                mock.patch.object(runner.resource, 'setrlimit'), \
                mock.patch.object(runner.os, 'execvp') as execute:
            with self.assertRaisesRegex(ValueError, 'did not restore'):
                runner.main([runner.RESTORE_NOFILE, str(INHERITED_NOFILE), '/tmp/test'])
        execute.assert_not_called()

    def test_missing_executable_refuses_before_resource_access_or_execution(self):
        with mock.patch.object(runner.resource, 'getrlimit') as limits, \
                mock.patch.object(runner.os, 'execvp') as execute:
            with self.assertRaisesRegex(ValueError, 'missing test executable'):
                runner.main([])
            with self.assertRaisesRegex(ValueError, 'missing inherited limit or test executable'):
                runner.main([runner.RESTORE_NOFILE, str(INHERITED_NOFILE)])
            with self.assertRaisesRegex(ValueError, 'missing test executable'):
                runner.unprivileged_command([], {})
        limits.assert_not_called()
        execute.assert_not_called()

    def test_real_child_insufficient_hard_limit_never_executes_target(self):
        launcher = '''
import importlib.util, resource, sys
from unittest import mock
script, reset, inherited, uid = sys.argv[1:]
spec = importlib.util.spec_from_file_location('runner', script)
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
resource.setrlimit(resource.RLIMIT_NOFILE, (int(reset), int(reset)))
with mock.patch.object(runner.os, 'geteuid', return_value=int(uid)):
    runner.main([runner.RESTORE_NOFILE, inherited, sys.executable,
                 '-c', 'print("target executed")'])
'''
        result = subprocess.run([
            sys.executable, '-c', launcher, str(SCRIPT), str(RESET_NOFILE),
            str(INHERITED_NOFILE), str(UNPRIVILEGED_UID),
        ], capture_output=True, text=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, '')
        self.assertIn('exceeds the unprivileged hard limit', result.stderr)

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

            with mock.patch.dict(sharded_cargo_tests.os.environ, {'RUST_TEST_USER': 'test-user', 'RUST_TEST_THREADS': TEST_THREAD_BUDGET}), \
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
                sys.executable, str(runner.SCRIPT),
                runner.RESTORE_NOFILE, '4096',
                '/tmp/test binary', 'one', '--exact'])
            self.assertEqual(command[-2], '--logfile')
            self.assertEqual(launch.call_args.kwargs['cwd'], directory)
            self.assertEqual(launch.call_args.kwargs['env']['RUST_TEST_THREADS'], TEST_THREAD_BUDGET)

    def test_soak_captures_parent_limit_before_runuser_and_preserves_arguments(self):
        item = {'executable': '/tmp/test binary', 'target': 'integration'}
        with mock.patch.dict(soak.os.environ,
                             {'RUST_TEST_USER': 'test-user', 'RUST_TEST_HOME': '/tmp/test home',
                              'RUST_TEST_THREADS': TEST_THREAD_BUDGET}), \
                mock.patch.object(resource, 'getrlimit', return_value=(4096, 8192)), \
                mock.patch.object(soak.subprocess, 'run') as launch:
            soak.run_binary(item, '/tmp', ['suite::test', '--exact'])
        self.assertEqual(launch.call_count, 1)
        self.assertEqual(launch.call_args.args[0], [
            'runuser', '-u', 'test-user', '--', 'env',
            'HOME=/tmp/test home', 'XDG_CONFIG_HOME=/tmp/test home/.config',
            'XDG_DATA_HOME=/tmp/test home/.local/share',
            sys.executable, str(runner.SCRIPT),
            runner.RESTORE_NOFILE, '4096', '/tmp/test binary',
            'suite::test', '--exact'])
        self.assertEqual(launch.call_args.kwargs['cwd'], '/tmp')
        self.assertEqual(launch.call_args.kwargs['env']['RUST_TEST_THREADS'], TEST_THREAD_BUDGET)


if __name__ == '__main__':
    unittest.main()
