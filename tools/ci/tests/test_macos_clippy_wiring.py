from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[3]
MAKEFILE = ROOT / 'Makefile'
CI_SOURCE = ROOT / 'ci/src/index.ts'
LANE_NAMES = ROOT / 'ci/src/verify-lane-names.ts'


class MacosClippyWiringTests(unittest.TestCase):
    def recipe(self, makefile, target):
        match = re.search(rf'^{re.escape(target)}:\n((?:\t[^\n]*\n)+)', makefile, re.MULTILINE)
        self.assertIsNotNone(match, target)
        return match.group(1)

    def test_both_gate_recipes_pass_a_complete_host_sdk_as_one_optional_argument(self):
        makefile = MAKEFILE.read_text()
        recipes = [self.recipe(makefile, target) for target in ('verify-fast', 'verify')]
        self.assertEqual(len(recipes), 2)
        for recipe in recipes:
            with self.subTest(recipe=recipe.splitlines()[0]):
                self.assertIn('set --;', recipe)
                self.assertIn('sdk="$${MACOS_SDK:-}"', recipe)
                self.assertIn('if [ -z "$$sdk" ] && [ "$(GATE_HOST_OS)" = Darwin ]; then', recipe)
                self.assertIn('xcrun --sdk macosx --show-sdk-path', recipe)
                self.assertIn('if [ -n "$$sdk" ]; then', recipe)
                self.assertIn('"$$sdk/usr/include/stdio.h"', recipe)
                self.assertIn('"$$sdk/usr/lib/libSystem.tbd"', recipe)
                self.assertRegex(recipe, r'set -- (?:"\$\$@" )?"--macos-sdk=\$\$sdk"')
                self.assertIn('$(GATE_DAGGER_RUN) verify', recipe)
                self.assertIn('"$$@"', recipe.split('$(GATE_DAGGER_RUN) verify', 1)[1])
                self.assertLess(recipe.index('if [ -n "$$sdk" ]; then'), recipe.index('$(GATE_DAGGER_RUN) verify'))

    def test_explicit_sdk_is_validated_on_every_host(self):
        makefile = MAKEFILE.read_text()
        for target in ('verify-fast', 'verify'):
            recipe = self.recipe(makefile, target)
            with self.subTest(target=target):
                self.assertLess(recipe.index('sdk="$${MACOS_SDK:-}"'), recipe.index('$(GATE_HOST_OS)'))
                self.assertLess(recipe.index('if [ -n "$$sdk" ]; then'), recipe.index('test -f "$$sdk/usr/include/stdio.h"'))
                self.assertIn('MACOS_SDK does not point to a complete macOS SDK directory', recipe)
                self.assertLess(recipe.index('exit 1; };', recipe.index('test -f "$$sdk/usr/include/stdio.h"')), recipe.index('$(GATE_DAGGER_RUN) verify'))
                self.assertLess(recipe.index('test -f "$$sdk/usr/lib/libSystem.tbd"'), recipe.index('"--macos-sdk=$$sdk"'))

    def test_missing_sdk_is_reported_as_skipped_without_a_pass(self):
        source = CI_SOURCE.read_text()
        lanes = LANE_NAMES.read_text()
        self.assertIn("const skippedMacosClippy = macosSdk === undefined ? '\\n\\n[macosClippy] SKIPPED\\nno macOS SDK' : ''", source)
        self.assertIn('return `${sizingReport}\\n${output}${skippedMacosClippy}`', source)
        self.assertIn('${error.message}${skippedMacosClippy}`', source)
        self.assertIn('new Error(`${sizingReport}${skippedMacosClippy}`, { cause: error })', source)
        self.assertIn('macosSdk === undefined\n      ? baseLaneNames\n      : [...baseLaneNames, MACOS_CLIPPY_LANE]', source)
        self.assertIn("export const MACOS_CLIPPY_LANE = 'macosClippy'", lanes)
        self.assertNotIn("'macosClippy'", lanes.split('] as const', 1)[0])

    def test_optional_sdk_adds_a_sized_clippy_lane_to_both_gate_modes(self):
        source = CI_SOURCE.read_text()
        lanes = LANE_NAMES.read_text()
        signature = re.search(r'async verify\(([^\n]+)\): Promise<string>', source)
        self.assertIsNotNone(signature)
        self.assertIn('macosSdk?: Directory', signature.group(1))
        self.assertIn('const laneNames: ReadonlyArray<(typeof VERIFY_LANE_NAMES)[number] | typeof MACOS_CLIPPY_LANE>', source)
        self.assertIn('macosSdk === undefined\n      ? baseLaneNames\n      : [...baseLaneNames, MACOS_CLIPPY_LANE]', source)
        self.assertIn('this.macosClippy(source, macosSdk, runId, sizing.cargoJobs)', source)
        self.assertIn('name === MACOS_CLIPPY_LANE ? macosClippyRunner : laneRunners[name]', source)
        self.assertIn('name !== RUST_LANE && CARGO_LANE_NAMES.has(name) ? runCargo(runner) : runner()', source)
        self.assertIn("'macosClippy'", lanes)
        self.assertIn('laneNames, CARGO_LANE_NAMES', source)

    def test_macos_lane_mounts_the_sdk_and_cross_compiles_the_workspace(self):
        source = CI_SOURCE.read_text()
        lane = source.split('private async macosClippy(', 1)[1].split('\n  @func()', 1)[0]
        self.assertIn(".withMountedDirectory('/opt/macos-sdk', macosSdk)", lane)
        self.assertIn(".withEnvVariable('SDKROOT', '/opt/macos-sdk')", lane)
        self.assertIn('test -f "$SDKROOT/usr/include/stdio.h"', lane)
        self.assertIn('test -f "$SDKROOT/usr/lib/libSystem.tbd"', lane)
        self.assertIn("CLI_ZIGBUILD_VERSION, 'cargo-zigbuild'", lane)
        self.assertIn("'--component', 'clippy'", lane)
        self.assertIn("'--target', '${CLI_MACOS_TARGET}'", lane)
        self.assertIn("CLI_MACOS_ZIG_TARGET", lane)
        self.assertIn("CLI_MACOS_ZIG_CC", lane)
        self.assertIn("CC_${CLI_MACOS_TARGET.replaceAll('-', '_')}", lane)
        self.assertIn("CARGO_TARGET_${CLI_MACOS_TARGET.replaceAll('-', '_').toUpperCase()}_LINKER", lane)
        self.assertIn("[...CARGO_SNAPSHOT, 'clippy', '--locked', '--workspace', '--all-targets', '--target', CLI_MACOS_TARGET, '--', '-D', 'warnings']", lane)
        self.assertIn('include: RUST_SOURCE', lane)
        self.assertIn('withLaneRunId(', lane)
        module = (ROOT / 'crates/agents/src/microvm/mod.rs').read_text()
        self.assertIn('#[cfg(target_os = "macos")]\nmod macos;', module)
        workspace = (ROOT / 'Cargo.toml').read_text()
        self.assertIn('"crates/agents"', workspace)


if __name__ == '__main__':
    unittest.main()
