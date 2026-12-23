import ast
import fnmatch
import os
from pathlib import Path
import re
import unittest

from tools.ci import declared_inputs


ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'
LOCAL_ONLY = ('.claude/', '.codex/', 'CLAUDE.md', 'AGENTS.override.md', '.envrc.local', 'tools/shims/', 'tools/youtrack/')
NAMED_NOT_READ = ('.cargo/**', 'crates/providers/graphql/octokit/**')


class SourceFilters(unittest.TestCase):
    def read_array(self, text, pattern):
        matches = re.findall(pattern, text)
        self.assertEqual(len(matches), 1)
        values = ast.literal_eval(matches[0])
        self.assertIsInstance(values, list)
        self.assertGreater(len(values), 0)
        return values

    def test_every_derived_input_is_mounted_in_the_ci_test_container(self):
        for constant, pattern in (('CI_TEST_SOURCE', 'ci/tests/test_*.py'), ('RUST_SOURCE', 'tools/ci/tests/test_*.py')):
            mounted = self.read_array(CI_SOURCE.read_text(), rf'const {constant} = (\[[^\]]*\])')
            modules = sorted(ROOT.glob(pattern))
            self.assertGreater(len(modules), 0)
            for module in modules:
                for path in declared_inputs.inputs(ROOT, module, ()) - set(NAMED_NOT_READ):
                    files = [path] if not path.endswith('/**') else [
                        file.relative_to(ROOT).as_posix() for file in (ROOT / path[:-3]).rglob('*') if file.is_file()]
                    with self.subTest(module=module.name, path=path):
                        self.assertTrue(any(fnmatch.fnmatchcase(file, glob) for file in files for glob in mounted))

    def test_no_test_module_derives_an_empty_input_set(self):
        modules = [*ROOT.glob('ci/tests/test_*.py'), *ROOT.glob('tools/ci/tests/test_*.py')]
        self.assertGreater(len(modules), 0)
        self.assertEqual([m.name for m in modules if not declared_inputs.referenced(ROOT, m)], [])


class MountedSourceFilters(unittest.TestCase):
    def setUp(self):
        if 'NGG_SOURCE_FILTER_PROBE' not in os.environ:
            self.fail('NGG_SOURCE_FILTER_PROBE is required for mount assertions')
        self.root = Path(os.environ['NGG_SOURCE_FILTER_PROBE'])
        self.original = self.files('original')
        self.assertGreater(len(self.original), 0)
        self.local = {path for path in self.original if path.startswith(LOCAL_ONLY)}
        self.assertGreater(len(self.local), 0)

    def files(self, name):
        directory = self.root / name
        self.assertTrue(directory.is_dir(), name)
        return {path.relative_to(directory).as_posix() for path in directory.rglob('*') if path.is_file()}

    def test_actual_dagger_source_excludes_only_local_tooling(self):
        expected = self.original - self.local
        self.assertGreater(len(expected), 0)
        self.assertEqual(self.files('source'), expected)


if __name__ == '__main__':
    unittest.main()
