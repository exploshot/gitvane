import hashlib
import importlib.util
import json
import re
import shutil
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
BASE_IMAGE = b'hsqsbase'
LAYER_IMAGE = b'hsqslayer'
REVISION = 'a' * 40
COMPONENTS = ['bash-5', 'musl-1']
STORE = 'nix/store/' + 'a' * 32
EXPECTED_LAYERS = {'codex', 'claude-code', 'rust-toolchain', 'nix-builder', 'antigravity'}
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
        trees = tempfile.TemporaryDirectory()
        self.addCleanup(trees.cleanup)
        self.trees = Path(trees.name)
        for name, copies in validator.DECLARED_COPIES.items():
            for copy in copies:
                self.put(name, copy, '#!/bin/sh\n')
            if validator.STORE_REGISTRATION in copies:
                self.put(name, f'{STORE}-bash-5/bin/bash', 'bash')
        patched = mock.patch.object(validator, 'extract', lambda image, destination: shutil.copytree(
            self.trees / (image.parent.name), destination, symlinks=True))
        patched.start()
        self.addCleanup(patched.stop)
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
                         'previewServices': validator.preview_services_contract(),
                         'layerDevices': [{'name': name, 'device': device,
                                           'mountPoint': f'/run/gitvane/layers/{name}'}
                                          for name, device in validator.LAYER_DEVICES.items()]}

    def put(self, image, relative, content):
        path = self.trees / image / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)

    def assert_refuses(self, image, relative, content, message):
        self.put(image, relative, content)
        with self.assertRaisesRegex(ValueError, message):
            self.validate()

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
        validator.validate(self.image, self.architecture, COMPONENTS)

    def test_the_image_check_expects_every_base_package(self):
        root = MODULE_PATH.parents[2]
        image = (root / 'nix/agent-guest-image.nix').read_text()
        runtimes = image.partition('baseRuntimes = [')[2].partition('];')[0]
        expected = re.search(r'EXPECTED_BASE_PACKAGES = (\d+)', (root / 'ci/src/guest_image.ts').read_text())
        self.assertEqual(int(expected.group(1)), len(re.findall(r'\bname = "', runtimes)))

    def test_accepts_exact_layer_population_on_both_architectures(self):
        self.assertGreater(len(validator.LAYER_DEVICES), 0)
        self.assertEqual(set(validator.LAYER_DEVICES), EXPECTED_LAYERS)
        for architecture in validator.ARCHITECTURES:
            with self.subTest(architecture=architecture):
                self.architecture = architecture
                self.validate()

    def test_a_launcher_layer_cannot_hold_the_program_it_starts(self):
        launchers = [layer for layer in self.layers if layer['name'] in ('claude-code', 'antigravity')]
        self.assertEqual(len(launchers), len({'claude-code', 'antigravity'} & set(validator.LAYER_DEVICES)))
        self.assertTrue(launchers)
        for layer in launchers:
            ceiling = validator.LAYER_CEILINGS[layer['name']][0]
            with self.subTest(name=layer['name']):
                self.assertLessEqual(ceiling, 4 * 1024 * 1024)
                size = layer['uncompressedBytes']
                layer['uncompressedBytes'] = ceiling + 1
                self.rewrite_manifest(layer)
                with self.assertRaisesRegex(ValueError, f'{layer["name"]} size exceeds ceiling'):
                    self.validate()
                layer['uncompressedBytes'] = size
                self.rewrite_manifest(layer)

    def test_rejects_a_store_path_without_a_licence(self):
        self.assert_refuses('codex', f'{STORE}-closed-2.0/bin/closed', 'x',
                            'no licence text collected for: closed-2.0')

    def test_rejects_a_file_copied_in_without_a_store_path(self):
        self.assert_refuses('codex', 'bin/extra', 'x', 'codex: bin/extra was copied in')

    def test_rejects_a_refused_program_by_store_name(self):
        self.assert_refuses('base', f'{STORE}-claude-code-2.1/cli.js', 'x', 'is a refused program')

    def test_rejects_a_refused_program_by_file_name(self):
        self.assert_refuses('claude-code', 'bin/claude', 'ELF', 'bin/claude is a refused program by name')

    def test_rejects_a_refused_program_by_hash(self):
        with mock.patch.object(validator, 'program_digests', lambda: {digest(b'vendor')}):
            self.assert_refuses('base', f'{STORE}-bash-5/bin/renamed', 'vendor', 'by hash')

    def test_rejects_a_refused_program_by_the_name_of_its_store_entry(self):
        self.assert_refuses('base', f'{STORE}-claude', 'ELF', 'refused program by name')

    def test_rejects_a_large_program_in_a_store_entry_without_a_licence_check(self):
        content = '\x7fELF' + '0' * validator.UNLISTED_PROGRAM_BYTES_CEILING
        for entry in ('helper', 'gitvane-agy-host-1'):
            with self.subTest(entry=entry):
                self.assert_refuses('codex', f'{STORE}-{entry}/bin/tool', content, f'{entry}/bin/tool is a large')

    def test_rejects_a_layer_disk_without_a_store_entry(self):
        shutil.rmtree(self.trees / 'codex' / 'nix')
        with self.assertRaisesRegex(ValueError, 'codex: no store entry'):
            self.validate()

    def test_an_unreadable_folder_stops_the_check(self):
        with self.assertRaises(FileNotFoundError):
            validator.inspect_tree('codex', self.trees / 'absent', set())

    def test_takes_only_digests_of_programs_and_none_of_archives(self):
        pins = validator.HOST_PROGRAM_PINS.read_text()
        digests = validator.program_digests()
        self.assertEqual(len(digests), validator.PROGRAM_DIGEST_COUNT)
        claude = pins[pins.index('pub fn claude_code_pin'):]
        self.assertEqual({value for value in digests if value in claude}, digests)

    def test_rejects_a_large_program_in_a_compiler_wrapper(self):
        content = '\x7fELF' + '0' * validator.UNLISTED_PROGRAM_BYTES_CEILING
        self.assert_refuses('base', f'{STORE}-gcc-wrapper-1/bin/tool', content, 'bin/tool is a large')

    def test_every_file_the_recipe_copies_in_is_declared(self):
        recipe = (MODULE_PATH.parents[2] / 'nix' / 'agent-guest-image.nix').read_text()
        copied = set(re.findall(r'^ +(?:cp|printf|cat)\b[^\n]*?[ >]root/([^$\s\']*[^$\s\'/])(?: <<\S+)?$',
                                recipe, re.MULTILINE))
        self.assertGreaterEqual(len(copied), 12)
        self.assertEqual(copied - validator.DECLARED_COPIES['base'], set())

    def test_rejects_a_layer_larger_packed_than_unpacked(self):
        self.layers[0]['uncompressedBytes'] = self.layers[0]['shippedBytes'] - 1
        self.rewrite_manifest(self.layers[0])
        with self.assertRaisesRegex(ValueError, 'larger packed than unpacked'):
            self.validate()

    def rewrite_manifest(self, layer):
        path = self.image / 'layers' / layer['name'] / 'manifest.json'
        path.write_text(json.dumps({**json.loads(path.read_text()), **layer}))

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

    def test_rejects_layer_manifest_mismatch(self):
        self.layers[0]['version'] = '2'
        with self.assertRaisesRegex(ValueError, 'manifest mismatch'):
            self.validate()

    def test_rejects_builder_revision_mismatch(self):
        self.manifest['nixpkgsRevision'] = 'b' * len(REVISION)
        with self.assertRaisesRegex(ValueError, 'nix-builder revision mismatch'):
            self.validate()

    def test_rejects_missing_required_kernel_option(self):
        self.write_reports()
        config = self.image / 'base/kernel.config'
        config.write_text(config.read_text().replace('CONFIG_VIRTIO_FS=y\n', ''))
        with self.assertRaisesRegex(ValueError, 'VIRTIO_FS'):
            validator.validate(self.image, self.architecture, COMPONENTS)

    def test_rejects_enabled_kernel_modules(self):
        for setting in ('CONFIG_MODULES=y', 'CONFIG_MODULES=m'):
            with self.subTest(setting=setting):
                self.write_reports()
                config = self.image / 'base/kernel.config'
                config.write_text(config.read_text().replace(
                    '# CONFIG_MODULES is not set', setting))
                with self.assertRaisesRegex(ValueError, 'enables modules'):
                    validator.validate(self.image, self.architecture, COMPONENTS)


if __name__ == '__main__':
    unittest.main()
