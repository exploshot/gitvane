import importlib.util
from pathlib import Path
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
CHECK = ROOT / 'tools/ci/check_desktop_binaries.py'
EXPECTED = ['/usr/bin/ngg', '/usr/bin/gitvane-structural-helper']


class DesktopBundleBinaryTests(unittest.TestCase):
    def test_generator_requires_explicit_feature_outside_tauri_bin_scan(self):
        manifest = tomllib.loads((ROOT / 'src-tauri/Cargo.toml').read_text())
        generators = [target for target in manifest['bin'] if target['name'] == 'generate_types']
        self.assertEqual(len(generators), 1)
        generator = generators[0]
        self.assertEqual(generator['required-features'], ['generate-types'])
        self.assertIn('generate-types', manifest['features'])
        self.assertEqual(generator['path'], 'src/dev/generate_types.rs')
        self.assertTrue((ROOT / 'src-tauri' / generator['path']).is_file())
        self.assertFalse((ROOT / 'src-tauri/src/bin/generate_types.rs').exists())

    def test_ipc_generator_enables_its_feature(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        self.assertIn("'--features', 'generate-types', '--bin', 'generate_types'", source)

    def test_deb_binary_listing_rejects_extra_missing_and_wrong_paths(self):
        spec = importlib.util.spec_from_file_location('check_desktop_binaries', CHECK)
        self.assertIsNotNone(spec)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        listing = ['/usr', '/usr/bin', *EXPECTED, '/usr/share/applications/gitvane.desktop']
        self.assertEqual(module.mismatched_binaries(listing, EXPECTED), [])
        cases = [
            (listing + ['/usr/bin/generate_types'], ['/usr/bin/generate_types']),
            ([path for path in listing if path != '/usr/bin/ngg'], ['/usr/bin/ngg']),
            (listing + ['/usr/bin/other'], ['/usr/bin/other']),
            (['/usr/bin/ngg', '/usr/bin/ngg', '/usr/bin/gitvane-structural-helper'],
             ['/usr/bin/ngg']),
            (['/usr/bin'], sorted(EXPECTED)),
        ]
        for paths, mismatch in cases:
            with self.subTest(mismatch=mismatch):
                self.assertEqual(module.mismatched_binaries(paths, EXPECTED), mismatch)

    def test_wdio_and_release_smoke_validate_installed_deb(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        wdio = ('check_desktop_binaries.py /usr/bin/ngg '
                '/usr/bin/${TAURI_STRUCTURAL_HELPER};')
        release = ('check_desktop_binaries.py /usr/bin/ngg '
                   '/usr/bin/${TAURI_STRUCTURAL_HELPER} /usr/bin/${CLI_BINARY} /usr/bin/cloud-hypervisor '
                   '/usr/bin/virtiofsd;')
        self.assertEqual(source.count(wdio), 1)
        self.assertEqual(source.count(release), 1)


if __name__ == '__main__':
    unittest.main()
