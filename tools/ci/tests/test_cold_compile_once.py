import re
import unittest
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[3] / 'ci/src/index.ts'


def verify_body(source):
    match = re.search(r'^  async verify\(', source, re.MULTILINE)
    return source[match.start():source.index('\n  @func()', match.end())]


def workspace_lane(verify):
    start = verify.index('const workspaceRust')
    return verify[start:verify.index('const runRust', start)]


def constant(source, name):
    return re.search(rf'^const {name} = [^\n]*', source, re.MULTILINE).group(0)


class ProductionFeatureSet(unittest.TestCase):
    def test_production_clippy_and_build_select_the_same_packages(self):
        source = SOURCE.read_text()
        clippy = re.search(r'const clippyProduction = [^\n]*', source).group(0)
        build = constant(source, 'PRODUCTION_BINARIES_BUILD')
        checks = re.search(r'^const PRODUCTION_CHECKS = (.*)$', source, re.MULTILINE).group(1)
        packages = re.findall(r'\w+_PACKAGE', checks)
        self.assertGreaterEqual(len(packages), 2)
        self.assertIn('...PRODUCTION_CHECKS.flat()', clippy)
        self.assertEqual(clippy.count('withExec('), 1)
        self.assertNotIn('--workspace', clippy)
        for package in packages:
            self.assertIn(f"'-p', {package}", build)
        self.assertEqual(len(re.findall(r"'-p'", build)), len(packages))
        for flag in ('--all-targets', '--tests', '--workspace', '--features', '--all-features'):
            self.assertNotIn(flag, build)

    def test_full_mode_lints_and_builds_the_production_feature_set(self):
        verify = verify_body(SOURCE.read_text())
        clippy = re.search(r'const clippyLinted = [^\n]*', verify).group(0)
        self.assertEqual(re.findall(r'withExec\(CLIPPY_\w+\)|clippyProduction\(', clippy),
                         ['clippyProduction(', 'withExec(CLIPPY_ALL_TARGETS)'])
        lane = workspace_lane(verify)
        self.assertEqual(lane.count('.withExec(PRODUCTION_BINARIES_BUILD)'), 1)
        installs = re.findall(r"\['install', '-D', `\$\{(\w+)\}/debug/", lane)
        self.assertGreaterEqual(len(installs), 2)
        self.assertEqual(set(installs), {'CARGO_TARGET_PATH'})
        self.assertNotIn('SHARDED_TEST_COPY_ROOT', lane)

    def test_build_is_ordered_before_the_installs_it_feeds(self):
        lane = workspace_lane(verify_body(SOURCE.read_text()))
        build = lane.index('PRODUCTION_BINARIES_BUILD)')
        installs = [match.start() for match in re.finditer(r"\['install', '-D'", lane)]
        self.assertGreaterEqual(len(installs), 2)
        self.assertTrue(all(build < position for position in installs))

    def test_release_pins_compile_runs_after_shards_off_the_volume_chain(self):
        verify = verify_body(SOURCE.read_text())
        volume = verify[verify.index('const volumeLanes'):verify.index('const volumeChain')]
        names = re.findall(r"\{ name: '(\w+)', run:", volume)
        self.assertGreaterEqual(len(names), 4)
        self.assertIn('guestPins', names)
        self.assertNotIn("'--release'", volume)
        release = verify[verify.index('const guestPinsRelease'):verify.index('const ciToolTests')]
        self.assertEqual(release.count("'--release'"), 1)
        phases = verify[verify.index('const output = await verifyLanes(['):]
        self.assertIn("...timedTasks(tests && laneNames.includes(RUST_LANE) ? [{ name: 'guestPinsRelease', run: guestPinsRelease }]", phases)
        self.assertIn('], { maxConcurrent: 1, reportAll, timeoutMs })', phases)
        self.assertNotIn('CARGO_SHARDED_TEST_VOLUME', release)


if __name__ == '__main__':
    unittest.main()
