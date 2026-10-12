import hashlib
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'install_guest_image.py'
SPEC = importlib.util.spec_from_file_location('install_guest_image', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
installer = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(installer)
EXPECTED_FILES = 4


def digest(contents):
    return hashlib.sha256(contents).hexdigest()


class GuestImageInstallValidationTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name)
        self.architecture = 'x86_64-linux'
        kernel = b'kernel'
        rootfs = b'rootfs'
        manifest = json.dumps({'arch': self.architecture,
                               'kernelSha256': digest(kernel),
                               'rootfsSha256': digest(rootfs)}).encode()
        report = json.dumps({'arch': self.architecture}).encode()
        for name, contents in (('kernel', kernel), ('rootfs.img.gz', rootfs),
                               ('manifest.json', manifest), ('size-report.json', report)):
            (self.directory / name).write_bytes(contents)
        self.oci_manifest = {
            'artifactType': installer.ARTIFACT_TYPE,
            'layers': [
                {'annotations': {'org.opencontainers.image.title': name},
                 'mediaType': media_type,
                 'digest': f'sha256:{installer.sha256(self.directory / name)}',
                 'size': (self.directory / name).stat().st_size}
                for name, media_type in installer.LAYER_TYPES.items()
            ],
        }

    def validate(self):
        with mock.patch.object(installer.platform, 'machine', return_value='x86_64'):
            installer.validate_files(self.directory, self.oci_manifest)

    def test_accepts_exact_signed_artifact_shape(self):
        self.assertEqual(len(installer.LAYER_TYPES), EXPECTED_FILES)
        self.assertEqual(len(self.oci_manifest['layers']), EXPECTED_FILES)
        self.validate()

    def test_refuses_layer_digest_mismatch(self):
        (self.directory / 'size-report.json').write_bytes(b'altered')
        with self.assertRaisesRegex(ValueError, 'OCI digest mismatch'):
            self.validate()

    def test_refuses_guest_manifest_digest_mismatch(self):
        manifest = json.loads((self.directory / 'manifest.json').read_text())
        manifest['kernelSha256'] = digest(b'other')
        (self.directory / 'manifest.json').write_text(json.dumps(manifest))
        self.oci_manifest['layers'][2]['digest'] = f'sha256:{installer.sha256(self.directory / "manifest.json")}'
        self.oci_manifest['layers'][2]['size'] = (self.directory / 'manifest.json').stat().st_size
        with self.assertRaisesRegex(ValueError, 'manifest digest mismatch'):
            self.validate()

    def test_refuses_extra_file(self):
        (self.directory / 'extra').write_bytes(b'extra')
        with self.assertRaisesRegex(ValueError, 'unexpected guest image files'):
            self.validate()

    def test_refuses_symlink(self):
        (self.directory / 'kernel').unlink()
        (self.directory / 'kernel').symlink_to(self.directory / 'rootfs.img.gz')
        with self.assertRaisesRegex(ValueError, 'regular file'):
            self.validate()

    def test_refuses_wrong_architecture(self):
        with mock.patch.object(installer.platform, 'machine', return_value='aarch64'):
            with self.assertRaisesRegex(ValueError, 'architecture'):
                installer.validate_files(self.directory, self.oci_manifest)


if __name__ == '__main__':
    unittest.main()
