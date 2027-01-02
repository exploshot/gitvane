import ast
import importlib.util
import hashlib
import io
import json
import re
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'lane_population.py'
SPEC = importlib.util.spec_from_file_location('lane_population', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)
ROOT = MODULE_PATH.parents[2]
AARCH64_LINUX_AGENT_TEST_COUNT = 230
AARCH64_LINUX_AGENT_NAME_DIGEST = '548ee3ae6ed4e225181c4eaba1bca039c1a982b175a48d91607ead33c278c271'


LORE_SERVER_TESTS = (
    'a_push_arrives_whole_in_a_clone',
    'an_older_revision_of_a_clone_loads_only_what_is_opened',
    'history_past_the_first_revisions_is_loaded_when_it_is_asked_for',
    'a_clone_shows_both_lines_of_a_merge',
    'a_fetch_changes_no_file_no_mark_and_no_revision',
    'a_pull_keeps_local_changes_and_refuses_the_ones_in_its_way',
    'two_new_histories_are_never_joined_on_their_own',
    'a_push_killed_anywhere_is_finished_by_the_next_one',
    'a_pull_killed_anywhere_keeps_local_work_and_is_finished_by_the_next_one',
    'a_killed_clone_leaves_nothing_under_the_chosen_name',
    'a_silent_or_stopped_server_is_refused_in_time_and_changes_nothing',
    'a_connection_cut_during_a_push_is_refused_and_the_next_push_finishes',
    'a_full_server_is_refused_and_changes_nothing',
    'only_a_trusted_certificate_for_this_name_is_accepted',
    'a_protected_address_is_never_asked_in_clear_text',
    'a_missing_expired_or_weak_token_is_named_and_no_token_is_kept',
    'a_token_exchanged_for_one_repository_is_not_kept',
    'a_pull_never_writes_through_a_link_out_of_the_repository',
    'a_pull_that_brings_a_linked_repository_writes_nothing',
)
IGNORED_IN_OTHER_LANES = (
    *LORE_SERVER_TESTS, 'native_coordinator_forwarder', 'release_build_ignores_invalid_dev_override')
IGNORED_FUNCTION = re.compile(r'#\[ignore\b[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:async )?fn (\w+)')


