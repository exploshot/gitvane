import re
import subprocess
import unittest
from pathlib import Path

import yaml


ROOT = Path(__file__).resolve().parents[3]
TARGET = 'x86_64-unknown-linux-gnu'
TAG = '"$GITHUB_SHA-gpui-$BUNDLE_TARGET"'
RUNNER = ['arc-next-git-gui']


def method(source, name):
    start = re.search(rf'^  (?:private )?(?:async )?{name}\(', source, re.M)
    assert start is not None, name
    end = re.search(r'^  (?:@func\(\)|private |async |\w+\()', source[start.end():], re.M)
    return source[start.start():start.end() + end.start()]


class GpuiLinuxBinaryTests(unittest.TestCase):
    def setUp(self):
        self.module = (ROOT / 'ci/src/index.ts').read_text()
        self.makefile = (ROOT / 'Makefile').read_text()
        self.flake = (ROOT / 'flake.nix').read_text()
        self.package = (ROOT / 'nix/gitvane-gpui.nix').read_text()
        self.workflow = yaml.safe_load((ROOT / '.github/workflows/desktop-bundles.yml').read_text())

    def test_dagger_function_is_public_and_returns_the_three_outputs(self):
        self.assertRegex(self.module, r'@func\(\)\s+async gpuiLinuxReleaseBinary\(')
        shared = method(self.module, 'gpuiReleaseOutput')
        self.assertIn('this.gpuiReleaseOutput(', method(self.module, 'gpuiLinuxReleaseBinary'))
        for output in ('GPUI_PACKAGE', 'GPUI_CHECKSUM_FILE', 'GPUI_METADATA_FILE', 'TAURI_MACOS_SOURCE_REVISION_FILE'):
            self.assertIn(output, shared)
        self.assertIn(f"GPUI_LINUX_TARGET = '{TARGET}'", self.module)

    def test_function_refuses_a_non_x86_64_linux_engine(self):
        body = method(self.module, 'gpuiLinuxReleaseBinary')
        self.assertIn("rustc -vV | grep -Fx 'host: ${GPUI_LINUX_TARGET}'", body)
        self.assertIn('GPUI_LINUX_HOST_MISMATCH', body)
        self.assertLess(body.index('GPUI_LINUX_HOST_MISMATCH'), body.index("'cargo', 'build'"))

    def test_make_target_exists_and_is_gated(self):
        self.assertIn('GPUI_PLATFORMS := macos linux', self.makefile)
        gated = re.search(r'^override GATED_TARGETS :=(.*)$', self.makefile, re.M).group(1).split()
        self.assertIn('gpui-linux-binary', gated)
        self.assertEqual(self.makefile.count('gpui-$*-release-binary'), 1)

    def test_make_target_resolves_for_linux(self):
        result = subprocess.run(['make', '-pn', 'gpui-linux-binary'], cwd=ROOT, capture_output=True, text=True)
        self.assertIn('gpui-linux-binary:', result.stdout)

    def test_workflow_publishes_the_artefact_on_a_self_hosted_runner(self):
        job = self.workflow['jobs']['linux']
        self.assertEqual(job['runs-on'], RUNNER)
        steps = {step.get('name'): step for step in job['steps']}
        build = steps['Build the GPUI binary']
        store = steps['Store GPUI binary in tailnet registry']
        self.assertIn(TARGET, build['if'])
        self.assertIn('make gpui-linux-binary', build['run'])
        self.assertNotIn('dagger --mod ci call --progress plain gpui-linux', build['run'])
        self.assertIn(f'--tag {TAG}', store['run'])
        self.assertIn('--directory dist/gpui-linux', store['run'])
        names = [step.get('name') for step in job['steps']]
        self.assertLess(names.index('Store GPUI binary in tailnet registry'), names.index('Leave tailnet'))
        self.assertEqual(self.workflow['jobs']['linux']['strategy']['matrix']['include'][0]['target'], TARGET)

    def test_flake_exposes_the_package_and_app_on_linux(self):
        self.assertRegex(self.flake, r'gitvane-gpui = import \./nix/gitvane-gpui\.nix')
        self.assertRegex(self.flake, r'apps = pkgs\.lib\.optionalAttrs pkgs\.stdenv\.isLinux rec \{\s+gitvane-gpui = flake-utils\.lib\.mkApp')

    def test_package_sets_runpath_and_does_not_export_ld_library_path(self):
        self.assertIn('patchelf --add-rpath', self.package)
        self.assertIn('addDriverRunpath', self.package)
        self.assertNotIn('LD_LIBRARY_PATH', self.package)
        self.assertNotIn('pkgs.cmake', self.package)
        self.assertNotIn('pkgs.clang', self.package)

    def test_package_ships_mesa_defaults_only_when_the_caller_sets_none(self):
        for variable in ('VK_DRIVER_FILES', '__EGL_VENDOR_LIBRARY_FILENAMES', 'LIBGL_DRIVERS_PATH'):
            self.assertIn(f'{variable}="\'\'${{{variable}:-', self.package)
        self.assertIn('[ ! -d ${driverRoot} ]', self.package)


if __name__ == '__main__':
    unittest.main()
