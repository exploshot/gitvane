import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools/ci'))
from check_sidecar_bundle import verify_bundle


class CheckSidecarBundleTests(unittest.TestCase):
    def test_shipped_bytes_match_manifest_and_mutation_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            binaries = []
            names = ('cloud-hypervisor', 'virtiofsd')
            for name in names:
                shipped = root / 'usr' / 'bin' / name
                shipped.parent.mkdir(parents=True, exist_ok=True)
                payload = name.encode()
                shipped.write_bytes(payload)
                binaries.append({
                    'name': name,
                    'version': '1.0',
                    'byteLength': len(payload),
                    'sha256': hashlib.sha256(payload).hexdigest(),
                })
            manifest = root / 'usr' / 'lib' / 'gitvane' / 'sidecar-manifest.json'
            manifest.parent.mkdir(parents=True)
            manifest.write_text(json.dumps({
                'schemaVersion': 1,
                'arch': 'x86_64-linux',
                'binaries': binaries,
            }))
            verify_bundle(root, 'x86_64-linux')
            with self.assertRaisesRegex(ValueError, 'architecture mismatch'):
                verify_bundle(root, 'aarch64-linux')
            (root / 'usr' / 'bin' / names[0]).write_bytes(b'wrong-bytes')
            with self.assertRaisesRegex(ValueError, 'mismatch'):
                verify_bundle(root, 'x86_64-linux')
            (root / 'usr' / 'bin' / names[0]).unlink()
            with self.assertRaisesRegex(ValueError, 'missing shipped sidecar'):
                verify_bundle(root, 'x86_64-linux')


if __name__ == '__main__':
    unittest.main()
