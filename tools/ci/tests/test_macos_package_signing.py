from pathlib import Path
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / 'macos_package.sh'


class MacosPackageSigningTests(unittest.TestCase):
    def test_sidecar_is_signed_before_bundle_and_bundle_is_verified_deeply(self):
        lines = SCRIPT.read_text().splitlines()
        self.assertIn('sidecar="$app/Contents/MacOS/gitvane-structural-helper"', lines)
        signed_sidecar = '\tcodesign --force --timestamp --options runtime --entitlements "$entitlements" --sign "$APPLE_SIGNING_IDENTITY" "$sidecar"'
        signed_bundle = '\tcodesign --force --timestamp --options runtime --entitlements "$entitlements" --sign "$APPLE_SIGNING_IDENTITY" "$app"'
        adhoc_sidecar = '\tcodesign --force --sign - "$sidecar"'
        adhoc_bundle = '\tcodesign --force --sign - "$app"'
        verification = 'codesign --verify --deep --strict --verbose=2 "$app"'
        signing = [signed_sidecar, signed_bundle, adhoc_sidecar, adhoc_bundle, verification]

        for command in signing:
            with self.subTest(command=command):
                self.assertEqual(lines.count(command), 1)
        self.assertLess(lines.index(signed_sidecar), lines.index(signed_bundle))
        self.assertLess(lines.index(signed_bundle), lines.index(adhoc_sidecar))
        self.assertLess(lines.index(adhoc_sidecar), lines.index(adhoc_bundle))
        self.assertLess(lines.index(adhoc_bundle), lines.index(verification))


if __name__ == '__main__':
    unittest.main()
