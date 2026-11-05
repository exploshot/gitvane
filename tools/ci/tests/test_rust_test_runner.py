import importlib.util
import io
import json
import os
from pathlib import Path
import resource
import subprocess
import sys
import unittest
from unittest import mock


SCRIPT = Path(__file__).resolve().parents[1] / 'rust_test_runner.py'
SPEC = importlib.util.spec_from_file_location('rust_test_runner', SCRIPT)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)
RESET_NOFILE = 32
INHERITED_NOFILE = 128
DESCRIPTOR_POPULATION = 64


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
        for value in values:
            with self.subTest(value=value), \
                    mock.patch.object(runner.resource, 'getrlimit', return_value=(value, 8192)):
                with self.assertRaisesRegex(ValueError, 'positive finite inherited'):
                    runner.unprivileged_command(['/tmp/test'], {})

    def test_invalid_transferred_limits_refuse_before_execution(self):
        values = ['', '0', '-1', '+128', ' 128', '128\n', '1.5', 'infinity']
        for value in values:
            with self.subTest(value=value), mock.patch.object(runner.os, 'execvp') as execute:
                with self.assertRaisesRegex(ValueError, 'positive finite integer'):
                    runner.main([runner.RESTORE_NOFILE, value, '/tmp/test'])
                execute.assert_not_called()

    def test_root_identity_is_refused_before_changing_limits(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=0), \
                mock.patch.object(runner.resource, 'setrlimit') as change:
            with self.assertRaisesRegex(ValueError, 'unprivileged user'):
                runner.restore_nofile('4096')
        change.assert_not_called()

    def test_restoration_preserves_hard_limit_and_checks_effective_values(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=1000), \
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
        with mock.patch.object(runner.os, 'geteuid', return_value=1000), \
                mock.patch.object(runner.resource, 'getrlimit', return_value=(1024, 2048)), \
                mock.patch.object(runner.resource, 'setrlimit') as change, \
                mock.patch.object(runner.os, 'execvp') as execute:
            with self.assertRaisesRegex(ValueError, 'exceeds.*hard limit'):
                runner.main([runner.RESTORE_NOFILE, '4096', '/tmp/test'])
        change.assert_not_called()
        execute.assert_not_called()

    def test_failed_restoration_or_readback_never_executes(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=1000), \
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
                  'arguments': sys.argv[2:]}))
sys.exit(17)
'''
        launcher = '''
import errno, importlib.util, os, resource, sys
from unittest import mock
script, reset, inherited, count, child = sys.argv[1:]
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
assert files
for file in files:
    file.close()
with mock.patch.object(runner.os, 'geteuid', return_value=1000):
    runner.main([runner.RESTORE_NOFILE, str(inherited), sys.executable, '-c', child,
                 count, 'suite::literal;$(false)', '--test-threads=3'])
'''
        result = subprocess.run([
            sys.executable, '-c', launcher, str(SCRIPT), str(RESET_NOFILE),
            str(INHERITED_NOFILE), str(DESCRIPTOR_POPULATION), child,
        ], capture_output=True, text=True, check=False)
        self.assertEqual(result.returncode, 17, result.stderr)
        output = json.loads(result.stdout)
        self.assertEqual(output['opened'], DESCRIPTOR_POPULATION)
        self.assertEqual(output['limit'], [INHERITED_NOFILE, INHERITED_NOFILE])
        self.assertEqual(output['arguments'], ['suite::literal;$(false)', '--test-threads=3'])
        self.assertEqual(resource.getrlimit(resource.RLIMIT_NOFILE), original)


if __name__ == '__main__':
    unittest.main()
