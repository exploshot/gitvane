import ast
import fnmatch
import importlib.util
import io
import json
import re
import tempfile
from pathlib import Path
import unittest

import ts_source

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('lane_population', ROOT / 'tools/ci/lane_population.py')
population = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(population)

CI_SOURCE = ROOT / 'ci/src/index.ts'
GATED_SOURCE = ROOT / 'crates/daemon/tests/ssh_owned_process.rs'
MUSL_LINT_TARGET = 'x86_64-unknown-linux-musl'
LANE_TEST_DIRECTORIES = (('CI_TEST_SOURCE', 'ci/tests'),
                         ('HOOK_SOURCE', '.claude/hooks/tests'))


def repository_anchors(tree, depth):
    anchors = set()
    for node in tree.body:
        if not (isinstance(node, ast.Assign) and len(node.targets) == 1
                and isinstance(node.targets[0], ast.Name)):
            continue
        value = node.value
        if (isinstance(value, ast.Subscript)
                and isinstance(value.value, ast.Attribute)
                and value.value.attr == 'parents'
                and isinstance(value.slice, ast.Constant)
                and value.slice.value == depth
                and '__file__' in ast.unparse(value.value)):
            anchors.add(node.targets[0].id)
    return anchors


def anchored_path(node, anchors):
    if isinstance(node, ast.Name):
        return [] if node.id in anchors else None
    if not (isinstance(node, ast.BinOp) and isinstance(node.op, ast.Div)):
        return None
    left = anchored_path(node.left, anchors)
    if left is None or not (isinstance(node.right, ast.Constant)
                            and isinstance(node.right.value, str)):
        return None
    return left + [node.right.value]


def repository_reads(directory):
    reads = {}
    for source in sorted((ROOT / directory).glob('*.py')):
        tree = ast.parse(source.read_text())
        depth = len(Path(directory).parts)
        anchors = repository_anchors(tree, depth)
        pending = [tree]
        while pending:
            node = pending.pop()
            parts = anchored_path(node, anchors)
            if parts:
                reads.setdefault('/'.join(parts), source.name)
                continue
            pending.extend(ast.iter_child_nodes(node))
    return reads


def mounted_by(path, patterns):
    return any(pattern == path or fnmatch.fnmatchcase(path, pattern)
               or (pattern.endswith('/**')
                   and (path + '/').startswith(pattern[:-2]))
               for pattern in patterns)


class Process:
    def __init__(self, output, status):
        self.stdout = io.StringIO(output)
        self.status = status

    def wait(self):
        return self.status


def launcher(output, status=0):
    calls = []

    def launch(command, stdout, stderr, text):
        calls.append(command)
        return Process(output, status)

    launch.calls = calls
    return launch


def artifact_message(src_path):
    return json.dumps({'reason': 'compiler-artifact', 'target': {'src_path': src_path}}) + '\n'


def diagnostic_message():
    return json.dumps({'reason': 'compiler-message', 'message': {}}) + '\n'


def harness(counts):
    return ''.join(f'running {count} tests\n' for count in counts)


class SelectedUnits(unittest.TestCase):
    def test_counts_every_explicitly_selected_binary(self):
        cases = {
            ('--locked', '-p', 'shared-errors', '--test', 'worker'): 1,
            ('--lib', '--test', 'a', '--test', 'b', '--test', 'c', '--test', 'd'): 5,
            ('--bin', 'gitvane-daemon', '--test', 'a', '--test', 'b'): 3,
            ('--lib', 'module::tests'): 1,
            ('--lib', '--', '--list'): 1,
        }
        for arguments, expected in cases.items():
            with self.subTest(arguments=arguments):
                self.assertEqual(population.selected_units(list(arguments)), expected)

    def test_rejects_selections_it_cannot_count(self):
        cases = [[], ['-p', 'store'], ['--all-targets'], ['--tests'], ['--bins'],
                 ['--benches'], ['--examples'], ['--test'], ['--test', '--locked']]
        for arguments in cases:
            with self.subTest(arguments=arguments), self.assertRaises(ValueError):
                population.selected_units(arguments)


