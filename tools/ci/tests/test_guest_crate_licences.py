import importlib.util
import pathlib
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location('crate_licences', ROOT / 'nix' / 'guest-crate-licences.py')
CRATES = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CRATES)


class GuestCrateLicenceTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        (self.root / 'spdx').mkdir()
        (self.root / 'spdx' / 'MIT.txt').write_text('standard MIT')
        (self.root / 'spdx' / 'MPL-2.0.txt').write_text('standard MPL')

    def crate(self, name, licence, files=()):
        directory = self.root / 'vendor' / f'{name}-1.0.0'
        directory.mkdir(parents=True)
        (directory / '.cargo-checksum.json').write_text('{}')
        (directory / 'Cargo.toml').write_text(
            f'[package]\nname = "{name}"\nversion = "1.0.0"\nlicense = "{licence}"\n')
        for file in files:
            (directory / file).write_text(f'{name} {file}')

    def run_collection(self):
        return CRATES.main(self.root / 'texts', self.root / 'sources', self.root / 'spdx',
                           [self.root / 'vendor'])

    def test_takes_own_texts_and_else_the_standard_one(self):
        self.crate('own', 'MIT', ['LICENSE-MIT', 'license.rs'])
        self.crate('bare', 'MIT')
        self.crate('weak', 'MPL-2.0')
        self.assertEqual(self.run_collection(), 3)
        texts = self.root / 'texts'
        self.assertEqual([path.name for path in (texts / 'own-1.0.0').iterdir()], ['LICENSE-MIT'])
        self.assertEqual((texts / 'bare-1.0.0' / 'MIT.txt').read_text(), 'standard MIT')
        self.assertEqual([path.name for path in (self.root / 'sources').iterdir()], ['weak-1.0.0'])

    def test_a_crate_without_any_text_stops_the_collection(self):
        self.crate('unknown', 'LicenseRef-closed')
        with self.assertRaisesRegex(ValueError, 'unknown-1.0.0'):
            self.run_collection()


if __name__ == '__main__':
    unittest.main()
