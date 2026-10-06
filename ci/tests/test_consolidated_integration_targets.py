from pathlib import Path
from unittest.mock import patch
import ast
import hashlib
import importlib.util
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
EXPECTED_MODULES = {
    'crates/agent-mcp': ('agent-mcp', 3),
    'crates/git-engine': ('git-engine', 147),
    'crates/store': ('store', 95),
    'src-tauri': ('ngg', 76),
    'crates/providers': ('providers', 47),
    'crates/shared-types': ('shared-types', 54),
    'crates/workspace-runtime': ('workspace-runtime', 47),
    'crates/cli': ('cli', 37),
}
MODULE = re.compile(r'^#\[path = "\.\./([a-z_][a-z_0-9]*)\.rs"\]\nmod \1;$', re.MULTILINE)
POPULATION_SPEC = importlib.util.spec_from_file_location(
    'lane_population', ROOT / 'tools/ci/lane_population.py')
population = importlib.util.module_from_spec(POPULATION_SPEC)
POPULATION_SPEC.loader.exec_module(population)


class ConsolidatedIntegrationTargets(unittest.TestCase):
    def test_ci_mount_contains_every_consolidated_target_input(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        declaration = re.findall(r'^const CI_TEST_SOURCE = (\[[^\]]+\])$', source, re.MULTILINE)
        self.assertEqual(len(declaration), 1)
        includes = ast.literal_eval(declaration[0])
        self.assertIn('tools/benchmarks/indexed_history_scale.js', includes)
        self.assertIn('Cargo.toml', includes)
        self.assertIn('Cargo.lock', includes)
        self.assertIn('tools/tauri-wdio/README.md', includes)
        self.assertIn('crates/daemon-binding/tests/worker_binding.rs', includes)
        self.assertEqual(len(EXPECTED_MODULES), 8)
        self.assertEqual(population.CONSOLIDATED_TESTS['agent-mcp'][1], 76)
        self.assertEqual(population.CONSOLIDATED_TESTS['git-engine'][1], 1977)
        self.assertEqual(population.CONSOLIDATED_TESTS['workspace-runtime'][1], 504)
        self.assertEqual(population.FEATURE_TESTS[3], 522)
        for crate, (directory, _) in EXPECTED_MODULES.items():
            with self.subTest(crate=crate):
                self.assertIn(f'{crate}/Cargo.toml', includes)
                self.assertIn(f'{crate}/tests/*.rs', includes)
                self.assertIn(f'{crate}/tests/{directory}/main.rs', includes)

    def test_every_former_crate_root_is_in_the_single_target(self):
        self.assertEqual(len(EXPECTED_MODULES), 8)
        for crate, (directory, expected) in EXPECTED_MODULES.items():
            with self.subTest(crate=crate):
                tests = ROOT / crate / 'tests'
                sources = {path.stem for path in tests.glob('*.rs')}
                self.assertEqual(len(sources), expected)
                manifest = (ROOT / crate / 'Cargo.toml').read_text()
                self.assertRegex(manifest, r'(?m)^autotests = false$')
                self.assertIn(f'path = "tests/{directory}/main.rs"', manifest)
                self.assertEqual(len(re.findall(r'(?m)^\[\[test\]\]$', manifest)), 1)
                main = (tests / directory / 'main.rs').read_text()
                modules = set(MODULE.findall(main))
                self.assertEqual(len(modules), expected)
                self.assertEqual(modules, sources)

    def test_account_pool_acceptance_is_in_the_agents_lane(self):
        main = (ROOT / 'crates/agents/tests/agents/main.rs').read_text()
        source = (ROOT / 'crates/agents/tests/account_pool.rs').read_text()
        names = re.findall(r'(?m)^#\[test\]\nfn (\w+)\(', source)
        self.assertEqual(len(names), 17)
        self.assertIn('#[path = "../account_pool.rs"]\nmod account_pool;', main)
        self.assertEqual(population.CONSOLIDATED_TESTS['agents'][1], 170)
        self.assertEqual(population.CONSOLIDATED_TESTS['store'][1], 759)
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

    def test_runtime_population_rejects_a_missing_required_name_at_the_expected_count(self):
        names = population.REQUIRED_TEST_NAMES['git-engine']
        self.assertEqual(len(names), 3)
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

    def test_runtime_population_is_wired_into_workspace_gate(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        self.assertEqual(source.count(".withExec([...LANE_POPULATION, 'consolidated'])"), 2)
