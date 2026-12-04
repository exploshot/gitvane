import ast
import fnmatch
import json
import os
from pathlib import Path
import re
import unittest

import ts_source

ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'
CLAUDE_WORKTREES = '.claude/worktrees'
HOOKS_DIRECTORY = ROOT / '.claude/hooks'
HOOK_MODULE_IMPORT = re.compile(r'^\s*from (\w+) import', re.M)
REQUIRED_HOOKS = {'.claude/hooks/guard-yt.py', '.claude/hooks/shell_commands.py',
                  '.claude/hooks/session-start.sh'}
PUBLIC_SOURCE_FUNCTIONS = 68


class SourceFilters(unittest.TestCase):
    def public_function_arguments(self, text):
        arguments = []
        marker = 0
        while True:
            marker = text.find('@func()', marker)
            if marker < 0:
                break
            opening = text.find('(', marker + len('@func()'))
            self.assertGreaterEqual(opening, 0)
            depth = 1
            closing = opening + 1
            while depth > 0:
                self.assertLess(closing, len(text))
                if text[closing] == '(':
                    depth += 1
                elif text[closing] == ')':
                    depth -= 1
                closing += 1
            arguments.append(text[opening + 1:closing - 1])
            marker = closing
        self.assertGreater(len(arguments), 0)
        return arguments

    def public_source_arguments(self, text):
        return [
            arguments for arguments in self.public_function_arguments(text)
            if re.search(r'\bsource\s*:\s*Directory\b', arguments)
        ]

    def read_array(self, text, pattern):
        matches = re.findall(pattern, text)
        self.assertEqual(len(matches), 1)
        values = ast.literal_eval(matches[0])
        self.assertIsInstance(values, list)
        self.assertGreater(len(values), 0)
        return values

    def ci_array(self, name):
        return self.read_array(CI_SOURCE.read_text(), rf'const {name} = (\[[^\]]*\])')

    def test_rust_source_excludes_repository_push_policy_hook(self):
        includes = self.ci_array('RUST_SOURCE')
        self.assertNotIn('.claude/hooks/git/pre-push', includes)
        self.assertIn('tools/e2e/**', includes)
        self.assertIn('nix/guest-inbox.h', includes)
        self.assertIn('nix/guest-mcp-channel.h', includes)
        self.assertIn('nix/guest-profile-control.h', includes)
        self.assertIn('nix/guest-mcp-relay.c', includes)

    def test_guest_dependencies_are_in_every_build_source_filter(self):
        sources = sorted((ROOT / 'nix').glob('*.c'))
        self.assertGreater(len(sources), 0)
        dependencies = {source.relative_to(ROOT).as_posix() for source in sources}
        for source in sources:
            local_headers = re.findall(
                r'(?m)^[ \t]*#[ \t]*include[ \t]+"([^"]+)"', source.read_text())
            for header in local_headers:
                dependency = source.parent / header
                self.assertTrue(dependency.is_file(), dependency)
                dependencies.add(dependency.relative_to(ROOT).as_posix())

        image = (ROOT / 'nix/agent-guest-image.nix').read_text()
        forced_headers = {
            f'nix/{header}'
            for line in image.splitlines()
            if re.search(r'\$\{\./[^}]+\.c\}', line)
            for header in re.findall(r'-include\s+\$\{\./([^}]+\.h)\}', line)
        }
        self.assertGreater(len(forced_headers), 0)
        dependencies.update(forced_headers)
        python_sources = sorted((ROOT / 'nix').glob('guest-*.py'))
        self.assertGreater(len(python_sources), 0)
        dependencies.update(source.relative_to(ROOT).as_posix() for source in python_sources)
        self.assertGreater(len(dependencies), 0)

        filters = {
            'RUST_SOURCE': self.ci_array('RUST_SOURCE'),
            'CI_TEST_SOURCE': self.ci_array('CI_TEST_SOURCE'),
            'GUEST_SOURCE': self.read_array(
                (ROOT / 'ci/src/guest_image.ts').read_text(),
                r'const GUEST_SOURCE = (\[[^\]]*\])'),
            'SIDECAR_SOURCE': self.read_array(
                (ROOT / 'ci/src/sidecar_bundle.ts').read_text(),
                r'const SIDECAR_SOURCE = (\[[^\]]*\])'),
        }
        self.assertGreater(len(filters), 0)
        for name, includes in filters.items():
            with self.subTest(filter=name):
                missing = {
                    dependency for dependency in dependencies
                    if not any(fnmatch.fnmatchcase(dependency, pattern) for pattern in includes)
                }
                self.assertEqual(missing, set())

    def test_claude_worktree_directory_and_descendants_are_excluded(self):
        ignores = self.ci_array('SOURCE_IGNORE')
        self.assertIn(CLAUDE_WORKTREES, ignores)
        self.assertIn(CLAUDE_WORKTREES + '/**', ignores)
        self.assertNotIn('.claude/**', ignores)

    def test_finder_metadata_is_excluded_at_root_and_nested_paths(self):
        ignores = self.ci_array('SOURCE_IGNORE')
        self.assertIn('.DS_Store', ignores)
        self.assertIn('**/.DS_Store', ignores)

    def test_every_public_source_argument_uses_the_global_exclusions(self):
        text = CI_SOURCE.read_text()
        public_source = self.public_source_arguments(text)
        decorated = [
            arguments for arguments in public_source
            if '@argument({ ignore: SOURCE_IGNORE }) source: Directory' in arguments
        ]
        self.assertEqual(len(public_source), PUBLIC_SOURCE_FUNCTIONS)
        self.assertEqual(len(public_source), len(decorated))
        for argument in public_source:
            self.assertIn('@argument({ ignore: SOURCE_IGNORE }) source: Directory', argument)

    def test_undecorated_public_source_argument_fails_the_global_exclusions_check(self):
        text = CI_SOURCE.read_text()
        missing_ignore = text.replace(
            '@argument({ ignore: SOURCE_IGNORE }) source: Directory', 'source: Directory', 1)
        public_source = self.public_source_arguments(missing_ignore)
        decorated = [
            arguments for arguments in public_source
            if '@argument({ ignore: SOURCE_IGNORE }) source: Directory' in arguments
        ]
        self.assertEqual(len(public_source), PUBLIC_SOURCE_FUNCTIONS)
        self.assertEqual(len(decorated), PUBLIC_SOURCE_FUNCTIONS - 1)

    def test_eslint_mount_preserves_all_config_exclusions(self):
        ignores = self.read_array((ROOT / 'eslint.config.js').read_text(), r'ignores:\s*(\[[^\]]*\])')
        mounted = self.ci_array('ESLINT_SOURCE_IGNORE')
        self.assertIn('.claude/**', ignores)
        self.assertIn('.claude/**', mounted)
        self.assertEqual(set(ignores) - set(mounted), set())
        self.assertEqual(set(mounted) - set(ignores), {'tools/tauri-mcp/**'})

    def test_only_required_youtrack_hooks_are_included(self):
        includes = self.ci_array('YOUTRACK_SOURCE')
        self.assertIn('tools/youtrack/**', includes)
        self.assertEqual({path for path in includes if path.startswith('.claude/')}, REQUIRED_HOOKS)

    def test_youtrack_mount_carries_every_module_the_guard_hook_imports(self):
        includes = self.ci_array('YOUTRACK_SOURCE')
        imported = HOOK_MODULE_IMPORT.findall((HOOKS_DIRECTORY / 'guard-yt.py').read_text())
        siblings = {name for name in imported if (HOOKS_DIRECTORY / f'{name}.py').is_file()}
        self.assertGreater(len(siblings), 0)
        for name in sorted(siblings):
            with self.subTest(module=name):
                self.assertIn(f'.claude/hooks/{name}.py', includes)

    def test_ci_regressions_are_in_the_full_gate_and_scoped_command(self):
        source = CI_SOURCE.read_text()
        body = ts_source.function_body(source, ts_source.VERIFY_SIGNATURE)
        runners = ts_source.lane_runners(body)
        self.assertGreater(len(runners), 0)
        self.assertEqual(runners.get('ciTests'), 'this.ciTests(source, runId)')
        self.assertEqual(runners.get('repositoryLeaseTests'), 'this.verifyRepositoryLeaseTests(source, runId, sizing.cargoJobs, repositoryLeaseRust)')
        self.assertIn("'lease-test-support'", (ROOT / 'tools/ci/sharded_cargo_tests.py').read_text())
        self.assertIn("LANE_POPULATION, LANE_POPULATION_HEADERS", source)
        includes = self.ci_array('CI_TEST_SOURCE')
        self.assertIn('ci/tests/**', includes)
        self.assertIn('src/stores/**', includes)
        self.assertIn('ci/src/index.ts', includes)
        self.assertIn('eslint.config.js', includes)
        self.assertIn('Makefile', includes)
        self.assertIn('ci-tests --source=.', (ROOT / 'Makefile').read_text())
        self.assertIn('repository-lease-tests --source=.', (ROOT / 'Makefile').read_text())
        self.assertIn("test.id().startswith('test_source_filters.MountedSourceFilters.')", source)

    def test_architecture_docs_suite_is_mounted_and_discovered(self):
        source = CI_SOURCE.read_text()
        includes = self.ci_array('CI_TEST_SOURCE')
        required = {
            'CLAUDE.md',
            'README.md',
            '.github/workflows/desktop-bundles.yml',
            'docs/architecture-plan.md',
            'docs/install-testers.md',
            'docs/tests/**',
            'src-tauri/**',
            'packaging/linux/apparmor/**',
            'src-tauri/src/lib.rs',
            'crates/store/src/schema.rs',
            'crates/agents/src/lib.rs',
            'crates/cli/src/commands/mod.rs',
            'src/**',
            'Cargo.toml',
        }
        self.assertGreater(len(required), 0)
        self.assertTrue(required <= set(includes), required - set(includes))
        lane = re.search(r'  async ciTests\([^\n]*\n(.*?)\n  \}', source, re.DOTALL)
        self.assertIsNotNone(lane)
        self.assertIn("const DOC_TESTS = 'docs/tests'", source)
        self.assertIn("discoveryProbe(DOC_TESTS, 'architecture docs')", lane.group(1))
        self.assertIn("'python3', '-m', 'unittest', 'discover', '-s', DOC_TESTS", lane.group(1))

    def test_missing_or_empty_ignore_lists_fail_the_regression(self):
        samples = ['', 'const SOURCE_IGNORE = []']
        self.assertGreater(len(samples), 0)
        for text in samples:
            with self.subTest(text=text), self.assertRaises(AssertionError):
                self.read_array(text, r'const SOURCE_IGNORE = (\[[^\]]*\])')


