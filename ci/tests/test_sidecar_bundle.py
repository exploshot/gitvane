import json
import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
FLAKE = ROOT / 'flake.nix'
DEFINITION = ROOT / 'nix/agent-sidecars.nix'
DAGGER = ROOT / 'ci/src/sidecar_bundle.ts'
ENTRYPOINT = ROOT / 'ci/src/index.ts'
LINUX_CONFIG = ROOT / 'src-tauri/tauri.linux.conf.json'
PROFILE = ROOT / 'src-tauri/linux/apparmor/gitvane'
POSTINST = ROOT / 'src-tauri/linux/apparmor/postinst'


class SidecarBundleTests(unittest.TestCase):
    def test_two_linux_architectures_and_static_derivations(self):
        flake = FLAKE.read_text()
        systems = re.search(r'flake-utils\.lib\.eachSystem\s*\[([^]]+)\]', flake)
        self.assertIsNotNone(systems)
        linux = re.findall(r'"([a-z0-9_]+-linux)"', systems.group(1))
        self.assertEqual(len(linux), 2)
        self.assertEqual(set(linux), {'x86_64-linux', 'aarch64-linux'})
        sidecars = re.findall(r'([a-z-]+)-sidecar = import ./nix/agent-sidecars.nix', flake)
        self.assertEqual(len(sidecars), 2)
        self.assertEqual(set(sidecars), {'cloud-hypervisor', 'virtiofsd'})
        self.assertIn('package = pkgs.pkgsStatic.cloud-hypervisor;', flake)
        self.assertIn('package = pkgs.pkgsStatic.virtiofsd;', flake)
        self.assertIn('readelf -l', DEFINITION.read_text())
        self.assertNotIn('passt', flake + DEFINITION.read_text())

    def test_dagger_generates_typed_manifest_fields(self):
        source = DAGGER.read_text()
        fields = set(re.findall(r'"(schemaVersion|arch|name|version|byteLength|sha256)"', source))
        self.assertEqual(len(fields), 6)
        self.assertEqual(fields, {'schemaVersion', 'arch', 'name', 'version', 'byteLength', 'sha256'})
        self.assertIn('selectGuestArchitecture(requestedArch, engineMachine)', source)
        self.assertIn('nix build --rebuild --no-link', source)
        self.assertIn('async sidecarBundle(', ENTRYPOINT.read_text())
        self.assertNotIn('passt', source)

    def test_linux_bundles_include_sidecars_and_manifest(self):
        config = json.loads(LINUX_CONFIG.read_text())
        binaries = config['bundle']['externalBin']
        self.assertEqual(len(binaries), 3)
        self.assertEqual(set(binaries), {
            'binaries/gitvane-structural-helper',
            'binaries/cloud-hypervisor',
            'binaries/virtiofsd',
        })
        self.assertEqual(config['bundle']['resources']['resources/sidecar-manifest.json'],
                         'sidecar-manifest.json')
        self.assertEqual(config['bundle']['linux']['deb']['files']['/etc/apparmor.d/gitvane'],
                         'linux/apparmor/gitvane')
        self.assertEqual(config['bundle']['linux']['deb']['postInstallScript'],
                         'linux/apparmor/postinst')
        builder = ENTRYPOINT.read_text()
        self.assertIn('sidecars.file(\'cloud-hypervisor\')', builder)
        self.assertIn('sidecars.file(\'virtiofsd\')', builder)
        self.assertIn('sidecars.file(\'manifest.json\')', builder)

    def test_apparmor_attachment_and_guarded_postinst(self):
        profile = PROFILE.read_text()
        attachments = re.findall(r'^profile [^ ]+ (/usr/bin/[^ ]+) \{', profile, re.MULTILINE)
        self.assertEqual(len(attachments), 3)
        self.assertEqual(set(attachments), {
            '/usr/bin/ngg', '/usr/bin/cloud-hypervisor', '/usr/bin/virtiofsd'
        })
        self.assertIn('abi <abi/4.0>', profile)
        self.assertEqual(profile.count('userns,'), 3)
        self.assertNotIn('unconfined', profile)
        postinst = POSTINST.read_text()
        self.assertIn('/sys/module/apparmor/parameters/enabled', postinst)
        self.assertIn("grep -q '^Y$'", postinst)
        self.assertIn('apparmor_parser -r /etc/apparmor.d/gitvane', postinst)


if __name__ == '__main__':
    unittest.main()
