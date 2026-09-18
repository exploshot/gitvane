import re
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'
SHIM_TOKEN = 'tools/shims'
PATH_VARIABLE_NAME = 'PATH'
ENV_VARIABLE_CALL_FLOOR = 10
HOOK_SOURCE_DECLARATION = re.compile(r"const HOOK_SOURCE = \[.*?\]")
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
        declaration = HOOK_SOURCE_DECLARATION.search(self.text)
        self.assertIsNotNone(declaration)
        occurrences = [m.start() for m in re.finditer(re.escape(SHIM_TOKEN), self.text)]
        self.assertGreaterEqual(len(occurrences), 1)
        for index in occurrences:
            self.assertTrue(declaration.start() <= index < declaration.end())


if __name__ == '__main__':
    unittest.main()
