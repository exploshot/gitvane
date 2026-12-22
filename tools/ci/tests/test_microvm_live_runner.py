import ast
import importlib.util
import hashlib
import io
import os
from pathlib import Path
import re
import tempfile
from contextlib import redirect_stdout
import unittest
from unittest.mock import MagicMock, patch


ROOT = Path(__file__).resolve().parents[3]
RUNNER = ROOT / 'tools/benchmarks/microvm/run_live_tests.py'
BACKEND = ROOT / 'crates/agents/tests/agents/backend.rs'
SESSION = ROOT / 'crates/agents/tests/agents/session.rs'
SHARE = ROOT / 'crates/agents/tests/agents/share.rs'
OVERLAY = ROOT / 'crates/agents/tests/agents/overlay.rs'
LANE_POPULATION = ROOT / 'tools/ci/lane_population.py'
SPEC = importlib.util.spec_from_file_location('run_live_tests', RUNNER)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)
EXECUTABLE_MODE = 0o755
STAGED_DIRECTORY_MODE = 0o555
WRITABLE_FILE_MODE = 0o644
IGNORED_LIVE_TEST = re.compile(
    r'(?m)^#\[(?:tokio::test(?:\([^\n]*\))?|test)\]\n'
    r'#\[ignore(?: = "[^"\n]+")?\]\n'
    r'(?:async )?fn ((?:live_|killed_native_guest_)[a-z_]+)\('
)
PASSED_RESULT = (
    'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; '
    '400 filtered out; finished in 0.01s\n'
)
ZERO_RESULT = (
    'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; '
    '400 filtered out; finished in 0.00s\n'
)
TWO_RESULT = (
    'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; '
    '399 filtered out; finished in 0.01s\n'
)


