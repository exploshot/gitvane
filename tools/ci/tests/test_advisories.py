import datetime
import importlib.util
from pathlib import Path
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location('advisories', ROOT / 'tools/ci/advisories.py')
ADVISORIES = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ADVISORIES)

ADVISORY = '''```toml
[advisory]
id = "RUSTSEC-2000-0001"

[versions]
patched = [">= 1.2.3"]
unaffected = ["< 1.0.0"]
```
'''


class AdvisoryTests(unittest.TestCase):
    def test_every_accepted_advisory_has_a_reason_and_an_end_date(self):
        until = ADVISORIES.ignored_until(tomllib.loads((ROOT / 'deny.toml').read_text()))
        self.assertTrue(until)

    def test_end_date_is_required_and_enforced(self):
        config = {'advisories': {'ignore': [{'id': 'X', 'reason': 'until 2000-01-02: why'}]}}
        until = ADVISORIES.ignored_until(config)
        self.assertEqual(ADVISORIES.expired(until, datetime.date(2000, 1, 2)), [])
        self.assertEqual(ADVISORIES.expired(until, datetime.date(2000, 1, 3)), ['X'])
        for entry in ['X', {'id': 'X'}, {'id': 'X', 'reason': 'no date'},
                      {'id': 'X', 'reason': 'until 2000-02-30: why'}]:
            with self.assertRaises(ValueError):
                ADVISORIES.ignored_until({'advisories': {'ignore': [entry]}})

    def test_vendored_crates_are_matched_by_version(self):
        with tempfile.TemporaryDirectory() as directory:
            databases = Path(directory)
            with self.assertRaises(ValueError):
                ADVISORIES.vendored_findings([], databases, {})
            crate = databases / 'db/crates/a'
            crate.mkdir(parents=True)
            (crate / 'RUSTSEC-2000-0001.md').write_text(ADVISORY)
            for version, hit in [('0.9.0', False), ('1.0.0', True), ('1.2.2+9', True), ('1.2.3', False)]:
                with self.subTest(version=version):
                    found = ADVISORIES.vendored_findings([{'name': 'a', 'version': version}], databases, {})
                    self.assertEqual(bool(found), hit)
            pinned = [{'name': 'a', 'version': '1.0.0'}]
            self.assertEqual(ADVISORIES.vendored_findings(pinned, databases, {'RUSTSEC-2000-0001': None}), [])
            backported = {**pinned[0], 'patched_files': {'src/lib.rs': 'x'},
                          'backported_advisories': {'RUSTSEC-2000-0001': '1.0.0'}}
            self.assertEqual(ADVISORIES.vendored_findings([backported], databases, {}), [])
            for unfit in [{**backported, 'version': '1.0.1'}, {**backported, 'patched_files': {}}]:
                with self.assertRaises(ValueError):
                    ADVISORIES.vendored_findings([unfit], databases, {})


if __name__ == '__main__':
    unittest.main()
