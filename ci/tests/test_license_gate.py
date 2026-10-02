import importlib.util
import json
from pathlib import Path
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
NPM_SPEC = importlib.util.spec_from_file_location('npm_license_gate', ROOT / 'tools/ci/npm_license_gate.py')
NPM = importlib.util.module_from_spec(NPM_SPEC)
NPM_SPEC.loader.exec_module(NPM)
INVENTORY_SPEC = importlib.util.spec_from_file_location('license_inventory', ROOT / 'tools/ci/license_inventory.py')
INVENTORY = importlib.util.module_from_spec(INVENTORY_SPEC)
INVENTORY_SPEC.loader.exec_module(INVENTORY)


class NpmLicenseGateTests(unittest.TestCase):
    def test_real_lock_package_population_matches_declared_snapshot(self):
        packages = NPM.lock_packages(ROOT / 'pnpm-lock.yaml')
        self.assertEqual(len(packages), 379)

    def test_gpl_fixture_fails_and_permissive_tree_passes(self):
        self.assertTrue(NPM.permitted('allowed@1.0.0', 'MIT'))
        self.assertFalse(NPM.permitted('gpl-fixture@1.0.0', 'GPL-3.0-only'))
        self.assertFalse(NPM.permitted('lgpl-fixture@1.0.0', 'LGPL-2.1-only'))
        self.assertFalse(NPM.permitted('agpl-fixture@1.0.0', 'AGPL-3.0-only'))

    def test_empty_and_duplicate_lock_populations_fail(self):
        with tempfile.TemporaryDirectory() as directory:
            lockfile = Path(directory) / 'pnpm-lock.yaml'
            for content in ('\npackages:\n\nsnapshots:\n',
                            "\npackages:\n  'a@1.0.0':\n  'a@1.0.0':\n\nsnapshots:\n"):
                with self.subTest(content=content):
                    lockfile.write_text(content)
                    with self.assertRaises(ValueError):
                        NPM.lock_packages(lockfile)


class InventoryTests(unittest.TestCase):
    def test_workspace_and_bundle_metadata_are_consistent(self):
        workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())
        members = workspace['workspace']['members']
        self.assertGreaterEqual(len(members), 15)
        inherited = [member for member in members
                     if tomllib.loads((ROOT / member / 'Cargo.toml').read_text())['package'].get('license')
                     == {'workspace': True}]
        self.assertEqual(len(inherited), len(members))
        self.assertEqual(workspace['workspace']['package']['license'], 'Apache-2.0')
        self.assertEqual(json.loads((ROOT / 'package.json').read_text())['license'], 'Apache-2.0')
        bundle = json.loads((ROOT / 'src-tauri/tauri.conf.json').read_text())['bundle']
        self.assertEqual(bundle['license'], 'Apache-2.0')
        self.assertEqual(set(bundle['resources'].values()), {'LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', 'LIBGIT2_COPYING'})

    def test_cargo_population_must_cover_entire_lock(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lockfile = root / 'Cargo.lock'
            lockfile.write_text('[[package]]\nname = "a"\nversion = "1.0.0"\n')
            metadata = root / 'metadata.json'
            metadata.write_text(json.dumps({'packages': []}))
            npm = root / 'npm.json'
            npm.write_text(json.dumps({'expected': 1, 'actual': 1, 'packages': {'b@1.0.0': 'MIT'}}))
            with self.assertRaisesRegex(ValueError, 'expected >= 1, actual 0'):
                INVENTORY.inventory(lockfile, metadata, npm)
            metadata.write_text(json.dumps({'packages': [{'name': 'a', 'version': '1.0.0', 'license': 'MIT'}]}))
            notices = INVENTORY.inventory(lockfile, metadata, npm)
            self.assertIn('Cargo packages: 1', notices)
            self.assertIn('npm packages: 1', notices)


if __name__ == '__main__':
    unittest.main()
