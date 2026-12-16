import re
import tomllib
import unittest
from pathlib import Path

INPUTS = (
    'Makefile',
    'ci/src/index.ts',
    'crates/gitvane-gpui/Cargo.toml',
    'tools/ci/gpui_macos_sign.sh',
    'tools/ci/gpui_macos_validate.py',
    'vendor/gpui-pre-platform/Cargo.toml',
)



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
        self.assertEqual(manifest['features'][FEATURE], [FORWARDED])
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
        self.assertIn("'cargo', 'zigbuild', '--locked', `--${GPUI_PROFILE}`, '-p', GPUI_PACKAGE, '--target', target, '--features', features", body)
        self.assertEqual(re.search(r"GPUI_FEATURES = \[([^\]]*)\]", self.module).group(1), f"'{FEATURE}'")
        for field in ('sourceRevision', 'target', 'features', 'toolchain'):
            self.assertIn(field, body)
        self.assertIn('sha256sum', method(self.module, 'gpuiReleaseOutput'))
        self.assertIn('this.fetchCargoRegistry(source)', method(self.module, 'gpuiMacosReleaseBinary'))

    def test_package_ships_three_daemon_targets(self):
        targets = re.search(r"MACOS_PACKAGE_DAEMON_TARGETS = \[([^\]]*)\]", self.module).group(1).split(', ')
        self.assertEqual(targets, ['DAEMON_MACOS_TARGET', 'MUSL_TARGET_X86_64', 'MUSL_TARGET_AARCH64'])
        body = method(self.module, 'gpuiMacosReleaseBinaryBody')
        self.assertIn('this.daemonMacosBuildBody(source, macosSdk)', body)
        self.assertIn('this.daemonBuildBody(source, daemonTarget)', body)
        self.assertIn('Promise.all(MACOS_PACKAGE_DAEMON_TARGETS.map', body)
        validator = (ROOT / 'tools/ci/gpui_macos_validate.py').read_text()
        self.assertIn('--verify-macos', (ROOT / 'tools/ci/gpui_macos_sign.sh').read_text())
        self.assertIn('verify_exported_macos(', validator)
        self.assertNotIn('DAEMON_TARGETS', validator)
        signer = (ROOT / 'tools/ci/gpui_macos_sign.sh').read_text()
        self.assertNotIn('--exclude', signer)

    def test_deep_sign_precedes_manifest_refresh_and_final_seal(self):
        source = (ROOT / 'tools/ci/gpui_macos_sign.sh').read_text()
        steps = []
        for line in source.splitlines():
            line = line.strip()
            if line.startswith('rcodesign sign --shallow'):
                steps.append('shallow')
            elif line.startswith('rcodesign sign '):
                steps.append('deep')
            elif '--refresh-signed-macos' in line:
                steps.append('refresh')
            elif '--verify-macos' in line:
                steps.append('verify')
        self.assertEqual(steps, ['deep', 'refresh', 'verify', 'shallow'] * 2)

    def test_make_target_calls_function_and_exports_to_dist(self):
        recipe = self.makefile.split('\ngpui-macos-binary:\n', 1)[1].split('\n\n', 1)[0]
        self.assertIn('$(DAGGER_RUN) gpui-macos-release-binary --source=. --macos-sdk="$$sdk" --source-revision="$$revision"', recipe)
        gated = re.search(r'^override GATED_TARGETS :=(.*)$', self.makefile, re.M).group(1).split()
        self.assertIn('gpui-macos-binary', gated)


if __name__ == '__main__':
    unittest.main()
