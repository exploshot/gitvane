import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from release_draft import draft


class ReleaseDraftTests(unittest.TestCase):
    def test_only_a_test_version_may_come_without_notarization(self):
        for version in ('0.1.0-beta.1', '0.1.0-rc.2'):
            for signing in ('adhoc', 'signed'):
                flags, notes = draft(f'v{version}', version, signing)
                self.assertEqual(flags, '--prerelease')
                self.assertIn('Open Anyway', notes)
            flags, notes = draft(f'v{version}', version, 'notarized')
            self.assertEqual(flags, '--prerelease')
            self.assertNotIn('Open Anyway', notes)
        flags, notes = draft('v0.1.0', '0.1.0', 'notarized')
        self.assertEqual(flags, '')
        self.assertIn('SHA256SUMS', notes)
        for signing in ('adhoc', 'signed'):
            with self.assertRaises(ValueError):
                draft('v0.1.0', '0.1.0', signing)

    def test_a_tag_that_does_not_fit_the_version_is_refused(self):
        refused = (('v0.1.1', '0.1.0'), ('v0.1.0-beta.1', '0.1.0'), ('v0.1.0', '0.1.0-beta.1'),
                   ('v0.1.0-beta', '0.1.0-beta'), ('v0.1.0-beta.0', '0.1.0-beta.0'),
                   ('v0.1.0-nightly.1', '0.1.0-nightly.1'), ('0.1.0', '0.1.0'))
        for tag, version in refused:
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                draft(tag, version, 'notarized')


if __name__ == '__main__':
    unittest.main()