def repin_module():
    path = MODULE_PATH.parent / 'repin.py'
    spec = importlib.util.spec_from_file_location('repin', path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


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


def running_output(path, names):
    body = ''.join(f'test {name} ... ok\n' for name in names)
    return f'     Running {path} (target/debug/deps/x-0)\nrunning {len(names)} tests\n{body}'


class LanePopulationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.repin = repin_module()
        cls.names_by_key = cls.repin.run_names(module)

    def test_repin_check_fails_on_a_stale_aarch64_lane_pin(self):
        repin = self.repin
        source = MODULE_PATH.read_text()
        stale = re.sub(r"(AARCH64_LINUX_CONSOLIDATED_TESTS = \{[^}]*?: )\d+",
                       r"\g<1>1", source)
        self.assertNotEqual(stale, source)
        with tempfile.TemporaryDirectory() as directory:
            lane_copy = Path(directory) / 'lane_population.py'
            lane_copy.write_text(stale)
            with mock.patch.object(repin, 'LANE_PATH', lane_copy), \
                    mock.patch.object(repin, 'run_names', return_value=self.names_by_key):
                updated = repin.updated_files(module)[lane_copy]
        self.assertNotEqual(updated, stale)
        self.assertEqual(
            repin.assignment_value(updated, 'AARCH64_LINUX_CONSOLIDATED_TESTS'),
            module.AARCH64_LINUX_CONSOLIDATED_TESTS)

    def test_gated_declaration_names_share_repin_parser(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'tests.rs'
            source.write_text('''
#[cfg_attr(feature = "extra", test)]
pub(crate) fn conditional() {}
#[test]
fn unconditional() {}
''')
            self.assertEqual(module.declared_test_names(source, set()), ['unconditional'])
            self.assertEqual(module.declared_test_names(source, {'extra'}), ['conditional', 'unconditional'])

    def test_agent_inventory_matches_every_target(self):
        main = MODULE_PATH.parents[2] / 'crates/agents/tests/agents/main.rs'
        cases = (
            ('x86_64-unknown-linux-gnu', module.CONSOLIDATED_TESTS['agents'][1],
             module.EXPECTED_NAME_DIGESTS['agents']),
            ('aarch64-apple-darwin', module.MACOS_CONSOLIDATED_TESTS['agents'],
             module.MACOS_NAME_DIGESTS['agents']),
            ('aarch64-unknown-linux-gnu', AARCH64_LINUX_AGENT_TEST_COUNT,
             AARCH64_LINUX_AGENT_NAME_DIGEST),
        )
        for triple, count, digest in cases:
            with self.subTest(triple=triple):
                names = module.source_parser().target_tests(main, triple)
                self.assertGreater(len(names), 0)
                self.assertEqual(len(names), len(set(names)))
                self.assertEqual(len(names), count)
                self.assertEqual(module.source_parser().digest(names, 'agents'), digest)

    def test_tools_ci_python_inventory_matches_pin(self):
        directory = Path(__file__).resolve().parent
        files = sorted(directory.glob('test_*.py'))
        names = sorted(
            node.name
            for file in files
            for node in ast.walk(ast.parse(file.read_text()))
            if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))
            and node.name.startswith('test_')
        )
        self.assertGreater(len(files), 0)
        self.assertGreater(len(names), 0)
        self.assertIn('test_bundles_above_32_mib_verify_digest_and_issue_advice_after_each_copy', names)
        self.assertIn('test_corrupted_large_staged_bundle_returns_actual_digest_in_guest_refusal', names)
        self.assertEqual(len(names), module.TOOLS_CI_TEST_COUNT)
        self.assertEqual(
            hashlib.sha256('\n'.join(names).encode()).hexdigest(),
            module.TOOLS_CI_TEST_DIGEST,
        )

    def test_top_level_test_files_are_reachable_from_a_test_target(self):
        root = Path(__file__).resolve().parents[3]

        def reachable_from(entry, seen):
            entry = entry.resolve()
            if entry in seen or entry.is_dir():
                return
            seen.add(entry)
            for relative in re.findall(r'#\[path = "([^"]+)"\]', entry.read_text()):
                reachable_from(entry.parent / relative, seen)

        crates = [
            manifest.parent
            for manifest in sorted((root / 'crates').rglob('Cargo.toml'))
            if 'autotests = false' in manifest.read_text()
        ]
        self.assertGreater(len(crates), 0)
        checked = 0
        for crate in crates:
            seen = set()
            for target in tomllib.loads((crate / 'Cargo.toml').read_text()).get('test', []):
                reachable_from(crate / target['path'], seen)
            files = sorted((crate / 'tests').glob('*.rs'))
            orphans = [file.name for file in files if file.resolve() not in seen]
            self.assertEqual(orphans, [], crate.name)
            checked += len(files)
        self.assertGreater(checked, 0)

    def test_every_ignored_test_is_pinned(self):
        sources = [file.read_text() for file in (ROOT / 'crates').rglob('*.rs')]
        found = [name for source in sources for name in IGNORED_FUNCTION.findall(source)]
        pinned = [
            name.rsplit('::', 1)[-1]
            for names in module.EXPECTED_IGNORED_TESTS.values() for name in names
        ]
        attributes = sum(len(re.findall(r'^\s*#\[ignore\b', source, re.MULTILINE)) for source in sources)
        self.assertEqual(len(found), attributes)
        self.assertEqual(sorted(found), sorted([*pinned, *IGNORED_IN_OTHER_LANES]))

    def test_consolidated_population_uses_only_the_approved_targets(self):
        identities = set(module.CONSOLIDATED_TESTS)
        identities.update(f'{package}/{target}' for package, target, _ in module.ADDITIONAL_TESTS)
        self.assertEqual(set(module.EXPECTED_NAME_DIGESTS), identities)
        requests = module.consolidated_requests()
        self.assertEqual(len(requests), len(module.CONSOLIDATED_TESTS) + len(module.FILTERED_TESTS) + len(module.ADDITIONAL_TESTS))

    def write_manifests(self, directory, binaries=None):
        workspace = [
            {'package': package, 'target': target, 'executable': f'/x/{target}', 'cwd': '/c'}
            for package, target, _, _ in module.consolidated_requests()
        ] if binaries is None else binaries
        path = Path(directory) / 'workspace.json'
        path.write_text(json.dumps({'binaries': workspace}))
        return [str(path)]

    def test_consolidated_lists_prepared_executables_without_invoking_cargo(self):
        requests = module.consolidated_requests()
        listed = []

        def listing(manifest, package, target):
            listed.append((package, target))
            return f'{target}::one: test\n\n1 test, 0 benchmarks\n'

        with tempfile.TemporaryDirectory() as directory:
            paths = self.write_manifests(directory)
            with mock.patch.object(module, 'prepared_listing', side_effect=listing):
                with mock.patch.object(module, 'assert_discovered') as checked:
                    with mock.patch.object(module, 'cargo') as cargo:
                        module.consolidated(paths[0])
        cargo.assert_not_called()
        self.assertEqual(checked.call_count, len(requests))
        self.assertEqual(len(listed), len(requests))
        skipped = [call for call in checked.call_args_list if call.args[4] is not None]
        self.assertEqual(len(skipped), len(module.FILTERED_TESTS))
        self.assertGreater(len(skipped), 0)

    def test_a_missing_or_ambiguous_prepared_executable_fails_loudly(self):
        entry = {'package': 'sample', 'target': 'alpha', 'executable': '/src/target/debug/deps/alpha', 'cwd': '/c'}
        with self.assertRaisesRegex(ValueError, '0 prepared test executables'):
            module.prepared_listing({'binaries': []}, 'sample', 'alpha')
        with self.assertRaisesRegex(ValueError, '2 prepared test executables'):
            module.prepared_listing({'binaries': [entry, dict(entry, executable='/x/other')]}, 'sample', 'alpha')

    def test_prepared_listing_runs_the_private_copy_and_reports_its_failure(self):
        entry = {'package': 'sample', 'target': 'alpha', 'executable': '/src/target/debug/deps/alpha', 'cwd': '/c'}
        done = mock.Mock(returncode=0, stdout='a: test\n', stderr='')
        with mock.patch.object(module.subprocess, 'run', return_value=done) as run:
            self.assertEqual(module.prepared_listing({'mode': 'workspace', 'binaries': [entry]}, 'sample', 'alpha'), 'a: test\n')
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0],
                         [str(module.COPY_ROOT / 'workspace/debug/deps/alpha'), '--list'])
        self.assertEqual(run.call_args.kwargs['cwd'], '/c')
        failed = mock.Mock(returncode=3, stdout='', stderr='boom')
        with mock.patch.object(module.subprocess, 'run', return_value=failed):
            with self.assertRaisesRegex(ValueError, 'exited 3'):
                module.prepared_listing({'mode': 'workspace', 'binaries': [entry]}, 'sample', 'alpha')

    def test_an_empty_listing_fails_the_population_check(self):
        with self.assertRaisesRegex(ValueError, 'expected 2 discovered tests'):
            module.assert_discovered('sample', 'alpha', 2, '\n0 tests, 0 benchmarks\n')

    def test_skip_filters_names_like_libtest_and_recounts(self):
        listing = 'a::keep: test\nb::drop_me: test\n\n2 tests, 0 benchmarks\n'
        filtered = module.skipped_listing(listing, 'drop_me')
        self.assertEqual(module.DISCOVERED_TEST.findall(filtered), ['a::keep'])
        self.assertEqual(module.DISCOVERED_SUMMARY.findall(filtered), [('1', '0')])

    def test_restored_inventory_requires_every_original_test(self):
        names = [f'commit_row_actions::{name}' for name in module.RESTORED_COMMIT_ROW_TESTS]
        module.assert_restored_commit_row_tests(names)
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests(names[1:])

    def test_gitvane_cli_inventory_descends_nested_test_modules(self):
        spec = importlib.util.spec_from_file_location('repin_for_nested_cli_inventory', MODULE_PATH.with_name('repin.py'))
        self.assertIsNotNone(spec)
        self.assertIsNotNone(spec.loader)
        repin = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(repin)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'main.rs').write_text('#[path = "child.rs"] mod child;')
            (root / 'child.rs').write_text('mod nested { #[test] fn counted() {} }')
            self.assertEqual(repin.source_tests(root / 'main.rs'), ['child::nested::counted'])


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
                self.assertEqual(module.selected_units(list(arguments)), expected)

    def test_rejects_selections_it_cannot_count(self):
        cases = [[], ['-p', 'store'], ['--all-targets'], ['--tests'], ['--bins'],
                 ['--benches'], ['--examples'], ['--test'], ['--test', '--locked']]
        for arguments in cases:
            with self.subTest(arguments=arguments), self.assertRaises(ValueError):
                module.selected_units(arguments)


