import hashlib
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

INPUTS = (
    'tools/ci/validate_guest_image.py',
)


MODULE_PATH = Path(__file__).resolve().parents[1] / 'validate_guest_image.py'
SPEC = importlib.util.spec_from_file_location('validate_guest_image', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
validator = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(validator)
KERNEL = b'kernel'
BASE_IMAGE = b'hsqsbase'
LAYER_IMAGE = b'hsqslayer'
REVISION = 'a' * 40
EXPECTED_LAYERS = {'codex', 'claude-code', 'rust-toolchain', 'nix-builder'}
KERNEL_CONFIG = {
    architecture: '\n'.join(
        [f'CONFIG_{option}=y' for option in sorted(
            validator.KERNEL_COMMON_OPTIONS | validator.KERNEL_ARCH_OPTIONS[architecture])]
        + ['# CONFIG_MODULES is not set', ''])
    for architecture in validator.ARCHITECTURES
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


class GuestImageValidationTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.image = Path(temporary.name)
        self.architecture = 'aarch64-linux'
        base = self.image / 'base'
        base.mkdir()
        (base / 'kernel').write_bytes(KERNEL)
        (base / 'rootfs.squashfs').write_bytes(BASE_IMAGE)
        layers_root = self.image / 'layers'
        layers_root.mkdir()
        self.layers = []
        for name, device in validator.LAYER_DEVICES.items():
            directory = layers_root / name
            directory.mkdir()
            (directory / 'layer.squashfs').write_bytes(LAYER_IMAGE)
            layer = {'name': name, 'version': '1', 'sha256': digest(LAYER_IMAGE),
                     'uncompressedBytes': len(LAYER_IMAGE), 'shippedBytes': len(LAYER_IMAGE),
                     'mountPoint': f'/run/gitvane/layers/{name}', 'device': device,
                     'format': 'squashfs', 'packages': ['/nix/store/fixture']}
            if name == 'nix-builder':
                layer['nixpkgsRevision'] = REVISION
            self.layers.append({key: value for key, value in layer.items() if key != 'packages'})
            (directory / 'manifest.json').write_text(json.dumps(layer))
        self.manifest = {'arch': self.architecture, 'format': 'squashfs',
                         'nixpkgsRevision': REVISION,
                         'kernelSha256': digest(KERNEL), 'rootfsSha256': digest(BASE_IMAGE),
                         'rootfsUncompressedBytes': len(BASE_IMAGE),
                         'rootfsShippedBytes': len(BASE_IMAGE), 'layers': self.layers,
                         'userLayerDevice': validator.USER_LAYER_DEVICE,
                         'layerDevices': [{'name': name, 'device': device,
                                           'mountPoint': f'/run/gitvane/layers/{name}'}
                                          for name, device in validator.LAYER_DEVICES.items()]}

    def write_reports(self):
        base = self.image / 'base'
        self.manifest['arch'] = self.architecture
        (base / 'kernel.config').write_text(KERNEL_CONFIG[self.architecture])
        (base / 'kernel.required.config').write_text(KERNEL_CONFIG[self.architecture])
        (base / 'manifest.json').write_text(json.dumps(self.manifest))
        contributor = [{'storePath': '/nix/store/fixture', 'narBytes': 1, 'closureBytes': 1}]
        (base / 'size-report.json').write_text(json.dumps({
            'arch': self.architecture, 'rootfsBytes': self.manifest['rootfsUncompressedBytes'],
            'shippedBytes': self.manifest['rootfsShippedBytes'], 'topContributors': contributor}))
        for layer in self.layers:
            directory = self.image / 'layers' / layer['name']
            (directory / 'size-report.json').write_text(json.dumps({
                'arch': self.architecture, 'uncompressedBytes': layer['uncompressedBytes'],
                'shippedBytes': layer['shippedBytes'], 'topContributors': contributor}))

    def validate(self):
        self.write_reports()
        validator.validate(self.image, self.architecture)

    def test_accepts_exact_layer_population_on_both_architectures(self):
        self.assertGreater(len(validator.LAYER_DEVICES), 0)
        self.assertEqual(set(validator.LAYER_DEVICES), EXPECTED_LAYERS)
        for architecture in validator.ARCHITECTURES:
            with self.subTest(architecture=architecture):
                self.architecture = architecture
                self.validate()

    def test_rejects_kernel_without_virtio_pci_interrupts_on_both_architectures(self):
        self.assertGreater(len(validator.ARCHITECTURES), 0)
        for architecture in validator.ARCHITECTURES:
            with self.subTest(architecture=architecture):
                self.architecture = architecture
                self.write_reports()
                path = self.image / 'base/kernel.config'
                path.write_text(path.read_text().replace('CONFIG_PCI_MSI=y\n', ''))
                with self.assertRaisesRegex(ValueError, 'PCI_MSI'):
                    validator.validate(self.image, self.architecture)

    def test_rejects_kernel_without_streaming_bundle_cache_reclamation(self):
        checked = 0
        self.assertGreaterEqual(len(validator.ARCHITECTURES), 2)
        for architecture in validator.ARCHITECTURES:
            with self.subTest(architecture=architecture):
                self.architecture = architecture
                self.write_reports()
                config = self.image / 'base/kernel.config'
                content = config.read_text()
                missing = content.replace('CONFIG_ADVISE_SYSCALLS=y\n', '')
                self.assertNotEqual(content, missing)
                config.write_text(missing)
                with self.assertRaisesRegex(ValueError, 'ADVISE_SYSCALLS'):
                    validator.validate(self.image, architecture)
                checked += 1
        self.assertGreaterEqual(checked, 2)

    def test_rejects_missing_layer(self):
        self.layers.pop()
        with self.assertRaisesRegex(ValueError, 'layer set mismatch'):
            self.validate()

    def test_rejects_extra_layer(self):
        (self.image / 'layers' / 'extra').mkdir()
        with self.assertRaisesRegex(ValueError, 'layer set mismatch'):
            self.validate()

    def test_rejects_corrupt_base_digest(self):
        (self.image / 'base' / 'rootfs.squashfs').write_bytes(b'hsqscorrupt')
        with self.assertRaisesRegex(ValueError, 'digest mismatch'):
            self.validate()

    def test_rejects_corrupt_layer_digest(self):
        (self.image / 'layers' / 'codex' / 'layer.squashfs').write_bytes(b'hsqscorrupt')
        with self.assertRaisesRegex(ValueError, 'digest mismatch'):
            self.validate()

    def test_rejects_non_squashfs_image(self):
        (self.image / 'base' / 'rootfs.squashfs').write_bytes(b'wrong')
        with self.assertRaisesRegex(ValueError, 'not squashfs'):
            self.validate()

    def test_rejects_base_ceiling(self):
        with mock.patch.object(validator, 'BASE_ROOTFS_BYTES_CEILING', len(BASE_IMAGE) - 1):
            with self.assertRaisesRegex(ValueError, 'ceiling'):
                self.validate()

    def test_rejects_each_layer_ceiling(self):
        for name in EXPECTED_LAYERS:
            with self.subTest(name=name):
                with mock.patch.dict(validator.LAYER_CEILINGS, {name: (len(LAYER_IMAGE) - 1, len(LAYER_IMAGE))}):
                    with self.assertRaisesRegex(ValueError, 'ceiling'):
                        self.validate()

    def test_rejects_layer_manifest_mismatch(self):
        self.layers[0]['version'] = '2'
        with self.assertRaisesRegex(ValueError, 'manifest mismatch'):
            self.validate()

    def test_rejects_device_contract_mismatch(self):
        self.manifest['layerDevices'][0]['device'] = '/dev/vdz'
        with self.assertRaisesRegex(ValueError, 'device contract'):
            self.validate()

    def test_rejects_user_device_contract_mismatch(self):
        self.manifest['userLayerDevice'] = {'name': 'user', 'device': '/dev/vdz',
                                            'mountPoint': '/run/gitvane/layers/user'}
        with self.assertRaisesRegex(ValueError, 'user layer device contract'):
            self.validate()

    def test_rejects_builder_revision_mismatch(self):
        self.manifest['nixpkgsRevision'] = 'b' * len(REVISION)
        with self.assertRaisesRegex(ValueError, 'nix-builder revision mismatch'):
            self.validate()

    def test_builder_has_no_speculative_size_ceiling(self):
        self.assertGreater(len(validator.LAYER_DEVICES), 0)
        self.assertIn('nix-builder', validator.UNBOUNDED_LAYERS)
        self.layers[-1]['uncompressedBytes'] = validator.RUST_TOOLCHAIN_UNCOMPRESSED_BYTES_CEILING + 1
        builder_manifest = self.image / 'layers/nix-builder/manifest.json'
        builder = json.loads(builder_manifest.read_text())
        builder['uncompressedBytes'] = self.layers[-1]['uncompressedBytes']
        builder_manifest.write_text(json.dumps(builder))
        self.validate()

    def test_rejects_missing_required_kernel_option(self):
        self.write_reports()
        config = self.image / 'base/kernel.config'
        config.write_text(config.read_text().replace('CONFIG_VIRTIO_FS=y\n', ''))
        with self.assertRaisesRegex(ValueError, 'VIRTIO_FS'):
            validator.validate(self.image, self.architecture)

    def test_rejects_enabled_kernel_modules(self):
        for setting in ('CONFIG_MODULES=y', 'CONFIG_MODULES=m'):
            with self.subTest(setting=setting):
                self.write_reports()
                config = self.image / 'base/kernel.config'
                config.write_text(config.read_text().replace(
                    '# CONFIG_MODULES is not set', setting))
                with self.assertRaisesRegex(ValueError, 'enables modules'):
                    validator.validate(self.image, self.architecture)

    def test_rejects_missing_pvh_on_x86_64(self):
        self.architecture = 'x86_64-linux'
        self.write_reports()
        config = self.image / 'base/kernel.config'
        config.write_text(config.read_text().replace('CONFIG_PVH=y\n', ''))
        with self.assertRaisesRegex(ValueError, 'PVH'):
            validator.validate(self.image, self.architecture)


if __name__ == '__main__':
    unittest.main()
