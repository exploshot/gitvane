from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
EXPECTED_MODULES = {
    'crates/git-engine': ('git-engine', 132),
    'crates/store': ('store', 84),
    'src-tauri': ('ngg', 64),
    'crates/providers': ('providers', 39),
    'crates/shared-types': ('shared-types', 45),
    'crates/workspace-runtime': ('workspace-runtime', 32),
    'crates/cli': ('cli', 37),
}
MODULE = re.compile(r'^#\[path = "\.\./([a-z_][a-z_0-9]*)\.rs"\]\nmod \1;$', re.MULTILINE)


class ConsolidatedIntegrationTargets(unittest.TestCase):
    def test_every_former_crate_root_is_in_the_single_target(self):
        self.assertEqual(len(EXPECTED_MODULES), 7)
        for crate, (directory, expected) in EXPECTED_MODULES.items():
            with self.subTest(crate=crate):
                tests = ROOT / crate / 'tests'
                sources = {path.stem for path in tests.glob('*.rs')}
                self.assertEqual(len(sources), expected)
                manifest = (ROOT / crate / 'Cargo.toml').read_text()
                self.assertRegex(manifest, r'(?m)^autotests = false$')
                self.assertIn(f'path = "tests/{directory}/main.rs"', manifest)
                self.assertEqual(len(re.findall(r'(?m)^\[\[test\]\]$', manifest)), 1)
                main = (tests / directory / 'main.rs').read_text()
                modules = set(MODULE.findall(main))
                self.assertEqual(len(modules), expected)
                self.assertEqual(modules, sources)
