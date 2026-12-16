import importlib.util
from pathlib import Path
import unittest

INPUTS = (
    'tools/ci/check_daemon_bundle_contents.py',
)


SCRIPT = Path(__file__).resolve().parents[1] / 'check_daemon_bundle_contents.py'
SPEC = importlib.util.spec_from_file_location('check_daemon_bundle_contents', SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class DaemonBundleContentsTests(unittest.TestCase):
    def test_deb_contents_list_includes_both_daemon_bundles(self):
        listing = [
            '/usr/bin/ngg',
            '/usr/lib/GitVane/daemon-bundles/x86_64-unknown-linux-musl/gitvane-daemon',
            '/usr/lib/GitVane/daemon-bundles/x86_64-unknown-linux-musl/manifest.json',
            '/usr/lib/GitVane/daemon-bundles/aarch64-unknown-linux-musl/gitvane-daemon',
            '/usr/lib/GitVane/daemon-bundles/aarch64-unknown-linux-musl/manifest.json',
        ]
        self.assertEqual(len(listing), 5)
        MODULE.check_listing(listing)

    def test_missing_bundle_file_is_rejected(self):
        expected = MODULE.expected_files()
        self.assertEqual(len(expected), 4)
        missing = MODULE.RESOURCE_ROOT / MODULE.TARGETS[0] / MODULE.FILES[0]
        listing = [str(path) for path in expected if path != missing]
        self.assertEqual(len(listing), 3)
        with self.assertRaisesRegex(ValueError, 'missing daemon bundle files'):
            MODULE.check_listing(listing)

    def test_appimage_contents_list_has_the_same_resource_paths(self):
        expected = MODULE.expected_files()
        self.assertEqual(len(expected), 4)
        root = Path('/tmp/squashfs-root')
        listing = [str(root / path.relative_to('/')) for path in expected]
        MODULE.check_listing(listing, root)


if __name__ == '__main__':
    unittest.main()
