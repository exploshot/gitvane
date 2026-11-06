from pathlib import Path
from unittest.mock import patch
import ast
import hashlib
import importlib.util
import glob
import re
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
EXPECTED_MODULES = {
    'crates/agent-mcp': ('agent-mcp', 4),
    'crates/git-engine': ('git-engine', 164),
    'crates/store': ('store', 127),
    'src-tauri': ('ngg', 92),
    'crates/providers': ('providers', 58),
    'crates/shared-types': ('shared-types', 64),
    'crates/workspace-runtime': ('workspace-runtime', 103),
    'crates/cli': ('cli', 91),
}
EXPECTED_MIGRATION_DIRECTORIES = 128
LATEST_MIGRATION_VERSION = 129
RESERVED_MIGRATION_VERSIONS = {90}
MIN_CONSOLIDATED_CRATES = 8
MIN_MODULE_FILES = 500
MIN_ACCOUNT_POOL_TESTS = 15
MIN_PATH_MODULES = 500
MIN_GITLAB_SCOPE_TESTS = 4
ACCOUNT_POOL_TEST_COUNT = 24
AGENTS_INTEGRATION_MODULE_FILES = 19
EXPECTED_AGENT_ROOT_FILES = 19
EXPECTED_GIT_ENGINE_REQUIRED_TESTS = 8
POPULATION_SPEC = importlib.util.spec_from_file_location(
    'lane_population', ROOT / 'tools/ci/lane_population.py')
population = importlib.util.module_from_spec(POPULATION_SPEC)
POPULATION_SPEC.loader.exec_module(population)
REPIN_SPEC = importlib.util.spec_from_file_location('repin', ROOT / 'tools/ci/repin.py')
repin = importlib.util.module_from_spec(REPIN_SPEC)
REPIN_SPEC.loader.exec_module(repin)


