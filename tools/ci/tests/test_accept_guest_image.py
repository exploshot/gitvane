import hashlib
import importlib.util
import io
import json
import os
from contextlib import redirect_stdout
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

INPUTS = (
    'tools/ci/accept_guest_image.py',
)


SCRIPT = Path(__file__).resolve().parents[1] / 'accept_guest_image.py'
SPEC = importlib.util.spec_from_file_location('accept_guest_image', SCRIPT)
sys.path.insert(0, str(SCRIPT.parent))
acceptance = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(acceptance)

PASSED = 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 399 filtered out; finished in 1.00s'


class GuestImageAcceptanceTests(unittest.TestCase):
    def stage_sidecars(self, directory):
        entries = []
        for name in acceptance.SIDECAR_NAMES:
            artifact = directory / name
            payload = name.encode()
            artifact.write_bytes(payload)
            artifact.chmod(0o755)
            entries.append({
                'name': name,
                'byteLength': len(payload),
                'sha256': hashlib.sha256(payload).hexdigest(),
            })
        (directory / 'manifest.json').write_text(json.dumps({
            'schemaVersion': acceptance.SIDECAR_SCHEMA,
            'arch': 'x86_64-linux',
            'binaries': entries,
        }))

    def test_boot_duration_requires_one_real_measurement_and_one_pass(self):
        output = f'test {acceptance.TEST_NAME} ... GITVANE_LAUNCH_TO_READY_NS=123456789\n{PASSED}\n'
        self.assertEqual(acceptance.boot_duration(output), 123456789)
        with self.assertRaises(ValueError):
            acceptance.boot_duration(PASSED)
        with self.assertRaises(ValueError):
            acceptance.boot_duration(f'GITVANE_LAUNCH_TO_READY_NS=0\n{PASSED}')
        with self.assertRaises(ValueError):
            acceptance.boot_duration(f'GITVANE_LAUNCH_TO_READY_NS=1\nGITVANE_LAUNCH_TO_READY_NS=2\n{PASSED}')
        with self.assertRaises(ValueError):
            acceptance.boot_duration(
                'GITVANE_LAUNCH_TO_READY_NS=1\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 399 filtered out; finished in 1.00s'
            )

    def test_environment_stages_immutable_artifacts_and_pinned_digests(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            base = root / 'image/base'
            sidecars = root / 'sidecars'
            stage = root / 'stage'
            scratch = root / 'scratch'
            for path in (base, sidecars, stage, scratch):
                path.mkdir(parents=True)
            kernel = b'kernel'
            rootfs = b'hsqsrootfs'
            (base / 'kernel').write_bytes(kernel)
            (base / 'rootfs.squashfs').write_bytes(rootfs)
            (base / 'manifest.json').write_text(json.dumps({
                'arch': 'x86_64-linux',
                'kernelSha256': hashlib.sha256(kernel).hexdigest(),
                'rootfsSha256': hashlib.sha256(rootfs).hexdigest(),
            }))
            self.stage_sidecars(sidecars)
            binary = root / 'agents_integration'
            binary.write_bytes(b'binary')
            binary.chmod(0o755)
            try:
                environment, manifest = acceptance.acceptance_environment(
                    root, 'x86_64-linux', root / 'image', sidecars, binary, stage, scratch,
                )
                self.assertEqual(manifest['arch'], 'x86_64-linux')
                self.assertEqual(len(acceptance.ARTIFACTS), 3)
                for name in acceptance.ARTIFACTS:
                    with self.subTest(name=name):
                        staged = stage / name
                        self.assertEqual(staged.read_bytes(), (base / name).read_bytes())
                        self.assertEqual(staged.stat().st_mode & 0o777, 0o444)
                self.assertEqual(stage.stat().st_mode & 0o777, 0o555)
                self.assertEqual(environment['NGG_MICROVM_BENCH_KERNEL_SHA256'], manifest['kernelSha256'])
                self.assertEqual(environment['NGG_MICROVM_BENCH_ROOTFS_SHA256'], manifest['rootfsSha256'])
            finally:
                stage.chmod(0o755)

    def test_host_mismatch_fails_before_kvm_access(self):
        with patch.object(acceptance.platform, 'machine', return_value='aarch64'), patch.object(
            acceptance.Path, 'stat', side_effect=AssertionError('KVM access')
        ):
            with self.assertRaisesRegex(ValueError, 'native host'):
                acceptance.require_host('x86_64-linux')

    def test_sidecar_inventory_rejects_modified_binary(self):
        with tempfile.TemporaryDirectory() as directory:
            sidecars = Path(directory)
            self.stage_sidecars(sidecars)
            self.assertGreater(len(acceptance.SIDECAR_NAMES), 0)
            acceptance.validate_sidecars(sidecars, 'x86_64-linux')
            (sidecars / acceptance.SIDECAR_NAMES[0]).write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, 'digest mismatch'):
                acceptance.validate_sidecars(sidecars, 'x86_64-linux')

    def test_successful_live_result_records_current_bytes_and_duration(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            base = root / 'dist/guest-images/x86_64-linux/base'
            sidecars = root / 'dist/sidecars/x86_64-linux'
            binary = root / 'dist/microvm/agents_integration'
            for path in (base, sidecars, binary.parent):
                path.mkdir(parents=True)
            kernel = b'kernel'
            rootfs = b'hsqsrootfs'
            (base / 'kernel').write_bytes(kernel)
            (base / 'rootfs.squashfs').write_bytes(rootfs)
            (base / 'manifest.json').write_text(json.dumps({
                'arch': 'x86_64-linux',
                'kernelSha256': hashlib.sha256(kernel).hexdigest(),
                'rootfsSha256': hashlib.sha256(rootfs).hexdigest(),
                'rootfsUncompressedBytes': 25,
                'rootfsShippedBytes': len(rootfs),
            }))
            self.stage_sidecars(sidecars)
            binary.write_bytes(b'binary')
            binary.chmod(0o755)
            output = f'GITVANE_LAUNCH_TO_READY_NS=123456789\n{PASSED}\n'
            result = SimpleNamespace(returncode=0, stdout=output, stderr='')
            environment = {
                'GITHUB_SHA': 'f' * 40,
                'RUNNER_TEMP': str(root),
                'NGG_GUEST_CI_SIDECARS': str(sidecars),
                'NGG_GUEST_CI_TEST_BINARY': str(binary),
            }
            with patch.object(acceptance, '__file__', str(root / 'tools/ci/accept_guest_image.py')), patch.object(
                acceptance, 'require_host'
            ), patch.object(acceptance, 'validate') as validator, patch.object(
                acceptance.subprocess, 'run', return_value=result
            ) as process, patch.dict(os.environ, environment, clear=True), redirect_stdout(io.StringIO()):
                acceptance.accept('x86_64-linux')
            validator.assert_called_once_with(root / 'dist/guest-images/x86_64-linux', 'x86_64-linux')
            self.assertEqual(process.call_count, 1)
            self.assertEqual(process.call_args.args[0], [
                acceptance.APPARMOR_EXEC, '-p', acceptance.APPARMOR_PROFILE, '--', str(binary),
                '--ignored', '--exact', acceptance.TEST_NAME, '--nocapture',
            ])
            record = json.loads((root / 'dist/guest-acceptance/x86_64-linux.json').read_text())
            self.assertEqual(record['sourceRevision'], environment['GITHUB_SHA'])
            self.assertEqual(record['rootfsShippedBytes'], len(rootfs))
            self.assertEqual(record['rootfsUncompressedBytes'], 25)
            self.assertEqual(record['launchToReadyNs'], 123456789)
            self.assertTrue(record['inGuestManifestRead'])


if __name__ == '__main__':
    unittest.main()
