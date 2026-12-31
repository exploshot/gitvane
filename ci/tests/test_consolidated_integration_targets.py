from pathlib import Path
from unittest.mock import patch
import hashlib
import importlib.util
import re
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
EXPECTED_MODULES = {
    'crates/agent-mcp': ('agent-mcp', 6),
    'crates/git-engine': ('git-engine', 184),
    'crates/store': ('store', 125),
    'crates/providers': ('providers', 66),
    'crates/shared-types': ('shared-types', 65),
    'crates/workspace-runtime': ('workspace-runtime', 147),
    'crates/cli': ('cli', 112),
    'crates/gitvane-gpui': ('gitvane-gpui', 147),
    'crates/gitvane-core': ('gitvane-core', 103),
    'crates/providers/remote': ('providers-remote', 23),
}
STANDALONE_TARGETS = {
    'crates/store': {'tests/owned_remote_data.rs'},
    'crates/gitvane-core': {
        'tests/accounts_issues_success.rs',
        'tests/agent_run_host_key.rs',
        'tests/clone_account_credentials.rs',
        'tests/issue_tracker_origin.rs',
        'tests/lfs_checkout.rs',
    },
    'crates/providers/remote': {
        'tests/daemon_artifact.rs',
        'tests/live_remote.rs',
        'tests/ssh_bootstrap.rs',
        'tests/ssh_connect.rs',
        'tests/ssh_destination.rs',
        'tests/ssh_directory.rs',
        'tests/ssh_launcher.rs',
        'tests/ssh_tunnel.rs',
    },
}
MIN_CONSOLIDATED_CRATES = 7
MIN_MODULE_FILES = 500
MIN_ACCOUNT_POOL_TESTS = 15
ACCOUNT_POOL_TEST_COUNT = 22
AGENTS_INTEGRATION_MODULE_FILES = 21
EXPECTED_AGENT_ROOT_FILES = 17
EXPECTED_GIT_ENGINE_REQUIRED_TESTS = 6
POPULATION_SPEC = importlib.util.spec_from_file_location(
    'lane_population', ROOT / 'tools/ci/lane_population.py')
population = importlib.util.module_from_spec(POPULATION_SPEC)
POPULATION_SPEC.loader.exec_module(population)
REPIN_SPEC = importlib.util.spec_from_file_location('repin', ROOT / 'tools/ci/repin.py')
repin = importlib.util.module_from_spec(REPIN_SPEC)
REPIN_SPEC.loader.exec_module(repin)


