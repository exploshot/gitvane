import re
import tomllib
import unittest
from pathlib import Path



ROOT = Path(__file__).resolve().parents[2]
FEATURE = 'runtime-shaders'
FORWARDED = 'gpui_platform/runtime_shaders'
MACOS_TOOLCHAIN_CALLERS = ('gpuiMacosReleaseBinaryBody',)


def method(source, name):
    start = re.search(rf'^  (?:private )?(?:async )?{name}\(', source, re.M)
    assert start is not None, name
    end = re.search(r'^  (?:@func\(\)|private |async |\w+\()', source[start.end():], re.M)
    return source[start.start():start.end() + end.start()]


class GpuiMacosBinaryTests(unittest.TestCase):
    def setUp(self):
        self.module = (ROOT / 'ci/src/index.ts').read_text()
        self.makefile = (ROOT / 'Makefile').read_text()

    def test_crate_feature_forwards_runtime_shaders(self):
        manifest = tomllib.loads((ROOT / 'crates/gitvane-gpui/Cargo.toml').read_text())
        self.assertEqual(manifest['features'], {FEATURE: [FORWARDED]})
        platform = tomllib.loads((ROOT / 'vendor/gpui-pre-platform/Cargo.toml').read_text())
        self.assertIn('gpui_macos/runtime_shaders', platform['features']['runtime_shaders'])

    def test_cross_toolchain_is_shared_not_copied(self):
        self.assertIn("'cargo-zigbuild'", method(self.module, 'macosCrossToolchain'))
        for caller in MACOS_TOOLCHAIN_CALLERS:
            self.assertNotIn("'cargo-zigbuild'", method(self.module, caller), caller)
            self.assertIn('this.macosCrossToolchain(source, macosSdk, cargoJobs, target)', method(self.module, caller), caller)
        self.assertEqual(len(MACOS_TOOLCHAIN_CALLERS), self.module.count('this.macosCrossToolchain('))

    def test_function_builds_release_binary_with_runtime_shaders(self):
        body = method(self.module, 'gpuiMacosReleaseBinaryBody')
        self.assertIn("'cargo', 'zigbuild', '--locked', '--release', '-p', GPUI_PACKAGE, '--target', target, '--features', features", body)
        self.assertEqual(re.search(r"GPUI_FEATURES = \[([^\]]*)\]", self.module).group(1), f"'{FEATURE}'")
        for field in ('sourceRevision', 'target', 'features', 'toolchain'):
            self.assertIn(field, body)
        self.assertIn('sha256sum', method(self.module, 'gpuiReleaseOutput'))
        self.assertIn('this.fetchCargoRegistry(source)', method(self.module, 'gpuiMacosReleaseBinary'))

    def test_make_target_calls_function_and_exports_to_dist(self):
        recipe = self.makefile.split('\ngpui-macos-binary:\n', 1)[1].split('\n\n', 1)[0]
        self.assertIn('$(DAGGER_RUN) gpui-macos-release-binary --source=. --macos-sdk="$$sdk" --source-revision="$$revision"', recipe)
        gated = re.search(r'^override GATED_TARGETS :=(.*)$', self.makefile, re.M).group(1).split()
        self.assertIn('gpui-macos-binary', gated)


if __name__ == '__main__':
    unittest.main()
