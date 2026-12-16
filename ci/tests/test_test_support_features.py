from pathlib import Path
import tomllib
import unittest

INPUTS = (
    'Cargo.toml',
    'crates/**',
)


ROOT = Path(__file__).resolve().parents[2]
TEST_SUPPORT_FEATURES = ('test-support', 'lease-test-support')
SHIPPED_DEPENDENCY_TABLES = ('dependencies', 'build-dependencies')
TEST_SUPPORT_OPT_IN_FEATURES = ('qa-bridge',)
DEV_DEPENDENCY_TABLE = 'dev-dependencies'
MANIFEST_ROOTS = ('crates',)


def manifests():
    paths = [ROOT / 'Cargo.toml']
    for directory in MANIFEST_ROOTS:
        paths.extend(sorted((ROOT / directory).rglob('Cargo.toml')))
    return [path for path in paths if 'target' not in path.relative_to(ROOT).parts]


def dependency_tables(document, name):
    tables = [document.get(name, {})]
    for target in document.get('target', {}).values():
        tables.append(target.get(name, {}))
    workspace = document.get('workspace', {})
    if name == 'dependencies':
        tables.append(workspace.get('dependencies', {}))
    return tables


def enabled_features(specification):
    if isinstance(specification, dict):
        return list(specification.get('features', []))
    return []


def is_test_support(feature):
    return feature.rsplit('/', 1)[-1] in TEST_SUPPORT_FEATURES


def enablements(document, table_names):
    found = []
    for name in table_names:
        for table in dependency_tables(document, name):
            for dependency, specification in table.items():
                for feature in enabled_features(specification):
                    if is_test_support(feature):
                        found.append((dependency, feature))
    return found


def default_closure(features):
    reached = set()
    pending = ['default']
    while pending:
        name = pending.pop()
        if name in reached:
            continue
        reached.add(name)
        for member in features.get(name, []):
            pending.append(member)
    return reached


class TestSupportFeatureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.documents = {
            path.relative_to(ROOT).as_posix(): tomllib.loads(path.read_text())
            for path in manifests()
        }

    def test_test_support_features_are_enabled_only_from_dev_dependencies(self):
        shipped = {
            path: enablements(document, SHIPPED_DEPENDENCY_TABLES)
            for path, document in self.documents.items()
        }
        self.assertEqual({path: found for path, found in shipped.items() if found}, {})
        dev = [
            (path, dependency, feature)
            for path, document in self.documents.items()
            for dependency, feature in enablements(document, (DEV_DEPENDENCY_TABLE,))
        ]
        defining = [
            path for path, document in self.documents.items()
            if any(feature in document.get('features', {}) for feature in TEST_SUPPORT_FEATURES)
        ]
        self.assertGreater(len(defining), 0)
        self.assertGreaterEqual(len(dev), len(defining))
        self.assertTrue(any(
            path == 'crates/daemon/Cargo.toml' and dependency == 'workspace-runtime'
            for path, dependency, _ in dev
        ))

    def test_no_feature_reachable_from_default_forwards_test_support(self):
        checked = 0
        for path, document in self.documents.items():
            features = document.get('features', {})
            checked += len(features)
            reached = default_closure(features)
            for name in reached:
                with self.subTest(manifest=path, feature=name):
                    self.assertFalse(is_test_support(name))
                    for member in features.get(name, []):
                        self.assertFalse(is_test_support(member))
        self.assertGreater(checked, 0)

    def test_test_support_forwarding_stays_inside_test_support_features(self):
        forwarders = 0
        for path, document in self.documents.items():
            for name, members in document.get('features', {}).items():
                if is_test_support(name) or name in TEST_SUPPORT_OPT_IN_FEATURES:
                    continue
                for member in members:
                    with self.subTest(manifest=path, feature=name, member=member):
                        self.assertFalse(is_test_support(member))
                forwarders += 1
        self.assertGreater(forwarders, 0)


if __name__ == '__main__':
    unittest.main()
