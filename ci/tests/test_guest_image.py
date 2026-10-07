import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
FLAKE = ROOT / 'flake.nix'
DEFINITION = ROOT / 'nix/agent-guest-image.nix'
LINT_SMOKE = ROOT / 'nix/guest-lint-smoke.sh'
DAGGER = ROOT / 'ci/src/guest_image.ts'
RELAY = ROOT / 'nix/guest-mcp-relay.c'
WORKFLOW = ROOT / '.github/workflows/guest-image.yml'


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
        package_names = re.findall(r'\{ name = "([a-z0-9-]+)"; package = [a-zA-Z0-9]+; (?:version = "[0-9]+"; )?\}', source)
        self.assertGreater(len(package_names), 0)
        self.assertEqual(len(package_names), 11)
        self.assertEqual(set(package_names),
                         {'busybox', 'cc', 'git', 'nodejs', 'python3', 'claude-code',
                          'codex', 'gitvane-mcp-relay', 'gitvane-task-service', 'gitvane-egress',
                          'rust-toolchain'})
        expected_packages = re.search(r'const EXPECTED_GUEST_PACKAGES = (\d+)', DAGGER.read_text())
        self.assertIsNotNone(expected_packages)
        self.assertEqual(int(expected_packages.group(1)), len(package_names))
        manifest = source.split('manifest = pkgs.writeText', 1)[1].split('closure =', 1)[0]
        self.assertGreater(len(manifest), 0)
        for field in ('arch = system;', 'kernel = {', 'version = kernel.version;',
                      'storePath = toString kernel;', 'nixpkgsRevision = nixpkgsRevision;',
                      'packages = map', 'version = runtime.version or runtime.package.version;',
                      'storePath = toString runtime.package;'):
            with self.subTest(field=field):
                self.assertIn(field, manifest)
        self.assertIn('root/etc/gitvane/guest-manifest.json', source)
        self.assertIn("manifest['kernelSha256']", source)
        self.assertIn("manifest['rootfsSha256']", source)
        self.assertIn("manifest['rootfsUncompressedSha256']", source)
        self.assertIn("manifest['rootfsUncompressedBytes']", source)
        self.assertIn("debugfs -R 'cat /etc/gitvane/guest-manifest.json'", source)
        self.assertIn('cmp guest-manifest.json extracted-manifest.json', source)

    def test_rootfs_and_kernel_are_direct_boot_artifacts(self):
        source = DEFINITION.read_text()
        self.assertIn('if system == "x86_64-linux" then "${kernel.dev}/vmlinux" else "${kernel}/Image";', source)
        self.assertIn('PVH = yes;', source)
        self.assertIn('VIRTIO_FS = yes;', source)
        self.assertIn('grep -qx "CONFIG_$option=y" ${kernel.configfile}', source)
        self.assertIn('mkfs.ext4', source)
        self.assertIn('hash_seed=${filesystemUuid}', source)
        self.assertIn('E2FSPROGS_FAKE_TIME=${sourceDateEpoch}', source)
        self.assertIn('tune2fs -O read-only rootfs.img', source)
        self.assertIn('grep -qw read-only', source)
        self.assertIn('root/init', source)
        self.assertIn('root/sbin/init', source)
        self.assertIn('ln -s /init root/sbin/init', source)
        self.assertIn('root/etc/inittab', source)
        self.assertIn('root/bin/true', source)
        self.assertIn('rootfs.img', source)
        self.assertIn('gzip -n -9 -c rootfs.img > rootfs.img.gz', source)
        self.assertNotIn('stagedBytes', source)
        self.assertIn('filesystemHeadroomBytes = 134217728;', source)
        self.assertNotIn('filesystemCapacityFactor', source)
        self.assertIn('mount -o remount,ro /', source)
        self.assertIn('root/bin/gitvane-mcp-relay', source)
        self.assertIn('chown -hR 0:0 root', source)
        self.assertNotIn('systemd', source)
        self.assertNotIn('network', source)

    def test_lint_commands_execute_from_the_built_rootfs(self):
        source = DEFINITION.read_text()
        smoke = LINT_SMOKE.read_text()
        self.assertIn('inherit pkgs pkgsUnstable rustToolchain system;', FLAKE.read_text())
        self.assertIn('ln -s ${nodejs}/bin/npm root/bin/npm', source)
        for executable in ('cargo', 'cargo-clippy', 'clippy-driver', 'rustc'):
            with self.subTest(executable=executable):
                self.assertIn(f'ln -s ${{rustToolchain}}/bin/{executable} root/bin/{executable}', source)
        self.assertIn('${busybox}/bin/sh ${./guest-lint-smoke.sh} rootfs.img', source)
        self.assertIn('debugfs -R "rdump / smoke-root" "$image"', smoke)
        self.assertIn('proot -R smoke-root', smoke)
        self.assertIn('cargo clippy --locked --offline -- -D warnings', smoke)
        self.assertIn('npm run lint', smoke)
        self.assertIn('test "$(cat smoke-worktree/npm-lint-ran)" = ok', smoke)

    def test_relay_connects_to_the_host_over_vsock(self):
        source = RELAY.read_text()
        self.assertIn('AF_VSOCK', source)
        self.assertIn('VMADDR_CID_HOST', source)
        self.assertIn('STDIN_FILENO', source)
        self.assertIn('STDOUT_FILENO', source)
        self.assertIn('shutdown(channel, SHUT_WR)', source)
        self.assertIn('pkgs.pkgsStatic.stdenv.mkDerivation', DEFINITION.read_text())

    def test_dagger_build_uses_native_engine_architecture(self):
        source = DAGGER.read_text()
        self.assertIn("withExec(['uname', '-m'])", source)
        self.assertIn('selectGuestArchitecture(requestedArch, engineMachine)', source)
        self.assertIn('nix build --no-link --print-out-paths', source)
        self.assertIn('nix build --rebuild --no-link', source)
        self.assertIn('guest-image-report-python = pkgs.python3;', FLAKE.read_text())
        self.assertIn('.guest-image-report-python)', source)
        self.assertIn('"$python/bin/python3"', source)
        self.assertIn("'path-info', '-rS', '--json'", source)
        self.assertIn('topContributors', source)
        self.assertNotIn('closureMembers', source)
        self.assertNotIn('closureNarBytes', source)
        self.assertNotIn('previousCapacityBytes', DEFINITION.read_text())
        self.assertNotIn('binfmt', source)
        self.assertNotIn('qemu', source)
        workflow = WORKFLOW.read_text()
        self.assertIn('python3 tools/ci/validate_guest_image.py', workflow)
        self.assertIn('tools/ci/validate_guest_image.py', workflow)


if __name__ == '__main__':
    unittest.main()