class FrontendSourceCoverage(unittest.TestCase):
    def test_agent_run_failure_spec_sources_are_mounted(self):
        includes = SourceFilters().ci_array('FRONTEND_TEST_SOURCE')
        spec = (ROOT / 'src/tests/agentRunFailureText.spec.ts').read_text()
        self.assertIn("../../crates/shared-errors/src/agent_run.rs?raw", spec)
        self.assertIn('crates/shared-errors/src/agent_run.rs', includes)
        self.assertTrue((ROOT / 'crates/shared-errors/src/agent_run.rs').is_file())
        self.assertIn("../../crates/shared-errors/src/agent_tooling.rs?raw", spec)
        self.assertIn('crates/shared-errors/src/agent_tooling.rs', includes)
        self.assertTrue((ROOT / 'crates/shared-errors/src/agent_tooling.rs').is_file())

    def imported_directories(self):
        tsconfig = json.loads((ROOT / 'tsconfig.json').read_text())
        directories = {entry.split('/', 1)[0] for entry in tsconfig['include'] if '/' in entry}
        vite_text = (ROOT / 'vite.config.ts').read_text()
        directories.update(re.findall(r"new URL\('\./([^/']+)", vite_text))
        for block in re.findall(r'include:\s*\[([^\]]*)\]', vite_text):
            for item in re.findall(r"'([^']+)'", block):
                if '/' in item:
                    directories.add(item.split('/', 1)[0])
        return directories

    def test_frontend_import_directories_are_covered_by_the_dagger_globs(self):
        directories = self.imported_directories()
        self.assertGreater(len(directories), 0)
        frontend = SourceFilters().ci_array('FRONTEND_SOURCE') + SourceFilters().ci_array('FRONTEND_TEST_SOURCE')
        for directory in sorted(directories):
            covered = any(entry == directory or entry.startswith(directory + '/') for entry in frontend)
            self.assertTrue(covered, directory)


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

    def test_actual_dagger_eslint_mount_excludes_nested_sources(self):
        mounted = self.files('eslint')
        self.assertIn('src/control.ts', self.original)
        self.assertEqual(mounted, {'src/control.ts'})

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
