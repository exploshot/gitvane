import ast
from pathlib import Path
import re
import unittest

INPUTS = (
    'ci/src/index.ts',
    'crates/cli/tests/stash.rs',
    'crates/git-engine/tests/ssh_transport.rs',
    'crates/git-engine/tests/stashes.rs',
    'crates/store/tests/sql_permissions.rs',
    'tools/ci/rust_test_runner.py',
    'tools/ci/sharded_cargo_tests.py',
)


ROOT = Path(__file__).resolve().parents[2]
CI_SOURCE = ROOT / 'ci/src/index.ts'
PERMISSION_TESTS = (
    ROOT / 'crates/cli/tests/stash.rs',
    ROOT / 'crates/git-engine/tests/stashes.rs',
)
ROOT_OWNERSHIP_TEST = ROOT / 'crates/store/tests/sql_permissions.rs'
EXPECTED_NON_ROOT_ASSERTIONS = 3
CI_PERMISSION_SOURCE = (
    'crates/cli/tests/stash.rs',
    'crates/git-engine/tests/stashes.rs',
    'crates/git-engine/tests/ssh_transport.rs',
    'crates/store/tests/sql_permissions.rs',
)


class RustTestUserTests(unittest.TestCase):
    def test_full_verify_runs_both_root_only_tests_from_one_inventory(self):
        source = CI_SOURCE.read_text()
        verify = source.split('async verify(@argument(', 1)[1].split('  @func()', 1)[0]
        names = re.findall(r"const ROOT_(?:SSH_)?OWNERSHIP_TEST = '([^']+)'", source)
        self.assertEqual(len(names), 2)
        inventory = re.search(r'const ROOT_ONLY_TESTS = \[(.*?)\n\]', source, re.DOTALL)
        self.assertIsNotNone(inventory)
        self.assertEqual(inventory.group(1).count('{ package:'), len(names))
        self.assertIn('ROOT_OWNERSHIP_TEST', inventory.group(1))
        self.assertIn('ROOT_SSH_OWNERSHIP_TEST', inventory.group(1))
        self.assertIn('JSON.stringify(ROOT_ONLY_TESTS)', verify)
        self.assertIn("SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST", verify)
        self.assertNotIn('...ROOT_SSH_OWNERSHIP_TEST_ARGS', verify)

    def test_standalone_workspace_lane_accounts_both_root_only_outcomes(self):
        source = CI_SOURCE.read_text()
        lane = source.split('private async testBody(', 1)[1].split('  @func()', 1)[0]
        self.assertIn("SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'workspace', JSON.stringify(ROOT_ONLY_TESTS)", lane)
        self.assertIn("SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST", lane)
        self.assertLess(lane.index("SHARDED_CARGO_TESTS, 'run-root'"), lane.index('this.rustTestContainer(prepared)'))
        self.assertIn('this.runPreparedTestShards(unprivileged, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, jobs, VERIFY_TIMEOUT_MS)', lane)

    def test_workspace_entrypoints_share_shard_runner_without_legacy_execution(self):
        source = CI_SOURCE.read_text()
        test_lane = source.split('private async testBody(', 1)[1].split('  @func()', 1)[0]
        verify_lane = source.split('private async verifyBody(', 1)[1].split('  @func()', 1)[0]
        self.assertIn('this.runPreparedTestShards(unprivileged, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, jobs, VERIFY_TIMEOUT_MS)', test_lane)
        self.assertIn('this.runPreparedTestShards(preparedShards, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, sizing.cargoJobs, timeoutMs)', verify_lane)
        self.assertEqual(source.count(".withExec([...LANE_POPULATION, 'consolidated', RUST_TEST_MANIFEST])"), 2)
        self.assertNotIn('UNPRIVILEGED_WORKSPACE_TEST_ARGS', source)
        workspace_invocations = re.findall(r"\.withExec\(\[\.\.\.CARGO_SNAPSHOT, 'test', [^\n]*'--workspace'[^\n]*", source)
        self.assertGreaterEqual(len(workspace_invocations), 2)
        guest_pins = "'--test', 'workspace_runtime_integration', '--', 'guest_layers::debug_override_embeds_and_fetches_dev_pins', '--exact', '--ignored'"
        self.assertTrue(all("'--doc'" in invocation or guest_pins in invocation for invocation in workspace_invocations))
        self.assertEqual(sum(guest_pins in invocation for invocation in workspace_invocations), 1)

    def test_serial_budget_phase_follows_shards_and_accounts_population(self):
        source = CI_SOURCE.read_text()
        body = source.split('private async runPreparedTestShards(', 1)[1].split('\n  }', 1)[0]
        self.assertLess(body.index('await verifyLanes('), body.index("'run-serial', manifest"))
        self.assertIn('inventory.selected - inventory.serialSelected', body)
        self.assertIn('Number(serialPopulation[0][2]) !== inventory.serialSelected', body)
        self.assertIn('Number(serialPopulation[0][3]) + Number(serialPopulation[0][4])', body)

    def test_ci_lane_mounts_permission_test_sources(self):
        source = CI_SOURCE.read_text()
        matches = re.findall(r'const CI_TEST_SOURCE = (\[[^\]]*\])', source)
        self.assertEqual(len(matches), 1)
        included = ast.literal_eval(matches[0])
        self.assertGreater(len(included), 0)
        for path in CI_PERMISSION_SOURCE:
            with self.subTest(path=path):
                self.assertIn(path, included)

    def test_rust_test_lanes_use_an_unprivileged_runner(self):
        source = CI_SOURCE.read_text()
        runner = re.search(
            r'private rustTestContainer\(container: Container\): Container \{(.*?)\n  \}',
            source,
            re.DOTALL,
        )
        self.assertIsNotNone(runner)
        self.assertIn("withExec(['useradd', '--system', '--create-home', RUST_TEST_USER])", runner.group(1))
        self.assertIn("withEnvVariable('RUST_TEST_USER', RUST_TEST_USER)", runner.group(1))
        self.assertIn('withEnvVariable(`CARGO_TARGET_${target}_RUNNER`, RUST_TEST_RUNNER)', runner.group(1))
        self.assertIn("const RUST_TEST_RUNNER = 'python3 /src/tools/ci/rust_test_runner.py'", source)
        runner_source = (ROOT / 'tools/ci/rust_test_runner.py').read_text()
        self.assertIn("['runuser', '-u', os.environ['RUST_TEST_USER'], '--', 'env'", runner_source)
        self.assertIn("home = os.environ['RUST_TEST_HOME']", runner_source)
        self.assertIn("'HOME': home", runner_source)
        self.assertIn("'XDG_CONFIG_HOME': f'{home}/.config'", runner_source)
        self.assertIn("'XDG_DATA_HOME': f'{home}/.local/share'", runner_source)
        self.assertNotIn('CARGO_TARGET_TMPDIR=', source)
        self.assertIn("withExec(['chown', '-R', RUST_TEST_USER, CARGO_TARGET_TMP_PATH])", runner.group(1))
        self.assertIn("withExec(['chown', RUST_TEST_USER, CARGO_TARGET_PATH])", runner.group(1))
        self.assertIn("'user.name', RUST_TEST_GIT_NAME", runner.group(1))
        self.assertIn("'user.email', RUST_TEST_GIT_EMAIL", runner.group(1))
        self.assertIn('X86_64_UNKNOWN_LINUX_GNU', source)
        self.assertIn('AARCH64_UNKNOWN_LINUX_GNU', source)

        test_lane = source.split('async test(@argument(', 1)[1].split('  @func()', 1)[0]
        package_lane = source.split('private async packageTestsBody(', 1)[1].split('  @func()', 1)[0]
        store_sql_lane = source.split('private async storeSqlTestsBody(', 1)[1].split('  @func()', 1)[0]
        verify_lane = source.split('async verify(@argument(', 1)[1].split('  @func()', 1)[0]
        self.assertIn('this.rustTestContainer(prepared)', test_lane)
        self.assertNotIn('...ROOT_OWNERSHIP_TEST_ARGS', test_lane)
        self.assertIn("SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST", test_lane)
        self.assertIn('this.runPreparedTestShards(unprivileged, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, jobs, VERIFY_TIMEOUT_MS)', test_lane)
        self.assertLess(test_lane.index("SHARDED_CARGO_TESTS, 'run-root'"), test_lane.index('this.runPreparedTestShards(unprivileged'))
        self.assertIn('this.rustTestContainer(rust)', verify_lane)
        self.assertNotIn('...ROOT_OWNERSHIP_TEST_ARGS', verify_lane)
        self.assertNotIn('...ROOT_SSH_OWNERSHIP_TEST_ARGS', verify_lane)
        self.assertIn("SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'workspace', JSON.stringify(ROOT_ONLY_TESTS)", verify_lane)
        self.assertIn("SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST", verify_lane)
        self.assertIn('this.runPreparedTestShards(preparedShards, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, sizing.cargoJobs, timeoutMs)', verify_lane)
        shard_runner = (ROOT / 'tools/ci/sharded_cargo_tests.py').read_text()
        self.assertIn('command = rust_test_runner.unprivileged_command(command, shard_env)', shard_runner)
        self.assertIn("pwd.getpwnam(os.environ['RUST_TEST_USER'])", shard_runner)
        self.assertNotIn("'rust-test'", shard_runner)
        self.assertLess(verify_lane.index("SHARDED_CARGO_TESTS, 'run-root'"), verify_lane.index('this.rustTestContainer(rust)'))
        self.assertIn("SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST", package_lane)
        invocation = source.split('private packageTestInvocation(', 1)[1].split('\n  }', 1)[0]
        self.assertIn('const rootTests = rootOnlyTests(packageName, target => target === testTarget)', invocation)
        self.assertIn('const rootOnlyTarget = rootTests.length > 0', invocation)
        self.assertIn("rootSkips.flatMap(name => ['--skip', name])", invocation)
        self.assertIn('if (invocation.rootTests.length > 0)', package_lane)
        self.assertNotIn('ROOT_OWNERSHIP_TEST_ARGS', source)
        self.assertIn('this.rustTestContainer(', store_sql_lane)
        self.assertIn("'--skip', ROOT_OWNERSHIP_TEST", store_sql_lane)
        self.assertIn("const ROOT_SSH_OWNERSHIP_TEST = 'stale_hook_gates_are_swept_before_the_next_push'", source)
        self.assertNotIn('ROOT_SSH_OWNERSHIP_TEST_ARGS', source)
        self.assertNotIn('UNPRIVILEGED_WORKSPACE_TEST_ARGS', source)

    def test_permission_tests_fail_as_root(self):
        contents = '\n'.join(path.read_text() for path in PERMISSION_TESTS)
        assertions = re.findall(
            r'assert_ne!\(unsafe \{ libc::geteuid\(\) \}, 0, "requires a non-root test runner"\);',
            contents,
        )
        self.assertEqual(len(assertions), EXPECTED_NON_ROOT_ASSERTIONS)
        self.assertNotRegex(contents, r'if unsafe \{ libc::geteuid\(\) \} == 0')

    def test_foreign_ownership_test_fails_without_root(self):
        contents = ROOT_OWNERSHIP_TEST.read_text()
        self.assertIn('assert!(geteuid().is_root(), "requires a root test runner");', contents)
        self.assertNotIn('if !geteuid().is_root()', contents)

    def test_foreign_hook_gate_checks_run_as_root(self):
        contents = (ROOT / 'crates/git-engine/tests/ssh_transport.rs').read_text()
        matches = re.findall(
            r'fn stale_hook_gates_are_swept_before_the_next_push\(\) \{(.*?)\n\}',
            contents,
            re.DOTALL,
        )
        self.assertEqual(len(matches), 1)
        body = matches[0]
        self.assertIn('assert_eq!(unsafe { libc::geteuid() }, 0, "requires a root test runner");', body)
        self.assertIn('assert_eq!(unsafe { libc::chown(path.as_ptr(), 1, 1) }, 0);', body)
        self.assertIn('assert!(foreign.exists());', body)
        self.assertNotIn('if unsafe { libc::geteuid() } == 0', body)


if __name__ == '__main__':
    unittest.main()