class MicroVmLiveRunner(unittest.TestCase):
    def live_process(self, output, exit_code=0):
        process = MagicMock()
        process.stdout = io.StringIO(output)
        process.wait.return_value = exit_code
        process.__enter__.return_value = process
        return process

    def staged_environment(self, root):
        binary = root / 'agents_integration'
        binary.write_bytes(b'fixture')
        binary.chmod(EXECUTABLE_MODE)
        stage = root / 'stage'
        stage.mkdir()
        environment = {
            'MICROVM_TEST_BIN': str(binary),
            'NGG_MICROVM_BENCH_RUN': 'macos-arm64-01',
        }
        scratch = root / 'scratch'
        scratch.mkdir(mode=runner.PRIVATE_DIRECTORY_MODE)
        repository = root / 'repository'
        repository.mkdir()
        (repository / '.git').mkdir()
        environment['GITVANE_MICROVM_SCRATCH_ROOT'] = str(scratch)
        environment['NGG_MICROVM_REAL_REPOSITORY'] = str(repository)
        for path_name, digest_name in runner.ARTIFACTS:
            path = stage / path_name.removeprefix('NGG_MICROVM_BENCH_').lower()
            path.write_bytes(path_name.encode())
            path.chmod(runner.READ_ONLY_FILE_MODE)
            environment[path_name] = str(path)
            environment[digest_name] = hashlib.sha256(path.read_bytes()).hexdigest()
        stage.chmod(STAGED_DIRECTORY_MODE)
        return environment, stage

    def test_runner_covers_every_ignored_live_session_test(self):
        names = [
            f'{source.stem}::{name}'
            for source in (BACKEND, SESSION, SHARE, OVERLAY)
            for name in IGNORED_LIVE_TEST.findall(source.read_text())
        ]
        self.assertGreaterEqual(len(names), 3)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(set(runner.LIVE_TESTS), set(names))
        self.assertEqual(len(runner.LIVE_TESTS), len(names))
        macos_only = [
            f'{source.stem}::{name}'
            for source in (BACKEND, OVERLAY)
            for name in re.findall(
                r'(?m)^#\[cfg\(target_os = "macos"\)\]\n#\[test\]\n#\[ignore\]\nfn ([a-z_]+)\(',
                source.read_text(),
            )
        ]
        self.assertGreaterEqual(len(macos_only), 1)
        self.assertEqual(
            set(runner.MACOS_ONLY_TESTS),
            set(macos_only),
        )
        self.assertEqual(runner.tests_for_platform('darwin'), runner.LIVE_TESTS)
        linux_names = runner.tests_for_platform('linux')
        self.assertGreaterEqual(len(linux_names), 1)
        self.assertEqual(set(linux_names), set(runner.LIVE_TESTS) - set(runner.MACOS_ONLY_TESTS))
        self.assertEqual(len(linux_names), len(set(linux_names)))
        inventory_tree = ast.parse(LANE_POPULATION.read_text())
        inventory = next(
            ast.literal_eval(node.value)
            for node in inventory_tree.body
            if isinstance(node, ast.Assign)
            and any(isinstance(target, ast.Name) and target.id == 'EXPECTED_IGNORED_TESTS'
                    for target in node.targets)
        )['agents/agents_integration']
        self.assertGreaterEqual(len(inventory), len(linux_names))
        self.assertTrue(set(linux_names).issubset(inventory))
        parser_path = ROOT / 'tools/ci/repin.py'
        parser_spec = importlib.util.spec_from_file_location('repin', parser_path)
        parser = importlib.util.module_from_spec(parser_spec)
        parser_spec.loader.exec_module(parser)
        macos_inventory = parser.target_tests(
            ROOT / 'crates/agents/tests/agents/main.rs',
            'aarch64-apple-darwin',
        )
        self.assertGreaterEqual(len(macos_inventory), len(runner.LIVE_TESTS))
        self.assertTrue(set(runner.LIVE_TESTS).issubset(macos_inventory))

    def test_runner_rejects_successful_zero_test_invocation(self):
        self.assertGreaterEqual(len(runner.LIVE_TESTS), 2)
        with patch.object(runner.subprocess, 'Popen', return_value=self.live_process(ZERO_RESULT)) as launch:
            with redirect_stdout(io.StringIO()), self.assertRaisesRegex(ValueError, 'did not execute exactly once'):
                runner.run_live_tests('/tmp/agents_integration', 'darwin')
        self.assertEqual(launch.call_count, 1)

    def test_runner_rejects_duplicate_or_missing_result(self):
        results = ('', TWO_RESULT, PASSED_RESULT + PASSED_RESULT)
        for output in results:
            with self.subTest(output=output), patch.object(
                runner.subprocess, 'Popen', return_value=self.live_process(output)
            ):
                with redirect_stdout(io.StringIO()), self.assertRaisesRegex(ValueError, 'did not execute exactly once'):
                    runner.run_live_tests('/tmp/agents_integration', 'darwin')

    def test_runner_propagates_nonzero_exit(self):
        with patch.object(runner.subprocess, 'Popen', return_value=self.live_process(ZERO_RESULT, 101)):
            with redirect_stdout(io.StringIO()), self.assertRaises(runner.subprocess.CalledProcessError):
                runner.run_live_tests('/tmp/agents_integration', 'darwin')

    def test_preflight_accepts_staged_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, stage = self.staged_environment(Path(directory))
            try:
                with patch.object(runner.sys, 'platform', 'darwin'), patch.object(
                    runner, 'verify_scratch', return_value=Path(environment['GITVANE_MICROVM_SCRATCH_ROOT'])
                ):
                    self.assertEqual(
                        runner.validate_environment(environment),
                        Path(environment['MICROVM_TEST_BIN']),
                    )
            finally:
                stage.chmod(EXECUTABLE_MODE)

    def test_preflight_rejects_writable_file_and_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, stage = self.staged_environment(Path(directory))
            try:
                rootfs = Path(environment['NGG_MICROVM_BENCH_ROOTFS'])
                rootfs.chmod(WRITABLE_FILE_MODE)
                with patch.object(runner.sys, 'platform', 'darwin'):
                    with self.assertRaisesRegex(ValueError, 'mode 0444'):
                        runner.validate_environment(environment)
                rootfs.chmod(runner.READ_ONLY_FILE_MODE)
                stage.chmod(EXECUTABLE_MODE)
                with patch.object(runner.sys, 'platform', 'darwin'):
                    with self.assertRaisesRegex(ValueError, 'non-writable'):
                        runner.validate_environment(environment)
            finally:
                stage.chmod(EXECUTABLE_MODE)

    def test_preflight_rejects_digest_mismatch(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, stage = self.staged_environment(Path(directory))
            try:
                environment['NGG_MICROVM_BENCH_ROOTFS_SHA256'] = '0' * 64
                with patch.object(runner.sys, 'platform', 'darwin'):
                    with self.assertRaisesRegex(ValueError, 'does not match'):
                        runner.validate_environment(environment)
            finally:
                stage.chmod(EXECUTABLE_MODE)

    def test_preflight_rejects_hard_linked_artifacts(self):
        self.assertEqual(len(runner.ARTIFACTS), 3)
        for path_name, _ in runner.ARTIFACTS:
            with self.subTest(path_name=path_name):
                with tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    environment, stage = self.staged_environment(root)
                    try:
                        os.link(environment[path_name], root / 'extra-link')
                        with patch.object(runner.sys, 'platform', 'darwin'):
                            with self.assertRaisesRegex(ValueError, 'must have one link'):
                                runner.validate_environment(environment)
                    finally:
                        stage.chmod(EXECUTABLE_MODE)
