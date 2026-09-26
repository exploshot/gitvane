from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'
PERMISSION_TESTS = (
    ROOT / 'crates/cli/tests/stash.rs',
    ROOT / 'crates/git-engine/tests/stashes.rs',
)
EXPECTED_NON_ROOT_ASSERTIONS = 3


class RustTestUserTests(unittest.TestCase):
    def test_rust_test_lanes_use_an_unprivileged_runner(self):
        source = CI_SOURCE.read_text()
        runner = re.search(
            r'private rustTestContainer\(container: Container\): Container \{(.*?)\n  \}',
            source,
            re.DOTALL,
        )
        self.assertIsNotNone(runner)
        self.assertIn("withExec(['useradd', '--system', '--create-home', RUST_TEST_USER])", runner.group(1))
        self.assertIn('withEnvVariable(`CARGO_TARGET_${target}_RUNNER`, RUST_TEST_RUNNER)', runner.group(1))
        self.assertIn('runuser -u ${RUST_TEST_USER} --', source)
        self.assertIn('X86_64_UNKNOWN_LINUX_GNU', source)
        self.assertIn('AARCH64_UNKNOWN_LINUX_GNU', source)

        test_lane = source.split('async test(@argument(', 1)[1].split('  @func()', 1)[0]
        verify_lane = source.split('async verify(@argument(', 1)[1].split('  @func()', 1)[0]
        self.assertIn('this.rustTestContainer(this.rustToolchainContainer(', test_lane)
        self.assertIn('this.rustTestContainer(rust)', verify_lane)

    def test_permission_tests_fail_as_root(self):
        contents = '\n'.join(path.read_text() for path in PERMISSION_TESTS)
        assertions = re.findall(
            r'assert_ne!\(unsafe \{ libc::geteuid\(\) \}, 0, "requires a non-root test runner"\);',
            contents,
        )
        self.assertEqual(len(assertions), EXPECTED_NON_ROOT_ASSERTIONS)
        self.assertNotRegex(contents, r'if unsafe \{ libc::geteuid\(\) \} == 0')


if __name__ == '__main__':
    unittest.main()
