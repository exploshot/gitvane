import ast
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
RUST_DECLARATION = re.compile(r'^pub const REMOTE_PROTOCOL_VERSION: u16 = ([0-9]+);$', re.MULTILINE)
DOCUMENTED_VERSION = re.compile(r'\bThe\s+daemon\s+and\s+desktop\s+must\s+both\s+use\s+protocol\s+([0-9]+)\.')


def single_version(pattern, source):
    matches = pattern.findall(source)
    if len(matches) != 1:
        raise ValueError(f'expected one protocol version declaration, found {len(matches)}')
    return int(matches[0])


class RemoteProtocolVersionTests(unittest.TestCase):
    def test_cross_tree_inputs_are_mounted_in_ci_test_lane(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        matches = re.findall(r'^const CI_TEST_SOURCE = (\[[^\]]+\])$', source, re.MULTILINE)
        self.assertEqual(len(matches), 1)
        mounted = ast.literal_eval(matches[0])
        self.assertGreater(len(mounted), 0)
        self.assertIn('crates/shared-types/src/remote_protocol.rs', mounted)
        self.assertIn('docs/remote-host-transport.md', mounted)

    def test_rust_and_documentation_versions_match(self):
        sources = [
            (RUST_DECLARATION, ROOT / 'crates/shared-types/src/remote_protocol.rs'),
            (DOCUMENTED_VERSION, ROOT / 'docs/remote-host-transport.md'),
        ]
        self.assertEqual(len(sources), 2)
        versions = [single_version(pattern, path.read_text()) for pattern, path in sources]
        self.assertEqual(len(versions), len(sources))
        self.assertEqual(versions, [versions[0]] * len(sources))

    def test_version_reader_accepts_wrapped_sentence_and_rejects_missing_pin(self):
        self.assertEqual(single_version(DOCUMENTED_VERSION, 'The daemon and desktop must both use\nprotocol 7.'), 7)
        for source in ['', 'The daemon and desktop must both use protocol 7.\nThe daemon and desktop must both use protocol 10.']:
            with self.subTest(source=source), self.assertRaises(ValueError):
                single_version(DOCUMENTED_VERSION, source)


if __name__ == '__main__':
    unittest.main()
