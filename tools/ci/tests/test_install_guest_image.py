import hashlib
import importlib.util
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

INPUTS = (
    'crates/**',
    'tools/ci/guest_image_pins.py',
    'tools/ci/install_guest_image.py',
)


MODULE_PATH = Path(__file__).resolve().parents[1] / 'install_guest_image.py'
SPEC = importlib.util.spec_from_file_location('install_guest_image', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
installer = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(installer)
PINS_PRODUCER = MODULE_PATH.with_name('guest_image_pins.py')
COMMITTED_PINS = MODULE_PATH.parents[2] / 'crates' / 'workspace-runtime' / 'src' / 'guest_image_pins.txt'
IMAGE = b'hsqsimage'
KERNEL = b'kernel'
DIGEST = 'a' * installer.SHA256_HEX_LENGTH
REVISION = 'a' * 40
REFERENCE = f'{installer.OCI_REPOSITORY}@sha256:{DIGEST}'
GUEST_DISK_READ_ONLY_MODE = 0o444
PERMISSION_BITS = 0o777


def digest(contents):
    return hashlib.sha256(contents).hexdigest()


class GuestImageInstallValidationTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name)
        self.base = self.directory / 'base'
        self.base.mkdir()
        self.architecture = 'x86_64-linux'
        self.oci_manifests = {}
        self.manifest_digests = {}
        layers = []
        for artifact in installer.ARTIFACTS[1:]:
            directory = self.directory / 'layers' / artifact
            directory.mkdir(parents=True)
            layer = {'name': artifact, 'sha256': digest(IMAGE), 'shippedBytes': len(IMAGE),
                     'packages': ['/nix/store/fixture']}
            if artifact == installer.BUILDER_ARTIFACT:
                layer['nixpkgsRevision'] = REVISION
            layers.append({key: value for key, value in layer.items() if key != 'packages'})
            (directory / 'layer.squashfs').write_bytes(IMAGE)
            (directory / 'manifest.json').write_text(json.dumps(layer))
            (directory / 'size-report.json').write_text('{}')
            self.oci_manifests[artifact] = self.oci(directory, installer.LAYER_TYPES)
            self.manifest_digests[artifact] = installer.sha256(directory / 'manifest.json')
        (self.base / 'kernel').write_bytes(KERNEL)
        (self.base / 'rootfs.squashfs').write_bytes(IMAGE)
        self.base_manifest = {'arch': self.architecture, 'format': 'squashfs',
                              'nixpkgsRevision': REVISION,
                              'kernelSha256': digest(KERNEL), 'kernelBytes': len(KERNEL),
                              'rootfsSha256': digest(IMAGE),
                              'rootfsShippedBytes': len(IMAGE), 'layers': layers,
                              'userLayerDevice': {'name': 'user', 'device': '/dev/vdg',
                                                  'mountPoint': '/run/gitvane/layers/user'}}
        (self.base / 'manifest.json').write_text(json.dumps(self.base_manifest))
        (self.base / 'size-report.json').write_text('{}')
        self.refresh_base()

    def oci(self, directory, types):
        return {'artifactType': installer.ARTIFACT_TYPE,
                'layers': [{'annotations': {'org.opencontainers.image.title': name},
                            'mediaType': media_type,
                            'digest': f'sha256:{installer.sha256(directory / name)}',
                            'size': (directory / name).stat().st_size}
                           for name, media_type in types.items()]}

    def refresh_base(self):
        self.oci_manifests['base'] = self.oci(self.base, installer.BASE_TYPES)
        self.manifest_digests['base'] = installer.sha256(self.base / 'manifest.json')

    def validate(self):
        with mock.patch.object(installer.platform, 'machine', return_value='x86_64'):
            manifest = installer.validate_single(
                'base', self.base, self.oci_manifests['base'],
                self.manifest_digests['base'], (self.base / 'manifest.json').stat().st_size,
                self.architecture)
            for artifact in installer.ARTIFACTS[1:]:
                installer.validate_single(
                    artifact, self.directory / 'layers' / artifact,
                    self.oci_manifests[artifact], self.manifest_digests[artifact],
                    (self.directory / 'layers' / artifact / 'manifest.json').stat().st_size,
                    self.architecture, manifest)

    def test_accepts_exact_signed_artifact_shape(self):
        self.assertGreater(len(installer.ARTIFACTS), 1)
        self.assertEqual(set(self.oci_manifests), set(installer.ARTIFACTS))
        self.validate()

    def test_accepts_one_on_demand_layer_against_the_installed_base(self):
        base = self.directory / 'base-stage'
        base.mkdir()
        for name in installer.BASE_TYPES:
            shutil.copyfile(self.base / name, base / name)
        artifact = 'codex'
        layer = self.directory / 'layers' / artifact
        with mock.patch.object(installer.platform, 'machine', return_value='x86_64'):
            manifest = installer.validate_single(
                'base', base, self.oci(base, installer.BASE_TYPES),
                installer.sha256(base / 'manifest.json'),
                (base / 'manifest.json').stat().st_size, self.architecture)
            installer.validate_single(
                artifact, layer, self.oci_manifests[artifact],
                self.manifest_digests[artifact], (layer / 'manifest.json').stat().st_size,
                self.architecture, manifest)

    def test_refuses_layer_digest_mismatch(self):
        (self.directory / 'layers' / 'codex' / 'size-report.json').write_bytes(b'altered')
        with self.assertRaisesRegex(ValueError, 'OCI size mismatch'):
            self.validate()

    def test_refuses_guest_manifest_digest_mismatch(self):
        self.base_manifest['kernelSha256'] = digest(b'other')
        (self.base / 'manifest.json').write_text(json.dumps(self.base_manifest))
        self.refresh_base()
        with self.assertRaisesRegex(ValueError, 'kernel manifest digest mismatch'):
            self.validate()

    def test_refuses_extra_file(self):
        (self.base / 'extra').write_bytes(b'extra')
        with self.assertRaisesRegex(ValueError, 'base files mismatch'):
            self.validate()

    def test_refuses_symlink(self):
        (self.base / 'kernel').unlink()
        (self.base / 'kernel').symlink_to(self.base / 'rootfs.squashfs')
        with self.assertRaisesRegex(ValueError, 'regular file'):
            self.validate()

    def test_refuses_missing_layer(self):
        (self.directory / 'layers' / 'codex' / 'layer.squashfs').unlink()
        with self.assertRaisesRegex(ValueError, 'files mismatch'):
            self.validate()

    def test_refuses_wrong_architecture(self):
        with mock.patch.object(installer.platform, 'machine', return_value='aarch64'):
            with self.assertRaisesRegex(ValueError, 'architecture'):
                installer.validate_single('base', self.base, self.oci_manifests['base'],
                                          self.manifest_digests['base'],
                                          (self.base / 'manifest.json').stat().st_size,
                                          'aarch64-linux')

    def test_refuses_builder_revision_mismatch(self):
        self.base_manifest['nixpkgsRevision'] = 'b' * len(REVISION)
        (self.base / 'manifest.json').write_text(json.dumps(self.base_manifest))
        self.refresh_base()
        with self.assertRaisesRegex(ValueError, 'nix-builder revision mismatch'):
            self.validate()

    def test_pins_require_complete_layer_set(self):
        valid = ''.join(f'{arch}/{artifact}={REFERENCE} {DIGEST} {len(KERNEL)}\n'
                        for arch in installer.ARCHITECTURES for artifact in installer.ARTIFACTS)
        self.assertEqual(len(installer.read_pins(valid, self.architecture)), len(installer.ARTIFACTS))
        with self.assertRaisesRegex(ValueError, 'missing pins artifact'):
            installer.read_pins(''.join(valid.splitlines(keepends=True)[1:]), self.architecture)

    def test_pins_reject_empty_file(self):
        with self.assertRaisesRegex(ValueError, 'pins file is empty'):
            installer.read_pins('', self.architecture)

    def test_pins_reject_duplicate_artifact(self):
        valid = COMMITTED_PINS.read_text()
        with self.assertRaisesRegex(ValueError, 'duplicate pins artifact'):
            installer.read_pins(valid + valid.splitlines(keepends=True)[0], self.architecture)

    def test_pins_reject_malformed_reference_digest_and_size(self):
        valid = COMMITTED_PINS.read_text()
        record = valid.splitlines(keepends=True)[0]
        key, value = record.split('=', 1)
        reference, manifest_digest, manifest_bytes = value.split()
        invalid_values = (
            f'{key}={reference.upper()} {manifest_digest} {manifest_bytes}\n',
            f'{key}={reference} {manifest_digest.upper()} {manifest_bytes}\n',
            f'{key}={reference} {manifest_digest} {installer.MAX_MANIFEST_BYTES + 1}\n',
            f'{key}={reference} {manifest_digest} 0\n',
            f'{key}={reference} {manifest_digest} ١\n',
        )
        for invalid in invalid_values:
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, 'malformed pins digest'):
                installer.read_pins(valid.replace(record, invalid, 1), self.architecture)

    def test_pins_reject_legacy_format(self):
        with self.assertRaisesRegex(ValueError, 'malformed pins artifact line'):
            installer.read_pins(f'{self.architecture} base {REFERENCE} {DIGEST} {len(KERNEL)}\n',
                                self.architecture)

    def test_reads_all_committed_pins(self):
        committed = COMMITTED_PINS.read_text()
        expected = len(installer.ARCHITECTURES) * len(installer.ARTIFACTS)
        self.assertEqual(len(committed.splitlines()), expected)
        parsed = {arch: installer.read_pins(committed, arch) for arch in installer.ARCHITECTURES}
        self.assertEqual(sum(map(len, parsed.values())), expected)
        self.assertGreater(expected, 0)
        for artifacts in parsed.values():
            self.assertEqual(set(artifacts), set(installer.ARTIFACTS))

    def test_legacy_pins_leave_builder_unavailable(self):
        committed = COMMITTED_PINS.read_text()
        legacy = ''.join(line for line in committed.splitlines(keepends=True)
                         if not line.split('=', 1)[0].endswith('/' + installer.BUILDER_ARTIFACT))
        self.assertGreater(len(legacy.splitlines()), 0)
        parsed = installer.read_pins(legacy, self.architecture)
        self.assertNotIn(installer.BUILDER_ARTIFACT, parsed)

    def test_dev_fetch_requests_the_oci_manifest_type(self):
        requests = []

        def refuse(request):
            requests.append(request)
            raise ValueError('registry refused')

        with tempfile.TemporaryDirectory() as directory:
            staged = Path(directory)
            with mock.patch.object(installer, 'open_registry', side_effect=refuse):
                with self.assertRaisesRegex(ValueError, 'registry refused'):
                    installer.dev_fetch('https://registry.test', 'gitvane-agent-guest',
                                        f'registry.test/gitvane-agent-guest@sha256:{DIGEST}',
                                        'base', staged, staged / 'oci.json')
        self.assertEqual(len(requests), 1)
        self.assertEqual(requests[0].full_url,
                         f'https://registry.test/v2/gitvane-agent-guest/manifests/sha256:{DIGEST}')
        self.assertEqual(requests[0].get_header('Accept'),
                         installer.guest_image_media.OCI_MANIFEST_TYPE)

    def test_dev_install_leaves_every_guest_file_read_only(self):
        encoded = json.dumps(self.oci_manifests['base']).encode()
        reference = f'{installer.OCI_REPOSITORY}@sha256:{digest(encoded)}'
        manifest_bytes = (self.base / 'manifest.json').stat().st_size
        pins = {'base': (reference, self.manifest_digests['base'], manifest_bytes)}
        pins_path = self.directory / 'pins.txt'
        pins_path.write_text('')
        data = self.directory / 'data'

        def fetch(origin, repository, fetched, artifact, staged, oci_path):
            for name in installer.BASE_TYPES:
                shutil.copyfile(self.base / name, staged / name)
            oci_path.write_bytes(encoded)
            return self.oci_manifests['base']

        with mock.patch.object(installer.platform, 'machine', return_value='x86_64'), \
                mock.patch.object(installer, 'read_pins', return_value=pins), \
                mock.patch.object(installer, 'data_directory', return_value=data), \
                mock.patch.object(installer, 'dev_registry',
                                  return_value=('https://registry.test', 'registry.test/guest')), \
                mock.patch.object(installer, 'dev_fetch', side_effect=fetch):
            installer.install(pins_path, 'base', 'dev')
        installed = sorted((data / installer.GUEST_DIRECTORY).iterdir())
        self.assertEqual(len(installed), len(installer.BASE_TYPES))
        self.assertGreater(len(installed), 0)
        self.assertEqual({path.stat().st_mode & PERMISSION_BITS for path in installed},
                         {GUEST_DISK_READ_ONLY_MODE})

    def test_default_pins_path_is_script_relative(self):
        with mock.patch.object(installer, 'install') as install:
            with mock.patch.dict('os.environ', {}, clear=True):
                installer.main()
            with mock.patch.dict('os.environ', {'GUEST_IMAGE_PINS_FILE': ''}):
                installer.main()
        self.assertEqual(install.call_args_list, [mock.call(COMMITTED_PINS, 'base', 'release')] * 2)

    def test_published_pin_records_round_trip_through_installer(self):
        expected = len(installer.ARCHITECTURES) * len(installer.ARTIFACTS)
        self.assertGreater(expected, 0)
        records = []
        for arch in installer.ARCHITECTURES:
            for artifact in installer.ARTIFACTS:
                output = subprocess.run(
                    [sys.executable, str(PINS_PRODUCER), 'emit', arch, artifact, REFERENCE, DIGEST,
                     str(len(KERNEL))],
                    check=True, capture_output=True, text=True).stdout
                records.append(output)
        self.assertEqual(len(records), expected)
        emitted = self.directory / 'emitted-pins.txt'
        converted = self.directory / 'converted-pins.txt'
        emitted.write_text(''.join(records))
        subprocess.run([sys.executable, str(PINS_PRODUCER), str(emitted), str(converted)],
                       check=True, capture_output=True, text=True)
        parsed = installer.read_pins(converted.read_text(), self.architecture)
        self.assertEqual(len(parsed), len(installer.ARTIFACTS))
        self.assertEqual(parsed, {artifact: (REFERENCE, DIGEST, len(KERNEL))
                                  for artifact in installer.ARTIFACTS})

    def test_x86_published_pins_install_alone_and_with_committed_aarch64_pins(self):
        architecture = 'x86_64-linux'
        other_architecture = 'aarch64-linux'
        self.assertGreater(len(installer.ARTIFACTS), 0)
        self.assertGreater(len(installer.CORE_ARTIFACTS), 0)
        records = []
        for artifact in installer.ARTIFACTS:
            records.append(subprocess.run(
                [sys.executable, str(PINS_PRODUCER), 'emit', architecture, artifact,
                 REFERENCE, DIGEST, str(len(KERNEL))],
                check=True, capture_output=True, text=True).stdout)
        self.assertEqual(len(records), len(installer.ARTIFACTS))
        emitted = self.directory / 'x86-emitted-pins.txt'
        converted = self.directory / 'x86-converted-pins.txt'
        emitted.write_text(''.join(records))
        subprocess.run([sys.executable, str(PINS_PRODUCER), str(emitted), str(converted),
                        '--architecture', architecture], check=True, capture_output=True, text=True)
        published = converted.read_text()
        self.assertEqual(len(published.splitlines()), len(installer.ARTIFACTS))
        x86_pins = installer.read_pins(published, architecture)
        self.assertEqual(set(x86_pins), set(installer.ARTIFACTS))
        with self.assertRaisesRegex(ValueError, 'missing pins artifact'):
            installer.read_pins(published, other_architecture)

        aarch64_rows = [line for line in COMMITTED_PINS.read_text().splitlines(keepends=True)
                        if line.startswith(other_architecture + '/')]
        self.assertEqual(len(aarch64_rows), len(installer.ARTIFACTS))
        aarch64_source = ''.join(aarch64_rows)
        aarch64_pins = installer.read_pins(aarch64_source, other_architecture)
        self.assertEqual(set(aarch64_pins), set(installer.ARTIFACTS))
        combined = published + aarch64_source
        self.assertEqual(set(installer.read_pins(combined, architecture)), set(installer.ARTIFACTS))
        self.assertEqual(set(installer.read_pins(combined, other_architecture)),
                         set(installer.ARTIFACTS))
        incomplete = combined.replace(aarch64_rows[0], '', 1)
        with self.assertRaisesRegex(ValueError, 'missing pins artifact'):
            installer.read_pins(incomplete, architecture)


if __name__ == '__main__':
    unittest.main()
