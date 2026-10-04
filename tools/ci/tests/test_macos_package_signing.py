from pathlib import Path
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / 'macos_package.sh'


class MacosPackageSigningTests(unittest.TestCase):
    def test_daemon_resource_is_verified_before_app_signing(self):
        lines = SCRIPT.read_text().splitlines()
        source_check = 'python3 "$root/tools/ci/daemon_bundle.py" --verify-macos "$daemon_bundle" "$root/Cargo.toml"'
        signed_daemon = '\tcodesign --force --timestamp --options runtime --sign "$APPLE_SIGNING_IDENTITY" "$daemon_resources/gitvane-daemon"'
        signature_check = 'codesign --verify --strict "$daemon_resources/gitvane-daemon"'
        refreshed_check = 'python3 "$root/tools/ci/daemon_bundle.py" --refresh-signed-macos "$daemon_resources" "$root/Cargo.toml"'
        copied_check = 'python3 "$root/tools/ci/daemon_bundle.py" --verify-macos "$daemon_resources" "$root/Cargo.toml"'
        signing = '\tcodesign --force --entitlements "$entitlements" --sign - "$app"'
        self.assertEqual(lines.count(source_check), 1)
        self.assertEqual(lines.count(signed_daemon), 1)
        self.assertEqual(lines.count(signature_check), 1)
        self.assertEqual(lines.count(refreshed_check), 1)
        self.assertEqual(lines.count(copied_check), 1)
        self.assertLess(lines.index(source_check), lines.index(signed_daemon))
        self.assertLess(lines.index(signed_daemon), lines.index(signature_check))
        self.assertLess(lines.index(signature_check), lines.index(refreshed_check))
        self.assertLess(lines.index(refreshed_check), lines.index(copied_check))
        self.assertLess(lines.index(copied_check), lines.index(signing))

    def test_sidecar_is_signed_before_bundle_and_bundle_is_verified_deeply(self):
        lines = SCRIPT.read_text().splitlines()
        self.assertIn('sidecar="$app/Contents/MacOS/gitvane-structural-helper"', lines)
        signed_sidecar = '\tcodesign --force --timestamp --options runtime --entitlements "$entitlements" --sign "$APPLE_SIGNING_IDENTITY" "$sidecar"'
        signed_bundle = '\tcodesign --force --timestamp --options runtime --entitlements "$entitlements" --sign "$APPLE_SIGNING_IDENTITY" "$app"'
        adhoc_sidecar = '\tcodesign --force --entitlements "$entitlements" --sign - "$sidecar"'
        adhoc_bundle = '\tcodesign --force --entitlements "$entitlements" --sign - "$app"'
        verification = 'codesign --verify --deep --strict --verbose=2 "$app"'
        signing = [signed_sidecar, signed_bundle, adhoc_sidecar, adhoc_bundle, verification]

        self.assertGreater(len(signing), 0)
        for command in signing:
            with self.subTest(command=command):
                self.assertEqual(lines.count(command), 1)
        self.assertLess(lines.index(signed_sidecar), lines.index(signed_bundle))
        self.assertLess(lines.index(signed_bundle), lines.index(adhoc_sidecar))
        self.assertLess(lines.index(adhoc_sidecar), lines.index(adhoc_bundle))
        self.assertLess(lines.index(adhoc_bundle), lines.index(verification))


if __name__ == '__main__':
    unittest.main()
