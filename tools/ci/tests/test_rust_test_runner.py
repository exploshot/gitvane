import importlib.util
import json
import os
from pathlib import Path
import resource
import subprocess
import sys
import unittest
from unittest import mock


SCRIPT = Path(__file__).resolve().parents[1] / 'rust_test_runner.py'
sys.path.insert(0, str(SCRIPT.parent))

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

    def test_root_identity_is_refused_before_changing_limits(self):
        with mock.patch.object(runner.os, 'geteuid', return_value=0), \
                mock.patch.object(runner.resource, 'setrlimit') as change:
            with self.assertRaisesRegex(ValueError, 'unprivileged user'):
                runner.restore_nofile('4096')
        change.assert_not_called()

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


if __name__ == '__main__':
    unittest.main()
