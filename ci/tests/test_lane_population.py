import ast
import fnmatch
import importlib.util
import io
import json
import re
import tempfile
import tomllib
from pathlib import Path
import unittest

from ci.tests import ts_source

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('lane_population', ROOT / 'tools/ci/lane_population.py')
population = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(population)

CI_SOURCE = ROOT / 'ci/src/index.ts'
GATED_SOURCE = ROOT / 'crates/daemon/tests/ssh_owned_process.rs'
MUSL_LINT_TARGET = 'x86_64-unknown-linux-musl'
LANE_TEST_DIRECTORIES = (('CI_TEST_SOURCE', 'ci/tests'),
                         ('HOOK_SOURCE', '.claude/hooks/tests'))
MIN_EXPLICIT_TEST_PAIRS = 30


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


def ts_constant_array(text, name):
    declaration = re.search(rf'^const {name} = \[(.*?)\]$', text, re.MULTILINE)
    if declaration is None:
        raise AssertionError(f'{name} is not a constant array in ci/src/index.ts')
    values = []
    for item in re.split(r',\s*', declaration.group(1).strip()):
        literal = re.fullmatch(r"'([^']*)'", item)
        if literal:
            values.append(literal.group(1))
            continue
        reference = re.search(rf"^const {re.escape(item)} = '([^']*)'$", text, re.MULTILINE)
        if reference is None:
            raise AssertionError(f'{item} is not a string constant in ci/src/index.ts')
        values.append(reference.group(1))
    return values


def ts_constant_string(text, name):
    return re.search(rf"^const {name} = '([^']*)'$", text, re.MULTILINE).group(1)


def ts_string_value(text, token):
    literal = re.fullmatch(r"(['\"])(.*?)\1", token)
    if literal is not None:
        return literal.group(2)
    if re.fullmatch(r'[A-Za-z_$][\w$]*', token) is None:
        raise AssertionError(f'{token} is not a string literal or constant in ci/src/index.ts')
    declaration = re.search(rf'^const {re.escape(token)} = (.+)$', text, re.MULTILINE)
    if declaration is None:
        raise AssertionError(f'{token} is not a string constant in ci/src/index.ts')
    literal = re.fullmatch(r"(['\"])(.*?)\1", declaration.group(1))
    if literal is None:
        raise AssertionError(f'{token} is not a string constant in ci/src/index.ts')
    return literal.group(2)


def ts_test_targets(text, arguments):
    tokens = re.findall(r"['\"]--test['\"]\s*,\s*([^,\]\s]+)", arguments)
    selections = re.findall(r"['\"]--test['\"]", arguments)
    if len(tokens) != len(selections):
        raise AssertionError('a --test selection has no value in ci/src/index.ts')
    return [ts_string_value(text, token) for token in tokens]


def running_output(path, names):
    body = ''.join(f'test {name} ... ok\n' for name in names)
    return f'     Running {path} (target/debug/deps/x-0)\nrunning {len(names)} tests\n{body}'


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
        declared = population.declared_target_test_names(GATED_SOURCE, MUSL_LINT_TARGET)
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


