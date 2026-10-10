import ast
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
RUST_DECLARATION = re.compile(r'^pub const REMOTE_PROTOCOL_VERSION: u16 = ([0-9]+);$', re.MULTILINE)
FRONTEND_DECLARATION = re.compile(r'^export const REMOTE_PROTOCOL_VERSION = ([0-9]+)$', re.MULTILINE)
PREVIEW_DECLARATION = re.compile(r'^export const PREVIEW_ADAPTER_PROTOCOL_VERSION = ([0-9]+)$', re.MULTILINE)
DOCUMENTED_VERSION = re.compile(r'\bThe\s+daemon\s+and\s+desktop\s+must\s+both\s+use\s+protocol\s+([0-9]+)\.')
NUMERIC_PROPERTY = re.compile(r'\b[\'\"]?protocolVersion[\'\"]?\s*[:=]\s*[0-9]+\b')
NUMERIC_CONSTANT = re.compile(r'\b[A-Z][A-Z0-9_]*PROTOCOL_VERSION\s*=\s*[0-9]+\b')
NUMERIC_ASSERTION = re.compile(r'\bprotocolVersion\b[^;]{0,200}?\)\s*\.toBe\(\s*[0-9]+\s*\)')


def single_version(pattern, source):
    matches = pattern.findall(source)
    if len(matches) != 1:
        raise ValueError(f'expected one protocol version declaration, found {len(matches)}')
    return int(matches[0])


def numeric_pins(source):
    return NUMERIC_PROPERTY.findall(source) + NUMERIC_CONSTANT.findall(source) + NUMERIC_ASSERTION.findall(source)


class RemoteProtocolVersionTests(unittest.TestCase):
    def test_cross_tree_inputs_are_mounted_in_ci_test_lane(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        matches = re.findall(r'^const CI_TEST_SOURCE = (\[[^\]]+\])$', source, re.MULTILINE)
        self.assertEqual(len(matches), 1)
        mounted = ast.literal_eval(matches[0])
        self.assertGreater(len(mounted), 0)
        self.assertIn('crates/shared-types/src/remote_protocol.rs', mounted)
        self.assertIn('src/**', mounted)
        self.assertIn('docs/remote-host-transport.md', mounted)

    def test_rust_frontend_and_documentation_versions_match(self):
        sources = [
            (RUST_DECLARATION, ROOT / 'crates/shared-types/src/remote_protocol.rs'),
            (FRONTEND_DECLARATION, ROOT / 'src/constants/remoteProtocol.ts'),
            (DOCUMENTED_VERSION, ROOT / 'docs/remote-host-transport.md'),
        ]
        self.assertEqual(len(sources), 3)
        versions = [single_version(pattern, path.read_text()) for pattern, path in sources]
        self.assertEqual(len(versions), len(sources))
        self.assertEqual(versions, [versions[0]] * len(sources))

    def test_frontend_contains_no_numeric_protocol_version_pins(self):
        files = [path for path in (ROOT / 'src').rglob('*') if path.is_file() and path.suffix in {'.ts', '.vue'}]
        self.assertGreaterEqual(len(files), 100)
        canonical = {ROOT / 'src/constants/remoteProtocol.ts', ROOT / 'src/constants/preview.ts'}
        self.assertEqual(len(canonical), 2)
        for path in canonical:
            self.assertIn(path, files)
        preview_source = (ROOT / 'src/constants/preview.ts').read_text()
        preview_version = single_version(PREVIEW_DECLARATION, preview_source)
        self.assertGreater(preview_version, 0)
        self.assertEqual(numeric_pins(preview_source), [f'PREVIEW_ADAPTER_PROTOCOL_VERSION = {preview_version}'])
        offenders = [(str(path.relative_to(ROOT)), pin) for path in files if path not in canonical
                     for pin in numeric_pins(path.read_text())]
        self.assertEqual(offenders, [])

    def test_scanner_finds_quoted_properties_and_assertions(self):
        samples = ["'protocolVersion': 7", '"protocolVersion": 7', 'protocolVersion = 7',
                   'REMOTE_CLONE_PROTOCOL_VERSION = 7',
                   'expect(frame.protocolVersion).toBe(7)']
        self.assertEqual(len(samples), 5)
        for sample in samples:
            with self.subTest(sample=sample):
                self.assertGreater(len(numeric_pins(sample)), 0)

    def test_version_reader_accepts_wrapped_sentence_and_rejects_missing_pin(self):
        self.assertEqual(single_version(DOCUMENTED_VERSION, 'The daemon and desktop must both use\nprotocol 7.'), 7)
        for source in ['', 'The daemon and desktop must both use protocol 7.\nThe daemon and desktop must both use protocol 10.']:
            with self.subTest(source=source), self.assertRaises(ValueError):
                single_version(DOCUMENTED_VERSION, source)


if __name__ == '__main__':
    unittest.main()