class ConsolidatedIntegrationTargets(unittest.TestCase):
    def test_store_migration_directory_count_and_reserved_versions(self):
        directories = sorted(
            path for path in (ROOT / 'crates/store/migrations').iterdir()
            if path.is_dir() and path.name[:14].isdigit()
        )
        self.assertGreater(len(directories), 0)
        self.assertEqual(len(directories), EXPECTED_MIGRATION_DIRECTORIES)
        versions = [int(path.name[:14]) for path in directories]
        self.assertEqual(len(set(versions)), len(directories))
        self.assertEqual(max(versions), LATEST_MIGRATION_VERSION)
        self.assertEqual(
            set(range(1, LATEST_MIGRATION_VERSION + 1)) - set(versions),
            RESERVED_MIGRATION_VERSIONS,
        )

    def test_gitlab_token_scope_map_tests_are_in_the_pinned_core_target(self):
        tests = ROOT / 'crates/gitvane-core/tests'
        module_names = repin.source_tests(tests / 'gitlab_token_scope_map.rs')
        self.assertGreaterEqual(len(module_names), MIN_GITLAB_SCOPE_TESTS)
        pinned_names = repin.source_tests(tests / 'issue_tracker_origin.rs')
        self.assertGreaterEqual(len(pinned_names), len(module_names))
        included = {
            name for name in pinned_names if name.startswith('gitlab_token_scope_map::')
        }
        expected = {f'gitlab_token_scope_map::{name}' for name in module_names}
        self.assertEqual(included, expected)
        self.assertEqual(len(pinned_names), population.CONSOLIDATED_TESTS['gitvane-core'][1])

    def test_stack_recovery_uses_the_pinned_cli_target(self):
        manifest = (ROOT / 'crates/cli/Cargo.toml').read_text()
        self.assertEqual(manifest.count('[[test]]'), 1)
        self.assertIn('path = "tests/cli/main.rs"', manifest)
        names = repin.source_tests(ROOT / 'crates/cli/tests/cli/main.rs')
        recovery = [name for name in names if name.startswith('stack_recovery::')]
        self.assertGreaterEqual(len(recovery), 6)
        self.assertEqual(len(names), population.CONSOLIDATED_TESTS['gitvane-cli'][1])

    def test_new_rust_test_file_updates_ci_module_pin_without_manual_count_edit(self):
        self.assertIn(repin.CI_TARGETS_PATH, repin.updated_files(population))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tests = root / 'crates/sample/tests'
            tests.mkdir(parents=True)
            (tests / 'first.rs').write_text('#[test]\nfn first() {}\n')
            account_pool = root / 'crates/agents/tests/account_pool.rs'
            account_pool.parent.mkdir(parents=True)
            account_pool.write_text('#[test]\nfn account() {}\n')
            source = (
                "EXPECTED_MODULES = {'crates/sample': ('sample', 1)}\n"
                "ACCOUNT_POOL_TEST_COUNT = 1\n"
                "EXPECTED_AGENT_ROOT_FILES = 1\n"
            )
            with patch.object(repin, 'ROOT', root):
                self.assertEqual(repin.ci_target_pins(source), source)
                (tests / 'second.rs').write_text('#[test]\nfn second() {}\n')
                updated = repin.ci_target_pins(source)
                account_pool.write_text('#[test]\nfn account() {}\n#[test]\nfn another() {}\n')
                updated_account_pool = repin.ci_target_pins(source)
                standalone = account_pool.parent / 'standalone.rs'
                standalone.write_text('#[test]\nfn standalone() {}\n')
                updated_agent_roots = repin.ci_target_pins(updated_account_pool)
                self.assertEqual(len(list(account_pool.parent.glob('*.rs'))), 2)
                self.assertEqual(
                    repin.assignment_value(updated_agent_roots, 'EXPECTED_AGENT_ROOT_FILES'), 2)
                self.assertEqual(repin.ci_target_pins(updated_agent_roots), updated_agent_roots)
                standalone.unlink()
                self.assertEqual(repin.ci_target_pins(updated_agent_roots), updated_account_pool)
                account_pool.unlink()
                with self.assertRaisesRegex(ValueError, 'agents: empty module population'):
                    repin.ci_target_pins(updated_account_pool)
            self.assertIn("'crates/sample': ('sample', 2)", updated)
            self.assertNotEqual(source, updated)
            self.assertIn('ACCOUNT_POOL_TEST_COUNT = 2', updated_account_pool)

    def test_ci_mount_contains_every_consolidated_target_input(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        declaration = re.findall(r'^const CI_TEST_SOURCE = (\[[^\]]+\])$', source, re.MULTILINE)
        self.assertEqual(len(declaration), 1)
        includes = ast.literal_eval(declaration[0])
        self.assertIn('tools/benchmarks/indexed_history_scale.js', includes)
        self.assertIn('Cargo.toml', includes)
        self.assertIn('Cargo.lock', includes)
        self.assertIn('tools/tauri-wdio/**', includes)
        self.assertIn('crates/daemon-binding/tests/worker_binding.rs', includes)
        self.assertIn('crates/**/src/**', includes)
        self.assertGreaterEqual(len(EXPECTED_MODULES), MIN_CONSOLIDATED_CRATES)
        for crate, (directory, _) in EXPECTED_MODULES.items():
            with self.subTest(crate=crate):
                self.assertIn(f'{crate}/Cargo.toml', includes)
                self.assertIn(f'{crate}/tests/*.rs', includes)
                self.assertIn(f'{crate}/tests/{directory}/main.rs', includes)

    def test_every_rust_test_path_module_is_mounted(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        declaration = re.findall(r'^const CI_TEST_SOURCE = (\[[^\]]+\])$', source, re.MULTILINE)
        self.assertEqual(len(declaration), 1)
        includes = ast.literal_eval(declaration[0])
        mounted = {
            Path(path).resolve()
            for pattern in includes
            for path in glob.glob(str(ROOT / pattern), recursive=True)
            if Path(path).is_file()
        }
        sources = [path for path in mounted if path.suffix == '.rs' and 'tests' in path.parts]
        targets = set()
        for source_path in sources:
            items = repin.tokens(source_path.read_text())
            for index in range(len(items) - 8):
                if items[index:index + 4] != ['#', '[', 'path', '=']:
                    continue
                if items[index + 5] != ']' or items[index + 6] != 'mod' or items[index + 8] != ';':
                    continue
                target = (source_path.parent / ast.literal_eval(items[index + 4])).resolve()
                targets.add(target)
        self.assertGreaterEqual(len(targets), MIN_PATH_MODULES)
        self.assertEqual({target for target in targets if target not in mounted}, set())

    def test_every_former_crate_root_is_in_the_single_target(self):
        self.assertGreaterEqual(len(EXPECTED_MODULES), MIN_CONSOLIDATED_CRATES)
        self.assertGreaterEqual(sum(count for _, count in EXPECTED_MODULES.values()), MIN_MODULE_FILES)
        for crate, (directory, expected) in EXPECTED_MODULES.items():
            with self.subTest(crate=crate):
                tests = ROOT / crate / 'tests'
                sources = {path.stem for path in tests.glob('*.rs')}
                self.assertGreater(len(sources), 0)
                self.assertEqual(len(sources), expected)
                manifest = (ROOT / crate / 'Cargo.toml').read_text()
                self.assertRegex(manifest, r'(?m)^autotests = false$')
                self.assertIn(f'path = "tests/{directory}/main.rs"', manifest)
                self.assertEqual(len(re.findall(r'(?m)^\[\[test\]\]$', manifest)), 1)
                visited = set()
                names = repin.source_tests(tests / directory / 'main.rs', visited=visited)
                self.assertGreater(len(names), 0)
                modules = [path.stem for path, _ in visited if path.parent == tests.resolve()]
                self.assertEqual(len(modules), expected)
                self.assertEqual(len(set(modules)), len(modules))
                self.assertEqual(set(modules), sources)

    def test_account_pool_acceptance_is_in_the_agents_lane(self):
        manifest = tomllib.loads((ROOT / 'crates/agents/Cargo.toml').read_text())
        self.assertTrue(manifest['package'].get('autotests', True))
        self.assertIn(
            {'name': 'agents_integration', 'path': 'tests/agents/main.rs'}, manifest['test'])
        main = (ROOT / 'crates/agents/tests/agents/main.rs').read_text()
        modules = re.findall(r'(?m)^mod ([a-z_][a-z_0-9]*);$', main)
        self.assertGreater(len(modules), 0)
        self.assertEqual(len(modules), AGENTS_INTEGRATION_MODULE_FILES)
        self.assertIn('#[path = "live_linux.rs"]\nmod live_linux;', main)
        root_files = list((ROOT / 'crates/agents/tests').glob('*.rs'))
        self.assertGreater(len(root_files), 0)
        self.assertEqual(len(root_files), EXPECTED_AGENT_ROOT_FILES)
        source = (ROOT / 'crates/agents/tests/account_pool.rs').read_text()
        names = re.findall(r'(?m)^#\[test\]\nfn (\w+)\(', source)
        self.assertGreaterEqual(len(names), MIN_ACCOUNT_POOL_TESTS)
        self.assertEqual(len(names), ACCOUNT_POOL_TEST_COUNT)
        self.assertIn('#[path = "../account_pool.rs"]\nmod account_pool;', main)
        self.assertEqual(len(set(names)), len(names))

    def test_self_spawning_workers_use_their_discovered_names(self):
        cases = {
            'crates/git-engine/tests/rebase_application.rs': 'restart_continuation_worker',
            'crates/git-engine/tests/clone_process.rs': 'clone_process_repository_helper',
            'crates/store/tests/cache_roles.rs':
                'cache_roles_are_process_scoped_and_cleanup_retains_live_owner',
            'crates/workspace-runtime/tests/repository_watch.rs':
                'failed_delivery_retires_subscription_and_owner_can_subscribe_again',
            'src-tauri/tests/local_clone.rs': 'local_clone_repository_helper',
        }
        self.assertEqual(len(cases), 5)
        for source, worker in cases.items():
            with self.subTest(source=source):
                text = (ROOT / source).read_text()
                module = Path(source).stem
                self.assertIn(f'"{module}::{worker}"', text)
                self.assertNotIn(f'"{worker}"', text)

    def test_ssh_environment_tests_reexec_in_isolated_processes(self):
        text = (ROOT / 'crates/git-engine/tests/ssh_transport.rs').read_text()
        tests = re.findall(r'(?m)^#\[test\]\nfn (\w+)\(\) \{', text)
        wrapped = re.findall(
            r'(?m)^#\[test\]\nfn (\w+)\(\) \{\n'
            r'    if isolated_ssh_test\(\s*"ssh_transport::\1"\s*,?\s*\)\s*\{', text)
        self.assertGreaterEqual(len(tests), 50)
        self.assertEqual(tests, wrapped)
        self.assertIn('.env(ISOLATED_SSH_TEST, "1")', text)

    def test_runtime_population_rejects_a_discovered_test_lost_to_filtering(self):
        output = 'suite::one: test\n1 test, 0 benchmarks\n'
        with patch.object(population, 'cargo', return_value=output) as cargo:
            with self.assertRaisesRegex(ValueError, 'expected 2 discovered tests'):
                population.assert_discovered('sample', 'sample_integration', 2, skip='hidden')
        cargo.assert_called_once_with(
            ['--locked', '-p', 'sample', '--test', 'sample_integration',
             '--', '--list', '--skip', 'hidden'], None)

    @patch.object(population.sys, 'platform', 'linux')
    def test_runtime_population_rejects_a_missing_required_name_at_the_expected_count(self):
        names = population.REQUIRED_TEST_NAMES['git-engine']
        self.assertEqual(len(names), EXPECTED_GIT_ENGINE_REQUIRED_TESTS)
        self.assertIn(
            'worktrees::prune_replays_registration_only_removal_with_inaccessible_checkout',
            names,
        )
        output = 'unrelated::test: test\n1 test, 0 benchmarks\n'
        with patch.object(population, 'cargo', return_value=output):
            with patch.dict(population.CONSOLIDATED_TESTS, {'git-engine': ('integration', 1)}):
                with self.assertRaisesRegex(ValueError, 'required tests absent'):
                    population.assert_discovered('git-engine', 'integration', 1)

    def test_runtime_population_rejects_replaced_names_without_a_count_change(self):
        output = 'sample::replacement: test\n1 test, 0 benchmarks\n'
        with patch.object(population, 'cargo', return_value=output):
            with patch.dict(population.CONSOLIDATED_TESTS, {'sample': ('integration', 1)}):
                with patch.dict(population.EXPECTED_NAME_DIGESTS, {'sample': '0' * 64}):
                    with self.assertRaises(ValueError) as caught:
                        population.assert_discovered('sample', 'integration', 1)
        actual = hashlib.sha256(b'replacement').hexdigest()
        self.assertIn(f'expected digest {"0" * 64}', str(caught.exception))
        self.assertIn(f'actual digest {actual}', str(caught.exception))
        self.assertIn('discovered count 1', str(caught.exception))

    def test_macos_preview_inventory_uses_macos_count_and_digest(self):
        source = ROOT / 'src-tauri/tests/ngg/main.rs'
        names = repin.target_tests(source, 'aarch64-apple-darwin')
        self.assertGreater(len(names), 0)
        output = '\n'.join(f'{name}: test' for name in names)
        output += f'\n{len(names)} tests, 0 benchmarks\n'
        target, linux_count = population.CONSOLIDATED_TESTS['ngg']
        self.assertEqual(target, 'ngg_integration')
        with patch.object(population.sys, 'platform', 'darwin'):
            with patch.object(population, 'cargo', return_value=output):
                population.assert_discovered('ngg', target, linux_count)

    def test_runtime_population_is_wired_into_workspace_gate(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        self.assertEqual(source.count(".withExec([...LANE_POPULATION, 'consolidated'])"), 2)