class TargetPlatform(unittest.TestCase):
    MUSL = 'x86_64-unknown-linux-musl'
    GNU = 'x86_64-unknown-linux-gnu'
    SOURCES = ('crates/daemon/tests/prepare_bootstrap.rs', 'crates/daemon/tests/ssh_owned_process.rs')

    def declared(self, source, triple):
        return population.source_parser().target_tests(ROOT / source, triple)

    def output(self, triple):
        return ''.join(running_output(source, self.declared(source, triple)) for source in self.SOURCES)

    def run_platform(self, output, triple=None):
        sources = [str(ROOT / source) for source in self.SOURCES]
        arguments = ['--locked', '--test', 'prepare_bootstrap', '--test', 'ssh_owned_process']
        population.target_platform(triple or self.MUSL, sources, arguments, launcher(output))

    def test_musl_declares_the_supported_module_the_gnu_target_compiles_out(self):
        musl = self.declared(self.SOURCES[0], self.MUSL)
        gnu = self.declared(self.SOURCES[0], self.GNU)
        supported = [name for name in musl if name.startswith('supported::')]
        self.assertGreaterEqual(len(supported), 9)
        self.assertEqual(set(musl) - set(gnu), set(supported))
        self.assertEqual(len(self.declared(self.SOURCES[1], self.MUSL)), 5)
        self.assertEqual(self.declared(self.SOURCES[1], self.GNU), [])

    def test_aarch64_musl_and_apple_silicon_both_declare_the_supported_module(self):
        for triple in ('aarch64-unknown-linux-musl', 'aarch64-apple-darwin'):
            with self.subTest(triple=triple):
                names = self.declared(self.SOURCES[0], triple)
                self.assertGreaterEqual(len([name for name in names if name.startswith('supported::')]), 9)

    def test_passes_when_every_declared_musl_test_ran(self):
        self.run_platform(self.output(self.MUSL))

    def test_fails_when_the_supported_module_was_compiled_out(self):
        output = (running_output(self.SOURCES[0], self.declared(self.SOURCES[0], self.GNU))
                  + running_output(self.SOURCES[1], self.declared(self.SOURCES[1], self.MUSL)))
        with self.assertRaisesRegex(ValueError, 'supported::'):
            self.run_platform(output)

    def test_fails_when_the_whole_gated_file_was_compiled_out(self):
        with self.assertRaisesRegex(ValueError, 'empty population'):
            self.run_platform(self.output(self.GNU))

    def test_fails_when_one_declared_test_did_not_run(self):
        names = self.declared(self.SOURCES[0], self.MUSL)
        output = (running_output(self.SOURCES[0], names[:-1])
                  + running_output(self.SOURCES[1], self.declared(self.SOURCES[1], self.MUSL)))
        with self.assertRaisesRegex(ValueError, names[-1]):
            self.run_platform(output)

    def test_fails_when_a_selected_binary_reports_no_tests(self):
        output = running_output(self.SOURCES[0], self.declared(self.SOURCES[0], self.MUSL)) + running_output(self.SOURCES[1], [])
        with self.assertRaisesRegex(ValueError, 'empty population'):
            self.run_platform(output)

    def test_fails_when_no_binary_ran_for_a_gated_source(self):
        output = running_output('tests/other.rs', ['a']) + running_output(self.SOURCES[0], self.declared(self.SOURCES[0], self.MUSL))
        with self.assertRaises(ValueError):
            self.run_platform(output)

    def test_mode_dispatch_requires_triple_sources_and_cargo_arguments(self):
        with self.assertRaises(ValueError):
            population.main([population.PLATFORM, self.MUSL])


