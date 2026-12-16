import gzip
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
from textwrap import dedent
import unittest

INPUTS = (
    'Makefile',
    'ci/src/guest_image.ts',
    'ci/src/index.ts',
    'nix/agent-guest-image.nix',
    'nix/verify-guest-kernel.py',
)


ROOT = Path(__file__).resolve().parents[3]
IMAGE = ROOT / "nix/agent-guest-image.nix"
VERIFIER = ROOT / "nix/verify-guest-kernel.py"
SPEC = importlib.util.spec_from_file_location("verify_guest_kernel", VERIFIER)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
GOOD_CONFIG = (b"CONFIG_IKCONFIG=y\nCONFIG_NAMESPACES=y\nCONFIG_PCI_MSI=y\n"
               b"CONFIG_SMP=y\nCONFIG_OVERLAY_FS=y\n"
               b"# CONFIG_MODULES is not set\n")
SANDBOX_OPTIONS = (
    "CONFIG_USER_NS", "CONFIG_PID_NS", "CONFIG_UTS_NS", "CONFIG_NET_NS",
    "CONFIG_SYSVIPC", "CONFIG_POSIX_MQUEUE", "CONFIG_IPC_NS", "CONFIG_SECCOMP",
    "CONFIG_SECCOMP_FILTER",
)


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

    def test_export_rejects_required_config_without_pci_msi(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.artifacts(Path(directory), required=GOOD_CONFIG.replace(
                b"CONFIG_PCI_MSI=y\n", b""))
            with self.assertRaisesRegex(ValueError, "CONFIG_PCI_MSI"):
                MODULE.verify(*paths)

    def test_export_rejects_x86_kernel_without_pci_msi(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.artifacts(Path(directory), embedded=GOOD_CONFIG.replace(
                b"CONFIG_PCI_MSI=y", b"# CONFIG_PCI_MSI is not set"))
            with self.assertRaisesRegex(ValueError, "CONFIG_PCI_MSI"):
                MODULE.verify(*paths)

    def test_export_rejects_stale_kernel_config(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.artifacts(Path(directory), declared=GOOD_CONFIG.replace(
                b"CONFIG_OVERLAY_FS=y", b"# CONFIG_OVERLAY_FS is not set"))
            with self.assertRaisesRegex(ValueError, "CONFIG_OVERLAY_FS"):
                MODULE.verify(*paths)

    def test_guest_kernel_supports_the_agent_cli_sandbox(self):
        fragment = IMAGE.read_text().split("kernelCommonConfig = pkgs.writeText ", 1)[1]
        common = MODULE.options(dedent(fragment.split("''", 2)[1]).encode())
        self.assertGreater(len(common), 0)
        self.assertEqual({option: common[option] for option in SANDBOX_OPTIONS},
                         dict.fromkeys(SANDBOX_OPTIONS, "y"))
        required = MODULE.options(GOOD_CONFIG)
        required.update(common)
        config = "".join(f"{name}={value}\n" for name, value in required.items()).encode()
        with tempfile.TemporaryDirectory() as directory:
            MODULE.verify(*self.artifacts(Path(directory), embedded=config,
                                          declared=config, required=config))
            for option in SANDBOX_OPTIONS:
                for artifact in ("embedded", "declared"):
                    with self.subTest(option=option, artifact=artifact):
                        configs = dict(embedded=config, declared=config, required=config)
                        configs[artifact] = config.replace(
                            f"{option}=y\n".encode(),
                            f"# {option} is not set\n".encode(),
                        )
                        paths = self.artifacts(Path(directory), **configs)
                        with self.assertRaisesRegex(ValueError, option):
                            MODULE.verify(*paths)

    def test_export_ignores_toolchain_only_difference(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.artifacts(
                Path(directory),
                embedded=GOOD_CONFIG + b"# CONFIG_CC_CAN_LINK is not set\n",
                declared=GOOD_CONFIG + b"CONFIG_CC_CAN_LINK=y\n",
            )
            MODULE.verify(*paths)

    def test_export_rejects_stale_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.artifacts(Path(directory))
            paths[3].write_text(json.dumps({"kernelSha256": "0" * 64,
                                           "kernelBytes": paths[0].stat().st_size}))
            with self.assertRaisesRegex(ValueError, "manifest"):
                MODULE.verify(*paths)

    def test_image_build_and_export_check_embedded_kernel(self):
        nix = (ROOT / "nix/agent-guest-image.nix").read_text()
        dagger = (ROOT / "ci/src/guest_image.ts").read_text()
        gate = (ROOT / "ci/src/index.ts").read_text()
        makefile = (ROOT / "Makefile").read_text()
        self.assertIn("CONFIG_IKCONFIG=y", nix)
        self.assertIn('CONFIG_NAMESPACES = "y"; CONFIG_IKCONFIG = "y";', nix)
        self.assertIn('cat ${kernelCommonConfig} ${kernelArchConfig}', nix)
        self.assertIn('python3 ${./verify-guest-kernel.py} "$out/base/kernel"', nix)
        self.assertIn('nix/verify-guest-kernel.py /guest-image/base/kernel', dagger)
        self.assertIn("'nix/verify-guest-kernel.py'", gate.split('const RUST_SOURCE = ', 1)[1].split('\n', 1)[0])
        self.assertIn('python3 nix/verify-guest-kernel.py "dist/guest-images/', makefile)
        self.assertIn('kernel.required.config', nix)
        self.assertIn('kernel.required.config', dagger)
        self.assertIn('kernel.required.config', makefile)


if __name__ == "__main__":
    unittest.main()
