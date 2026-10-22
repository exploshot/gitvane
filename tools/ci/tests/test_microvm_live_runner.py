import importlib.util
import hashlib
import os
from pathlib import Path
import plistlib
import re
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[3]
RUNNER = ROOT / 'tools/benchmarks/microvm/run_live_tests.py'
SESSION = ROOT / 'crates/agents/tests/agents/session.rs'
SHARE = ROOT / 'crates/agents/tests/agents/share.rs'
OVERLAY = ROOT / 'crates/agents/tests/agents/overlay.rs'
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


class MicroVmLiveRunner(unittest.TestCase):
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
            for source in (SESSION, SHARE, OVERLAY)
            for name in IGNORED_LIVE_TEST.findall(source.read_text())
        ]
        self.assertGreaterEqual(len(names), 3)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(set(runner.LIVE_TESTS), set(names))
        self.assertEqual(len(runner.LIVE_TESTS), len(names))

    def test_runner_executes_each_live_test_exactly_once(self):
        self.assertGreaterEqual(len(runner.LIVE_TESTS), 2)
        with patch.object(runner.subprocess, 'run') as run:
            runner.run_live_tests('/tmp/agents_integration')
        self.assertEqual(run.call_count, len(runner.LIVE_TESTS))
        self.assertEqual(
            [call.args[0] for call in run.call_args_list],
            [
                ['/tmp/agents_integration', '--ignored', '--exact', name, '--nocapture']
                for name in runner.LIVE_TESTS
            ],
        )
        self.assertTrue(all(call.kwargs == {'check': True} for call in run.call_args_list))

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

    def test_preflight_rejects_system_volume_scratch(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, stage = self.staged_environment(Path(directory))
            try:
                external_disk = SimpleNamespace(stdout=plistlib.dumps({'Internal': False}))
                with patch.object(runner.sys, 'platform', 'darwin'), patch.object(
                    runner, 'SYSTEM_VOLUME', Path(directory)
                ), patch.object(runner.subprocess, 'run', return_value=external_disk):
                    with self.assertRaisesRegex(ValueError, 'external volume'):
                        runner.validate_environment(environment)
            finally:
                stage.chmod(EXECUTABLE_MODE)

    def test_preflight_accepts_external_scratch_volume(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, stage = self.staged_environment(Path(directory))
            try:
                other_volume = SimpleNamespace(stat=lambda: SimpleNamespace(st_dev=-1))
                external_disk = SimpleNamespace(stdout=plistlib.dumps({'Internal': False}))
                with patch.object(runner.sys, 'platform', 'darwin'), patch.object(
                    runner, 'SYSTEM_VOLUME', other_volume
                ), patch.object(
                    runner.subprocess, 'run', return_value=external_disk
                ) as diskutil:
                    self.assertEqual(
                        runner.validate_environment(environment),
                        Path(environment['MICROVM_TEST_BIN']),
                    )
                    diskutil.assert_called_once_with(
                        ['diskutil', 'info', '-plist', environment['GITVANE_MICROVM_SCRATCH_ROOT']],
                        check=True,
                        capture_output=True,
                    )
            finally:
                stage.chmod(EXECUTABLE_MODE)

    def test_preflight_rejects_other_internal_volume(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, stage = self.staged_environment(Path(directory))
            try:
                other_volume = SimpleNamespace(stat=lambda: SimpleNamespace(st_dev=-1))
                internal_disk = SimpleNamespace(stdout=plistlib.dumps({'Internal': True}))
                with patch.object(runner.sys, 'platform', 'darwin'), patch.object(
                    runner, 'SYSTEM_VOLUME', other_volume
                ), patch.object(runner.subprocess, 'run', return_value=internal_disk):
                    with self.assertRaisesRegex(ValueError, 'external volume'):
                        runner.validate_environment(environment)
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

    def test_preflight_rejects_empty_and_oversized_artifacts(self):
        sizes = (0, runner.MAX_BASE_IMAGE_BYTES + 1)
        self.assertEqual(len(sizes), 2)
        self.assertEqual(len(runner.ARTIFACTS), 3)
        for path_name, _ in runner.ARTIFACTS:
            for size in sizes:
                with self.subTest(path_name=path_name, size=size):
                    with tempfile.TemporaryDirectory() as directory:
                        environment, stage = self.staged_environment(Path(directory))
                        try:
                            artifact = Path(environment[path_name])
                            artifact.chmod(WRITABLE_FILE_MODE)
                            with artifact.open('r+b') as output:
                                output.truncate(size)
                            artifact.chmod(runner.READ_ONLY_FILE_MODE)
                            with patch.object(runner.sys, 'platform', 'darwin'):
                                with self.assertRaisesRegex(ValueError, 'nonempty and at most'):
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
