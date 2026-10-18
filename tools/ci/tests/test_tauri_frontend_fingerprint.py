import importlib.util
import os
from pathlib import Path
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'tauri_frontend_fingerprint.py'
SPEC = importlib.util.spec_from_file_location('tauri_frontend_fingerprint', SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
SNAPSHOT_SPEC = importlib.util.spec_from_file_location(
    'cargo_snapshot', SCRIPT.with_name('cargo_snapshot.py'))
SNAPSHOT = importlib.util.module_from_spec(SNAPSHOT_SPEC)
sys.path.insert(0, str(SCRIPT.parent))
try:
    SNAPSHOT_SPEC.loader.exec_module(SNAPSHOT)
finally:
    sys.path.pop(0)


class TauriFrontendFingerprintTests(unittest.TestCase):
    def test_embedded_content_identity_changes_independently_of_timestamps(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Cargo.toml').write_text('[workspace]\n')
            (root / 'src-tauri').mkdir()
            dist = root / 'dist'
            dist.mkdir()
            index = dist / 'index.html'
            index.write_text('frontend A')
            os.utime(index, (1, 1))
            MODULE.write_fingerprint(root)
            output = root / 'src-tauri' / MODULE.OUTPUT_NAME
            original = output.read_text()
            original_package = SNAPSHOT.source_digest(root, ['src-tauri'])
            os.utime(index, (5000, 5000))
            MODULE.write_fingerprint(root)
            self.assertEqual(output.read_text(), original)
            self.assertEqual(SNAPSHOT.source_digest(root, ['src-tauri']), original_package)
            index.write_text('frontend B')
            os.utime(index, (1, 1))
            MODULE.write_fingerprint(root)
            self.assertNotEqual(output.read_text(), original)
            self.assertNotEqual(SNAPSHOT.source_digest(root, ['src-tauri']), original_package)
            changed = output.read_text()
            asset = dist / 'asset.js'
            asset.write_text('asset')
            MODULE.write_fingerprint(root)
            self.assertNotEqual(output.read_text(), changed)
            added = output.read_text()
            asset.rename(dist / 'renamed.js')
            MODULE.write_fingerprint(root)
            self.assertNotEqual(output.read_text(), added)

    def test_empty_or_symlinked_assets_refuse_fingerprint(self):
        with tempfile.TemporaryDirectory() as temporary:
            dist = Path(temporary)
            with self.assertRaises(ValueError):
                MODULE.fingerprint_dist(dist)
            (dist / 'index.html').write_text('frontend')
            (dist / 'link.js').symlink_to(dist / 'index.html')
            with self.assertRaises(ValueError):
                MODULE.fingerprint_dist(dist)
