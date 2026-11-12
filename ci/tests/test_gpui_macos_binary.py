import re
import tomllib
import unittest
from pathlib import Path

import yaml


ROOT = Path(__file__).resolve().parents[2]
FEATURE = 'runtime-shaders'
FORWARDED = 'gpui_platform/runtime_shaders'
TAG = '"$GITHUB_SHA-gpui-aarch64-apple-darwin"'
MACOS_TOOLCHAIN_CALLERS = ('tauriMacosExperimentalBuildBody', 'gpuiMacosReleaseBinaryBody')


def method(source, name):
    start = re.search(rf'^  (?:private )?(?:async )?{name}\(', source, re.M)
    assert start is not None, name
    end = re.search(r'^  (?:@func\(\)|private |async |\w+\()', source[start.end():], re.M)
    return source[start.start():start.end() + end.start()]


class GpuiMacosBinaryTests(unittest.TestCase):
    def setUp(self):
        self.module = (ROOT / 'ci/src/index.ts').read_text()
        self.makefile = (ROOT / 'Makefile').read_text()
        self.workflow = yaml.safe_load((ROOT / '.github/workflows/desktop-bundles.yml').read_text())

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
        recipe = self.makefile.split('\n$(GPUI_BINARY_TARGETS): gpui-%-binary:\n', 1)[1].split('\n\n', 1)[0]
        self.assertIn('$(DAGGER_RUN) gpui-$*-release-binary --source=. $(GPUI_CALL_ARGUMENTS) --source-revision="$$revision"', recipe)
        self.assertIn('gpui-macos-binary: GPUI_CALL_ARGUMENTS = --macos-sdk="$$sdk"', self.makefile)
        self.assertIn('GPUI_PLATFORMS := macos linux', self.makefile)
        gated = re.search(r'^override GATED_TARGETS :=(.*)$', self.makefile, re.M).group(1).split()
        self.assertIn('gpui-macos-binary', gated)

    def test_macos_job_builds_and_publishes_after_the_bundle(self):
        steps = self.workflow['jobs']['macos']['steps']
        names = [step.get('name') for step in steps]
        self.assertGreater(len(names), 0)
        build = names.index('Cross-build the GPUI binary')
        store = names.index('Store GPUI binary in tailnet registry')
        self.assertLess(names.index('Store bundle in tailnet registry'), build)
        self.assertLess(build, store)
        self.assertLess(store, names.index('Leave tailnet'))
        self.assertIn('gpui-macos-release-binary --source=. --macos-sdk=dist/macos-sdk', steps[build]['run'])
        self.assertIn(f'--tag {TAG}', steps[store]['run'])
        self.assertEqual(len(self.workflow['jobs']), 3)


if __name__ == '__main__':
    unittest.main()