class Headers(unittest.TestCase):
    def test_accepts_a_run_whose_binaries_all_reported(self):
        run = launcher(harness([15, 20, 30]))
        population.headers(['--lib', '--test', 'a', '--test', 'b'], run)
        self.assertEqual(len(run.calls), 1)
        self.assertEqual(run.calls[0][1:4], [population.SNAPSHOT, 'test', '--lib'])

    def test_singular_population_passes_and_reordered_zero_names_actual_harness(self):
        output = ('     Running tests/dependency_boundary.rs (target/debug/deps/dependency_boundary-123)\n'
                  'running 1 test\n'
                  '     Running tests/ssh_owned_process.rs (target/debug/deps/ssh_owned_process-456)\n'
                  'running 0 tests\n')
        with self.assertRaises(ValueError) as failure:
            population.headers(['--test', 'ssh_owned_process', '--test', 'dependency_boundary'], launcher(output))
        self.assertIn('ssh_owned_process.rs', str(failure.exception))
        self.assertNotIn('dependency_boundary', str(failure.exception))
        population.headers(['--test', 'dependency_boundary'], launcher(output.split('     Running tests/ssh_owned_process.rs')[0]))

    def test_zero_without_target_header_never_guesses_argv_identity(self):
        with self.assertRaises(ValueError) as failure:
            population.headers(['--test', 'second', '--test', 'first'], launcher(harness([1, 0])))
        self.assertIn('harness #2', str(failure.exception))
        self.assertNotIn('--test first', str(failure.exception))

    def test_a_cache_replay_that_reprints_one_binary_fails(self):
        replays = [harness([15]), harness([]), harness([15, 20])]
        for stdout in replays:
            with self.subTest(stdout=stdout), self.assertRaises(ValueError):
                population.headers(['--lib', '--test', 'a', '--test', 'b'], launcher(stdout))

    def test_an_all_empty_population_fails_even_when_every_binary_reported(self):
        with self.assertRaises(ValueError):
            population.headers(['--lib', '--test', 'a'], launcher(harness([0, 0])))

    def test_a_nonzero_cargo_exit_fails(self):
        with self.assertRaises(ValueError):
            population.headers(['--lib'], launcher(harness([3]), 101))


class Gated(unittest.TestCase):
    def source(self, text):
        handle = tempfile.NamedTemporaryFile('w', suffix='.rs', delete=False)
        handle.write(text)
        handle.close()
        self.addCleanup(Path(handle.name).unlink)
        return handle.name

    def test_declared_count_matches_the_musl_gated_daemon_test_file(self):
        text = GATED_SOURCE.read_text()
        declared = population.declared_test_names(GATED_SOURCE)
        self.assertGreater(len(declared), 0)
        self.assertEqual(len(declared), len(re.findall(r'\n#\[(?:tokio::)?test\]\n', text)))

    def test_passes_when_the_target_produces_a_matching_compiler_artifact(self):
        source = self.source('#[tokio::test]\nasync fn a() {}\n#[test]\nfn b() {}\n')
        run = launcher(diagnostic_message() + artifact_message(source))
        population.gated(source, ['--all-targets'], run)
        self.assertEqual(run.calls[0][1:3], [population.SNAPSHOT, 'clippy'])

    def test_a_cfg_excluded_target_that_never_compiles_fails(self):
        source = self.source('#[tokio::test]\nasync fn a() {}\n#[test]\nfn b() {}\n')
        for output in ('', artifact_message('/src/crates/daemon/tests/other.rs')):
            with self.subTest(output=output), self.assertRaises(ValueError):
                population.gated(source, ['--all-targets'], launcher(output))

    def test_a_nonzero_clippy_exit_fails(self):
        source = self.source('#[test]\nfn a() {}\n')
        run = launcher(artifact_message(source), status=101)
        with self.assertRaises(ValueError):
            population.gated(source, ['--all-targets'], run)

    def test_a_source_without_test_attributes_fails_before_running_cargo(self):
        source = self.source('fn helper() {}\n')
        run = launcher('')
        with self.assertRaises(ValueError):
            population.gated(source, ['--all-targets'], run)
        self.assertEqual(run.calls, [])


