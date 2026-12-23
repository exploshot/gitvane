import ast
import fnmatch
import os
from pathlib import Path
import re
import unittest

from tools.ci import declared_inputs


ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'
CLAUDE_WORKTREES = '.claude/worktrees'
REQUIRED_HOOKS = {'.claude/hooks/guard-yt.py', '.claude/hooks/shell_commands.py',
                  '.claude/hooks/session-start.sh'}
NAMED_NOT_READ = ('.codex/hooks/**', 'tools/shims/**', 'tools/shims/git', 'tools/youtrack/**', 'tools/youtrack/yt', '.cargo/**', 'crates/providers/graphql/octokit/**')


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
        self.nested = {path for path in self.original if path.startswith(CLAUDE_WORKTREES + '/')}
        self.assertGreater(len(self.nested), 0)
        self.assertIn(CLAUDE_WORKTREES + '/agent-probe/.git', self.nested)

    def files(self, name):
        directory = self.root / name
        self.assertTrue(directory.is_dir(), name)
        return {path.relative_to(directory).as_posix() for path in directory.rglob('*') if path.is_file()}

    def test_actual_dagger_source_excludes_only_nested_checkout(self):
        mounted = self.files('source')
        expected = self.original - self.nested
        self.assertGreater(len(expected), 0)
        self.assertEqual(mounted, expected)
        self.assertEqual(mounted & self.nested, set())

    def test_youtrack_mount_covers_hooks_without_unrelated_claude_files(self):
        claude_files = {path for path in self.original if path.startswith('.claude/')}
        self.assertTrue(REQUIRED_HOOKS <= claude_files)
        self.assertGreater(len(claude_files), len(REQUIRED_HOOKS))
        self.assertIn('.claude/briefs/control.md', claude_files)
        youtrack_files = {path for path in self.original if path.startswith('tools/youtrack/')}
        self.assertGreater(len(youtrack_files), 0)
        self.assertIn('tools/youtrack/yt', youtrack_files)
        mounted = self.files('youtrack')
        self.assertEqual(mounted & claude_files, REQUIRED_HOOKS)
        self.assertEqual(mounted, REQUIRED_HOOKS | youtrack_files)


if __name__ == '__main__':
    unittest.main()
