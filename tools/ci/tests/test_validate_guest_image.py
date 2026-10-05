import hashlib
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'validate_guest_image.py'
SPEC = importlib.util.spec_from_file_location('validate_guest_image', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
validator = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(validator)
KERNEL = b'kernel'
ROOTFS = b'compressed-rootfs'
EXPECTED_ARCHITECTURES = {'x86_64-linux', 'aarch64-linux'}


def digest(data):
    return hashlib.sha256(data).hexdigest()


class GuestImageValidationTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.image = Path(self.temporary.name)
        (self.image / 'kernel').write_bytes(KERNEL)
        (self.image / 'rootfs.img.gz').write_bytes(ROOTFS)
        self.architecture = 'aarch64-linux'
        self.manifest = {
            'arch': self.architecture,
            'kernelSha256': digest(KERNEL),
            'rootfsSha256': digest(ROOTFS),
            'rootfsUncompressedBytes': len(ROOTFS),
        }
        self.report = {
            'arch': self.architecture,
            'stagedBytes': len(ROOTFS),
            'rootfsBytes': len(ROOTFS),
            'shippedBytes': len(ROOTFS),
            'closureMembers': 1,
            'closureNarBytes': len(ROOTFS),
            'topContributors': [{'storePath': '/nix/store/fixture',
                                 'narBytes': len(ROOTFS), 'closureBytes': len(ROOTFS)}],
        }

    def validate(self):
        (self.image / 'manifest.json').write_text(json.dumps(self.manifest))
        (self.image / 'size-report.json').write_text(json.dumps(self.report))
        validator.validate(self.image, self.architecture)

    def test_both_architectures_accept_matching_reports(self):
        self.assertEqual(len(validator.SHIPPED_BYTES_CEILINGS), 2)
        for architecture in validator.SHIPPED_BYTES_CEILINGS:
            with self.subTest(architecture=architecture):
                self.architecture = architecture
                self.manifest['arch'] = architecture
                self.report['arch'] = architecture
                self.validate()

    def test_rejects_wrong_architecture(self):
        self.report['arch'] = 'x86_64-linux'
        with self.assertRaisesRegex(ValueError, 'architecture mismatch'):
            self.validate()

    def test_rejects_zero_or_invalid_sizes(self):
        for field, value in (('stagedBytes', 0), ('rootfsBytes', False),
                             ('shippedBytes', -1), ('closureNarBytes', '17')):
            with self.subTest(field=field):
                self.report[field] = value
                with self.assertRaisesRegex(ValueError, field):
                    self.validate()
                self.report[field] = len(ROOTFS)

    def test_rejects_stale_report_sizes(self):
        for field in ('rootfsBytes', 'shippedBytes'):
            with self.subTest(field=field):
                self.report[field] += 1
                with self.assertRaisesRegex(ValueError, 'size does not match'):
                    self.validate()
                self.report[field] -= 1

    def test_rejects_size_above_each_architecture_ceiling(self):
        self.assertGreater(len(validator.SHIPPED_BYTES_CEILINGS), 0)
        for architecture in validator.SHIPPED_BYTES_CEILINGS:
            with self.subTest(architecture=architecture):
                self.architecture = architecture
                self.manifest['arch'] = architecture
                self.report['arch'] = architecture
                with mock.patch.dict(validator.SHIPPED_BYTES_CEILINGS,
                                     {architecture: len(ROOTFS) - 1}):
                    with self.assertRaisesRegex(ValueError, 'ceiling'):
                        self.validate()

    def test_accepts_rootfs_at_each_architecture_ceiling(self):
        self.assertGreater(len(validator.ROOTFS_BYTES_CEILINGS), 0)
        self.assertEqual(set(validator.ROOTFS_BYTES_CEILINGS), EXPECTED_ARCHITECTURES)
        for architecture, ceiling in validator.ROOTFS_BYTES_CEILINGS.items():
            with self.subTest(architecture=architecture):
                self.architecture = architecture
                self.manifest['arch'] = architecture
                self.manifest['rootfsUncompressedBytes'] = ceiling
                self.report['arch'] = architecture
                self.report['rootfsBytes'] = ceiling
                self.validate()

    def test_rejects_rootfs_above_each_architecture_ceiling(self):
        self.assertGreater(len(validator.ROOTFS_BYTES_CEILINGS), 0)
        self.assertEqual(set(validator.ROOTFS_BYTES_CEILINGS), EXPECTED_ARCHITECTURES)
        for architecture, ceiling in validator.ROOTFS_BYTES_CEILINGS.items():
            with self.subTest(architecture=architecture):
                self.architecture = architecture
                self.manifest['arch'] = architecture
                self.manifest['rootfsUncompressedBytes'] = ceiling + 1
                self.report['arch'] = architecture
                self.report['rootfsBytes'] = ceiling + 1
                with self.assertRaisesRegex(ValueError, 'rootfs size exceeds'):
                    self.validate()

    def test_rejects_corrupted_artifact(self):
        (self.image / 'rootfs.img.gz').write_bytes(b'corrupted')
        with self.assertRaisesRegex(ValueError, 'digest mismatch'):
            self.validate()

    def test_rejects_empty_closure(self):
        self.report['topContributors'] = []
        with self.assertRaisesRegex(ValueError, 'nonempty'):
            self.validate()


if __name__ == '__main__':
    unittest.main()
