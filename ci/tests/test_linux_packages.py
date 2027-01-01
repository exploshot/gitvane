import re
import unittest
from pathlib import Path

from ts_source import method_body


ROOT = Path(__file__).resolve().parents[2]
CI = (ROOT / 'ci/src/index.ts').read_text()
PROFILE = (ROOT / 'packaging/linux/apparmor/gitvane').read_text()
SIDECAR_DIRECTORY = 'lib/GitVane/sidecars'
PROGRAMS = ('cloud-hypervisor', 'virtiofsd')


class LinuxPackageTests(unittest.TestCase):
    def setUp(self):
        self.deb = method_body(CI, 'gpuiLinuxDeb')

    def test_deb_and_app_archive_carry_the_microvm_programs_and_the_daemon(self):
        self.assertIn(f"const SIDECAR_INSTALL_DIRECTORY = '{SIDECAR_DIRECTORY}'", CI)
        self.assertIn(
            'const LINUX_DAEMON_INSTALL_DIRECTORY = '
            '`lib/GitVane/${DAEMON_RESOURCE_DIRECTORY}/${MUSL_TARGET_X86_64}`', CI)
        for installed in ('/full/${SIDECAR_INSTALL_DIRECTORY}/${name}',
                          '/full/${SIDECAR_INSTALL_DIRECTORY}/manifest.json',
                          '/full/${LINUX_DAEMON_INSTALL_DIRECTORY}/${DAEMON_BINARY}',
                          '/full/${LINUX_DAEMON_INSTALL_DIRECTORY}/manifest.json',
                          'cp -r /full/bin /full/lib /full/share /deb/usr/',
                          "[['/full', APP_LINUX_ARCHIVE, 'bin lib share']"):
            self.assertIn(installed, self.deb)
        for prefix in ('/usr', '/usr/local'):
            self.assertIn(f"sidecarSmoke('{prefix}')", self.deb)
            self.assertIn(f"daemonSmoke('{prefix}')", self.deb)

    def test_the_release_joins_the_daemon_it_already_built(self):
        workflow = (ROOT / '.github/workflows/desktop-bundles.yml').read_text()
        self.assertIn('DAEMONS_DIGEST: ${{ needs.daemons-x86.outputs.macos-daemons-x86_64 }}', workflow)
        self.assertIn('GPUI_BUNDLE_CLI=dist/gpui-bundle-linux-cli '
                      'GPUI_BUNDLE_DAEMONS=dist/gpui-bundle-macos-daemons', workflow)
        self.assertIn('daemon = daemons.directory(MUSL_TARGET_X86_64)', self.deb)

    def test_the_nix_package_carries_the_microvm_programs_and_the_daemon(self):
        resources = (ROOT / 'nix/gitvane-resources.nix').read_text()
        for program in PROGRAMS:
            self.assertIn(f'"$root/sidecars/{program}"', resources)
        self.assertIn('${daemonBundle}/daemon-bundles/. "$root/daemon-bundles/"', resources)
        self.assertIn('${resources}/lib $out/lib', (ROOT / 'nix/gitvane-gpui.nix').read_text())

    def test_the_helper_profiles_attach_where_the_package_puts_the_programs(self):
        attached = re.findall(r'^profile \S+ (/\S+) ', PROFILE, re.MULTILINE)
        self.assertEqual(attached, [f'/usr/{SIDECAR_DIRECTORY}/{name}' for name in PROGRAMS])
        for block in re.findall(r'^profile \S+ /\S+ [^\n]+\{(.*?)^\}', PROFILE,
                                re.MULTILINE | re.DOTALL):
            self.assertIn('\n  userns,\n', block)

    def test_the_linux_package_step_knows_the_release_tag(self):
        workflow = (ROOT / '.github/workflows/desktop-bundles.yml').read_text()
        package = workflow.split('      - name: Package\n', 1)[1].split('        run: |', 1)[0]
        self.assertIn('GITVANE_RELEASE_TAG: ', package)

    def test_the_profile_is_a_conffile_with_scripts_around_it(self):
        self.assertIn("const DEB_MAINTAINER_SCRIPTS = ['preinst', 'postinst', 'prerm']", CI)
        self.assertIn('echo ${APPARMOR_PROFILE} > /deb/DEBIAN/conffiles', self.deb)
        scripts = {name: (ROOT / f'packaging/linux/apparmor/{name}').read_text()
                   for name in ('preinst', 'postinst', 'prerm')}
        self.assertIn('mv "$profile" "$profile.dpkg-old"', scripts['preinst'])
        self.assertIn('apparmor_parser -r /etc/apparmor.d/gitvane', scripts['postinst'])
        for name in ('postinst', 'prerm'):
            self.assertIn('[ -e /etc/apparmor.d/abi/4.0 ]', scripts[name])
        self.assertIn('[ "$1" = remove ]', scripts['prerm'])
        self.assertIn('apparmor_parser -R /etc/apparmor.d/gitvane', scripts['prerm'])


if __name__ == '__main__':
    unittest.main()
