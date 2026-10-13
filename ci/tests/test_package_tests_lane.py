from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'


class PackageTestsLane(unittest.TestCase):
    def test_builds_structural_helper_before_selected_package_tests(self):
        source = CI_SOURCE.read_text()
        bodies = re.findall(
            r'private async packageTestsBody\(.*?\n  \}',
            source,
            re.DOTALL,
        )
        self.assertEqual(len(bodies), 1)
        body = bodies[0]
        helper_build = (
            ".withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', "
            "'git-engine', '--bin', TAURI_STRUCTURAL_HELPER])"
        )
        helper_present = (
            ".withExec(['test', '-x', "
            "`target/debug/${TAURI_STRUCTURAL_HELPER}`])"
        )
        package_test = (
            ".withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', "
            "packageName, '--test', testTarget, ...filterArgs])"
        )
        self.assertIn(helper_build, body)
        self.assertIn(package_test, body)
        self.assertIn(helper_present, body)
        self.assertLess(body.index(helper_build), body.index(helper_present))
        self.assertLess(body.index(helper_present), body.index(package_test))


if __name__ == '__main__':
    unittest.main()
