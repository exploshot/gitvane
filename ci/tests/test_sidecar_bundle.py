import json
import re
import tomllib
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
FLAKE = ROOT / 'flake.nix'
DEFINITION = ROOT / 'nix/agent-sidecars.nix'
DAGGER = ROOT / 'ci/src/sidecar_bundle.ts'
ENTRYPOINT = ROOT / 'ci/src/index.ts'
LINUX_CONFIG = ROOT / 'src-tauri/tauri.linux.conf.json'
LINUX_BUNDLE_CONFIG = ROOT / 'src-tauri/tauri.linux.bundle.conf.json'
PROFILE = ROOT / 'packaging/linux/apparmor/gitvane'
POSTINST = ROOT / 'packaging/linux/apparmor/postinst'
UNCONFINED_SHUTDOWN_RULE = 'signal (receive) set=(term, int) peer=unconfined,'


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
        self.assertIn('package = pkgs.pkgsStatic.cloud-hypervisor.overrideAttrs', flake)
        self.assertIn('pkgs.pkgsStatic.virtiofsd.override {', flake)
        self.assertIn('libcap_ng = pkgs.pkgsStatic.libcap_ng.overrideAttrs', flake)
        self.assertIn('NIX_CFLAGS_COMPILE = "-mno-outline-atomics";', flake)
        self.assertIn('else pkgs.pkgsStatic.virtiofsd;', flake)
        self.assertIn('readelf -l', DEFINITION.read_text())
        self.assertNotIn('passt', flake + DEFINITION.read_text())

    def test_cloud_hypervisor_skips_only_emulated_aio_tests(self):
        flake = FLAKE.read_text()
        declarations = re.findall(
            r'cloud-hypervisor-sidecar = import ./nix/agent-sidecars.nix \{(.*?)\n            \};',
            flake, re.DOTALL)
        self.assertEqual(len(declarations), 1)
        declaration = declarations[0]
        self.assertIn('package = pkgs.pkgsStatic.cloud-hypervisor.overrideAttrs (previous: {',
                      declaration)
        self.assertIn('cargoTestFlags = previous.cargoTestFlags ++ [', declaration)
        skips = re.findall(r'"(--skip=[^"]+)"', declaration)
        self.assertEqual(len(skips), 5)
        self.assertEqual(skips, [
            '--skip=raw_async_aio::unit_tests::test_punch_hole',
            '--skip=raw_async_aio::unit_tests::test_punch_hole_multiple_operations',
            '--skip=raw_async_aio::unit_tests::test_write_zeroes',
            '--skip=raw_disk::unit_tests::aio_backend_disables_batch_requests',
            '--skip=raw_disk::unit_tests::try_clone_preserves_aio_backend',
        ])
        self.assertNotIn('doCheck = false;', declaration)

    def test_dagger_generates_typed_manifest_fields(self):
        source = DAGGER.read_text()
        fields = set(re.findall(r'"(schemaVersion|arch|name|version|byteLength|sha256)"', source))
        self.assertEqual(len(fields), 6)
        self.assertEqual(fields, {'schemaVersion', 'arch', 'name', 'version', 'byteLength', 'sha256'})
        self.assertIn('selectGuestArchitecture(requestedArch, await dag.defaultPlatform())', source)
        self.assertIn('nix build --print-build-logs --rebuild --no-link', source)
        self.assertIn('async sidecarBundle(', ENTRYPOINT.read_text())
        self.assertNotIn('passt', source)

    def test_linux_bundles_include_sidecars_and_manifest(self):
        base = json.loads(LINUX_CONFIG.read_text())
        self.assertNotIn('externalBin', base['bundle'])
        self.assertNotIn('resources', base['bundle'])
        config = json.loads(LINUX_BUNDLE_CONFIG.read_text())
        binaries = config['bundle']['externalBin']
        self.assertEqual(len(binaries), 4)
        self.assertEqual(set(binaries), {
            'binaries/gitvane-structural-helper',
            'binaries/gv',
            'binaries/cloud-hypervisor',
            'binaries/virtiofsd',
        })
        self.assertEqual(config['bundle']['resources']['resources/sidecar-manifest.json'],
                         'sidecar-manifest.json')
        resources = config['bundle']['resources']
        self.assertEqual(len(resources), 8)
        self.assertFalse(any('guest-image' in path for path in resources))
        for name in ('cloud-hypervisor', 'virtiofsd', 'manifest.json'):
            self.assertEqual(resources[f'resources/sidecars/{name}'], f'sidecars/{name}')
        daemon_targets = ('x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl')
        self.assertEqual(len(daemon_targets), 2)
        for target in daemon_targets:
            for name in ('gitvane-daemon', 'manifest.json'):
                path = f'daemon-bundles/{target}/{name}'
                self.assertEqual(resources[f'resources/{path}'], path)
        self.assertEqual(base['bundle']['linux']['deb']['files']['/etc/apparmor.d/gitvane'],
                         '../packaging/linux/apparmor/gitvane')
        self.assertEqual(base['bundle']['linux']['deb']['postInstallScript'],
                         '../packaging/linux/apparmor/postinst')
        builder = ENTRYPOINT.read_text()
        self.assertIn("...(sidecars === undefined ? [] : ['--config', 'src-tauri/tauri.linux.bundle.conf.json'])", builder)
        self.assertIn('sidecars.file(\'cloud-hypervisor\')', builder)
        self.assertIn('sidecars.file(\'virtiofsd\')', builder)
        self.assertIn('sidecars.file(\'manifest.json\')', builder)
        self.assertNotIn("withDirectory('/src/src-tauri/resources/guest-image', guest)", builder)
        self.assertNotIn('const guest = await guestImage(source, sidecarArch)', builder)
        self.assertIn(".withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', CLI_PACKAGE, '--bin', CLI_BINARY, '--target', target,", builder)
        self.assertIn('`${TAURI_CLI_BUNDLE}-${target}`', builder)
        self.assertIn("withDirectory('/src/src-tauri/resources/sidecars', sidecars)", builder)
        self.assertEqual(builder.count('check_sidecar_bundle.py /tmp/gitvane-deb'), 1)
        self.assertEqual(builder.count("'/src/tools/ci/check_sidecar_bundle.py', '/tmp/squashfs-root'"), 1)
        self.assertEqual(builder.count('apparmor_parser -Q -K /tmp/gitvane-policy/etc/apparmor.d/gitvane'), 1)

    def test_macos_bundle_omits_guest_image(self):
        builder = ENTRYPOINT.read_text()
        bundle = builder.split('async tauriMacosBundle(', 1)[1].split('async failureSessionProbe(', 1)[0]
        self.assertNotIn('guestImage(', bundle)
        self.assertNotIn("withDirectory('/app/guest-image'", bundle)
        self.assertNotIn("'--guest-image'", bundle)

    def test_apparmor_attachment_and_guarded_postinst(self):
        profile = PROFILE.read_text()
        attachments = re.findall(
            r'^profile [^ ]+ (/[^ ]+) flags=\(attach_disconnected\) \{',
            profile, re.MULTILINE)
        self.assertEqual(len(attachments), 3)
        self.assertEqual(set(attachments), {
            '/usr/bin/{ngg,gv}', '/usr/lib/GitVane/sidecars/cloud-hypervisor',
            '/usr/lib/GitVane/sidecars/virtiofsd'
        })
        self.assertIn('abi <abi/4.0>', profile)
        self.assertEqual(profile.count('userns,'), 3)
        self.assertNotRegex(profile, r'(?m)^\s*unconfined\b|\b[Uu]x\b')
        postinst = POSTINST.read_text()
        self.assertIn('/sys/module/apparmor/parameters/enabled', postinst)
        self.assertIn("grep -q '^Y$'", postinst)
        self.assertIn('apparmor_parser -r /etc/apparmor.d/gitvane', postinst)
        self.assertIn('command -v apparmor_parser', postinst)
        self.assertIn('apparmor_parser -r /etc/apparmor.d/gitvane || :', postinst)
        self.assertEqual(profile.count(' Px -> gitvane-cloud-hypervisor,'), 2)
        self.assertEqual(profile.count(' Px -> gitvane-virtiofsd,'), 2)
        self.assertIn('change_profile -> gitvane-cloud-hypervisor,', profile)
        self.assertIn('change_profile -> gitvane-virtiofsd,', profile)
        ptrace_rules = re.findall(
            r'^\s*(?:(?:allow|deny|audit|owner)\s+)*ptrace\b[^\n]*$',
            profile, re.MULTILINE)
        self.assertEqual(len(ptrace_rules), 5)
        self.assertEqual([rule.strip() for rule in ptrace_rules], [
            'ptrace (read, readby) peer=gitvane,',
            'ptrace (read) peer=gitvane-cloud-hypervisor,',
            'ptrace (read) peer=gitvane-virtiofsd,',
            'ptrace (readby) peer=gitvane,',
            'ptrace (readby) peer=gitvane,',
        ])
        self.assertEqual(profile.count(UNCONFINED_SHUTDOWN_RULE), 1)
        self.assertNotRegex(
            profile.replace(UNCONFINED_SHUTDOWN_RULE, '', 1),
            r'\bpeer\s*=\s*unconfined\b')
        self.assertEqual(profile.count('  dbus,'), 1)
        signal_rules = re.findall(
            r'^\s*(?:(?:allow|deny|audit|owner)\s+)*signal\b[^\n]*$',
            profile, re.MULTILINE)
        self.assertEqual(len(signal_rules), 10)
        self.assertEqual([rule.strip() for rule in signal_rules], [UNCONFINED_SHUTDOWN_RULE] + [
            'signal peer=gitvane,',
            'signal peer=gitvane-cloud-hypervisor,',
            'signal peer=gitvane-virtiofsd,',
        ] * 3)

    def test_packaged_microvm_entrypoints_attach_to_enforced_parent_profile(self):
        gui_manifest = tomllib.loads((ROOT / 'src-tauri/Cargo.toml').read_text())
        cli_manifest = tomllib.loads((ROOT / 'crates/cli/Cargo.toml').read_text())
        launchers = {
            gui_manifest['package']['default-run'],
            *(binary['name'] for binary in cli_manifest['bin']),
        }
        self.assertGreater(len(launchers), 0)
        bundle = json.loads(LINUX_BUNDLE_CONFIG.read_text())['bundle']
        packaged = {gui_manifest['package']['default-run']}
        packaged.update(Path(path).name for path in bundle['externalBin'])
        self.assertGreaterEqual(len(packaged), len(launchers))
        self.assertTrue(launchers <= packaged)

        profile = PROFILE.read_text()
        parent = re.findall(r'^profile gitvane (/usr/bin/[^ ]+) flags=\(attach_disconnected\) \{([^}]+)\}',
                            profile, re.MULTILINE | re.DOTALL)
        self.assertEqual(len(parent), 1)
        attachment, rules = parent[0]
        alternatives = re.fullmatch(r'/usr/bin/\{([^{}]+)\}', attachment)
        self.assertIsNotNone(alternatives)
        attached = {f'/usr/bin/{name}' for name in alternatives.group(1).split(',')}
        self.assertGreaterEqual(len(attached), len(launchers))
        self.assertEqual(attached, {f'/usr/bin/{name}' for name in launchers})
        self.assertIn('userns,', rules)
        self.assertIn('change_profile -> gitvane-cloud-hypervisor,', rules)
        self.assertIn('change_profile -> gitvane-virtiofsd,', rules)

    def test_apparmor_profiles_use_nonexec_file_rules(self):
        profile = PROFILE.read_text()
        blocks = re.findall(r'^profile [^\n]+ \{(.*?)^\}', profile, re.MULTILINE | re.DOTALL)
        self.assertEqual(len(blocks), 3)
        for block in blocks:
            self.assertNotRegex(block, re.compile(r'^\s*file,\s*$', re.MULTILINE))
            self.assertNotRegex(block, re.compile(r'^\s*/\*\* .*x.*,$', re.MULTILINE))


if __name__ == '__main__':
    unittest.main()
