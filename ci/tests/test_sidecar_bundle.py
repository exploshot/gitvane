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
LINUX_BUNDLE_CONFIG = ROOT / 'src-tauri/tauri.linux.bundle.conf.json'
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
        self.assertIn('pkgs.pkgsStatic.virtiofsd.override {', flake)
        self.assertIn('libcap_ng = pkgs.pkgsStatic.libcap_ng.overrideAttrs', flake)
        self.assertIn('NIX_CFLAGS_COMPILE = "-mno-outline-atomics";', flake)
        self.assertIn('else pkgs.pkgsStatic.virtiofsd;', flake)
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
        base = json.loads(LINUX_CONFIG.read_text())
        self.assertNotIn('externalBin', base['bundle'])
        self.assertNotIn('resources', base['bundle'])
        config = json.loads(LINUX_BUNDLE_CONFIG.read_text())
        binaries = config['bundle']['externalBin']
        self.assertEqual(len(binaries), 3)
        self.assertEqual(set(binaries), {
            'binaries/gitvane-structural-helper',
            'binaries/cloud-hypervisor',
            'binaries/virtiofsd',
        })
        self.assertEqual(config['bundle']['resources']['resources/sidecar-manifest.json'],
                         'sidecar-manifest.json')
        resources = config['bundle']['resources']
        self.assertEqual(len(resources), 7)
        self.assertEqual(resources['resources/guest-image/kernel'], 'guest-image/kernel')
        self.assertEqual(resources['resources/guest-image/rootfs.img.gz'], 'guest-image/rootfs.img.gz')
        self.assertEqual(resources['resources/guest-image/manifest.json'], 'guest-image/manifest.json')
        for name in ('cloud-hypervisor', 'virtiofsd', 'manifest.json'):
            self.assertEqual(resources[f'resources/sidecars/{name}'], f'sidecars/{name}')
        self.assertEqual(base['bundle']['linux']['deb']['files']['/etc/apparmor.d/gitvane'],
                         'linux/apparmor/gitvane')
        self.assertEqual(base['bundle']['linux']['deb']['postInstallScript'],
                         'linux/apparmor/postinst')
        builder = ENTRYPOINT.read_text()
        self.assertIn("...(sidecars === undefined ? [] : ['--config', 'src-tauri/tauri.linux.bundle.conf.json'])", builder)
        self.assertIn('sidecars.file(\'cloud-hypervisor\')', builder)
        self.assertIn('sidecars.file(\'virtiofsd\')', builder)
        self.assertIn('sidecars.file(\'manifest.json\')', builder)
        self.assertIn("withDirectory('/src/src-tauri/resources/guest-image', guest)", builder)
        self.assertIn("withDirectory('/src/src-tauri/resources/sidecars', sidecars)", builder)
        self.assertEqual(builder.count('check_sidecar_bundle.py /tmp/gitvane-deb'), 1)
        self.assertEqual(builder.count("'/src/tools/ci/check_sidecar_bundle.py', '/tmp/squashfs-root'"), 1)
        self.assertEqual(builder.count('apparmor_parser -Q -K /tmp/gitvane-policy/etc/apparmor.d/gitvane'), 1)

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
        self.assertIn('command -v apparmor_parser', postinst)
        self.assertIn('apparmor_parser -r /etc/apparmor.d/gitvane || :', postinst)
        self.assertEqual(profile.count('/** Pix,'), 3)
        self.assertEqual(profile.count('  dbus,'), 1)
        self.assertEqual(profile.count('  signal,'), 3)

    def test_apparmor_profiles_use_nonexec_file_rules(self):
        profile = PROFILE.read_text()
        blocks = re.findall(r'^profile [^\n]+ \{(.*?)^\}', profile, re.MULTILINE | re.DOTALL)
        self.assertEqual(len(blocks), 3)
        for block in blocks:
            self.assertNotRegex(block, re.compile(r'^\s*file,\s*$', re.MULTILINE))
            self.assertRegex(block, re.compile(r'^\s*/\*\* Pix,\s*$', re.MULTILINE))


if __name__ == '__main__':
    unittest.main()
