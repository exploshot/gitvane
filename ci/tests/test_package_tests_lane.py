from pathlib import Path
import re
import unittest

INPUTS = (
    'ci/src/index.ts',
)


ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'


class PackageTestsLane(unittest.TestCase):
    def test_root_only_prepare_is_scoped_to_the_selected_package_target(self):
        source = CI_SOURCE.read_text()
        bodies = re.findall(r'private async packageTestsBody\(.*?\n  \}', source,
                            re.DOTALL)
        self.assertEqual(len(bodies), 1)
        body = bodies[0]
        self.assertIn("ROOT_ONLY_TESTS.filter(test => test.package === packageName && selects(test.target))", source)
        self.assertIn("rootOnlyTests(packageName, target => target === testTarget)", source)
        self.assertIn("SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'package', packageName, testTarget, JSON.stringify(invocation.rootTests)", body)
        self.assertNotIn("SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'workspace'", body)
        self.assertIn("SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST", body)

    def test_builds_structural_helper_before_selected_package_tests(self):
        source = CI_SOURCE.read_text()
        bodies = re.findall(
            r'private async packageTestsBody\(.*?\n  \}',
            source,
            re.DOTALL,
        )
        self.assertEqual(len(bodies), 1)
        body = bodies[0]
        helper = re.search(r'private withStructuralHelper\(container: Container\): Container \{.*?\n  \}', source, re.DOTALL)
        self.assertIsNotNone(helper)
        helper_build = ".withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', 'git-engine', '--bin', STRUCTURAL_HELPER])"
        helper_present = ".withExec(['test', '-x', `target/debug/${STRUCTURAL_HELPER}`])"
        self.assertLess(helper.group().index(helper_build), helper.group().index(helper_present))
        invocation = re.search(r'private packageTestInvocation\(.*?\n  \}', source, re.DOTALL)
        self.assertIsNotNone(invocation)
        self.assertIn("['python3', PACKAGE_TEST_RUNNER, packageName, testTarget, ...(rootSkips.length === 0 ? [] : ['--', ...rootSkips])]", invocation.group())
        self.assertIn("[...CARGO_SNAPSHOT, 'test', '--locked', '-p', packageName, '--test', testTarget, ...filterArgs]", invocation.group())
        self.assertLess(body.index('this.withStructuralHelper('), body.index('.withExec(invocation.command)'))


if __name__ == '__main__':
    unittest.main()