class Headers(unittest.TestCase):
    def test_accepts_a_run_whose_binaries_all_reported(self):
        run = launcher(harness([15, 20, 30]))
        module.headers(['--lib', '--test', 'a', '--test', 'b'], run)
        self.assertEqual(len(run.calls), 1)
        self.assertEqual(run.calls[0][1:4], [module.SNAPSHOT, 'test', '--lib'])

    def test_singular_population_passes_and_reordered_zero_names_actual_harness(self):
        output = ('     Running tests/dependency_boundary.rs (target/debug/deps/dependency_boundary-123)\n'
                  'running 1 test\n'
                  '     Running tests/ssh_owned_process.rs (target/debug/deps/ssh_owned_process-456)\n'
                  'running 0 tests\n')
        with self.assertRaises(ValueError) as failure:
            module.headers(['--test', 'ssh_owned_process', '--test', 'dependency_boundary'], launcher(output))
        self.assertIn('ssh_owned_process.rs', str(failure.exception))
        self.assertNotIn('dependency_boundary', str(failure.exception))
        module.headers(['--test', 'dependency_boundary'], launcher(output.split('     Running tests/ssh_owned_process.rs')[0]))

    def test_a_cache_replay_that_reprints_one_binary_fails(self):
        replays = [harness([15]), harness([]), harness([15, 20])]
        for stdout in replays:
            with self.subTest(stdout=stdout), self.assertRaises(ValueError):
                module.headers(['--lib', '--test', 'a', '--test', 'b'], launcher(stdout))

    def test_an_all_empty_population_fails_even_when_every_binary_reported(self):
        with self.assertRaises(ValueError):
            module.headers(['--lib', '--test', 'a'], launcher(harness([0, 0])))

    def test_a_nonzero_cargo_exit_fails(self):
        with self.assertRaises(ValueError):
            module.headers(['--lib'], launcher(harness([3]), 101))


