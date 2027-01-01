from pathlib import Path
import sys
import tempfile
import unittest


sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import lore_helper_notices

WRITTEN = 'By hand\n\nlisted 1.0.0 (MIT)\n'


class LoreHelperNoticesTests(unittest.TestCase):
    def package(self, root: Path, name: str, source: str | None) -> dict:
        folder = root / name
        folder.mkdir(parents=True, exist_ok=True)
        manifest = str(folder / 'Cargo.toml')
        return {'id': name, 'name': name, 'version': '1.0.0', 'license': 'MIT', 'source': source, 'manifest_path': manifest}

    def notices(self, packages: list[dict]) -> tuple[str, int, int]:
        nodes = [{'id': package['id']} for package in packages if package['name'] != 'elsewhere']
        return lore_helper_notices.notices({'packages': packages, 'resolve': {'nodes': nodes}}, WRITTEN)

    def test_every_linked_package_is_named_with_its_text(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            checkout = root / 'checkout'
            packages = [
                self.package(checkout, 'lore', 'git+https://example.test/lore'),
                self.package(root, 'first', 'registry+index'),
                self.package(root, 'second', 'registry+index'),
                self.package(root, 'listed', 'registry+index'),
                self.package(root, 'bare', 'registry+index'),
                self.package(root, 'elsewhere', 'registry+index'),
                self.package(root, 'own', None),
            ]
            (checkout / 'LICENSE').write_text('lore text\n')
            (checkout / '.cargo-ok').write_text('')
            for name in ('first', 'second'):
                (root / name / 'LICENSE-MIT').write_text('shared text\n')
            text, count, without = self.notices(packages)
            self.assertEqual((count, without), (5, 1))
            self.assertTrue(text.startswith('By hand'))
            self.assertEqual(text.count('shared text'), 1)
            for expected in ('lore text', 'first 1.0.0 (MIT)\nsecond 1.0.0 (MIT)', 'bare 1.0.0 (MIT)'):
                self.assertIn(expected, text)
            for absent in ('elsewhere', 'own 1.0.0'):
                self.assertNotIn(absent, text)

            (checkout / 'LICENSE').unlink()
            with self.assertRaisesRegex(ValueError, 'lore 1.0.0 .* no licence text'):
                self.notices(packages)
            with self.assertRaisesRegex(ValueError, 'no Lore'):
                self.notices(packages[1:])


if __name__ == '__main__':
    unittest.main()
