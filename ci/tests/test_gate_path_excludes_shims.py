import re
from pathlib import Path
import unittest

INPUTS = (
    'ci/src/index.ts',
    'tools/shims/**',
)

ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'
SHIM_TOKEN = 'tools/shims'
PATH_VARIABLE_NAME = 'PATH'
ENV_VARIABLE_CALL_FLOOR = 10
SHIM_SOURCE_DECLARATIONS = re.compile(
    r"const (?:HOOK_SOURCE = \[.*?\]|SHIM_TESTS = '[^']*')")
ENV_VARIABLE_CALL = re.compile(r"withEnvVariable\(\s*'([^']*)'")


class GateContainerPathExcludesShimsTests(unittest.TestCase):
    def setUp(self):
        self.text = CI_SOURCE.read_text()

    def test_the_env_variable_sweep_finds_a_non_trivial_population(self):
        names = ENV_VARIABLE_CALL.findall(self.text)
        self.assertGreater(len(names), ENV_VARIABLE_CALL_FLOOR)

    def test_no_container_sets_a_path_environment_variable(self):
        names = ENV_VARIABLE_CALL.findall(self.text)
        self.assertNotIn(PATH_VARIABLE_NAME, names)

    def test_the_shim_directory_is_named_only_inside_the_hook_source_mount(self):
        declarations = list(SHIM_SOURCE_DECLARATIONS.finditer(self.text))
        self.assertEqual(len(declarations), 2)
        occurrences = [m.start() for m in re.finditer(re.escape(SHIM_TOKEN), self.text)]
        self.assertEqual(len(occurrences), len(declarations))
        for index in occurrences:
            self.assertTrue(any(match.start() <= index < match.end()
                                for match in declarations))


if __name__ == '__main__':
    unittest.main()
