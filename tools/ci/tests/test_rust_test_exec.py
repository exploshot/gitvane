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


SCRIPT = Path(__file__).resolve().parents[1] / 'rust_test_exec.py'
sys.path.insert(0, str(SCRIPT.parent))
import rust_test_exec


class RustTestExecTests(unittest.TestCase):
    def test_runuser_command_captures_parent_soft_and_preserves_argv(self):
        arguments = ['env', 'HOME=/tmp/test home', '/tmp/test binary',
                     '--exact', 'suite::test', '$(false)', '--test-threads=1']
        with mock.patch.object(resource, 'getrlimit', return_value=(2048, 8192)):
            command = rust_test_exec.runuser_command('rust-test', arguments)
        self.assertEqual(command, [
            'runuser', '-u', 'rust-test', '--', sys.executable, str(SCRIPT),
            'restore', '2048', *arguments])

    def test_restore_preserves_hard_limit(self):
        with mock.patch.object(resource, 'getrlimit',
                               side_effect=[(1024, 8192), (2048, 8192)]), \
                mock.patch.object(resource, 'setrlimit') as update:
            self.assertEqual(rust_test_exec.restore_nofile(2048), (2048, 8192))
        update.assert_called_once_with(resource.RLIMIT_NOFILE, (2048, 8192))

    def test_existing_parent_limit_does_not_trigger_a_syscall(self):
        with mock.patch.object(resource, 'getrlimit', return_value=(131072, 262144)), \
                mock.patch.object(resource, 'setrlimit') as update:
            self.assertEqual(rust_test_exec.restore_nofile(131072), (131072, 262144))
        update.assert_not_called()

    def test_infinite_parent_limit_is_restored_without_changing_hard_limit(self):
        unlimited = resource.RLIM_INFINITY
        with mock.patch.object(resource, 'getrlimit',
                               side_effect=[(1024, unlimited), (unlimited, unlimited)]), \
                mock.patch.object(resource, 'setrlimit') as update:
            self.assertEqual(rust_test_exec.restore_nofile(unlimited),
                             (unlimited, unlimited))
        update.assert_called_once_with(resource.RLIMIT_NOFILE, (unlimited, unlimited))

    def test_insufficient_hard_limit_refuses_before_exec(self):
        desired = [2048, resource.RLIM_INFINITY]
        self.assertGreaterEqual(len(desired), 2)
        for soft in desired:
            with self.subTest(soft=soft), \
                    mock.patch.object(resource, 'getrlimit', return_value=(1024, 1024)), \
                    mock.patch.object(resource, 'setrlimit') as update, \
                    mock.patch.object(os, 'execvp') as execute:
                with self.assertRaisesRegex(ValueError, 'cannot restore soft limit'):
                    rust_test_exec.main(['restore', str(soft), 'sentinel'])
                update.assert_not_called()
                execute.assert_not_called()

    def test_invalid_prefix_and_saved_limit_refuse_before_exec(self):
        cases = [[], ['unknown', '2048', 'sentinel'], ['run-user', 'rust-test'],
                 ['run-user', '', 'sentinel'], ['restore', 'invalid', 'sentinel'],
                 ['restore', '-2', 'sentinel']]
        self.assertGreaterEqual(len(cases), 6)
        for arguments in cases:
            with self.subTest(arguments=arguments), \
                    mock.patch.object(resource, 'getrlimit') as limits, \
                    mock.patch.object(os, 'execvp') as execute:
                with self.assertRaises(ValueError):
                    rust_test_exec.main(arguments)
                limits.assert_not_called()
                execute.assert_not_called()

    def test_setrlimit_failure_refuses_before_exec(self):
        with mock.patch.object(resource, 'getrlimit', return_value=(1024, 8192)), \
                mock.patch.object(resource, 'setrlimit', side_effect=OSError('denied')), \
                mock.patch.object(os, 'execvp') as execute:
            with self.assertRaisesRegex(OSError, 'denied'):
                rust_test_exec.main(['restore', '2048', 'sentinel'])
        execute.assert_not_called()

    def test_changed_soft_or_hard_postcondition_refuses_before_exec(self):
        observed = [(1024, 8192), (2048, 4096)]
        self.assertGreaterEqual(len(observed), 2)
        for actual in observed:
            with self.subTest(actual=actual), \
                    mock.patch.object(resource, 'getrlimit',
                                      side_effect=[(1024, 8192), actual]), \
                    mock.patch.object(resource, 'setrlimit'), \
                    mock.patch.object(os, 'execvp') as execute:
                with self.assertRaisesRegex(ValueError, 'observed'):
                    rust_test_exec.main(['restore', '2048', 'sentinel'])
                execute.assert_not_called()

    def test_restore_logs_actual_limit_and_executes_unchanged_argv(self):
        arguments = ['env', 'VALUE=with spaces', 'test', '--list', '--exact']
        with mock.patch.object(resource, 'getrlimit', return_value=(2048, 8192)), \
                mock.patch.object(os, 'execvp') as execute, \
                mock.patch('sys.stderr', new_callable=io.StringIO) as stderr:
            rust_test_exec.main(['restore', '2048', *arguments])
        execute.assert_called_once_with('env', arguments)
        self.assertEqual(stderr.getvalue(),
                         'rust test resources: nofile soft=2048 hard=8192\n')

    def test_real_child_restores_captured_limit_opens_files_and_preserves_exit(self):
        with tempfile.TemporaryDirectory() as directory:
            runuser = Path(directory) / 'runuser'
            runuser.write_text(
                f'#!{sys.executable}\n'
                'import os, resource, sys\n'
                'assert sys.argv[1:4] == ["-u", "rust-test", "--"]\n'
                'soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)\n'
                'assert soft == 2048\n'
                'resource.setrlimit(resource.RLIMIT_NOFILE, (1024, hard))\n'
                'os.execv(sys.argv[4], sys.argv[4:])\n'
            )
            runuser.chmod(0o755)
            probe = (
                'import json, os, resource, sys\n'
                'descriptors = [os.open(os.devnull, os.O_RDONLY) for _ in range(1100)]\n'
                'try:\n'
                ' print(json.dumps({"count": len(descriptors), "limits": '
                'resource.getrlimit(resource.RLIMIT_NOFILE), "argv": sys.argv[1:], '
                '"home": os.environ["HOME"], "marker": os.environ["NGG_TEST_MARKER"], '
                '"test_threads": os.environ["RUST_TEST_THREADS"]}))\n'
                'finally:\n'
                ' for descriptor in descriptors: os.close(descriptor)\n'
                'raise SystemExit(37)\n'
            )
            bootstrap = (
                'import os, resource, sys\n'
                'soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)\n'
                'resource.setrlimit(resource.RLIMIT_NOFILE, (2048, hard))\n'
                'os.execv(sys.executable, [sys.executable, *sys.argv[1:]])\n'
            )
            environment = os.environ.copy()
            environment['PATH'] = directory + os.pathsep + environment['PATH']
            environment['NGG_TEST_MARKER'] = 'preserved'
            environment['RUST_TEST_THREADS'] = '4'
            arguments = ['with spaces', '$(false)', '--exact', '--test-threads=1']
            control = subprocess.run(
                [sys.executable, '-c', bootstrap, str(runuser), '-u', 'rust-test', '--',
                 sys.executable, '-c', probe, *arguments],
                env=environment, capture_output=True, text=True, check=False,
            )
            self.assertNotEqual(control.returncode, 0)
            self.assertIn('Too many open files', control.stderr)
            result = subprocess.run(
                [sys.executable, '-c', bootstrap, str(SCRIPT), 'run-user', 'rust-test',
                 'env', 'HOME=/tmp/test home', sys.executable, '-c', probe, *arguments],
                env=environment, capture_output=True, text=True, check=False,
            )
        self.assertEqual(result.returncode, 37, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report['count'], 1100)
        self.assertGreater(report['count'], 1024)
        self.assertEqual(report['limits'], [2048, resource.getrlimit(resource.RLIMIT_NOFILE)[1]])
        self.assertEqual(report['argv'], arguments)
        self.assertEqual(report['home'], '/tmp/test home')
        self.assertEqual(report['marker'], 'preserved')
        self.assertEqual(report['test_threads'], '4')
        self.assertIn('rust test resources: nofile soft=2048 hard=', result.stderr)

    def test_real_child_insufficient_hard_limit_never_executes_target(self):
        bootstrap = (
            'import os, resource, sys\n'
            'resource.setrlimit(resource.RLIMIT_NOFILE, (1024, 1024))\n'
            'os.execv(sys.executable, [sys.executable, *sys.argv[1:]])\n'
        )
        result = subprocess.run(
            [sys.executable, '-c', bootstrap, str(SCRIPT), 'restore', '2048',
             sys.executable, '-c', 'print("target executed")'],
            capture_output=True, text=True, check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, '')
        self.assertIn('hard limit 1024 cannot restore soft limit 2048', result.stderr)


if __name__ == '__main__':
    unittest.main()