class LaneWiring(unittest.TestCase):
    def setUp(self):
        self.text = CI_SOURCE.read_text()

    def test_ci_lane_runs_fast_and_scale_e2e_tests(self):
        mounted = re.search(r'const CI_TEST_SOURCE = (\[[^\]]*\])', self.text)
        lane = re.search(r'async ciTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(mounted)
        self.assertIsNotNone(lane)
        self.assertIn("'tools/e2e/**'", mounted.group(1))
        self.assertIn("'test_auto_fast.py'", lane.group(1))
        self.assertIn("'test_auto_scale_ui.py'", lane.group(1))
        self.assertIn("'test_auto_scale_incus.py'", lane.group(1))
        self.assertIn('ciTests: () => this.ciTests(source, runId)', self.text)
        suite = unittest.TestLoader().discover(str(ROOT / 'tools/e2e/tests'))
        pending = [suite]
        discovered = set()
        while pending:
            item = pending.pop()
            if isinstance(item, unittest.TestSuite):
                pending.extend(item)
            else:
                discovered.add(item.id().split('.', 1)[0])
        self.assertGreater(suite.countTestCases(), 0)
        self.assertTrue({'test_auto_fast', 'test_auto_scale_ui', 'test_auto_scale_incus'}.issubset(discovered))

    def test_incus_fixture_has_a_remote_gate_target(self):
        makefile = (ROOT / 'Makefile').read_text()
        self.assertIn('test-e2e-auto-scale-fixture: gate-lock-acquire', makefile)
        self.assertIn('e2e-auto-scale-fixture --source=.', makefile)
        self.assertIn('async e2eAutoScaleFixture(', self.text)

    def test_auto_scale_ui_target_requires_owned_app_startup(self):
        makefile = (ROOT / 'Makefile').read_text()
        target = re.search(r'^test-e2e-auto-scale-ui:\n((?:\t[^\n]*\n)+)', makefile, re.MULTILINE)
        self.assertIsNotNone(target)
        self.assertIn('E2E_APP_BINARY', target.group(1))

    def test_cache_bust_lanes_take_an_optional_run_id(self):
        lanes = sorted(set(re.findall(
            r"async (\w+)\(@argument\(\{ ignore: SOURCE_IGNORE \}\) source: Directory, runId: string = ''\)",
            self.text,
        )))
        self.assertGreaterEqual(len(lanes), 2)
        makefile = (ROOT / 'Makefile').read_text()
        self.assertIn('LANE_RUN_ID', makefile)
        for lane in lanes:
            with self.subTest(lane=lane):
                signature = re.search(rf'async {lane}\(([^\n]*)\)', self.text)
                self.assertIsNotNone(signature)
                self.assertIn("runId: string = ''", signature.group(1))

    def test_git_credential_lane_uses_pinned_git_and_runs_populated_provider_tests(self):
        builder = re.search(r'private gitCredentialBinary\(\): Directory \{(.*?)\n  \}', self.text, re.DOTALL)
        lane = re.search(r'async gitCredentialAttributes\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(builder)
        self.assertIsNotNone(lane)
        self.assertIn('GIT_CREDENTIAL_SHA256', builder.group(1))
        self.assertIn('sha256sum -c -', builder.group(1))
        self.assertIn('this.rustToolchainContainer(source,', lane.group(1))
        self.assertIn('this.gitCredentialBinary()', lane.group(1))
        self.assertIn('git --version', lane.group(1))
        self.assertIn("LANE_POPULATION_HEADERS, '--locked', '-p', 'providers', '--test', GIT_CREDENTIAL_TEST", lane.group(1))
        self.assertIn('gitCredentialAttributes', ts_source.lane_names(ROOT))
        runners = ts_source.lane_runners(ts_source.function_body(self.text, ts_source.VERIFY_SIGNATURE))
        self.assertEqual(runners.get('gitCredentialAttributes'),
                         'this.gitCredentialAttributes(source, runId, sizing.cargoJobs)')

    def test_musl_clippy_lints_and_proves_the_gated_file_compiled(self):
        lane = re.search(r'async muslClippy\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(lane)
        body = lane.group(1)
        self.assertIn("'clippy'", body)
        self.assertIn("'-D', 'warnings'", body)
        self.assertIn('MUSL_LINT_TARGET', body)
        self.assertIn('GATED', body)
        self.assertIn('MUSL_GATED_TEST_SOURCE', body)
        self.assertIn(f"const MUSL_LINT_TARGET = '{MUSL_LINT_TARGET}'", self.text)

    def test_native_lifecycle_runs_daemon_unit_and_omits_musl_only_binary(self):
        native = re.search(r'async daemonLifecycleTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        musl = re.search(r'async muslDaemonTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(native)
        self.assertIsNotNone(musl)
        self.assertIn("'--test', 'daemon_unit'", native.group(1))
        self.assertIn("'--test', 'dependency_boundary'", native.group(1))
        self.assertNotIn("'--test', MUSL_GATED_TEST", native.group(1))
        self.assertIn("'--test', MUSL_GATED_TEST", musl.group(1))
        self.assertIn('LANE_POPULATION_HEADERS', musl.group(1))
        self.assertIn('MUSL_LINT_TARGET', musl.group(1))
        self.assertIn('muslDaemonTests: () => this.muslDaemonTests(', self.text)

    def test_daemon_lifecycle_runs_the_unignored_fencing_fixture(self):
        native = re.search(r'async daemonLifecycleTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(native)
        self.assertIn("'-p', DAEMON_PACKAGE", native.group(1))
        self.assertIn("'--test', 'process'", native.group(1))
        source = (ROOT / 'crates/daemon/tests/process.rs').read_text()
        self.assertNotIn('#[ignore', source)
        self.assertIn(
            'async fn daemon_run_start_pause_resume_cancel_rejects_stale_fences_over_remote_protocol()',
            source)
        self.assertIn('let mut daemon = Running(', source)
        self.assertIn('let started =', source)
        self.assertIn('let stale_pause =', source)
        self.assertIn('let stale_resume =', source)
        self.assertIn('let stale_cancel =', source)
        self.assertIn('let cancelled =', source)

    def test_daemon_build_runs_no_cargo_tests_and_packages_the_release_binary(self):
        build = re.search(r'async daemonBuild\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(build)
        body = build.group(1)
        self.assertNotIn("'test'", body)
        self.assertNotIn('MUSL_GATED_TEST', body)
        built = body.index("'build', '--locked', '--release', '-p', DAEMON_PACKAGE")
        copied = body.index("'cp', `${release}/gitvane-daemon`")
        self.assertLess(built, copied)
        self.assertNotIn('daemonBundle', self.text)

    def test_the_store_sql_lane_runs_the_schema_conformance_test(self):
        lane = re.search(r'async storeSqlTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(lane)
        targets = re.findall(r"'--test', '(\w+)'", lane.group(1))
        self.assertGreater(len(targets), 1)
        self.assertEqual(len(targets), len(set(targets)))
        self.assertIn('sql_schema_conformance', targets)

    def test_review_contracts_builds_then_runs_each_contract_harness_once(self):
        lane = re.search(r'async reviewContracts\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(lane)
        body = lane.group(1)
        self.assertIn("...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'", body)
        self.assertIn('...LANE_POPULATION, LANE_POPULATION_HEADERS', body)
        self.assertIn("'--locked', '-p', 'shared-types'", body)
        self.assertNotIn("'--no-run'", body)
        targets = re.findall(r"'--test', '(\w+)'", body)
        self.assertEqual(
            targets,
            [
                'local_review',
                'repository_provider_link',
                'lease_settlement',
                'lease_settlement_error',
                'pull_request_sync',
            ],
        )
        self.assertIn("'-p', 'shared-errors', '--test', 'lease_settlement'", body)
        self.assertIn("'-p', 'ngg', '--test', 'lease_settlement_error'", body)
        self.assertIn("'-p', 'ngg', '--test', 'lease_settlement_error', '--test', 'pull_request_sync'", body)
        makefile = (ROOT / 'Makefile').read_text()
        target = re.search(r'\ntest-review-contracts: gate-lock-acquire\n((?:\t[^\n]*\n)+)', makefile)
        self.assertIsNotNone(target)
        self.assertIn('gate-lock-release', target.group(1))
        self.assertIn('review-contracts --source=.', target.group(1))

    def test_review_integration_lane_runs_each_failed_binary_with_population_guard(self):
        lane = re.search(r'async reviewIntegrationTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(lane)
        body = lane.group(1)
        selected = re.findall(r"'--test', '(\w+)'", body)
        self.assertEqual(len(selected) + body.count("'--lib'"), 16)
        self.assertEqual(body.count('LANE_POPULATION_HEADERS'), 5)
        self.assertEqual(body.count("'--no-fail-fast'"), 5)
        self.assertEqual(body.count("'--locked'"), 5)
        for target in [
            'local_pull_request', 'review_diff_evidence', 'providers_stack_retarget',
            'review_capture', 'reconciliation', 'repository_scope_coverage',
            'sql_migration_login_case', 'sql_migration_pull_request_inbox',
            'sql_migration_stack_operation_collapse', 'sql_migration_stack_persistence',
            'sql_migration_stack_step_resolution', 'sql_migration_stack_submission_actions',
            'sql_saved_pr_view_scope', 'sql_review_analysis', 'sql_migration_review_analysis',
        ]:
            with self.subTest(target=target):
                self.assertIn(f"'--test', '{target}'", body)
        self.assertIn("'-p', 'ngg', '--lib'", body)
        makefile = (ROOT / 'Makefile').read_text()
        self.assertIn('test-review-integration: gate-lock-acquire', makefile)
        self.assertIn('review-integration-tests --source=. --run-id="$(LANE_RUN_ID)"', makefile)

    def test_repository_lease_lane_executes_one_populated_feature_harness(self):
        lane = re.search(r'async repositoryLeaseTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(lane)
        body = lane.group(1)
        self.assertEqual(body.count('.withExec('), 1)
        self.assertIn('LANE_POPULATION, LANE_POPULATION_HEADERS', body)
        self.assertIn("'--locked', '-p', 'workspace-runtime'", body)
        self.assertIn("'--features', 'lease-test-support'", body)
        self.assertIn("'--test', 'repository_leases'", body)
        self.assertIn("'--no-fail-fast'", body)

    def test_every_verify_lane_is_run_id_threaded(self):
        body = ts_source.function_body(self.text, ts_source.VERIFY_SIGNATURE)
        names = ts_source.lane_names(ROOT)
        self.assertGreater(len(names), 0)
        runners = ts_source.lane_runners(body)
        self.assertGreater(len(runners), 0)
        self.assertEqual(set(runners), set(names))
        self.assertIn(
            'let rust = this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs)), runId)',
            body,
        )
        self.assertIn('mcpRust = rust', body)
        self.assertIn("mcpRust = rust\n        .withExec([...CARGO_SNAPSHOT, 'test'", body)
        self.assertEqual(runners.get('rust'), 'runRust()')
        self.assertIn('const output = await rust.stdout()', body)
        self.assertIn('await mcpRust.stdout()', body)
        for name, expression in runners.items():
            if name == 'rust':
                continue
            with self.subTest(lane=name):
                self.assertRegex(expression, r'^this\.\w+\(source, runId(?:, sizing\.cargoJobs)?\)$')

    def test_every_verify_lane_wraps_its_container_with_run_id(self):
        names = ts_source.lane_names(ROOT)
        self.assertGreater(len(names), 0)
        body = ts_source.function_body(self.text, ts_source.VERIFY_SIGNATURE)
        runners = ts_source.lane_runners(body)
        self.assertEqual(set(runners), set(names))
        self.assertIn(
            'let rust = this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs)), runId)',
            body,
        )
        checked = 1
        for name in names:
            if name == 'rust':
                continue
            with self.subTest(lane=name):
                method = re.fullmatch(r'this\.(\w+)\(source, runId(?:, sizing\.cargoJobs)?\)', runners[name])
                self.assertIsNotNone(method)
                signature = re.search(rf'  async {re.escape(method.group(1))}\([^\n]*\): Promise<string> \{{', self.text)
                self.assertIsNotNone(signature)
                lane_body = ts_source.brace_body(self.text, signature.end())
                self.assertRegex(lane_body, r'return this\.withLaneRunId\(\s*(?:this\.\w+\(|dag\.container\()')
                checked += 1
        self.assertEqual(checked, len(names))

    def test_the_hook_lane_runs_the_guard_suites_in_the_container_with_git(self):
        lane = re.search(r'async hookTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(lane)
        body = lane.group(1)
        self.assertIn('HOOK_SOURCE', body)
        self.assertIn("'apt-get', 'install', '-y', '--no-install-recommends', 'git'", body)
        self.assertIn("discoveryProbe(HOOK_TESTS, 'hook')", body)
        probe = ts_source.discovery_probe_body(self.text)
        self.assertIn('countTestCases() > 0', probe)
        self.assertIn('${root}', probe)
        self.assertIn("'python3', '-m', 'unittest', 'discover', '-s', HOOK_TESTS", body)
        self.assertIn("const HOOK_TESTS = '.claude/hooks/tests'", self.text)
        self.assertIn('hookTests', ts_source.lane_names(ROOT))
        self.assertIn('hook-tests --source=.', (ROOT / 'Makefile').read_text())

    def test_the_youtrack_lane_shares_the_discovery_probe(self):
        lane = re.search(r'async youtrackTests\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(lane)
        body = lane.group(1)
        self.assertIn("discoveryProbe(YOUTRACK_TESTS, 'YouTrack')", body)
        self.assertNotIn('countTestCases() > 0', body)

    def test_make_lint_runs_the_musl_clippy_lane(self):
        makefile = (ROOT / 'Makefile').read_text()
        lint = re.search(r'\nlint:\n((?:\t[^\n]*\n)+)', makefile)
        self.assertIsNotNone(lint)
        self.assertIn('musl-clippy --source=.', lint.group(1))
        self.assertIn('lint-musl:\n\t$(DAGGER_RUN) musl-clippy --source=.', makefile)

    def test_no_lane_regenerates_or_diffs_the_hand_maintained_schema(self):
        makefile = (ROOT / 'Makefile').read_text()
        self.assertIn('storeSqlTests', self.text)
        self.assertIn('store-sql-tests', makefile)
        retired = ('schema.patch', 'print-schema', 'diesel_cli', 'sqlSchema', 'sql-schema')
        for token in retired:
            with self.subTest(token=token):
                self.assertNotIn(token, self.text)
                self.assertNotIn(token, makefile)

    def test_ci_test_source_mounts_every_file_these_tests_read(self):
        includes = re.search(r'const CI_TEST_SOURCE = (\[[^\]]*\])', self.text)
        self.assertIsNotNone(includes)
        mounted = includes.group(1)
        required = ['tools/ci/lane_population.py', 'crates/daemon/tests/ssh_owned_process.rs',
                    'ci/tests/**', 'ci/src/index.ts', 'ci/src/verify-lane-names.ts', 'Makefile',
                    '.claude/hooks/**', 'tools/ci/gate.py']
        for path in required:
            with self.subTest(path=path):
                self.assertIn(f"'{path}'", mounted)

    def test_each_python_lane_mounts_every_repository_file_its_tests_read(self):
        self.assertEqual(len(LANE_TEST_DIRECTORIES), 2)
        for constant, directory in LANE_TEST_DIRECTORIES:
            with self.subTest(lane=constant):
                declaration = re.search(
                    r'const %s = (\[[^\]]*\])' % constant, self.text)
                self.assertIsNotNone(declaration)
                patterns = json.loads(declaration.group(1).replace("'", '"'))
                self.assertGreater(len(patterns), 0)
                reads = repository_reads(directory)
                self.assertGreater(len(reads), 0)
                self.assertIn('Makefile', reads)
                for path, reader in sorted(reads.items()):
                    with self.subTest(path=path, reader=reader):
                        self.assertTrue(mounted_by(path, patterns))


if __name__ == '__main__':
    unittest.main()
