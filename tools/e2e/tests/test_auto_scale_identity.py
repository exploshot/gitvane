import hashlib
import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

E2E = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(E2E))
from test_constants import PROTOCOL_VERSION

SPEC = importlib.util.spec_from_file_location('auto_scale', E2E / 'auto_scale.py')
auto_scale = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_scale)

TARGET = 'x86_64-unknown-linux-musl'


def write_bundle(directory, **overrides):
    binary = Path(directory) / 'gitvane-daemon'
    binary.write_bytes(b'release daemon')
    binary.chmod(0o755)
    manifest = {'schemaVersion': auto_scale.BUNDLE_SCHEMA_VERSION,
                'product': 'gitvane-daemon', 'target': TARGET,
                'byteLength': len(b'release daemon'),
                'sha256': hashlib.sha256(b'release daemon').hexdigest(),
                'protocolVersion': PROTOCOL_VERSION}
    manifest.update(overrides)
    (Path(directory) / 'manifest.json').write_text(json.dumps(manifest))
    return Path(directory)


class ReleaseDaemonIdentityTest(unittest.TestCase):
    def identity(self, bundle):
        with patch.object(auto_scale.platform, 'system', return_value='Linux'):
            with patch.object(auto_scale.platform, 'machine', return_value='x86_64'):
                return auto_scale.release_daemon_identity(bundle)

    def test_identity_carries_the_manifest_protocol_version(self):
        with tempfile.TemporaryDirectory() as directory:
            digest, protocol = self.identity(write_bundle(directory))
        self.assertEqual(digest, hashlib.sha256(b'release daemon').hexdigest())
        self.assertEqual(protocol, PROTOCOL_VERSION)

    def test_manifest_without_an_integer_protocol_version_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(RuntimeError, 'does not match'):
                self.identity(write_bundle(directory, protocolVersion=str(PROTOCOL_VERSION)))


if __name__ == '__main__':
    unittest.main()
