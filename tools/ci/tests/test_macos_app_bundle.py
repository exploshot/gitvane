import importlib.util
import json
from pathlib import Path
import plistlib
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'macos_app_bundle.py'
SPEC = importlib.util.spec_from_file_location('macos_app_bundle', SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
REPOSITORY_CONFIG = Path(__file__).resolve().parents[3] / 'src-tauri/tauri.conf.json'


class MacosAppBundleTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.executable = self.root / 'ngg'
        self.executable.write_bytes(b'mach-o fixture')
        self.sidecar = self.root / 'gitvane-structural-helper'
        self.sidecar.write_bytes(b'helper fixture')
        self.icons = self.root / 'icons'
        self.icons.mkdir()
        (self.icons / 'icon.icns').write_bytes(b'icns fixture')
        self.resources = self.root / 'resources'
        self.resources.mkdir()
        for name in ('LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', 'LIBGIT2_COPYING'):
            (self.resources / name).write_text(f'{name} fixture')
        daemon = self.resources / 'daemon-bundles/aarch64-apple-darwin'
        daemon.mkdir(parents=True)
        (daemon / 'gitvane-daemon').write_bytes(b'daemon fixture')
        (daemon / 'manifest.json').write_bytes(b'manifest fixture')
        self.config = self.root / 'tauri.conf.json'
        self.write_config({
            'productName': 'Fixture', 'version': '1.2.3', 'identifier': 'dev.example.fixture',
            'bundle': {'icon': ['icons/32x32.png', 'icons/icon.icns'],
                       'externalBin': ['binaries/gitvane-structural-helper']},
            'plugins': {'deep-link': {'desktop': {'schemes': ['dev.example.fixture']}}},
        })

    def write_config(self, config):
        self.config.write_text(json.dumps(config))

    def assemble(self, output='out'):
        return MODULE.main(['--config', str(self.config), '--executable', str(self.executable),
                            '--sidecar', str(self.sidecar),
                            '--icons', str(self.icons), '--resources', str(self.resources),
                            '--minimum-system-version', '11.0',
                            '--output', str(self.root / output)])

    def test_assembles_bundle_layout_and_information_property_list(self):
        self.assertEqual(self.assemble(), 0)
        contents = self.root / 'out/Fixture.app/Contents'
        binary = contents / 'MacOS/ngg'
        self.assertEqual(binary.read_bytes(), b'mach-o fixture')
        self.assertEqual(binary.stat().st_mode & 0o777, 0o755)
        helper = contents / 'MacOS/gitvane-structural-helper'
        self.assertEqual(helper.read_bytes(), b'helper fixture')
        self.assertEqual(helper.stat().st_mode & 0o777, 0o755)
        self.assertEqual(sorted(path.name for path in (contents / 'MacOS').iterdir()),
                         ['gitvane-structural-helper', 'ngg'])
        self.assertEqual((contents / 'Resources/icon.icns').read_bytes(), b'icns fixture')
        for name in ('LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', 'LIBGIT2_COPYING'):
            self.assertEqual((contents / 'Resources' / name).read_text(), f'{name} fixture')
        daemon = contents / 'Resources/daemon-bundles/aarch64-apple-darwin'
        self.assertEqual((daemon / 'gitvane-daemon').read_bytes(), b'daemon fixture')
        self.assertEqual((daemon / 'manifest.json').read_bytes(), b'manifest fixture')
        self.assertFalse((contents / 'Resources/guest-image').exists())
        self.assertEqual((contents / 'PkgInfo').read_text(), 'APPL????')
        plist = plistlib.loads((contents / 'Info.plist').read_bytes())
        expected = {
            'CFBundleExecutable': 'ngg', 'CFBundleIdentifier': 'dev.example.fixture',
            'CFBundleName': 'Fixture', 'CFBundleShortVersionString': '1.2.3',
            'CFBundleVersion': '1.2.3', 'CFBundleIconFile': 'icon.icns',
            'CFBundlePackageType': 'APPL', 'LSMinimumSystemVersion': '11.0',
            'NSHighResolutionCapable': True,
            'CFBundleURLTypes': [{'CFBundleURLName': 'dev.example.fixture',
                                  'CFBundleURLSchemes': ['dev.example.fixture']}],
        }
        self.assertGreaterEqual(len(plist), len(expected))
        for key, value in expected.items():
            with self.subTest(key=key):
                self.assertEqual(plist[key], value)

    def test_repository_config_is_accepted(self):
        self.config.write_text(REPOSITORY_CONFIG.read_text())
        self.assertEqual(self.assemble(), 0)
        bundles = list((self.root / 'out').glob('*.app'))
        self.assertEqual(len(bundles), 1)

    def test_bundle_does_not_require_or_include_guest_image(self):
        self.assertFalse((self.root / 'guest-image').exists())
        self.assertEqual(self.assemble(), 0)
        self.assertFalse((self.root / 'out/Fixture.app/Contents/Resources/guest-image').exists())

    def test_invalid_inputs_never_produce_a_bundle(self):
        base = json.loads(self.config.read_text())
        cases = [
            {key: value for key, value in base.items() if key != 'productName'},
            {**base, 'productName': '../../outside'},
            {**base, 'version': 'latest'},
            {**base, 'identifier': 'no-dots'},
            {**base, 'bundle': {'icon': ['icons/icon.png']}},
            {**base, 'plugins': {'deep-link': {'desktop': {'schemes': [7]}}}},
        ]
        self.assertGreater(len(cases), 0)
        for index, config in enumerate(cases):
            with self.subTest(index=index):
                self.write_config(config)
                self.assertEqual(self.assemble(f'out-{index}'), 1)
                self.assertFalse((self.root / f'out-{index}').exists())

    def test_existing_output_or_missing_executable_fails(self):
        (self.root / 'out').mkdir()
        self.assertEqual(self.assemble(), 1)
        self.executable.unlink()
        self.assertEqual(self.assemble('fresh'), 1)
        self.assertFalse((self.root / 'fresh').exists())

    def test_missing_daemon_bundle_fails(self):
        (self.resources / 'daemon-bundles/aarch64-apple-darwin/manifest.json').unlink()
        self.assertEqual(self.assemble(), 1)
        self.assertFalse((self.root / 'out').exists())


if __name__ == '__main__':
    unittest.main()