class ConsolidatedIntegrationTargets(unittest.TestCase):
    def test_new_rust_test_file_updates_ci_module_pin_without_manual_count_edit(self):
        self.assertIn(repin.CI_TARGETS_PATH, repin.updated_files(population))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tests = root / 'crates/sample/tests'
            tests.mkdir(parents=True)
            (tests / 'first.rs').write_text('#[test]\nfn first() {}\n')
            agents = root / 'crates/agents/tests'
            account_pool = agents / 'agents/account_pool.rs'
            account_pool.parent.mkdir(parents=True)
            account_pool.write_text('#[test]\nfn account() {}\n')
            (agents / 'worker.rs').write_text('#[test]\nfn worker() {}\n')
            source = (
                "EXPECTED_MODULES = {'crates/sample': ('sample', 1)}\n"
                "ACCOUNT_POOL_TEST_COUNT = 1\n"
                "EXPECTED_AGENT_ROOT_FILES = 1\n"
            )
            with patch.object(repin, 'ROOT', root):
                self.assertEqual(repin.ci_target_pins(source), source)
                (tests / 'second.rs').write_text('#[test]\nfn second() {}\n')
                (agents / 'standalone.rs').write_text('#[test]\nfn standalone() {}\n')
                account_pool.write_text('#[test]\nfn account() {}\n#[test]\nfn another() {}\n')
                updated = repin.ci_target_pins(source)
                for path in agents.glob('*.rs'):
                    path.unlink()
                with self.assertRaisesRegex(ValueError, 'agents: empty module population'):
                    repin.ci_target_pins(source)
            self.assertIn("'crates/sample': ('sample', 2)", updated)
            self.assertIn('EXPECTED_AGENT_ROOT_FILES = 2', updated)
            self.assertIn('ACCOUNT_POOL_TEST_COUNT = 2', updated)

    def test_every_former_crate_root_is_in_the_single_target(self):
        self.assertGreaterEqual(len(EXPECTED_MODULES), MIN_CONSOLIDATED_CRATES)
        self.assertGreaterEqual(sum(count for _, count in EXPECTED_MODULES.values()), MIN_MODULE_FILES)
        for crate, (directory, expected) in EXPECTED_MODULES.items():
            with self.subTest(crate=crate):
                tests = ROOT / crate / 'tests'
                manifest = (ROOT / crate / 'Cargo.toml').read_text()
                gated = {Path(target['path']).stem for target in tomllib.loads(manifest).get('test', []) if 'required-features' in target}
                sources = {path.stem for path in tests.glob('*.rs')}
                self.assertGreater(len(sources), 0)
                self.assertEqual(len(sources), expected)
                self.assertRegex(manifest, r'(?m)^autotests = false$')
                self.assertIn(f'path = "tests/{directory}/main.rs"', manifest)
                standalone = STANDALONE_TARGETS.get(crate, set())
                declared = tomllib.loads(manifest).get('test', [])
                ungated = [target for target in declared if 'required-features' not in target]
                self.assertEqual(len(ungated), 1 + len(standalone))
                self.assertEqual(
                    {target['path'] for target in ungated if target['path'] != f'tests/{directory}/main.rs'},
                    standalone)
                visited = set()
                names = repin.source_tests(tests / directory / 'main.rs', visited=visited)
                self.assertGreater(len(names), 0)
                modules = [path.stem for path, _ in visited if path.parent == tests.resolve()]
                standalone_roots = {Path(path).stem for path in standalone if Path(path).parent == Path('tests')}
                self.assertEqual(len(modules) + len(gated) + len(standalone_roots), expected)
                self.assertEqual(len(set(modules)), len(modules))
                self.assertEqual(set(modules) | gated | standalone_roots, sources)

    def test_account_pool_acceptance_is_in_the_agents_lane(self):
        manifest = tomllib.loads((ROOT / 'crates/agents/Cargo.toml').read_text())
        self.assertTrue(manifest['package'].get('autotests', True))
        self.assertIn(
            {'name': 'agents_integration', 'path': 'tests/agents/main.rs'}, manifest['test'])
        main = (ROOT / 'crates/agents/tests/agents/main.rs').read_text()
        modules = re.findall(r'(?m)^mod ([a-z_][a-z_0-9]*);$', main)
        self.assertGreater(len(modules), 0)
        self.assertEqual(len(modules), AGENTS_INTEGRATION_MODULE_FILES)
        root_files = list((ROOT / 'crates/agents/tests').glob('*.rs'))
        self.assertGreater(len(root_files), 0)
        self.assertEqual(len(root_files), EXPECTED_AGENT_ROOT_FILES)
        source = (ROOT / 'crates/agents/tests/agents/account_pool.rs').read_text()
        names = re.findall(r'(?m)^#\[test\]\nfn (\w+)\(', source)
        self.assertGreaterEqual(len(names), MIN_ACCOUNT_POOL_TESTS)
        self.assertEqual(len(names), ACCOUNT_POOL_TEST_COUNT)
        self.assertIn('mod account_pool;', main)
        self.assertEqual(len(set(names)), len(names))

    def test_runtime_population_rejects_a_discovered_test_lost_to_filtering(self):
        output = 'suite::one: test\n1 test, 0 benchmarks\n'
        with self.assertRaisesRegex(ValueError, 'expected 2 discovered tests'):
            population.assert_discovered('sample', 'sample_integration', 2, output, skip='hidden')

    @patch.object(population.sys, 'platform', 'linux')
    def test_runtime_population_rejects_a_missing_required_name_at_the_expected_count(self):
        names = population.REQUIRED_TEST_NAMES['git-engine']
        self.assertEqual(len(names), EXPECTED_GIT_ENGINE_REQUIRED_TESTS)
        self.assertIn('transport_tls::per_remote_ca_locations_preserve_verification', names)
        output = 'unrelated::test: test\n1 test, 0 benchmarks\n'
        with patch.dict(population.CONSOLIDATED_TESTS, {'git-engine': ('integration', 1)}):
            with self.assertRaisesRegex(ValueError, 'required tests absent'):
                population.assert_discovered('git-engine', 'integration', 1, output)

    def test_runtime_population_rejects_replaced_names_without_a_count_change(self):
        output = 'sample::replacement: test\n1 test, 0 benchmarks\n'
        with patch.dict(population.CONSOLIDATED_TESTS, {'sample': ('integration', 1)}):
            with patch.dict(population.EXPECTED_NAME_DIGESTS, {'sample': '0' * 64}):
                with self.assertRaises(ValueError) as caught:
                    population.assert_discovered('sample', 'integration', 1, output)
        actual = hashlib.sha256(b'replacement').hexdigest()
        self.assertIn(f'expected digest {"0" * 64}', str(caught.exception))
        self.assertIn(f'actual digest {actual}', str(caught.exception))
        self.assertIn('discovered count 1', str(caught.exception))
