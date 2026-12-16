import importlib.util
import json
from pathlib import Path
import tempfile
import tomllib
import unittest

INPUTS = (
    'Cargo.lock',
    'Cargo.toml',
    'tools/ci/license_inventory.py',
)


ROOT = Path(__file__).resolve().parents[2]
INVENTORY_SPEC = importlib.util.spec_from_file_location('license_inventory', ROOT / 'tools/ci/license_inventory.py')
INVENTORY = importlib.util.module_from_spec(INVENTORY_SPEC)
INVENTORY_SPEC.loader.exec_module(INVENTORY)


class InventoryTests(unittest.TestCase):
    def test_workspace_metadata_is_consistent(self):
        workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())
        members = workspace['workspace']['members']
        self.assertGreaterEqual(len(members), 15)
        inherited = [member for member in members
                     if tomllib.loads((ROOT / member / 'Cargo.toml').read_text())['package'].get('license')
                     == {'workspace': True}]
        self.assertEqual(len(inherited), len(members))
        self.assertEqual(workspace['workspace']['package']['license'], 'Apache-2.0')

    def test_cargo_population_must_cover_entire_lock(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lockfile = root / 'Cargo.lock'
            lockfile.write_text('[[package]]\nname = "a"\nversion = "1.0.0"\n')
            metadata = root / 'metadata.json'
            metadata.write_text(json.dumps({'packages': []}))
            with self.assertRaisesRegex(ValueError, 'expected >= 1, actual 0'):
                INVENTORY.inventory(lockfile, metadata)
            metadata.write_text(json.dumps({'packages': [{'name': 'a', 'version': '1.0.0', 'license': 'MIT'}]}))
            notices = INVENTORY.inventory(lockfile, metadata)
            self.assertIn('Cargo packages: 1', notices)


if __name__ == '__main__':
    unittest.main()
