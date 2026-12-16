import importlib.util
from pathlib import Path
import tempfile
import unittest

INPUTS = (
    'Cargo.lock',
    'THIRD_PARTY_NOTICES.txt',
    'tools/ci/license_inventory.py',
)


ROOT = Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location('license_inventory', ROOT / 'tools/ci/license_inventory.py')
INVENTORY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(INVENTORY)


def check(lock_packages, notice_packages):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        lockfile = root / 'Cargo.lock'
        lockfile.write_text(''.join(f'[[package]]\nname = "{name}"\nversion = "{version}"\n' for name, version in lock_packages))
        notices = root / 'THIRD_PARTY_NOTICES.txt'
        entries = ''.join(f'{name}@{version} | MIT\n' for name, version in notice_packages)
        notices.write_text(f'Cargo packages: {len(notice_packages)}\n\nCargo:\n{entries}')
        return INVENTORY.check_notices(lockfile, notices)


class NoticesCheck(unittest.TestCase):
    def test_matching_population_passes(self):
        self.assertEqual(check([('a', '1.0.0'), ('b', '2.0.0')], [('a', '1.0.0'), ('b', '2.0.0')]), 2)

    def test_added_package_is_named(self):
        with self.assertRaisesRegex(ValueError, r"missing from notices: \['c@1.0.0'\]"):
            check([('a', '1.0.0'), ('c', '1.0.0')], [('a', '1.0.0')])

    def test_version_bump_names_missing_and_extra(self):
        with self.assertRaisesRegex(ValueError, r"missing from notices: \['a@1.1.0'\].*extra in notices: \['a@1.0.0'\]"):
            check([('a', '1.1.0')], [('a', '1.0.0')])

    def test_empty_lock_fails(self):
        with self.assertRaisesRegex(ValueError, 'empty'):
            check([], [])


if __name__ == '__main__':
    unittest.main()
