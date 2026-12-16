import importlib.util
import re
import unittest
from pathlib import Path

INPUTS = (
    'Cargo.toml',
    'crates/agents/src/microvm/linux.rs',
    'crates/agents/src/microvm/macos.rs',
    'nix/agent-guest-image.nix',
    'nix/verify-guest-kernel.py',
    'tools/ci/validate_guest_image.py',
)


ROOT = Path(__file__).resolve().parents[3]
IMAGE = ROOT / 'nix/agent-guest-image.nix'
VALIDATOR = ROOT / 'tools/ci/validate_guest_image.py'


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
        self.assertIn('for fragment in ${kernelCommonConfig} ${kernelArchConfig}; do', self.image)
        self.assertIn('if ! grep -Fqx "$option" .config; then', self.image)

    def test_pvh_keeps_hypervisor_guest_parent(self):
        selected = set(re.findall(r'^\s*CONFIG_(\w+)=y$', self.arch, re.MULTILINE))
        self.assertGreaterEqual(len(selected), 10)
        self.assertTrue({'HYPERVISOR_GUEST', 'PVH'} <= selected)
        self.assertIn('cat ${kernelCommonConfig} ${kernelArchConfig} > "$out/base/kernel.required.config"', self.image)
        self.assertIn('python3 ${./verify-guest-kernel.py} "$out/base/kernel"', self.image)

    def test_x86_fragment_requires_pci_msi_and_smp(self):
        x86 = self.arch.split("'' else ''", 1)[0]
        selected = set(re.findall(r'^\s*CONFIG_(\w+)=y$', x86, re.MULTILINE))
        self.assertGreater(len(selected), 0)
        self.assertIn('PCI_MSI', selected)
        self.assertIn('SMP', selected)

    def test_virtio_rng_is_available_on_both_vmm_paths(self):
        selected = set(re.findall(r'^\s*CONFIG_(\w+)=y$', self.common, re.MULTILINE))
        self.assertGreaterEqual(len(selected), 40)
        self.assertTrue({'HW_RANDOM', 'HW_RANDOM_VIRTIO', 'VIRTIO_MENU', 'VIRTIO_PCI'} <= selected)
        self.assertIn('cat ${kernelCommonConfig} ${kernelArchConfig} > "$out/base/kernel.required.config"', self.image)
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

    def test_exported_image_keeps_resolved_kernel_config(self):
        self.assertIn('cp ${kernel.configfile} "$out/base/kernel.config"', self.image)

    def test_exported_config_checks_match_image_assertions(self):
        spec = importlib.util.spec_from_file_location('validate_guest_image', VALIDATOR)
        self.assertIsNotNone(spec)
        self.assertIsNotNone(spec.loader)
        validator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(validator)
        selected_common = set(re.findall(r'^\s*CONFIG_(\w+)=y$', self.common, re.MULTILINE))
        self.assertGreaterEqual(len(selected_common), 40)
        self.assertGreater(len(validator.KERNEL_COMMON_OPTIONS), 0)
        self.assertEqual(selected_common, validator.KERNEL_COMMON_OPTIONS)
        self.assertIn('cat ${kernelCommonConfig} ${kernelArchConfig} > "$out/base/kernel.required.config"', self.image)
        self.assertIn('for name, value in sorted(required.items()):',
                      (ROOT / 'nix/verify-guest-kernel.py').read_text())
        self.assertGreater(len(validator.KERNEL_ARCH_OPTIONS), 0)
        self.assertEqual(set(validator.KERNEL_ARCH_OPTIONS), validator.ARCHITECTURES)
        x86, arm = self.arch.split("'' else ''", 1)
        for architecture, fragment in (('x86_64-linux', x86), ('aarch64-linux', arm)):
            selected = set(re.findall(r'CONFIG_(\w+)=y', fragment))
            self.assertGreater(len(selected), 0)
            self.assertEqual(selected, validator.KERNEL_ARCH_OPTIONS[architecture])
        self.assertNotIn('ARM_GIC_V3_ITS_PCI', validator.KERNEL_ARCH_OPTIONS['aarch64-linux'])


if __name__ == '__main__':
    unittest.main()
