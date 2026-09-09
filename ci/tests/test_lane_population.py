import importlib.util
import io
import re
import tempfile
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('lane_population', ROOT / 'tools/ci/lane_population.py')
population = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(population)

CI_SOURCE = ROOT / 'ci/src/index.ts'
GATED_SOURCE = ROOT / 'crates/daemon/tests/ssh_owned_process.rs'
MUSL_LINT_TARGET = 'x86_64-unknown-linux-musl'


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


def listing(names):
    return ''.join(f'{name}: test\n' for name in names) + f'\n{len(names)} tests, 0 benchmarks\n'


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
        declared = population.DECLARED_TEST.findall(text)
        self.assertGreater(len(declared), 0)
        self.assertEqual(len(declared), len(re.findall(r'\n#\[(?:tokio::)?test\]\n', text)))

    def test_passes_when_the_target_compiles_every_declared_test(self):
        source = self.source('#[tokio::test]\nasync fn a() {}\n#[test]\nfn b() {}\n')
        run = launcher(listing(['a', 'b']))
        population.gated(source, ['--test', 'x'], run)
        self.assertEqual(run.calls[0][-2:], ['--', '--list'])

    def test_a_cfg_excluded_file_that_compiles_to_nothing_fails(self):
        source = self.source('#[tokio::test]\nasync fn a() {}\n#[test]\nfn b() {}\n')
        for names in ([], ['a']):
            with self.subTest(names=names), self.assertRaises(ValueError):
                population.gated(source, ['--test', 'x'], launcher(listing(names)))

    def test_a_source_without_test_attributes_fails_before_running_cargo(self):
        source = self.source('fn helper() {}\n')
        run = launcher('')
        with self.assertRaises(ValueError):
            population.gated(source, ['--test', 'x'], run)
        self.assertEqual(run.calls, [])


class LaneWiring(unittest.TestCase):
    def setUp(self):
        self.text = CI_SOURCE.read_text()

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

    def test_the_full_gate_runs_the_schema_drift_lane(self):
        lanes = re.findall(r"name: '([^']+)', run: \(\) => this\.(\w+)\(source, runId\)", self.text)
        self.assertGreater(len(lanes), 0)
        self.assertIn(('sqlSchema', 'sqlSchemaCheck'), lanes)

    def function_body(self, signature):
        start = self.text.index(signature)
        open_index = start + len(signature)
        self.assertEqual(self.text[open_index - 1], '{')
        depth = 1
        index = open_index
        while depth > 0:
            character = self.text[index]
            if character == '{':
                depth += 1
            elif character == '}':
                depth -= 1
            index += 1
        return self.text[open_index:index - 1]

    def test_every_verify_lane_is_run_id_threaded(self):
        body = self.function_body(
            "async verify(@argument({ ignore: SOURCE_IGNORE }) source: Directory, "
            "tests: boolean = true, runId: string = ''): Promise<string> {",
        )
        pushed_lanes = re.findall(r"name: '([^']+)'", body)
        self.assertGreater(len(pushed_lanes), 0)
        self.assertIn(
            'let rust = this.withLaneRunId(this.rustToolchainContainer(source), runId)',
            body,
        )
        threaded_lanes = re.findall(
            r"name: '([^']+)', run: \(\) => this\.\w+\(source, runId\)", body,
        )
        threaded_lanes.append('rust')
        self.assertGreater(len(threaded_lanes), 0)
        self.assertGreaterEqual(len(pushed_lanes), len(threaded_lanes))
        for lane in pushed_lanes:
            with self.subTest(lane=lane):
                self.assertIn(lane, threaded_lanes)

    def test_make_lint_runs_the_musl_clippy_lane(self):
        makefile = (ROOT / 'Makefile').read_text()
        lint = re.search(r'\nlint:\n((?:\t[^\n]*\n)+)', makefile)
        self.assertIsNotNone(lint)
        self.assertIn('musl-clippy --source=.', lint.group(1))
        self.assertIn('lint-musl:\n\t$(DAGGER_RUN) musl-clippy --source=.', makefile)

    def test_schema_drift_lane_diffs_the_committed_file_and_counts_tables(self):
        self.assertIn('SQL_SCHEMA_DRIFT', self.text)
        self.assertIn('diff -u ${SQL_SCHEMA_PATH} ${SQL_SCHEMA_GENERATED}', self.text)
        self.assertIn('SQL_SCHEMA_TABLE_QUERY', self.text)
        self.assertIn('SQL_SCHEMA_TABLE_MISMATCH', self.text)

    def test_ci_test_source_mounts_every_file_these_tests_read(self):
        includes = re.search(r'const CI_TEST_SOURCE = (\[[^\]]*\])', self.text)
        self.assertIsNotNone(includes)
        mounted = includes.group(1)
        required = ['tools/ci/lane_population.py', 'crates/daemon/tests/ssh_owned_process.rs',
                    'ci/tests/**', 'ci/src/index.ts', 'Makefile']
        for path in required:
            with self.subTest(path=path):
                self.assertIn(f"'{path}'", mounted)


if __name__ == '__main__':
    unittest.main()
