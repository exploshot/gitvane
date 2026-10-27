from pathlib import Path
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / 'macos_sign_package.sh'


class MacosSigningTests(unittest.TestCase):
    def test_deep_sign_precedes_manifest_refresh_and_final_seal(self):
        source = SCRIPT.read_text()
        signing = [line.strip() for line in source.splitlines()
                   if line.strip().startswith('rcodesign sign ')]
        self.assertEqual(len(signing), 3)
        self.assertIn('--for-notarization', signing[0])
        self.assertNotIn('--shallow', signing[0])
        self.assertIn('Contents/MacOS/gitvane-structural-helper:', signing[0])
        self.assertIn('--shallow', signing[1])
        self.assertIn('--for-notarization', signing[1])
        self.assertIn('"$dmg"', signing[2])
        self.assertLess(source.index(signing[0]), source.index('--refresh-signed-macos'))
        self.assertLess(source.index('--refresh-signed-macos'), source.index(signing[1]))

    def test_signatures_and_staples_are_checked_before_checksums(self):
        source = SCRIPT.read_text()
        checks = [line.strip() for line in source.splitlines()
                  if line.strip().startswith(('rcodesign verify ',
                                              'rcodesign print-signature-info ',
                                              'python3 /src/tools/ci/macos_validate_package.py '))]
        self.assertEqual(len(checks), 6)
        self.assertEqual(sum(line.startswith('rcodesign verify ') for line in checks), 3)
        self.assertIn('rcodesign notary-submit --api-key-file "$api_key" --wait --staple "$dmg"', source)
        self.assertLess(source.index('rcodesign staple "$app"'), source.index('mode=notarized'))
        self.assertLess(source.index('macos_validate_package.py "$output"'),
                        source.index('sha256sum -- *.dmg *.app.zip'))


if __name__ == '__main__':
    unittest.main()
