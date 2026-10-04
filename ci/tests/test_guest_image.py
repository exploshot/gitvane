import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
FLAKE = ROOT / 'flake.nix'
DEFINITION = ROOT / 'nix/agent-guest-image.nix'
DAGGER = ROOT / 'ci/src/guest_image.ts'


class GuestImageDefinitionTests(unittest.TestCase):
    def test_both_linux_architectures_share_one_definition(self):
        flake = FLAKE.read_text()
        systems = re.search(r'flake-utils\.lib\.eachSystem\s*\[([^]]+)\]', flake)
        self.assertIsNotNone(systems)
        linux = re.findall(r'"([a-z0-9_]+-linux)"', systems.group(1))
        self.assertEqual(len(linux), 2)
        self.assertEqual(set(linux), {'x86_64-linux', 'aarch64-linux'})
        definitions = re.findall(r'agent-guest-image\s*=\s*import\s+([^\s]+)', flake)
        self.assertEqual(len(definitions), 1)
        self.assertEqual(definitions[0], './nix/agent-guest-image.nix')
        self.assertTrue(DEFINITION.is_file())

    def test_manifest_contains_every_runtime_and_required_field(self):
        source = DEFINITION.read_text()
        package_names = re.findall(r'\{ name = "([a-z0-9-]+)"; package = [a-zA-Z0-9]+; \}', source)
        self.assertGreater(len(package_names), 0)
        self.assertEqual(len(package_names), 6)
        self.assertEqual(set(package_names),
                         {'busybox', 'git', 'nodejs', 'python3', 'claude-code', 'codex'})
        manifest = source.split('manifest = pkgs.writeText', 1)[1].split('closure =', 1)[0]
        self.assertGreater(len(manifest), 0)
        for field in ('arch = system;', 'kernel = {', 'version = kernel.version;',
                      'storePath = toString kernel;', 'nixpkgsRevision = nixpkgsRevision;',
                      'packages = map', 'version = runtime.package.version;',
                      'storePath = toString runtime.package;'):
            with self.subTest(field=field):
                self.assertIn(field, manifest)
        self.assertIn('root/etc/gitvane/guest-manifest.json', source)
        self.assertIn('cp ${manifest} "$out/manifest.json"', source)

    def test_rootfs_and_kernel_are_direct_boot_artifacts(self):
        source = DEFINITION.read_text()
        self.assertIn('if system == "x86_64-linux" then "${kernel.dev}/vmlinux" else "${kernel}/Image";', source)
        self.assertIn('PVH = yes;', source)
        self.assertIn('mkfs.ext4', source)
        self.assertIn('hash_seed=${filesystemUuid}', source)
        self.assertIn('E2FSPROGS_FAKE_TIME=${sourceDateEpoch}', source)
        self.assertIn('root/init', source)
        self.assertIn('rootfs.img', source)
        self.assertIn('mount -o remount,ro /', source)
        self.assertIn('/run/gitvane/vsock-relay', source)
        self.assertNotIn('systemd', source)
        self.assertNotIn('network', source)

    def test_dagger_build_uses_native_engine_architecture(self):
        source = DAGGER.read_text()
        self.assertIn("withExec(['uname', '-m'])", source)
        self.assertIn('selectGuestArchitecture(requestedArch, engineMachine)', source)
        self.assertIn('nix build --no-link --print-out-paths', source)
        self.assertNotIn('binfmt', source)
        self.assertNotIn('qemu', source)


if __name__ == '__main__':
    unittest.main()
