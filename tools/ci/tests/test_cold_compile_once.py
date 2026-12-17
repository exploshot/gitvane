import re
import unittest
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[3] / 'ci/src/index.ts'
PATHS = Path(__file__).resolve().parents[3] / 'ci/src/sharded_cargo_paths.json'


def verify_body(source):
    match = re.search(r'^  async verify\(', source, re.MULTILINE)
    return source[match.start():source.index('\n  @func()', match.end())]


def workspace_lane(verify):
    start = verify.index('const workspaceRust')
    return verify[start:verify.index('const runRust', start)]


class ColdCompileOnce(unittest.TestCase):
    def test_workspace_lane_compiles_nothing_it_installs_from_the_snapshot(self):
        lane = workspace_lane(verify_body(SOURCE.read_text()))
        execs = re.findall(r"\.withExec\(\[\.\.\.CARGO_SNAPSHOT, '(\w+)'", lane)
        self.assertGreaterEqual(len(re.findall(r'\.withExec\(', lane)), 5)
        self.assertEqual([verb for verb in execs if verb != 'test'], [])
        self.assertEqual(len(execs), 1)
        installs = re.findall(r"\['install', '-D', `\$\{(\w+)\}/workspace/debug/", lane)
        self.assertGreaterEqual(len(installs), 2)
        self.assertEqual(set(installs), {'SHARDED_TEST_COPY_ROOT'})
        self.assertNotIn('CARGO_TARGET_PATH}/debug/', lane)

    def test_snapshot_root_matches_the_shard_paths_config(self):
        self.assertIn('/opt/ngg-test-binaries', PATHS.read_text())

    def test_full_mode_clippy_runs_one_pass(self):
        verify = verify_body(SOURCE.read_text())
        lane = re.search(r'const clippyLane = [^\n]*', verify).group(0)
        passes = re.findall(r'withExec\(CLIPPY_\w+\)', lane)
        self.assertEqual(passes, ['withExec(CLIPPY_ALL_TARGETS)'])
        fast = re.search(r'if \(!tests\) rust = [^\n]*', verify).group(0)
        self.assertEqual(len(re.findall(r'withExec\(CLIPPY_\w+\)', fast)), 2)

    def test_full_mode_compile_steps_are_bounded_by_populated_lanes(self):
        verify = verify_body(SOURCE.read_text())
        lanes = re.findall(r"\{ name: '(\w+)', run:", verify[verify.index('const volumeLanes'):])
        self.assertGreaterEqual(len(lanes), 4)
        builds = re.findall(r"CARGO_SNAPSHOT, 'build'", verify)
        self.assertEqual(builds, [])


if __name__ == '__main__':
    unittest.main()