class Gated(unittest.TestCase):
    def source(self, text):
        handle = tempfile.NamedTemporaryFile('w', suffix='.rs', delete=False)
        handle.write(text)
        handle.close()
        self.addCleanup(Path(handle.name).unlink)
        return handle.name

    def test_passes_when_the_target_produces_a_matching_compiler_artifact(self):
        source = self.source('#[tokio::test]\nasync fn a() {}\n#[test]\nfn b() {}\n')
        run = launcher(diagnostic_message() + artifact_message(source))
        module.gated(source, ['--all-targets'], run)
        self.assertEqual(run.calls[0][1:3], [module.SNAPSHOT, 'clippy'])

    def test_a_cfg_excluded_target_that_never_compiles_fails(self):
        source = self.source('#[tokio::test]\nasync fn a() {}\n#[test]\nfn b() {}\n')
        for output in ('', artifact_message('/src/crates/daemon/tests/other.rs')):
            with self.subTest(output=output), self.assertRaises(ValueError):
                module.gated(source, ['--all-targets'], launcher(output))

    def test_a_nonzero_clippy_exit_fails(self):
        source = self.source('#[test]\nfn a() {}\n')
        run = launcher(artifact_message(source), status=101)
        with self.assertRaises(ValueError):
            module.gated(source, ['--all-targets'], run)

    def test_a_source_without_test_attributes_fails_before_running_cargo(self):
        source = self.source('fn helper() {}\n')
        run = launcher('')
        with self.assertRaises(ValueError):
            module.gated(source, ['--all-targets'], run)
        self.assertEqual(run.calls, [])


class TargetPlatform(unittest.TestCase):
    MUSL = 'x86_64-unknown-linux-musl'
    GNU = 'x86_64-unknown-linux-gnu'
    SOURCES = ('crates/daemon/tests/prepare_bootstrap.rs', 'crates/daemon/tests/ssh_owned_process.rs')

    def declared(self, source, triple):
        return module.source_parser().target_tests(ROOT / source, triple)

    def output(self, triple):
        return ''.join(running_output(source, self.declared(source, triple)) for source in self.SOURCES)

    def run_platform(self, output, triple=None):
        sources = [str(ROOT / source) for source in self.SOURCES]
        arguments = ['--locked', '--test', 'prepare_bootstrap', '--test', 'ssh_owned_process']
        module.target_platform(triple or self.MUSL, sources, arguments, launcher(output))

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


if __name__ == '__main__':
    unittest.main()
