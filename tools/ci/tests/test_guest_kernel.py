import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
IMAGE = ROOT / 'nix/agent-guest-image.nix'


class GuestKernelTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image = IMAGE.read_text()
        cls.common = cls.image.split('kernelCommonConfig =', 1)[1].split('kernelArchConfig =', 1)[0]
        cls.arch = cls.image.split('kernelArchConfig =', 1)[1].split('kernelConfig =', 1)[0]

    def test_virtio_transports_keep_their_parent_menu(self):
        selected = set(re.findall(r'^\s*CONFIG_(\w+)=y$', self.common, re.MULTILINE))
        self.assertGreaterEqual(len(selected), 40)
        self.assertTrue({'VIRTIO_MENU', 'VIRTIO_MMIO', 'VIRTIO_PCI', 'VIRTIO_BLK',
                         'VIRTIO_CONSOLE', 'VIRTIO_FS'} <= selected)
        self.assertIn('VIRTIO_MENU VIRTIO_MMIO VIRTIO_PCI', self.image)

    def test_pvh_keeps_hypervisor_guest_parent(self):
        selected = set(re.findall(r'^\s*CONFIG_(\w+)=y$', self.arch, re.MULTILINE))
        self.assertGreaterEqual(len(selected), 10)
        self.assertTrue({'HYPERVISOR_GUEST', 'PVH'} <= selected)
        self.assertIn('grep -qx "CONFIG_HYPERVISOR_GUEST=y"', self.image)

    def test_virtio_rng_is_available_on_both_vmm_paths(self):
        selected = set(re.findall(r'^\s*CONFIG_(\w+)=y$', self.common, re.MULTILINE))
        self.assertGreaterEqual(len(selected), 40)
        self.assertTrue({'HW_RANDOM', 'HW_RANDOM_VIRTIO', 'VIRTIO_MENU', 'VIRTIO_PCI'} <= selected)
        self.assertIn('HW_RANDOM HW_RANDOM_VIRTIO', self.image)
        features = (ROOT / 'Cargo.toml').read_text()
        self.assertIn('"VZEntropyDeviceConfiguration"', features)
        self.assertIn('"VZVirtioEntropyDeviceConfiguration"', features)
        macos = (ROOT / 'crates/agents/src/microvm/macos.rs').read_text()
        self.assertIn('VZVirtioEntropyDeviceConfiguration::new()', macos)
        self.assertIn('config.setEntropyDevices(', macos)
        linux = (ROOT / 'crates/agents/src/microvm/linux.rs').read_text()
        self.assertRegex(linux, r'\.arg\("--rng"\)\s*\.arg\(RNG_SOURCE\)')
        self.assertIn('const RNG_SOURCE: &str = "src=/dev/urandom";', linux)

    def test_resolved_config_names_dropped_options(self):
        self.assertIn("make ARCH=${pkgs.stdenv.hostPlatform.linuxArch} HOSTCC=${pkgs.buildPackages.stdenv.cc.targetPrefix}gcc olddefconfig", self.image)
        self.assertIn("if ! grep -Fqx \"$option\" .config; then", self.image)
        self.assertIn("printf 'kernel config dropped %s; resolved entry: '", self.image)
        self.assertIn("grep -E \"^$name=|^# $name is not set$\"", self.image)
        self.assertIn("# CONFIG_MODULES is not set", self.image)


if __name__ == '__main__':
    unittest.main()
