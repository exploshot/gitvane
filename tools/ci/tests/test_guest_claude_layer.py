import importlib.util
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location('claude_layer', ROOT / 'nix' / 'guest-claude-layer.py')
LAYER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(LAYER)


class GuestClaudeLayerTest(unittest.TestCase):
    def test_the_launcher_copies_the_program_the_app_pins(self):
        source = (ROOT / 'crates/shared-types/src/host_program.rs').read_text()
        version = re.search(r'CLAUDE_CODE_PROGRAM_VERSION: &str = "([^"]+)"', source)
        self.assertEqual(version.group(1), LAYER.PROGRAM_VERSION)
        claude = source[source.index('pub fn claude_code_pin'):]
        sizes = [int(value.replace('_', '')) for value in re.findall(r'^ +([0-9_]+),$', claude, re.M)]
        self.assertEqual(len(sizes), len(LAYER.PROGRAM_BYTES))
        self.assertGreaterEqual(len(sizes), 2)
        self.assertEqual(sizes, [LAYER.PROGRAM_BYTES['x86_64-linux'],
                                 LAYER.PROGRAM_BYTES['aarch64-linux']])


if __name__ == '__main__':
    unittest.main()
