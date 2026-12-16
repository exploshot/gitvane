import importlib.util
import io
import json
import os
from pathlib import Path
import resource
import signal
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr
from unittest import mock

INPUTS = (
    'ci/src/index.ts',
    'tools/ci/rust_test_exec.py',
    'tools/ci/rust_test_runner.py',
)


SCRIPT = Path(__file__).resolve().parents[1] / 'rust_test_exec.py'
SPEC = importlib.util.spec_from_file_location('rust_test_exec', SCRIPT)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)
LOW_SOFT_LIMIT = 64
INHERITED_HARD_LIMIT = 4096
OPEN_DESCRIPTOR_COUNT = 256
CHILD_EXIT_STATUS = 23
CHILD_PROBE = '''import json, os, resource, sys
descriptors = [os.open(os.devnull, os.O_RDONLY) for _ in range(int(sys.argv[1]))]
print(json.dumps({'limits': resource.getrlimit(resource.RLIMIT_NOFILE),
                  'opened': len(descriptors), 'args': sys.argv[2:],
                  'cwd': os.getcwd(), 'uid': os.geteuid(),
                  'environment': os.environ['NGG_TEST_EXEC_VALUE']}))
for descriptor in descriptors:
    os.close(descriptor)
'''


def constrained_child(command, **kwargs):
    launcher = '''import os, resource, sys
resource.setrlimit(resource.RLIMIT_NOFILE, (int(sys.argv[1]), int(sys.argv[2])))
os.execvp(sys.argv[3], sys.argv[3:])
'''
    return subprocess.run(
        [sys.executable, '-c', launcher, str(LOW_SOFT_LIMIT),
         str(INHERITED_HARD_LIMIT), *command],
        capture_output=True, text=True, check=False, **kwargs,
    )


class RustTestExecTests(unittest.TestCase):
    def test_exec_child_opens_files_past_reset_limit_without_changing_identity(self):
        arguments = ['space separated', '$(not-a-command)', '--exact']
        command = [sys.executable, '-c', CHILD_PROBE, str(OPEN_DESCRIPTOR_COUNT), *arguments]
        with tempfile.TemporaryDirectory() as directory:
            environment = dict(os.environ, NGG_TEST_EXEC_VALUE='inherited value')
            before = constrained_child(command, cwd=directory, env=environment)
            self.assertNotEqual(before.returncode, 0)
            self.assertIn('Too many open files', before.stderr)
            after = constrained_child([sys.executable, str(SCRIPT), *command],
                                      cwd=directory, env=environment)
            self.assertEqual(after.returncode, 0, after.stderr)
            observed = json.loads(after.stdout)
            self.assertEqual(observed['opened'], OPEN_DESCRIPTOR_COUNT)
            self.assertGreater(observed['opened'], LOW_SOFT_LIMIT)
            self.assertEqual(observed['limits'], [INHERITED_HARD_LIMIT, INHERITED_HARD_LIMIT])
            self.assertEqual(observed['args'], arguments)
            self.assertEqual(Path(observed['cwd']), Path(directory).resolve())
            self.assertEqual(observed['uid'], os.geteuid())
            self.assertEqual(observed['environment'], environment['NGG_TEST_EXEC_VALUE'])
            self.assertIn(f'inherited_soft={LOW_SOFT_LIMIT} soft={INHERITED_HARD_LIMIT} '
                          f'hard={INHERITED_HARD_LIMIT}', after.stderr)

    def test_exec_preserves_child_failure_status(self):
        result = constrained_child([sys.executable, str(SCRIPT), sys.executable,
                                    '-c', f'raise SystemExit({CHILD_EXIT_STATUS})'])
        self.assertEqual(result.returncode, CHILD_EXIT_STATUS, result.stderr)

    def test_exec_preserves_child_signal(self):
        result = constrained_child([sys.executable, str(SCRIPT), sys.executable,
                                    '-c', 'import os, signal; os.kill(os.getpid(), signal.SIGTERM)'])
        self.assertEqual(result.returncode, -signal.SIGTERM, result.stderr)

    def test_limit_read_failure_refuses_execution(self):
        with mock.patch.object(runner.resource, 'getrlimit', side_effect=OSError('read denied')), \
                mock.patch.object(runner.os, 'execvp') as execute:
            with self.assertRaisesRegex(OSError, 'read denied'):
                runner.run(['test-binary'])
        execute.assert_not_called()

    def test_limit_write_failure_refuses_execution(self):
        with mock.patch.object(runner.resource, 'getrlimit',
                               return_value=(LOW_SOFT_LIMIT, INHERITED_HARD_LIMIT)), \
                mock.patch.object(runner.resource, 'setrlimit', side_effect=OSError('write denied')), \
                mock.patch.object(runner.os, 'execvp') as execute:
            with self.assertRaisesRegex(OSError, 'write denied'):
                runner.run(['test-binary'])
        execute.assert_not_called()

    def test_limit_verification_refuses_execution_when_promotion_did_not_apply(self):
        with mock.patch.object(runner.resource, 'getrlimit',
                               return_value=(LOW_SOFT_LIMIT, INHERITED_HARD_LIMIT)), \
                mock.patch.object(runner.resource, 'setrlimit') as change, \
                mock.patch.object(runner.os, 'execvp') as execute:
            with self.assertRaisesRegex(ValueError, 'file descriptor limits differ'):
                runner.run(['test-binary'])
        change.assert_called_once_with(resource.RLIMIT_NOFILE,
                                       (INHERITED_HARD_LIMIT, INHERITED_HARD_LIMIT))
        execute.assert_not_called()

    def test_already_promoted_limit_is_not_rewritten(self):
        with mock.patch.object(runner.resource, 'getrlimit',
                               return_value=(INHERITED_HARD_LIMIT, INHERITED_HARD_LIMIT)), \
                mock.patch.object(runner.resource, 'setrlimit') as change, \
                mock.patch.object(runner.os, 'execvp') as execute, \
                redirect_stderr(io.StringIO()):
            runner.run(['test-binary', '--exact'])
        change.assert_not_called()
        execute.assert_called_once_with('test-binary', ['test-binary', '--exact'])

    def test_missing_executable_refuses_before_changing_limits(self):
        with mock.patch.object(runner.resource, 'getrlimit') as read:
            with self.assertRaisesRegex(ValueError, 'executable is required'):
                runner.run([])
        read.assert_not_called()

    def test_cargo_target_runner_restores_limits_after_switching_user(self):
        source = (SCRIPT.parents[2] / 'ci/src/index.ts').read_text()
        runners = [line for line in source.splitlines()
                   if line.startswith('const RUST_TEST_RUNNER = ')]
        self.assertEqual(len(runners), 1)
        self.assertIn("const RUST_TEST_RUNNER = 'python3 /src/tools/ci/rust_test_runner.py'", source)
        wrapper = (SCRIPT.parent / 'rust_test_runner.py').read_text()
        self.assertIn("TEST_EXEC = SCRIPT.with_name('rust_test_exec.py')", wrapper)
        self.assertIn('command = [sys.executable, str(TEST_EXEC), *arguments[2:]]', wrapper)
        self.assertIn('withEnvVariable(`CARGO_TARGET_${target}_RUNNER`, RUST_TEST_RUNNER)', source)


if __name__ == '__main__':
    unittest.main()
