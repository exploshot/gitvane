import importlib.util
from pathlib import Path
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / 'check_bundle_notices.py'
SPEC = importlib.util.spec_from_file_location('check_bundle_notices', SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
NAMES = ('LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', 'LIBGIT2_COPYING')


class BundleNoticeTests(unittest.TestCase):
    def test_all_three_matching_resources_are_required(self):
        self.assertGreater(len(NAMES), 0)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            expected = root / 'expected'
            bundle = root / 'bundle'
            expected.mkdir()
            bundle.mkdir()
            for name in NAMES:
                (expected / name).write_text(name)
                (bundle / name).write_text(name)
            MODULE.check(list(bundle.iterdir()), expected)
            (bundle / 'NOTICE').unlink()
            with self.assertRaisesRegex(ValueError, 'NOTICE'):
                MODULE.check(list(bundle.iterdir()), expected)


if __name__ == '__main__':
    unittest.main()
