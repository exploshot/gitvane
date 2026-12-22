import gzip
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
VERIFIER = ROOT / "nix/verify-guest-kernel.py"
SPEC = importlib.util.spec_from_file_location("verify_guest_kernel", VERIFIER)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
GOOD_CONFIG = (b"CONFIG_IKCONFIG=y\nCONFIG_NAMESPACES=y\nCONFIG_PCI_MSI=y\n"
               b"CONFIG_SMP=y\nCONFIG_OVERLAY_FS=y\n"
               b"# CONFIG_MODULES is not set\n")


class GuestKernelTests(unittest.TestCase):
    def artifacts(self, root, embedded=GOOD_CONFIG, declared=GOOD_CONFIG,
                  required=GOOD_CONFIG):
        kernel = b"kernel-image" + MODULE.START + gzip.compress(embedded) + MODULE.END
        kernel_path = root / "kernel"
        config_path = root / "kernel.config"
        required_path = root / "kernel.required.config"
        manifest_path = root / "manifest.json"
        kernel_path.write_bytes(kernel)
        config_path.write_bytes(declared)
        required_path.write_bytes(required)
        manifest_path.write_text(json.dumps({
            "kernelSha256": hashlib.sha256(kernel).hexdigest(),
            "kernelBytes": len(kernel),
        }))
        return kernel_path, config_path, required_path, manifest_path

    def test_exported_kernel_matches_embedded_config_and_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            MODULE.verify(*self.artifacts(Path(directory)))

    def test_export_rejects_kernel_without_namespace(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.artifacts(Path(directory), embedded=GOOD_CONFIG.replace(
                b"CONFIG_NAMESPACES=y", b"# CONFIG_NAMESPACES is not set"))
            with self.assertRaisesRegex(ValueError, "CONFIG_NAMESPACES"):
                MODULE.verify(*paths)

    def test_export_rejects_stale_kernel_config(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.artifacts(Path(directory), declared=GOOD_CONFIG.replace(
                b"CONFIG_OVERLAY_FS=y", b"# CONFIG_OVERLAY_FS is not set"))
            with self.assertRaisesRegex(ValueError, "CONFIG_OVERLAY_FS"):
                MODULE.verify(*paths)

    def test_export_rejects_stale_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.artifacts(Path(directory))
            paths[3].write_text(json.dumps({"kernelSha256": "0" * 64,
                                           "kernelBytes": paths[0].stat().st_size}))
            with self.assertRaisesRegex(ValueError, "manifest"):
                MODULE.verify(*paths)


if __name__ == "__main__":
    unittest.main()
