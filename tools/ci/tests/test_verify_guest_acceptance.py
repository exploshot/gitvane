import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

INPUTS = (
    'tools/ci/verify_guest_acceptance.py',
)


SCRIPT = Path(__file__).resolve().parents[1] / 'verify_guest_acceptance.py'
SPEC = importlib.util.spec_from_file_location('verify_guest_acceptance', SCRIPT)
verification = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verification)
REVISION = 'f' * 40


class GuestAcceptanceVerificationTests(unittest.TestCase):
    def stage(self, root):
        records = root / 'dist/guest-acceptance'
        records.mkdir(parents=True)
        self.assertGreater(len(verification.HOST_ARCHITECTURES), 0)
        for arch, host in verification.HOST_ARCHITECTURES.items():
            base = root / 'dist/guest-images' / arch / 'base'
            base.mkdir(parents=True)
            kernel = base / 'kernel'
            rootfs = base / 'rootfs.squashfs'
            kernel.write_bytes(b'kernel')
            rootfs.write_bytes(b'hsqsrootfs')
            manifest = {
                'arch': arch,
                'kernelSha256': hashlib.sha256(kernel.read_bytes()).hexdigest(),
                'rootfsSha256': hashlib.sha256(rootfs.read_bytes()).hexdigest(),
                'rootfsUncompressedBytes': 25,
                'rootfsShippedBytes': rootfs.stat().st_size,
            }
            manifest_path = base / 'manifest.json'
            manifest_path.write_text(json.dumps(manifest))
            record = {
                'arch': arch,
                'sourceRevision': REVISION,
                'hostArchitecture': host,
                'manifestSha256': hashlib.sha256(manifest_path.read_bytes()).hexdigest(),
                'kernelSha256': manifest['kernelSha256'],
                'kernelBytes': kernel.stat().st_size,
                'rootfsSha256': manifest['rootfsSha256'],
                'rootfsUncompressedBytes': manifest['rootfsUncompressedBytes'],
                'rootfsShippedBytes': manifest['rootfsShippedBytes'],
                'launchToReadyNs': 123456789,
                'inGuestManifestRead': True,
            }
            (records / f'{arch}.json').write_text(json.dumps(record))
        self.assertEqual(len(list(records.iterdir())), len(verification.HOST_ARCHITECTURES))

    def test_requires_both_current_driver_records(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.stage(root)
            verification.verify(root, REVISION)
            record = root / 'dist/guest-acceptance/aarch64-linux.json'
            document = json.loads(record.read_text())
            document['sourceRevision'] = '0' * 40
            record.write_text(json.dumps(document))
            with self.assertRaisesRegex(ValueError, 'revision'):
                verification.verify(root, REVISION)
            record.unlink()
            with self.assertRaisesRegex(ValueError, 'inventory mismatch'):
                verification.verify(root, REVISION)

    def test_rejects_zero_timing_and_changed_image(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.stage(root)
            record = root / 'dist/guest-acceptance/x86_64-linux.json'
            document = json.loads(record.read_text())
            document['launchToReadyNs'] = 0
            record.write_text(json.dumps(document))
            with self.assertRaisesRegex(ValueError, 'launch-to-ready'):
                verification.verify(root, REVISION)
            document['launchToReadyNs'] = 123456789
            record.write_text(json.dumps(document))
            (root / 'dist/guest-images/x86_64-linux/base/kernel').write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, 'manifest mismatch'):
                verification.verify(root, REVISION)


if __name__ == '__main__':
    unittest.main()
