import re
import subprocess
import unittest
from pathlib import Path

INPUTS = (
    'Makefile',
    'ci/src/index.ts',
    'flake.nix',
    'nix/gitvane-gpui.nix',
)



ROOT = Path(__file__).resolve().parents[3]
TARGET = 'x86_64-unknown-linux-gnu'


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

    def test_dagger_function_is_public_and_returns_the_three_outputs(self):
        self.assertRegex(self.module, r'@func\(\)\s+async gpuiLinuxReleaseBinary\(')
        shared = method(self.module, 'gpuiReleaseOutput')
        self.assertIn('this.gpuiReleaseOutput(', method(self.module, 'gpuiLinuxReleaseBinary'))
        for output in ('GPUI_PACKAGE', 'GPUI_CHECKSUM_FILE', 'GPUI_METADATA_FILE', 'MACOS_SOURCE_REVISION_FILE'):
            self.assertIn(output, shared)
        self.assertIn(f"GPUI_LINUX_TARGET = '{TARGET}'", self.module)

    def test_function_refuses_a_non_x86_64_linux_engine(self):
        body = method(self.module, 'gpuiLinuxReleaseBinary')
        self.assertIn("rustc -vV | grep -Fx 'host: ${GPUI_LINUX_TARGET}'", body)
        self.assertIn('GPUI_LINUX_HOST_MISMATCH', body)
        self.assertLess(body.index('GPUI_LINUX_HOST_MISMATCH'), body.index("'cargo', 'build'"))

    def test_make_target_exists_and_is_gated(self):
        gated = re.search(r'^override GATED_TARGETS :=(.*)$', self.makefile, re.M).group(1).split()
        self.assertIn('gpui-linux-binary', gated)
        self.assertEqual(self.makefile.count('$(DAGGER_RUN) gpui-linux-release-binary'), 1)

    def test_make_target_resolves_for_linux(self):
        result = subprocess.run(['make', '-pn', 'gpui-linux-binary'], cwd=ROOT, capture_output=True, text=True)
        self.assertIn('gpui-linux-binary:', result.stdout)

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