class LaneWiring(unittest.TestCase):
    def setUp(self):
        self.text = CI_SOURCE.read_text()

    def lane(self, name):
        return ts_source.method_body(self.text, name)

    def test_unresolved_test_target_identifier_fails(self):
        with self.assertRaisesRegex(AssertionError, 'MISSING_DAEMON_ARTIFACT_TEST'):
            ts_test_targets(self.text, "['--test', MISSING_DAEMON_ARTIFACT_TEST]")

    def test_invalid_daemon_artifact_target_fails(self):
        declaration = "const DAEMON_ARTIFACT_TEST = 'daemon_artifact'"
        self.assertIn(declaration, self.text)
        self.text = self.text.replace(declaration, "const DAEMON_ARTIFACT_TEST = 'absent_daemon_artifact'")
        with self.assertRaisesRegex(AssertionError, 'absent_daemon_artifact'):
            self.test_explicit_lane_test_targets_exist_in_package_manifests()

    def test_explicit_lane_test_targets_exist_in_package_manifests(self):
        targets = {}
        manifests = [ROOT / 'src-tauri/Cargo.toml', *ROOT.glob('crates/**/Cargo.toml')]
        for manifest in manifests:
            data = tomllib.loads(manifest.read_text())
            package = data['package']
            names = {test['name'] for test in data.get('test', [])}
            if package.get('autotests', True):
                directory = manifest.parent / 'tests'
                if directory.is_dir():
                    names.update(path.stem for path in directory.glob('*.rs'))
                    names.update(path.name for path in directory.iterdir()
                                 if path.is_dir() and (path / 'main.rs').is_file())
            targets[package['name']] = names

        pairs = []
        for arguments in re.findall(r'\[([^\[\]]*)\]', self.text, re.DOTALL):
            package = re.search(r"'-p', '([^']+)'", arguments)
            if package is None:
                continue
            pairs.extend((package.group(1), name)
                         for name in ts_test_targets(self.text, arguments))

        artifact = re.search(r'private daemonArtifactTestArguments\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(artifact)
        branches = re.search(r'const testArgs = name === (\w+)\s*\?\s*(\[[^\]]*\])\s*:\s*(\[[^\]]*\])', artifact.group(1))
        self.assertIsNotNone(branches)
        selected_package = ts_string_value(self.text, branches.group(1))
        callers = re.findall(r'this\.daemonArtifactTestArguments\(\s*([^,\s()]+)\s*,', self.text)
        self.assertGreater(len(callers), 0)
        packages = [ts_string_value(self.text, caller) for caller in callers]
        self.assertIn(selected_package, packages)
        self.assertTrue(any(package != selected_package for package in packages))
        artifact_pairs = []
        for package in packages:
            arguments = branches.group(2) if package == selected_package else branches.group(3)
            artifact_pairs.extend((package, name)
                                  for name in ts_test_targets(self.text, arguments))
        self.assertGreater(len(artifact_pairs), 0)
        pairs.extend(artifact_pairs)

        self.assertGreaterEqual(len(pairs), MIN_EXPLICIT_TEST_PAIRS)
        missing = [(package, name) for package, name in pairs if name not in targets[package]]
        self.assertEqual(missing, [])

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
        self.assertIn('test-e2e-auto-scale-fixture:', makefile)
        self.assertIn('e-2-e-auto-scale-fixture --source=.', makefile)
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
        self.assertIsNotNone(builder)
        lane = self.lane('gitCredentialAttributes')
        self.assertIn('GIT_CREDENTIAL_SHA256', builder.group(1))
        self.assertIn('sha256sum -c -', builder.group(1))
        self.assertIn('this.rustToolchainContainer(source,', lane)
        self.assertIn('this.gitCredentialBinary()', lane)
        self.assertIn('git --version', lane)
        self.assertIn("LANE_POPULATION_HEADERS, '--locked', '-p', 'providers', '--test', 'providers_integration'", lane)
        self.assertIn('`${GIT_CREDENTIAL_TEST}::`', lane)
        self.assertIn('gitCredentialAttributes', ts_source.lane_names(ROOT))
        runners = ts_source.lane_runners(ts_source.function_body(self.text, ts_source.VERIFY_SIGNATURE))
        self.assertEqual(runners.get('gitCredentialAttributes'),
                         'this.gitCredentialAttributesBody(source, runId, sizing.cargoJobs)')

    def test_verify_fast_checks_the_shipping_feature_set_without_dev_dependencies(self):
        manifests = {
            constant: tomllib.loads((ROOT / path / 'Cargo.toml').read_text())
            for constant, path in (('APP_PACKAGE', 'src-tauri'), ('CLI_PACKAGE', 'crates/cli'), ('DAEMON_PACKAGE', 'crates/daemon'))
        }
        checks = re.search(r"^const PRODUCTION_CHECKS = (\[.*\])$", self.text, re.MULTILINE)
        self.assertIsNotNone(checks)
        selected = re.findall(r"\['-p', (\w+)", checks.group(1))
        self.assertEqual(len(selected), len(set(selected)))
        self.assertEqual(set(selected), set(manifests))
        unified = 0
        for constant, manifest in manifests.items():
            with self.subTest(package=constant):
                self.assertIn(f"const {constant} = '{manifest['package']['name']}'", self.text)
                features = [feature for dependency in manifest.get('dev-dependencies', {}).values()
                            if isinstance(dependency, dict) for feature in dependency.get('features', [])]
                unified += sum(1 for feature in features if feature.startswith('test-'))
        self.assertGreater(unified, 0)
        self.assertIn("['-p', APP_PACKAGE, '--features', APP_GENERATE_TYPES_FEATURE]", checks.group(1))
        app = manifests['APP_PACKAGE']
        generator = [binary for binary in app['bin'] if binary.get('required-features')]
        self.assertEqual(len(generator), 1)
        self.assertEqual(generator[0]['required-features'], ['generate-types'])
        self.assertIn('generate-types', app['features'])
        self.assertIn("const APP_GENERATE_TYPES_FEATURE = `${APP_PACKAGE}/generate-types`", self.text)
        body = self.lane('productionCheck')
        self.assertIn('PRODUCTION_CHECKS.reduce(', body)
        self.assertIn("container.withExec([...CARGO_SNAPSHOT, 'check', '--locked', ...selection])", body)
        for widening in ('--all-targets', '--tests', '--workspace', '--all-features', '--benches', '--examples'):
            self.assertNotIn(widening, body)
        self.assertIn('this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, cargoJobs)), runId)', body)
        verify = ts_source.function_body(self.text, ts_source.VERIFY_SIGNATURE)
        self.assertIn('      : FAST_VERIFY_LANE_NAMES\n', verify)
        self.assertIn('const productionCheckRunner = () => this.productionCheck(source, runId, sizing.cargoJobs)', verify)
        self.assertIn('name === PRODUCTION_CHECK_LANE ? productionCheckRunner', verify)

    def test_musl_clippy_lints_and_proves_the_gated_file_compiled(self):
        body = self.lane('muslClippy')
        self.assertIn("'clippy'", body)
        self.assertIn("'-D', 'warnings'", body)
        self.assertIn('MUSL_LINT_TARGET', body)
        self.assertIn('GATED', body)
        self.assertIn('MUSL_GATED_TEST_SOURCE', body)
        self.assertIn(f"const MUSL_LINT_TARGET = '{MUSL_LINT_TARGET}'", self.text)

    def test_native_lifecycle_runs_daemon_unit_and_omits_musl_only_binary(self):
        native = self.lane('daemonLifecycleTests')
        self.assertIn("'--test', 'daemon_unit'", native)
        self.assertIn("'--test', 'dependency_boundary'", native)
        for name in ts_constant_array(self.text, 'MUSL_DAEMON_TESTS'):
            if name in ('ssh_owned_process',):
                self.assertNotIn(f"'--test', '{name}'", native)
        self.assertIn('muslDaemonTests: () => this.muslDaemonTestsBody(', self.text)

    def test_musl_daemon_tests_run_every_test_file_whose_musl_population_differs(self):
        selected = ts_constant_array(self.text, 'MUSL_DAEMON_TESTS')
        sources = ts_constant_array(self.text, 'MUSL_POPULATION_SOURCES')
        parser = population.source_parser()
        daemon_tests = sorted((ROOT / 'crates/daemon/tests').glob('*.rs'))
        self.assertGreaterEqual(len(daemon_tests), 8)
        musl_gated = [
            path for path in daemon_tests
            if parser.target_tests(path, 'x86_64-unknown-linux-musl') != parser.target_tests(path, 'x86_64-unknown-linux-gnu')
        ]
        self.assertGreaterEqual(len(musl_gated), 2)
        for path in musl_gated:
            with self.subTest(file=path.name):
                self.assertIn(path.stem, selected)
                self.assertIn(path.relative_to(ROOT).as_posix(), sources)
        self.assertEqual(sorted(Path(source).stem for source in sources), sorted(path.stem for path in musl_gated))
        self.assertEqual(len(selected), len(set(selected)))
        for name in selected:
            self.assertTrue((ROOT / 'crates/daemon/tests' / f'{name}.rs').is_file(), name)
        for source in sources:
            self.assertGreater(len(parser.target_tests(ROOT / source, 'x86_64-unknown-linux-musl')), 0, source)

    def test_musl_daemon_tests_pin_the_full_selection(self):
        selected = ts_constant_array(self.text, 'MUSL_DAEMON_TESTS')
        self.assertEqual(
            selected,
            ['probe', 'process', 'dependency_boundary', 'prepare_bootstrap', 'owned_process', 'ssh_owned_process'],
        )

    def test_daemon_lifecycle_selects_only_test_targets_with_a_population(self):
        body = self.lane('daemonLifecycleTests')
        self.assertNotIn("'--bin'", body)
        selected = re.findall(r"'--test', '(\w+)'", body)
        self.assertGreater(len(selected), 0)
        for name in selected:
            self.assertTrue((ROOT / 'crates/daemon/tests' / f'{name}.rs').is_file(), name)

    def test_musl_daemon_tests_use_the_engine_native_target_and_population_modes(self):
        musl = self.lane('muslDaemonTests')
        native = re.search(r'private async nativeMuslTarget\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(native)
        body = musl
        self.assertIn('await dag.defaultPlatform()', native.group(1))
        self.assertIn('MUSL_NATIVE_TARGETS[', native.group(1))
        self.assertIn('throw new Error(MUSL_TARGET_UNSUPPORTED)', native.group(1))
        self.assertIn('await this.nativeMuslTarget()', body)
        self.assertNotIn('MUSL_LINT_TARGET', body)
        self.assertIn('${DAEMON_CACHE_PREFIX}-${target}-${DAEMON_TEST_CACHE}', body)
        self.assertIn(".withEnvVariable('CARGO_PROFILE_TEST_DEBUG', MUSL_DAEMON_TEST_DEBUG)", body)
        self.assertIn(".withEnvVariable('CARGO_PROFILE_TEST_STRIP', MUSL_DAEMON_TEST_STRIP)", body)
        self.assertIn('LANE_POPULATION_PLATFORM, target, MUSL_POPULATION_SOURCES.join(', body)
        self.assertIn("...MUSL_DAEMON_TESTS.flatMap(name => ['--test', name])", body)
        self.assertEqual(body.count('this.daemonArtifactTestArguments('), 2)
        self.assertIn("'--locked', '-p', DAEMON_PACKAGE", body)
        self.assertNotIn("'--profile'", body)
        self.assertIn('const capacity = await this.engineCapacity(source)', body)
        self.assertIn('sizeOptimizedTestJobs(sizeGate(capacity, cargoJobs).cargoJobs, capacity)', body)
        artifact = re.search(r'private daemonArtifactTestArguments\([^\n]*\n(.*?)\n  \}', self.text, re.DOTALL)
        self.assertIsNotNone(artifact)
        self.assertIn("'--locked', '-p', name", artifact.group(1))
        self.assertNotIn("'--profile'", artifact.group(1))
        cargo = (ROOT / 'Cargo.toml').read_text()
        self.assertRegex(cargo, r'\[profile\.test\.package\."\*"\]\nopt-level = 2\n')
        self.assertNotIn('[profile.release-test]', cargo)
        self.assertIn('lto = true', cargo.split('[profile.release]')[1].split('[')[0])
        self.assertIn("const LANE_POPULATION_PLATFORM = 'platform'", self.text)
        self.assertEqual(ts_constant_string(self.text, 'LANE_POPULATION_PLATFORM'), population.PLATFORM)

    def test_native_target_mapping_covers_exactly_the_musl_platforms(self):
        for target, platform in (('MUSL_TARGET_AARCH64', 'ENGINE_PLATFORM_ARM64'), ('MUSL_TARGET_X86_64', 'ENGINE_PLATFORM_AMD64')):
            with self.subTest(target=target):
                self.assertIn(f'[{target}]: {platform}', self.text)
                self.assertIn(f'[{platform}]: {target}', self.text)
        self.assertEqual(ts_constant_string(self.text, 'MUSL_TARGET_AARCH64'), 'aarch64-unknown-linux-musl')
        self.assertEqual(ts_constant_string(self.text, 'MUSL_TARGET_X86_64'), 'x86_64-unknown-linux-musl')

    def test_daemon_artifact_tests_are_platform_independent_and_run_per_package(self):
        packages = [ts_constant_string(self.text, 'DAEMON_ARTIFACT_SHARED_TYPES'), ts_constant_string(self.text, 'DAEMON_ARTIFACT_REMOTE')]
        self.assertEqual(ts_constant_string(self.text, 'DAEMON_ARTIFACT_TEST'), 'daemon_artifact')
        sources = [ROOT / 'crates/shared-types/tests/daemon_artifact.rs', ROOT / 'crates/providers/remote/tests/daemon_artifact.rs']
        parser = population.source_parser()
        for source in sources:
            with self.subTest(source=source.parent.parent.name):
                self.assertEqual(parser.target_tests(source, 'x86_64-unknown-linux-musl'), parser.target_tests(source, 'x86_64-unknown-linux-gnu'))
                self.assertGreater(len(parser.target_tests(source, 'x86_64-unknown-linux-musl')), 0)
                self.assertNotIn('target_env', source.read_text())
        self.assertEqual(packages, ['shared-types', 'providers-remote'])
        self.assertIn("['--test', 'shared_types_integration'", self.text)
        self.assertIn("['--test', DAEMON_ARTIFACT_TEST", self.text)
        self.assertIn("'-p', name, '--target', target, ...testArgs", self.text)

    def test_daemon_lifecycle_runs_the_unignored_fencing_fixture(self):
        native = self.lane('daemonLifecycleTests')
        self.assertIn("'-p', DAEMON_PACKAGE", native)
        self.assertIn("'--test', 'process'", native)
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

    def test_daemon_build_cross_compiles_validates_natively_and_probes_on_target(self):
        body = self.lane('daemonBuildBody')
        self.assertNotIn("'test'", body)
        self.assertNotIn('MUSL_GATED_TEST', body)
        self.assertIn('const nativeTarget = await this.nativeMuslTarget()', body)
        self.assertIn('this.muslContainer(source, nativeTarget, cache,', body)
        self.assertIn("'--bin', 'verify_daemon_bundle', '--target', nativeTarget]", body)
        self.assertIn("'install', '-D', `${CARGO_TARGET_PATH}/${nativeTarget}/${DAEMON_RELEASE_PROFILE}/verify_daemon_bundle`, DAEMON_VERIFY_TOOL]", body)
        self.assertIn("nativeBuilder.file(DAEMON_VERIFY_TOOL)", body)
        self.assertIn('this.muslCrossContainer(nativeBuilder, nativeTarget, target)', body)
        self.assertIn("cross ? 'zigbuild' : 'build'", body)
        self.assertIn("'--profile', DAEMON_RELEASE_PROFILE", body)
        built = body.index("cross ? 'zigbuild' : 'build'")
        copied = body.index("'cp', `${buildOutput}/${DAEMON_BINARY}`")
        self.assertLess(built, copied)
        runtime = body.split('const runtime =', 1)[1].split('const probeOutput =', 1)[0]
        validator = body.split('const validator =', 1)[1]
        checked = body.index("'python3', '/daemon_bundle.py'")
        probed = body.index("'timeout', DAEMON_PROBE_TIMEOUT_SECONDS, `/bundle/${DAEMON_BINARY}`")
        self.assertLess(copied, probed)
        self.assertLess(probed, checked)
        self.assertIn('dag.container({ platform: await dag.defaultPlatform() })', validator)
        self.assertIn('.withFile(\'/verify_daemon_bundle\', nativeBuilder.file(', validator)
        self.assertIn(".withDirectory('/bundle', builder.directory('/bundle'))", runtime)
        self.assertIn(".withDirectory(DAEMON_STAGED_BUNDLE, runtime.directory('/bundle'))", validator)
        self.assertLess(validator.index("'cp', '-R', DAEMON_STAGED_BUNDLE, '/bundle'"), validator.index("'python3', '/daemon_bundle.py'"))
        self.assertIn('const probeOutput = await runtime.stdout()', body)
        self.assertIn(".withFile('/probe.json', dag.directory().withNewFile('probe.json', probeOutput).file('probe.json'))", validator)
        self.assertIn("'/verify_daemon_bundle', '/probe.json'", validator)
        self.assertIn("return validator.directory('/bundle')", body)
        self.assertIn('platform: this.muslPlatform(target)', runtime)
        self.assertNotIn("'apk', 'add'", runtime)
        self.assertNotIn("'/daemon_bundle.py'", runtime)
        self.assertNotIn("'/verify_daemon_bundle'", runtime)
        self.assertEqual(runtime.count("'--probe'"), 1)
        self.assertNotIn("'--probe'", validator)
        cross = self.text.split('  private muslCrossContainer(', 1)[1].split('\n  }', 1)[0]
        self.assertIn('this.withMuslCFlags(container, target)', cross)
        self.assertIn('`CC_${targetEnvironment}`', cross)
        self.assertIn('`AR_${targetEnvironment}`', cross)
        platforms = re.search(r'^const MUSL_PLATFORMS: Record<string, Platform \| undefined> = \{(.*?)\}$', self.text, re.MULTILINE)
        self.assertIsNotNone(platforms)
        target_names = re.findall(r'\[(MUSL_TARGET_[A-Z0-9_]+)\]:', platforms.group(1))
        targets = [ts_constant_string(self.text, name) for name in target_names]
        self.assertGreaterEqual(len(targets), 2)
        self.assertEqual(len(targets), len(set(targets)))
        expected_linkers = {
            'aarch64-unknown-linux-musl': 'CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER',
            'x86_64-unknown-linux-musl': 'CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER',
        }
        self.assertEqual(set(targets), set(expected_linkers))
        self.assertIn("const targetEnvironment = target.replaceAll('-', '_')", cross)
        linker_bindings = re.findall(r"\.withEnvVariable\(`(CARGO_TARGET)_\$\{targetEnvironment\.toUpperCase\(\)\}(_LINKER)`, ([A-Z_]+)\)", cross)
        self.assertEqual(len(linker_bindings), 1)
        prefix, suffix, value = linker_bindings[0]
        self.assertEqual(value, 'DAEMON_ZIG_CC')
        linker_bindings = [
            f'{prefix}_{target.replace("-", "_").upper()}{suffix}'
            for target in targets
        ]
        self.assertEqual(len(linker_bindings), len(targets))
        self.assertEqual(linker_bindings, [expected_linkers[target] for target in targets])
        self.assertIn(".withEnvVariable('OPENSSL_NO_VENDOR', DAEMON_OPENSSL_VENDOR_ENABLED)", cross)
        self.assertNotIn('daemonBundle', self.text)

    def test_cross_compiler_wrapper_has_two_executable_lines_for_each_target(self):
        cross = self.text.split('  private muslCrossContainer(', 1)[1].split('\n  }', 1)[0]
        mapping = re.search(r'^const MUSL_ZIG_TARGETS:.*? = \{(.*?)\}$', self.text, re.MULTILINE)
        self.assertIsNotNone(mapping)
        targets = re.findall(r"\[(MUSL_TARGET_[A-Z0-9_]+)\]: '([^']+)'", mapping.group(1))
        self.assertGreater(len(targets), 0)
        wrappers = re.findall(
            r'\.withFile\(DAEMON_ZIG_CC, dag\.directory\(\)\.withNewFile\(DAEMON_ZIG_CC_FILE, `([^`]*)`\)\.file\(DAEMON_ZIG_CC_FILE\)\)', cross)
        self.assertEqual(len(wrappers), 1)
        self.assertIn("const DAEMON_ZIG_CC_FILE = 'zigcc-musl'", self.text)
        self.assertIn('const DAEMON_ZIG_CC = `/opt/zig/${DAEMON_ZIG_CC_FILE}`', self.text)
        self.assertIn("const DAEMON_ZIG_CC_MODE = '755'", self.text)
        for target_name, zig_target in targets:
            target = ts_constant_string(self.text, target_name)
            self.assertIn(target, ('aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl'))
            wrapper = wrappers[0].replace('${zigTarget}', zig_target)
            self.assertEqual(wrapper.splitlines(), [
                '#!/bin/sh',
                f'exec cargo-zigbuild zig cc -- -target {zig_target} "$@"',
            ])
            self.assertTrue(wrapper.endswith('\n'))

    def test_cross_compiler_wrapper_avoids_numeric_graphql_file_permissions(self):
        cross = self.text.split('  private muslCrossContainer(', 1)[1].split('\n  }', 1)[0]
        created = cross.index('.withFile(DAEMON_ZIG_CC, dag.directory().withNewFile(DAEMON_ZIG_CC_FILE,')
        executable = cross.index(".withExec(['chmod', DAEMON_ZIG_CC_MODE, DAEMON_ZIG_CC])")
        linker = cross.index('.withEnvVariable(`CC_${targetEnvironment}`, DAEMON_ZIG_CC)')
        self.assertLess(created, executable)
        self.assertLess(executable, linker)
        self.assertNotIn('.withNewFile(DAEMON_ZIG_CC,', cross)
        self.assertNotIn('permissions:', cross)
        self.assertIn("const DAEMON_ZIG_CC_MODE = '755'", self.text)

    def test_cross_tool_install_targets_the_native_triple_to_keep_proc_macros_dynamic(self):
        cross = self.text.split('  private muslCrossContainer(', 1)[1].split('\n  }', 1)[0]
        self.assertIn("'--version', CLI_ZIGBUILD_VERSION, '--target', nativeTarget, 'cargo-zigbuild']", cross)

    def test_ci_lane_runs_the_cross_serialization_spec(self):
        lane = self.lane('ciTests')
        self.assertIn("'ci/tests/daemon-cross.test.mjs'", lane)
        self.assertIn("'node', '--test', 'ci/tests/daemon-cross.test.mjs'", lane)
        self.assertIn("'ci/tests/cli-cross.test.mjs'", lane)
        self.assertIn("'node', '--test', 'ci/tests/cli-cross.test.mjs'", lane)
        self.assertIn("'ci/package.json'", lane)
        self.assertIn("'npm', 'install', '--prefix', 'ci'", lane)
        self.assertIn(".withExec(['node', '--test', 'ci/tests/daemon-cross.test.mjs'])\n        .withExec(['node', '--test', 'ci/tests/cli-cross.test.mjs']),\n      runId,", lane)

    def test_the_store_sql_lane_runs_the_schema_conformance_test(self):
        body = self.lane('storeSqlTests')
        self.assertIn("'--test', 'store_integration'", body)
        self.assertIn("'sql_schema_conformance::'", body)

    def test_review_contracts_builds_then_runs_each_contract_harness_once(self):
        body = self.lane('reviewContracts')
        self.assertIn("...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'", body)
        self.assertIn('...LANE_POPULATION, LANE_POPULATION_HEADERS', body)
        self.assertIn("'--locked', '-p', 'shared-types'", body)
        self.assertNotIn("'--no-run'", body)
        targets = re.findall(r"'--test', '(\w+)'", body)
        self.assertEqual(
            targets,
            [
                'shared_types_integration',
                'shared_errors_integration',
                'ngg_integration',
            ],
        )
        for module in ('local_review', 'repository_provider_link', 'lease_settlement',
                       'lease_settlement_error', 'pull_request_sync'):
            self.assertIn(f"'{module}::'", body)
        makefile = (ROOT / 'Makefile').read_text()
        target = re.search(r'\ntest-review-contracts:\n((?:\t[^\n]*\n)+)', makefile)
        self.assertIsNotNone(target)
        self.assertIn('test-review-contracts', makefile.split('GATED_TARGETS :=', 1)[1].split('\n', 1)[0])
        self.assertIn('review-contracts --source=.', target.group(1))

    def test_review_integration_lane_runs_each_failed_binary_with_population_guard(self):
        body = self.lane('reviewIntegrationTests')
        selected = re.findall(r"'--test', '(\w+)'", body)
        self.assertEqual(selected, ['git_engine_integration', 'providers_integration',
                                    'reconciliation', 'ngg_integration', 'store_integration'])
        self.assertEqual(body.count('LANE_POPULATION_HEADERS'), 6)
        self.assertEqual(body.count("'--no-fail-fast'"), 6)
        self.assertEqual(body.count("'--locked'"), 6)
        for module in [
            'local_pull_request', 'review_diff_evidence', 'providers_stack_retarget',
            'review_capture', 'repository_scope_coverage',
            'sql_migration_login_case', 'sql_migration_pull_request_inbox',
            'sql_migration_stack_operation_collapse', 'sql_migration_stack_persistence',
            'sql_migration_stack_step_resolution', 'sql_migration_stack_submission_actions',
            'sql_saved_pr_view_scope', 'sql_review_analysis', 'sql_migration_review_analysis',
        ]:
            with self.subTest(module=module):
                self.assertIn(f"'{module}::'", body)
        self.assertIn("'-p', 'ngg', '--lib'", body)
        makefile = (ROOT / 'Makefile').read_text()
        self.assertIn('test-review-integration:', makefile)
        self.assertIn('review-integration-tests --source=. --run-id="$(LANE_RUN_ID)"', makefile)

    def test_review_scale_lane_runs_measurement_with_population_guard(self):
        body = self.lane('reviewScaleTests')
        self.assertIn('LANE_POPULATION_EXPECTED_TEST_COUNT, REVIEW_SCALE_TEST_COUNT', body)
        self.assertIn("'--test', 'analysis_scale'", body)
        self.assertNotIn("'--ignored'", body)
        self.assertIn('records_authoritative_diff_for_bounded_review_inventory', body)
        makefile = (ROOT / 'Makefile').read_text()
        self.assertIn('test-review-scale:', makefile)
        self.assertIn('review-scale-tests --source=. --run-id="$(LANE_RUN_ID)"', makefile)

    def test_repository_lease_lane_compiles_once_and_derives_shards(self):
        body = self.lane('repositoryLeaseTests')
        self.assertEqual(body.count('.withExec('), 1)
        self.assertIn("SHARDED_CARGO_TESTS, 'prepare', LEASE_TEST_MANIFEST, 'lease'", body)
        self.assertIn('this.runPreparedTestShards(prepared, LEASE_TEST_MANIFEST, RUST_TEST_SHARDS, jobs)', body)
        self.assertIn('const count = Math.min(requestedCount, inventory.selectedBinaries)', self.text)
        self.assertNotIn('LEASE_TEST_SHARDS', self.text)
        self.assertIn(".withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', LEASE_TEST_MANIFEST, 'lease'])", self.text)

    def test_every_verify_lane_is_run_id_threaded(self):
        body = ts_source.function_body(self.text, ts_source.VERIFY_SIGNATURE)
        names = ts_source.lane_names(ROOT)
        self.assertGreater(len(names), 0)
        runners = ts_source.lane_runners(body)
        self.assertGreater(len(runners), 0)
        self.assertEqual(set(runners), set(names))
        self.assertIn(
            'let rust = this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs, CARGO_SHARDED_TEST_VOLUME)), runId)',
            body,
        )
        self.assertIn('const workspaceRust = (): Container => tests', body)
        self.assertIn("run: () => workspaceRust().withExec([...CARGO_SNAPSHOT, 'test'", body)
        self.assertEqual(runners.get('rust'),
                         'verifyLanes(rustSubLanes, { maxConcurrent: rustSubLanes.length, reportAll: true })')
        self.assertIn('const ciToolTests = (): Promise<string> => this.withLaneRunId(', body)
        self.assertIn("{ name: 'cargo', run: runRust }", body)
        self.assertIn('return verifyLanes([', body)
        self.assertIn("{ name: 'workspace', run: () => workspaceRust().stdout() }", body)
        self.assertIn("{ name: 'mcp', run: () => workspaceRust().withExec", body)
        self.assertIn("{ name: 'acceptance', run: () => acceptance.withEnvVariable", body)
        self.assertIn('maxConcurrent: 1, reportAll: true', body)
        for name, expression in runners.items():
            if name == 'rust':
                continue
            with self.subTest(lane=name):
                if name == 'repositoryLeaseTests':
                    self.assertEqual(expression, 'this.verifyRepositoryLeaseTests(source, runId, sizing.cargoJobs, repositoryLeaseRust)')
                    self.assertIn("repositoryLeaseRust = rust.withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', LEASE_TEST_MANIFEST, 'lease'])", body)
                    continue
                self.assertRegex(expression, r'^this\.\w+\(source, runId(?:, sizing\.cargoJobs)?\)$')
                called = re.match(r'^this\.(\w+)\(', expression)
                self.assertIsNotNone(called)
                if called.group(1).endswith('Body'):
                    self.assertIn('await this.fetchCargoRegistry(source)', ts_source.method_body(self.text, called.group(1)[:-4], follow=False))

    def test_every_verify_lane_wraps_its_container_with_run_id(self):
        names = ts_source.lane_names(ROOT)
        self.assertGreater(len(names), 0)
        body = ts_source.function_body(self.text, ts_source.VERIFY_SIGNATURE)
        runners = ts_source.lane_runners(body)
        self.assertEqual(set(runners), set(names))
        self.assertIn(
            'let rust = this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs, CARGO_SHARDED_TEST_VOLUME)), runId)',
            body,
        )
        checked = 1
        for name in names:
            if name == 'rust':
                continue
            with self.subTest(lane=name):
                if name == 'repositoryLeaseTests':
                    self.assertEqual(runners[name], 'this.verifyRepositoryLeaseTests(source, runId, sizing.cargoJobs, repositoryLeaseRust)')
                    self.assertIn("repositoryLeaseRust = rust.withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', LEASE_TEST_MANIFEST, 'lease'])", body)
                    checked += 1
                    continue
                method = re.fullmatch(r'this\.(\w+)\(source, runId(?:, sizing\.cargoJobs)?\)', runners[name])
                self.assertIsNotNone(method)
                lane_body = self.lane(method.group(1))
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
        required = ['tools/ci/lane_population.py', 'crates/daemon/tests/**', 'crates/providers/remote/tests/daemon_artifact.rs',
                    'tools/ci/**', 'ci/tests/**', 'ci/src/index.ts', 'ci/src/verify-lane-names.ts', 'Makefile',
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
