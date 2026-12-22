from pathlib import Path
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
OPT_IN_FEATURES = ('qa-bridge',)
REMOVED_FEATURES = ('test-support', 'lease-test-support', 'test-fixtures')


class TestSupportFeatureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        paths = sorted((ROOT / 'crates').rglob('Cargo.toml'))
        cls.documents = {path: tomllib.loads(path.read_text()) for path in paths}

    def test_no_crate_defines_a_test_only_feature(self):
        self.assertGreater(len(self.documents), 10)
        defined = [(path, name) for path, document in self.documents.items()
                   for name in document.get('features', {}) if name in REMOVED_FEATURES]
        self.assertEqual(defined, [])

    def test_features_reach_vendored_test_support_only_through_an_opt_in(self):
        members = [(name, member) for document in self.documents.values()
                   for name, enabled in document.get('features', {}).items() for member in enabled]
        self.assertGreater(len(members), 0)
        self.assertEqual([entry for entry in members
                          if entry[1].endswith('/test-support') and entry[0] not in OPT_IN_FEATURES], [])
        self.assertEqual([name for name, member in members
                          if name == 'default' and member in OPT_IN_FEATURES], [])

    def test_shipped_dependencies_enable_no_test_support(self):
        tables = [table for document in self.documents.values()
                  for scope in (document, *document.get('target', {}).values())
                  for name in ('dependencies', 'build-dependencies')
                  for table in [scope.get(name, {})]]
        tables.append(tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['dependencies'])
        entries = [entry for table in tables for entry in table.items()]
        self.assertGreater(len(entries), 100)
        self.assertEqual([name for name, value in entries if isinstance(value, dict)
                          and 'test-support' in value.get('features', ())], [])


if __name__ == '__main__':
    unittest.main()
