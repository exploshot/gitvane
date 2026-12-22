import ast
import hashlib
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
import tempfile
import time
import tomllib
import unittest
from process_bounds import PROCESS_START_SECONDS

SCRIPT = Path(__file__).resolve().parents[1] / 'cargo_snapshot.py'
REPO_ROOT = SCRIPT.parents[2]
INVALID_FUTURE_MTIME_OFFSET_NS = 24 * 60 * 60 * 1_000_000_000
SILENCE_SAMPLE_SECONDS = 0.5
PIPE_READ_BYTES = 4096
POLL_INTERVAL_SECONDS = 0.05
LEGACY_JOURNAL_VERSION = 1
JOURNAL_VERSION = 2
UNKNOWN_JOURNAL_VERSIONS = (0, 3, '2', True, 2.0, None)
FAKE_CARGO = '''#!/usr/bin/env python3
import json, os, pathlib, sys
root = pathlib.Path.cwd()
args = sys.argv[1:]
options = args[1:args.index('--')] if '--' in args else args[1:]
def option(name, default=None):
    if name in options:
        return options[options.index(name) + 1]
    for argument in options:
        if argument.startswith(name + '='):
            return argument.split('=', 1)[1]
    return default
profile = option('--profile', 'release' if '--release' in options or '-r' in options or args[0] == 'bench' else 'dev')
triple = option('--target', os.environ.get('CARGO_BUILD_TARGET'))
artifact = root / 'target'
if triple:
    artifact = artifact / triple
if profile != 'dev':
    artifact = artifact / profile
artifact = artifact / 'artifact'
if '--unit-graph' in args:
    sys.exit(1)
with (root / 'calls.jsonl').open('a') as log:
    log.write(json.dumps(args) + '\\n')
if args[0] == 'metadata':
    if os.environ.get('FAIL_METADATA'):
        sys.exit(2)
    workspace_members = ['ngg', 'shared-types']
    packages = [
        {'id': 'ngg', 'name': 'ngg', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'crates' / 'app' / 'Cargo.toml')},
        {'id': 'shared-types', 'name': 'shared-types', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'crates' / 'shared-types' / 'Cargo.toml')} ,
        {'id': 'vendor', 'name': 'vendor', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'vendor' / 'fixture' / 'Cargo.toml')},
        {'name': 'registry-dependency', 'version': '1.0.0', 'source': 'registry+fixture'},
    ]
    if os.environ.get('FAKE_GIT_ENGINE'):
        workspace_members.append('git-engine')
        packages.append({'id': 'git-engine', 'name': 'git-engine', 'version': '1.0.0',
                         'source': None, 'manifest_path': str(root / 'crates' / 'git-engine' / 'Cargo.toml')})
    dropped = os.environ.get('DROP_PACKAGE')
    if dropped:
        workspace_members = [member for member in workspace_members if member != dropped]
        packages = [package for package in packages if package.get('id') != dropped]
    print(json.dumps({'workspace_members': workspace_members, 'packages': packages}))
elif args[0] == 'clean':
    tag = root / 'target' / 'CACHEDIR.TAG'
    if not tag.is_file() or not tag.read_bytes().startswith(b'Signature: 8a477f597d28d172789f06886806bc55'):
        sys.exit(101)
    if os.environ.get('FAIL_CLEAN'):
        sys.exit(4)
    artifact.unlink(missing_ok=True)
    if 'git-engine' in args:
        (root / 'target' / 'debug' / 'gitvane-structural-helper').unlink(missing_ok=True)
else:
    artifact.parent.mkdir(parents=True, exist_ok=True)
    if not artifact.exists():
        artifact.write_text((root / 'crates' / 'shared-types' / 'lib.rs').read_text())
    if args[0] == 'build' and option('--bin') == 'gitvane-structural-helper':
        helper = root / 'target' / 'debug' / 'gitvane-structural-helper'
        helper.parent.mkdir(parents=True, exist_ok=True)
        helper.write_text('fixture helper')
    if args[0] == 'test' and os.environ.get('REQUIRE_HELPER'):
        if not (root / 'target' / 'debug' / 'gitvane-structural-helper').is_file():
            sys.exit(5)
    if '--message-format=json-render-diagnostics' in args:
        for name in json.loads(os.environ.get('FAKE_ARTIFACTS', '[]')):
            print(json.dumps({'reason': 'compiler-artifact', 'target': {'name': name}}), flush=True)
    if args[0] == 'test' and '--no-run' not in args and os.environ.get('HANG_TEST'):
        (root / 'test-started').touch()
        print('fake test started', file=sys.stderr, flush=True)
        import time
        time.sleep(30)
    if args[0] == 'test' and '--no-run' not in args and os.environ.get('FAKE_TEST_BINARY'):
        print('    Finished `test` profile [unoptimized] target(s) in 0.01s', file=sys.stderr, flush=True)
        for name in ('sample-123', 'other-456'):
            print(f'     Running target/debug/deps/{name} (target/debug/deps/{name})', file=sys.stderr, flush=True)
            print('running 1 test', flush=True)
            print('test sample ... ok', flush=True)
            print('test result: ok. 1 passed; 0 failed', flush=True)
    if os.environ.get('FAIL_BUILD'):
        sys.exit(3)
'''


class CargoSnapshotTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'Cargo.toml').write_text('[workspace]\nmembers = []\n')
        source = self.root / 'crates' / 'shared-types'
        source.mkdir(parents=True)
        (source / 'Cargo.toml').write_text('[package]')
        (self.root / 'crates' / 'app').mkdir()
        (self.root / 'crates' / 'app' / 'Cargo.toml').write_text('[package]')
        vendor = self.root / 'vendor' / 'fixture'
        vendor.mkdir(parents=True)
        (vendor / 'Cargo.toml').write_text('[package]')
        self.vendor = vendor / 'lib.rs'
        self.vendor.write_text('vendor version A')
        self.source = source / 'lib.rs'
        self.source.write_text('version A')
        binary = self.root / 'bin'
        binary.mkdir()
        cargo = binary / 'cargo'
        cargo.write_text(FAKE_CARGO)
        cargo.chmod(0o755)
        self.env = dict(os.environ, PATH=str(binary) + os.pathsep + os.environ['PATH'])
        self.env.pop('CARGO_TARGET_DIR', None)
        self.env.pop('CARGO_BUILD_TARGET', None)
        self.env['CARGO_HOME'] = str(self.root / 'cargo-home')
        self.env['NGG_CARGO_CACHE_TARGET'] = str(self.root / 'target')

    def run_cargo(self, succeeds=True, arguments=None, **environment):
        if arguments is None:
            arguments = ['check', '--workspace']
        result = subprocess.run([sys.executable, str(SCRIPT), *arguments], cwd=self.root,
                                env=dict(self.env, **environment), capture_output=True, text=True)
        self.assertEqual(result.returncode == 0, succeeds, result.stderr)
        return self.calls()

    def test_cli_integration_rebuilds_sidecar_after_clean_under_snapshot_lock(self):
        git_engine = self.root / 'crates' / 'git-engine'
        git_engine.mkdir()
        (git_engine / 'Cargo.toml').write_text('[package]')
        source = git_engine / 'lib.rs'
        source.write_text('first revision')
        helper = self.root / 'target' / 'debug' / 'gitvane-structural-helper'
        self.run_cargo(arguments=[
            'build', '--locked', '-p', 'git-engine', '--bin', 'gitvane-structural-helper',
        ], FAKE_GIT_ENGINE='1')
        self.assertTrue(helper.is_file())
        source.write_text('second revision')
        before = len(self.calls())
        calls = self.run_cargo(arguments=[
            'test', '--locked', '-p', 'gitvane-cli', '--test', 'gitvane_cli_integration',
        ], FAKE_GIT_ENGINE='1', REQUIRE_HELPER='1')[before:]
        self.assertEqual([call[0] for call in calls], ['metadata', 'clean', 'build', 'test'])
        self.assertIn('git-engine', calls[1])
        self.assertEqual(calls[2], [
            'build', '--locked', '--profile', 'dev', '-p', 'git-engine',
            '--bin', 'gitvane-structural-helper',
        ])
        self.assertTrue(helper.is_file())
        before = len(self.calls())
        calls = self.run_cargo(arguments=[
            'test', '--locked', '-p', 'shared-types', '--test', 'shared_types_integration',
        ], FAKE_GIT_ENGINE='1')[before:]
        self.assertEqual([call[0] for call in calls], ['metadata', 'test'])

    def test_build_reports_each_compiler_artifact_before_warm_build(self):
        expected = ['first', 'second', 'third']
        result = subprocess.run([sys.executable, str(SCRIPT), 'build', '--workspace'],
                                cwd=self.root, env=dict(self.env, FAKE_ARTIFACTS=json.dumps(expected)),
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        progress = [line for line in result.stderr.splitlines()
                    if line.startswith('cargo snapshot: artifact ')]
        self.assertEqual(progress, [f'cargo snapshot: artifact {name}' for name in expected])
        builds = [call for call in self.calls() if call[0] == 'build']
        self.assertEqual(builds, [
            ['build', '--workspace', '--message-format=json-render-diagnostics'],
            ['build', '--workspace'],
        ])
        for arguments in (['test', '--workspace', '--no-run'],
                          ['test', '--workspace', '--', '--list']):
            with self.subTest(arguments=arguments):
                before = len(self.calls())
                self.run_cargo(arguments=arguments)
                invoked = [call for call in self.calls()[before:] if call[0] == 'test']
                self.assertEqual(invoked, [arguments])

    def test_running_test_uses_one_cargo_invocation_and_tracks_ordered_binaries(self):
        profile = tomllib.loads((REPO_ROOT / 'Cargo.toml').read_text())['profile']['test']
        self.assertEqual(profile['opt-level'], 0)
        self.assertEqual(profile['debug'], 0)
        self.assertIs(profile['incremental'], False)
        self.assertEqual(profile['codegen-units'], 256)
        self.assertIn(profile['package']['*']['opt-level'], (2, 3))
        process = subprocess.Popen(
            [sys.executable, str(SCRIPT), 'test', '--workspace', '--', '--skip', 'root-only'],
            cwd=self.root, env=dict(self.env, HANG_TEST='1'),
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        observed = b''
        try:
            deadline = time.monotonic() + PROCESS_START_SECONDS
            while b'fake test started\n' not in observed and time.monotonic() < deadline:
                ready, _, _ = select.select([process.stdout], [], [], 0.1)
                chunk = os.read(process.stdout.fileno(), PIPE_READ_BYTES) if ready else None
                if chunk:
                    observed += chunk
                elif process.poll() is not None:
                    break
            self.assertTrue((self.root / 'test-started').exists(), observed.decode(errors='replace'))
            self.assertIn(b'fake test started\n', observed)
            ready, _, _ = select.select([process.stdout], [], [], SILENCE_SAMPLE_SECONDS)
            self.assertFalse(ready, 'Snapshot produced progress while the test process was silent')
        finally:
            if process.poll() is None:
                try:
                    os.killpg(process.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
            stdout, stderr = process.communicate(timeout=PROCESS_START_SECONDS)
        self.assertEqual(stdout, b'')
        tests = [call for call in self.calls() if call[0] == 'test']
        self.assertEqual(tests, [['test', '--workspace', '--', '--skip', 'root-only']])
        measured = subprocess.run([sys.executable, str(SCRIPT), 'test', '--workspace'],
                                  cwd=self.root, env=dict(self.env, FAKE_TEST_BINARY='1'),
                                  capture_output=True, text=True)
        self.assertEqual(measured.returncode, 0, measured.stderr)
        self.assertEqual(measured.stdout.count('test result: ok. 1 passed; 0 failed'), 2)
        events = [json.loads(line.removeprefix('cargo snapshot: '))
                  for line in measured.stderr.splitlines() if line.startswith('cargo snapshot: {')]
        named = [event for event in events if event['event'] == 'test_binary_done']
        self.assertEqual([event['binary'] for event in named],
                         ['target/debug/deps/sample-123', 'target/debug/deps/other-456'])
        self.assertTrue(all(event['run_elapsed_s'] >= 0 for event in named))
        self.assertEqual(len([event for event in events if event['event'] == 'cargo_compile_done']), 1)
        completed = [event for event in events if event['event'] == 'cargo_done']
        self.assertEqual(len(completed), 1)
        self.assertGreaterEqual(completed[0]['command_elapsed_s'],
                                sum(event['run_elapsed_s'] for event in named))
        self.assertEqual([call for call in self.calls() if call[0] == 'test'][-1],
                         ['test', '--workspace'])

    def unit_set_states(self, arguments):
        result = subprocess.run([sys.executable, str(SCRIPT), *arguments], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        events = [json.loads(line.removeprefix('cargo snapshot: ')) for line in result.stderr.splitlines()
                  if line.startswith('cargo snapshot: {')]
        return [(event['set'], event['state']) for event in events if event['event'] == 'test_unit_set']

    def test_test_unit_set_is_cold_until_a_test_run_warms_it_and_no_run_counts(self):
        selection = ['test', '-p', 'ngg', '--lib']
        cold = self.unit_set_states([*selection, '--no-run'])
        self.assertEqual(len(cold), 1)
        self.assertEqual(cold[0][1], 'cold')
        self.assertEqual(self.unit_set_states(selection), [(cold[0][0], 'warm')])
        self.assertEqual(self.unit_set_states([*selection, '--', '--skip', 'x']), [(cold[0][0], 'warm')])

    def cache_states(self):
        result = subprocess.run([sys.executable, str(SCRIPT), 'check', '--workspace'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        return [json.loads(line.removeprefix('cargo snapshot: ')) for line in result.stderr.splitlines()
                if '"event": "cache_state"' in line]

    def test_cache_state_counts_the_dependency_artifacts_a_cut_off_build_left_behind(self):
        cold = self.cache_states()
        self.assertEqual([state['dependency_artifacts'] for state in cold], [0])
        deps = self.root / 'target' / 'debug' / 'deps'
        deps.mkdir(parents=True)
        left = ['libserde-1.rlib', 'libserde-1.rmeta', 'libsyn-2.rlib', 'libserde_derive-3.so',
                'libthiserror_impl-4.dylib']
        for name in [*left, 'serde-1.d']:
            (deps / name).write_text('')
        warm = self.cache_states()
        self.assertEqual([state['dependency_artifacts'] for state in warm], [len(left)])

    def test_another_test_selection_is_cold_and_the_first_stays_warm(self):
        first = self.unit_set_states(['test', '-p', 'ngg', '--lib'])
        other = self.unit_set_states(['test', '-p', 'shared-types', '--lib'])
        self.assertEqual(other[0][1], 'cold')
        self.assertNotEqual(first[0][0], other[0][0])
        self.assertEqual(self.unit_set_states(['test', '-p', 'ngg', '--lib']), [(first[0][0], 'warm')])
        marker = json.loads((self.root / 'target/.gitvane-source-v2').read_text())
        recorded = [scope['test_sets'] for scope in marker['scopes'].values()]
        self.assertEqual(recorded, [sorted([first[0][0], other[0][0]])])

    def test_a_source_change_makes_the_unit_set_cold_again_and_builds_report_none(self):
        selection = ['test', '-p', 'ngg', '--lib']
        self.unit_set_states(selection)
        self.source.write_text('version B')
        self.assertEqual(self.unit_set_states(selection)[0][1], 'cold')
        self.assertEqual(self.unit_set_states(['build', '--workspace']), [])

    def calls(self):
        calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
        self.assertGreaterEqual(len(calls), 1)
        return calls

    def clean_count(self):
        return sum(call[0] == 'clean' for call in self.calls())

    def stabilizing_run(self):
        result = subprocess.run([sys.executable, str(SCRIPT), 'check', '--workspace'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        events = [json.loads(line.removeprefix('cargo snapshot: '))
                  for line in result.stderr.splitlines() if line.startswith('cargo snapshot: {')]
        names = [event['event'] for event in events]
        self.assertLess(names.index('mtimes_stabilized'), names.index('cargo_start'))
        return events[names.index('mtimes_stabilized')]

    def source_entries(self):
        directories = [self.root / 'crates', self.source.parent, self.root / 'crates' / 'app',
                       self.root / 'vendor', self.vendor.parent]
        files = [self.root / 'Cargo.toml', self.source, self.source.parent / 'Cargo.toml',
                 self.root / 'crates' / 'app' / 'Cargo.toml', self.vendor, self.vendor.parent / 'Cargo.toml']
        return directories + files

    def test_mtimes_follow_content_across_fresh_copies(self):
        entries = self.source_entries()
        first = self.stabilizing_run()
        self.assertEqual(first['entries'], len(entries))
        self.assertEqual(first['restamped'], len(entries))
        stable = {path: path.stat().st_mtime_ns for path in entries}
        fresh_copy_ns = max(stable.values()) + 10**9
        for path in entries:
            os.utime(path, ns=(fresh_copy_ns, fresh_copy_ns))
        unchanged = self.stabilizing_run()
        self.assertEqual((unchanged['entries'], unchanged['restamped'], unchanged['touched']),
                         (len(entries), 0, len(entries)))
        self.assertEqual({path: path.stat().st_mtime_ns for path in entries}, stable)
        settled = self.stabilizing_run()
        self.assertEqual((settled['entries'], settled['restamped'], settled['touched']),
                         (len(entries), 0, 0))
        self.assertGreaterEqual(settled['fingerprint_s'], 0)
        self.assertGreaterEqual(settled['utime_s'], 0)
        self.assertEqual({path: path.stat().st_mtime_ns for path in entries}, stable)
        self.source.write_text('version B')
        added = self.vendor.parent / 'added.rs'
        added.write_text('added input')
        changed = self.stabilizing_run()
        self.assertEqual(changed['entries'], len(entries) + 1)
        self.assertEqual(changed['restamped'], 3)
        for path in (self.source, self.vendor.parent, added):
            self.assertGreater(path.stat().st_mtime_ns, stable.get(path, 0), path)
        for path in set(entries) - {self.source, self.vendor.parent}:
            self.assertEqual(path.stat().st_mtime_ns, stable[path], path)

    def test_malformed_mtime_ledger_refuses_before_cargo(self):
        self.run_cargo()
        ledger = self.root / 'target' / '.gitvane-mtimes-v1'
        self.assertTrue(ledger.is_file())
        recorded = json.loads(ledger.read_text())
        self.assertGreater(len(recorded['entries']), 0)
        digest, mtime_ns = recorded['entries']['Cargo.toml']
        calls = self.calls()
        cases = {
            'missing mtime': [digest],
            'short digest': [digest[:-1], mtime_ns],
            'long digest': [digest + '0', mtime_ns],
            'uppercase digest': ['A' + digest[1:], mtime_ns],
            'nonhex digest': ['g' + digest[1:], mtime_ns],
            'negative mtime': [digest, -1],
            'future mtime': [digest, time.time_ns() + INVALID_FUTURE_MTIME_OFFSET_NS],
            'boolean mtime': [digest, True],
            'fractional mtime': [digest, 1.5],
        }
        for name, entry in cases.items():
            with self.subTest(name=name):
                ledger.write_text(json.dumps({'version': 1, 'entries': {'Cargo.toml': entry}}))
                result = subprocess.run([sys.executable, str(SCRIPT), 'check', '--workspace'],
                                        cwd=self.root, env=self.env, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('mtime ledger has a malformed entry', result.stderr)
                self.assertEqual(self.calls(), calls)

    def test_symlinked_directory_content_change_is_refused_before_cargo(self):
        self.run_cargo()
        calls = self.calls()
        linked_source = self.root / 'linked-source'
        linked_source.mkdir()
        content = linked_source / 'lib.rs'
        content.write_text('version A')
        link = self.source.parent / 'linked'
        link.symlink_to(linked_source, target_is_directory=True)
        for version in ('version A', 'version B'):
            with self.subTest(version=version):
                content.write_text(version)
                result = subprocess.run([sys.executable, str(SCRIPT), 'check', '--workspace'],
                                        cwd=self.root, env=self.env, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('Cargo source directory must not be a symlink:', result.stderr)
                self.assertIn('crates/shared-types/linked', result.stderr)
                self.assertEqual(self.calls(), calls)

    def test_symlinked_source_root_is_refused_before_cargo(self):
        self.run_cargo()
        calls = self.calls()
        source_root = self.root / 'crates' / 'app'
        relocated = self.root / 'relocated-app'
        source_root.rename(relocated)
        source_root.symlink_to(relocated, target_is_directory=True)
        result = subprocess.run([sys.executable, str(SCRIPT), 'check', '--workspace'],
                                cwd=self.root, env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Cargo source directory must not be a symlink: crates/app', result.stderr)
        self.assertEqual(self.calls(), calls)

    def test_finder_metadata_does_not_clean_but_vendor_source_and_build_script_do(self):
        self.run_cargo()
        initial_cleans = self.clean_count()
        self.assertGreater(initial_cleans, 0)
        metadata = self.vendor.parent / '.DS_Store'
        for content in ('finder layout A', 'finder layout B'):
            metadata.write_text(content)
            self.run_cargo()
            self.assertEqual(self.clean_count(), initial_cleans)
        metadata.unlink()
        self.run_cargo()
        self.assertEqual(self.clean_count(), initial_cleans)
        changed = 0
        for source in (self.vendor, self.vendor.parent / 'build.rs'):
            source.write_text('changed compiler input')
            calls = self.run_cargo()
            changed += 1
            self.assertEqual(self.clean_count(), initial_cleans + changed)
            clean = [call for call in calls if call[0] == 'clean'][-1]
            self.assertIn('vendor', clean)
        self.assertGreater(changed, 0)

    def test_diagnostics_explain_invalidation_without_exposing_configuration(self):
        private_value = 'fixture-private-value-never-log'
        config_home = Path(self.env['CARGO_HOME'])
        config_home.mkdir()
        (config_home / 'config.toml').write_text(f'[env]\nPRIVATE_FIXTURE = "{private_value}"\n')

        def observed_run():
            result = subprocess.run([sys.executable, str(SCRIPT), 'check', '--workspace'],
                                    cwd=self.root, env=self.env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn(private_value, result.stdout + result.stderr)
            events = [json.loads(line.removeprefix('cargo snapshot: '))
                      for line in result.stderr.splitlines() if line.startswith('cargo snapshot: {')]
            self.assertGreaterEqual(len(events), 10)
            elapsed = [event['elapsed_s'] for event in events]
            self.assertEqual(elapsed, sorted(elapsed))
            return {event['event']: event for event in events}

        initial = observed_run()
        self.assertEqual(initial['clean_selection']['packages']['vendor@1.0.0'], ['missing'])
        self.assertIn('cleanup_done', initial)
        self.assertIn('cargo_done', initial)
        self.assertGreaterEqual(initial['cargo_done']['build_elapsed_s'], 0)
        unchanged = observed_run()
        self.assertFalse(unchanged['clean_selection']['needed'])
        self.assertNotIn('cleanup_start', unchanged)
        self.assertEqual(self.clean_count(), 1)
        self.source.write_text('changed source without vendor edits')
        changed = observed_run()
        self.assertEqual(changed['clean_selection']['packages'], {'shared-types@1.0.0': ['changed']})
        self.assertEqual(self.clean_count(), 2)
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'changed source without vendor edits')

    def test_ci_harness_change_does_not_clean_workspace_artifacts(self):
        self.run_cargo()
        initial_cleans = self.clean_count()
        self.assertGreater(initial_cleans, 0)
        ci = self.root / 'tools' / 'ci'
        ci.mkdir(parents=True)
        (ci / 'probe.py').write_text('changed CI harness')
        self.run_cargo()
        self.assertEqual(self.clean_count(), initial_cleans)

    def test_older_mtime_ipc_refusal_change_cleans_shared_types(self):
        refusal = self.source.parent / 'src' / 'ipc_refusal.rs'
        refusal.parent.mkdir(parents=True)
        refusal.write_text('before')
        self.run_cargo()
        initial_cleans = self.clean_count()
        self.assertGreater(initial_cleans, 0)
        refusal.write_text('after')
        os.utime(refusal, (1, 1))
        calls = self.run_cargo()
        self.assertEqual(self.clean_count(), initial_cleans + 1)
        cleans = [call for call in calls if call[0] == 'clean']
        self.assertGreater(len(cleans), 0)
        self.assertIn('shared-types', cleans[-1])

    def test_older_mtime_source_changes_and_reverts_invalidate_shared_contracts(self):
        self.run_cargo()
        self.source.write_text('version B')
        os.utime(self.source, (1, 1))
        self.run_cargo()
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'version B')
        self.source.write_text('version A')
        os.utime(self.source, (1, 1))
        self.run_cargo()
        self.assertEqual(self.clean_count(), 3)
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'version A')

    def test_unchanged_content_reuses_cache_and_registry_dependencies_are_retained(self):
        self.run_cargo()
        os.utime(self.source, None)
        calls = self.run_cargo()
        self.assertEqual(self.clean_count(), 1)
        clean = next(call for call in calls if call[0] == 'clean')
        self.assertIn('ngg', clean)
        self.assertIn('shared-types', clean)
        self.assertNotIn('registry-dependency', clean)

    def test_failed_build_has_no_success_marker_and_retry_cleans_partial_artifacts(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())
        self.run_cargo()
        self.assertEqual(self.clean_count(), 3)

    def test_failed_new_snapshot_then_revert_cannot_reuse_old_success_marker(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.source.write_text('version A')
        self.run_cargo()
        self.assertEqual(self.clean_count(), 3)
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'version A')

    def test_toolchain_only_change_invalidates_workspace_members_but_not_vendor(self):
        toolchain = self.root / 'rust-toolchain.toml'
        toolchain.write_text('[toolchain]\nchannel = "1.98.0"\n')
        self.run_cargo()
        toolchain.write_text('[toolchain]\nchannel = "1.99.0"\n')
        calls = self.run_cargo()
        clean = [call for call in calls if call[0] == 'clean'][-1]
        self.assertIn('ngg', clean)
        self.assertIn('shared-types', clean)
        self.assertNotIn('vendor', clean)
        self.assertNotIn('registry-dependency', clean)

    def test_metadata_failure_does_not_compile_or_mark_success(self):
        calls = self.run_cargo(succeeds=False, FAIL_METADATA='1')
        self.assertEqual([call[0] for call in calls], ['metadata'])
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())

    def test_every_dagger_rust_compilation_uses_the_same_exec_wrapper(self):
        index = SCRIPT.parents[2] / 'ci' / 'src' / 'index.ts'
        source = index.read_text()
        commands = ['check', 'test', 'run', 'clippy']
        count = sum(source.count(f"...CARGO_SNAPSHOT, '{command}'") for command in commands)
        self.assertGreaterEqual(count, 9)
        for command in commands:
            self.assertNotIn(f".withExec(['cargo', '{command}'", source)
        self.assertIn("'tools/ci/**'", source)

    def test_workspace_change_retains_vendor_artifacts_but_vendor_change_invalidates_them(self):
        self.run_cargo()
        self.source.write_text('version B')
        calls = self.run_cargo()
        clean = [call for call in calls if call[0] == 'clean']
        self.assertEqual(len(clean), 2)
        self.assertIn('vendor', clean[0])
        self.assertNotIn('vendor', clean[1])
        self.vendor.write_text('vendor version B')
        os.utime(self.vendor, (1, 1))
        calls = self.run_cargo()
        clean = [call for call in calls if call[0] == 'clean']
        self.assertEqual(len(clean), 3)
        self.assertIn('vendor', clean[2])

    def test_unchanged_workspace_member_is_not_cleaned_when_a_sibling_changes(self):
        self.run_cargo()
        self.source.write_text('version B')
        calls = self.run_cargo()
        clean_calls = [call for call in calls if call[0] == 'clean']
        self.assertGreaterEqual(len(clean_calls), 1)
        clean = clean_calls[-1]
        self.assertIn('shared-types', clean)
        self.assertNotIn('ngg', clean)

    def test_package_removed_from_the_workspace_drops_its_recorded_digest(self):
        self.run_cargo()
        marker = json.loads((self.root / 'target' / '.gitvane-source-v2').read_text())
        scope = next(iter(marker['scopes']))
        self.assertIn('ngg@1.0.0', marker['scopes'][scope]['packages'])
        self.source.write_text('version B')
        calls = self.run_cargo(DROP_PACKAGE='ngg')
        clean_calls = [call for call in calls if call[0] == 'clean']
        self.assertGreaterEqual(len(clean_calls), 1)
        clean = clean_calls[-1]
        self.assertNotIn('ngg', clean)
        self.assertIn('shared-types', clean)
        marker = json.loads((self.root / 'target' / '.gitvane-source-v2').read_text())
        self.assertNotIn('ngg@1.0.0', marker['scopes'][scope]['packages'])
        self.assertIn('shared-types@1.0.0', marker['scopes'][scope]['packages'])

    def test_missing_tag_is_initialized_only_for_the_owned_workspace_mount(self):
        self.run_cargo()
        tag = self.root / 'target' / 'CACHEDIR.TAG'
        self.assertTrue(tag.read_bytes().startswith(b'Signature: 8a477f597d28d172789f06886806bc55'))

    def test_owned_target_named_through_a_symlinked_root_is_accepted(self):
        aliases = tempfile.TemporaryDirectory()
        self.addCleanup(aliases.cleanup)
        alias = Path(aliases.name) / 'workspace'
        alias.symlink_to(self.root, target_is_directory=True)
        self.run_cargo(NGG_CARGO_CACHE_TARGET=str(alias / 'target'))
        tag = self.root / 'target' / 'CACHEDIR.TAG'
        self.assertTrue(tag.read_bytes().startswith(b'Signature: 8a477f597d28d172789f06886806bc55'))

    def test_owned_target_symlink_to_another_directory_is_refused(self):
        elsewhere = tempfile.TemporaryDirectory()
        self.addCleanup(elsewhere.cleanup)
        alias = Path(elsewhere.name) / 'workspace'
        alias.symlink_to(Path(elsewhere.name), target_is_directory=True)
        result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                env=dict(self.env, NGG_CARGO_CACHE_TARGET=str(alias / 'target')),
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / 'target').exists())
        self.assertFalse((self.root / 'calls.jsonl').exists())

    def test_invalid_existing_tag_is_preserved_and_no_cargo_command_runs(self):
        target = self.root / 'target'
        target.mkdir()
        tag = target / 'CACHEDIR.TAG'
        tag.write_text('unrelated cache tag')
        result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(tag.read_text(), 'unrelated cache tag')
        self.assertFalse((self.root / 'calls.jsonl').exists())

    def test_unrelated_custom_target_is_not_tagged_even_with_an_ownership_override(self):
        target = self.root / 'unrelated'
        environment = dict(self.env, CARGO_TARGET_DIR=str(target), NGG_CARGO_CACHE_TARGET=str(target))
        result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                env=environment, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(target.exists())
        self.assertFalse((self.root / 'calls.jsonl').exists())

    def test_symlink_cache_tag_is_refused_without_modifying_its_target(self):
        target = self.root / 'target'
        target.mkdir()
        protected = self.root / 'protected'
        protected.write_text('unrelated file')
        (target / 'CACHEDIR.TAG').symlink_to(protected)
        result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(protected.read_text(), 'unrelated file')
        self.assertFalse((self.root / 'calls.jsonl').exists())


    def test_clean_forwards_target_and_profile_selection_before_package_specs(self):
        cases = [
            (['build', '--target', 'aarch64-unknown-linux-musl', '--release'],
             ['--profile', 'release', '--target', 'aarch64-unknown-linux-musl']),
            (['test', '--target=x86_64-unknown-linux-musl', '-r'],
             ['--profile', 'release', '--target', 'x86_64-unknown-linux-musl']),
            (['build', '--profile=fast', '--target', 'aarch64-unknown-linux-musl'],
             ['--profile', 'fast', '--target', 'aarch64-unknown-linux-musl']),
            (['check', '--profile', 'custom'], ['--profile', 'custom']),
            (['bench'], ['--profile', 'release']),
            (['test', '--', '--target', 'not-a-build-target', '--release'], ['--profile', 'dev']),
            (['zigbuild', '--profile', 'daemon-release', '--target', 'x86_64-unknown-linux-musl'],
             ['--profile', 'daemon-release', '--target', 'x86_64-unknown-linux-musl']),
        ]
        self.assertEqual(len(cases), 7)
        for index, (arguments, selectors) in enumerate(cases):
            self.source.write_text(f'case {index}')
            calls = self.run_cargo(arguments=arguments)
            clean = [call for call in calls if call[0] == 'clean'][-1]
            self.assertEqual(clean[:3], ['clean', '--target-dir', str(self.root.resolve() / 'target')])
            self.assertEqual(clean[3:3 + len(selectors)], selectors)
            packages = [clean[index + 1] for index, argument in enumerate(clean)
                        if argument == '-p']
            self.assertGreaterEqual(len(packages), 1)
            self.assertTrue(all('@' not in package for package in packages))
            self.assertIn('shared-types', clean)
            self.assertNotIn('registry-dependency', clean)
            self.assertEqual(calls[-1], arguments)
        self.assertEqual(self.clean_count(), 7)

    def test_source_changes_invalidate_each_populated_target_profile_scope(self):
        release = ['build', '--target', 'aarch64-unknown-linux-musl', '--release']
        debug = ['check', '--workspace']
        self.run_cargo(arguments=release)
        self.run_cargo(arguments=debug)
        release_artifact = self.root / 'target/aarch64-unknown-linux-musl/release/artifact'
        debug_artifact = self.root / 'target/artifact'
        self.assertEqual(release_artifact.read_text(), 'version A')
        self.assertEqual(debug_artifact.read_text(), 'version A')
        self.source.write_text('version B')
        os.utime(self.source, (1, 1))
        self.run_cargo(arguments=debug)
        self.assertEqual(debug_artifact.read_text(), 'version B')
        self.assertEqual(release_artifact.read_text(), 'version A')
        self.run_cargo(arguments=release)
        self.assertEqual(release_artifact.read_text(), 'version B')
        self.assertEqual(self.clean_count(), 4)
        self.run_cargo(arguments=release)
        self.run_cargo(arguments=debug)
        self.assertEqual(self.clean_count(), 4)

    def test_repeated_targets_and_environment_target_get_distinct_scopes(self):
        arguments = ['build', '--release', '--target', 'aarch64-unknown-linux-musl',
                     '--target=x86_64-unknown-linux-musl']
        calls = self.run_cargo(arguments=arguments)
        clean = [call for call in calls if call[0] == 'clean'][-1]
        self.assertEqual(clean.count('--target'), 2)
        self.assertIn('aarch64-unknown-linux-musl', clean)
        self.assertIn('x86_64-unknown-linux-musl', clean)
        for triple in ['aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl']:
            self.run_cargo(CARGO_BUILD_TARGET=triple)
            self.assertEqual((self.root / 'target' / triple / 'artifact').read_text(), 'version A')
        self.assertEqual(self.clean_count(), 3)

    def test_legacy_global_marker_cannot_authorize_target_profile_cache(self):
        artifact = self.root / 'target/aarch64-unknown-linux-musl/release/artifact'
        artifact.parent.mkdir(parents=True)
        artifact.write_text('stale normalized timestamp artifact')
        (self.root / 'target/.gitvane-source-v1').write_text(json.dumps({'source': 'legacy', 'packages': {}}))
        self.run_cargo(arguments=['build', '--release', '--target=aarch64-unknown-linux-musl'])
        self.assertEqual(artifact.read_text(), 'version A')
        self.assertEqual(self.clean_count(), 1)
        self.assertTrue((self.root / 'target/.gitvane-source-v2').is_file())
        self.assertFalse((self.root / 'target/.gitvane-source-v1').exists())

    def test_invalid_selector_or_target_override_runs_no_cargo(self):
        cases = [['build', '--target'], ['test', '--profile='],
                 ['build', '--release', '--profile', 'fast'],
                 ['build', '--target-dir', '/outside-owned-cache'],
                 ['build', '--config', 'build.target="x86_64-unknown-linux-musl"'],
                 ['+stable', 'build']]
        self.assertEqual(len(cases), 6)
        for arguments in cases:
            result = subprocess.run([sys.executable, str(SCRIPT), *arguments], cwd=self.root,
                                    env=self.env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((self.root / 'calls.jsonl').exists())


    def test_changed_cargo_target_configuration_invalidates_the_scope(self):
        configuration = self.root / '.cargo'
        configuration.mkdir()
        path = configuration / 'config.toml'
        for triple in ['aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl']:
            path.write_text(f'[build]\ntarget = "{triple}"\n')
            self.run_cargo()
        self.assertEqual(self.clean_count(), 2)
        self.run_cargo()
        self.assertEqual(self.clean_count(), 2)

    def test_cargo_configuration_cannot_redirect_the_owned_target_directory(self):
        configuration = self.root / '.cargo'
        configuration.mkdir()
        (configuration / 'config.toml').write_text('[build]\ntarget-dir = "/unowned"\n')
        result = subprocess.run([sys.executable, str(SCRIPT), 'build'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / 'calls.jsonl').exists())


    def test_equivalent_target_profile_spellings_reuse_the_same_scope(self):
        cases = [
            ['build', '--target', 'aarch64-unknown-linux-musl', '--release'],
            ['test', '--target=aarch64-unknown-linux-musl', '-r'],
            ['build', '--profile=release', '--target', 'aarch64-unknown-linux-musl'],
        ]
        self.assertEqual(len(cases), 3)
        for arguments in cases:
            self.run_cargo(arguments=arguments)
        self.assertEqual(self.clean_count(), 1)

    def test_environment_cannot_redirect_intermediate_or_target_directories(self):
        variables = ['CARGO_BUILD_TARGET_DIR', 'CARGO_BUILD_BUILD_DIR', 'CARGO_BUILD_DIR']
        self.assertEqual(len(variables), 3)
        for variable in variables:
            result = subprocess.run([sys.executable, str(SCRIPT), 'build'], cwd=self.root,
                                    env=dict(self.env, **{variable: '/unowned'}), capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((self.root / 'calls.jsonl').exists())


    def test_reverting_after_an_overlapping_selection_cannot_reuse_its_old_marker(self):
        single = ['build', '--release', '--target', 'aarch64-unknown-linux-musl']
        overlap = [*single, '--target', 'x86_64-unknown-linux-musl']
        self.run_cargo(arguments=single)
        artifact = self.root / 'target/aarch64-unknown-linux-musl/release/artifact'
        self.assertEqual(artifact.read_text(), 'version A')
        self.source.write_text('version B')
        os.utime(self.source, (1, 1))
        self.run_cargo(arguments=overlap)
        self.assertEqual(artifact.read_text(), 'version B')
        self.source.write_text('version A')
        os.utime(self.source, (1, 1))
        self.run_cargo(arguments=single)
        self.assertEqual(artifact.read_text(), 'version A')
        self.assertEqual(self.clean_count(), 3)

    # NGG-265
    def test_failed_build_retry_retains_unchanged_vendor_and_unchanged_sibling(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())
        self.assertTrue((self.root / 'target' / '.gitvane-recovery-v1').exists())
        calls = self.run_cargo()
        self.assertEqual(self.clean_count(), 3)
        clean_calls = [call for call in calls if call[0] == 'clean']
        last_clean = clean_calls[-1]
        self.assertIn('shared-types', last_clean)
        self.assertNotIn('vendor', last_clean)
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse((self.root / 'target' / '.gitvane-recovery-v1').exists())

    # NGG-265
    def test_failed_new_snapshot_then_revert_retains_unchanged_vendor(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.source.write_text('version A')
        calls = self.run_cargo()
        self.assertEqual(self.clean_count(), 3)
        clean_calls = [call for call in calls if call[0] == 'clean']
        last_clean = clean_calls[-1]
        self.assertIn('shared-types', last_clean)
        self.assertNotIn('vendor', last_clean)
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'version A')
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse((self.root / 'target' / '.gitvane-recovery-v1').exists())

    # NGG-265
    def test_failed_clean_retry_cleans_dirty_and_retains_unchanged_vendor(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_CLEAN='1')
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())
        journal = self.root / 'target' / '.gitvane-recovery-v1'
        self.assertTrue(journal.is_file())
        journal_data = json.loads(journal.read_text())
        all_dirty = [spec for d in journal_data['dirty_by_scope'].values() for spec in d]
        self.assertIn('shared-types@1.0.0', all_dirty)
        calls = self.run_cargo()
        clean_calls = [call for call in calls if call[0] == 'clean']
        last_clean = clean_calls[-1]
        self.assertIn('shared-types', last_clean)
        self.assertNotIn('vendor', last_clean)
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse(journal.exists())

    # NGG-265
    def test_failed_run_without_source_change_then_retry_reuses_every_package(self):
        self.run_cargo()
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())
        journal = self.root / 'target' / '.gitvane-recovery-v1'
        self.assertTrue(journal.is_file())
        journal_data = json.loads(journal.read_text())
        self.assertEqual(journal_data['version'], JOURNAL_VERSION)
        self.assertEqual(len(journal_data['dirty_by_scope']), 1)
        self.assertEqual([spec for d in journal_data['dirty_by_scope'].values() for spec in d], [])
        self.run_cargo()
        self.assertEqual(self.clean_count(), 1)
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse(journal.exists())

    def kill_hanging_test(self):
        process = subprocess.Popen(
            [sys.executable, str(SCRIPT), 'test', '--workspace'], cwd=self.root,
            env=dict(self.env, HANG_TEST='1'), stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, start_new_session=True)
        try:
            deadline = time.monotonic() + PROCESS_START_SECONDS
            while not (self.root / 'test-started').exists() and time.monotonic() < deadline:
                self.assertIsNone(process.poll())
                time.sleep(POLL_INTERVAL_SECONDS)
            self.assertTrue((self.root / 'test-started').exists())
        finally:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()
        self.assertEqual(process.returncode, -signal.SIGKILL)

    def test_killed_attempt_then_incremental_run_cleans_only_the_invalidated_package(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.kill_hanging_test()
        self.assertEqual([call[0] for call in self.calls()].count('clean'), 2)
        journal = self.root / 'target' / '.gitvane-recovery-v1'
        journal_data = json.loads(journal.read_text())
        self.assertEqual(journal_data['version'], JOURNAL_VERSION)
        self.assertEqual(len(journal_data['dirty_by_scope']), 1)
        self.assertEqual(list(journal_data['dirty_by_scope'].values()), [['shared-types@1.0.0']])
        calls = self.run_cargo()
        clean_calls = [call for call in calls if call[0] == 'clean']
        self.assertEqual(len(clean_calls), 3)
        self.assertIn('shared-types', clean_calls[-1])
        self.assertNotIn('ngg', clean_calls[-1])
        self.assertNotIn('vendor', clean_calls[-1])
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse(journal.exists())

    # NGG-2239
    def seed_legacy_journal_dirtying_every_member(self):
        journal = self.root / 'target' / '.gitvane-recovery-v1'
        journal_data = json.loads(journal.read_text())
        self.assertEqual(journal_data['version'], JOURNAL_VERSION)
        self.assertGreaterEqual(len(journal_data['dirty_by_scope']), 1)
        members = sorted({spec for value in journal_data['last_success'].values()
                          for spec in value['workspace']})
        self.assertIn('ngg@1.0.0', members)
        self.assertIn('shared-types@1.0.0', members)
        journal_data['version'] = LEGACY_JOURNAL_VERSION
        journal_data['dirty_by_scope'] = {scope: members for scope in journal_data['dirty_by_scope']}
        journal.write_text(json.dumps(journal_data))
        return journal, members

    def test_legacy_journal_dirtying_every_member_cleans_only_what_the_killed_attempt_invalidated(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.kill_hanging_test()
        journal, members = self.seed_legacy_journal_dirtying_every_member()
        self.source.write_text('version A')
        os.utime(self.source, (1, 1))
        calls = self.run_cargo()
        clean_calls = [call for call in calls if call[0] == 'clean']
        self.assertEqual(len(clean_calls), 3)
        self.assertIn('shared-types', clean_calls[-1])
        self.assertNotIn('ngg', clean_calls[-1])
        self.assertNotIn('vendor', clean_calls[-1])
        self.assertLess(sum(name in clean_calls[-1] for name in ('ngg', 'shared-types')), len(members))
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'version A')
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse(journal.exists())

    def test_legacy_journal_is_rewritten_in_the_current_version_with_its_narrowed_dirty_set(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.kill_hanging_test()
        journal, _ = self.seed_legacy_journal_dirtying_every_member()
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        journal_data = json.loads(journal.read_text())
        self.assertEqual(journal_data['version'], JOURNAL_VERSION)
        self.assertEqual(len(journal_data['dirty_by_scope']), 1)
        self.assertEqual(list(journal_data['dirty_by_scope'].values()), [['shared-types@1.0.0']])

    def test_legacy_cross_scope_revert_drops_dirt_but_ledger_restamps_sources_past_the_stale_artifact(self):
        release = ['check', '--workspace', '--release']
        self.run_cargo()
        self.run_cargo(arguments=release)
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, arguments=release, FAIL_BUILD='1')
        stale = self.root / 'target' / 'release' / 'artifact'
        self.assertEqual(stale.read_text(), 'version B')
        self.source.write_text('version A')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        journal, _ = self.seed_legacy_journal_dirtying_every_member()
        self.assertEqual(len(json.loads(journal.read_text())['dirty_by_scope']), 2)
        cleans_before = self.clean_count()
        self.run_cargo(arguments=release)
        self.assertEqual(self.clean_count(), cleans_before)
        self.assertEqual(stale.read_text(), 'version B')
        self.assertGreater(self.source.stat().st_mtime_ns, stale.stat().st_mtime_ns)

    def test_current_journal_round_trips_and_its_dirty_set_is_honoured_verbatim(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        journal = self.root / 'target' / '.gitvane-recovery-v1'
        written = json.loads(journal.read_text())
        self.assertEqual(set(written), {'version', 'last_success', 'attempted_packages', 'dirty_by_scope'})
        self.assertEqual(written['version'], JOURNAL_VERSION)
        self.assertEqual(list(written['dirty_by_scope'].values()), [['shared-types@1.0.0']])
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.assertEqual(json.loads(journal.read_text()), written)
        written['dirty_by_scope'] = {scope: ['ngg@1.0.0', 'shared-types@1.0.0']
                                     for scope in written['dirty_by_scope']}
        journal.write_text(json.dumps(written))
        calls = self.run_cargo()
        clean_calls = [call for call in calls if call[0] == 'clean']
        self.assertIn('ngg', clean_calls[-1])
        self.assertIn('shared-types', clean_calls[-1])
        self.assertNotIn('vendor', clean_calls[-1])
        self.assertFalse(journal.exists())

    def test_unknown_journal_version_is_refused_before_cargo(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        journal = self.root / 'target' / '.gitvane-recovery-v1'
        valid = json.loads(journal.read_text())
        calls = self.root / 'calls.jsonl'
        refused = 0
        for version in UNKNOWN_JOURNAL_VERSIONS:
            with self.subTest(version=version):
                content = json.dumps(dict(valid, version=version))
                journal.write_text(content)
                calls.unlink(missing_ok=True)
                result = subprocess.run([sys.executable, str(SCRIPT), 'check', '--workspace'],
                                        cwd=self.root, env=self.env, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('unsupported version', result.stderr)
                self.assertEqual(journal.read_text(), content)
                self.assertFalse(calls.exists())
                refused += 1
        self.assertEqual(refused, len(UNKNOWN_JOURNAL_VERSIONS))

    # NGG-265
    def test_interrupted_journal_states_recover_cleanly(self):
        self.run_cargo()
        target = self.root / 'target'
        marker = target / '.gitvane-source-v2'
        journal = target / '.gitvane-recovery-v1'

        marker_data = json.loads(marker.read_text())
        scope_key = next(iter(marker_data['scopes']))
        journal.write_text(json.dumps({
            'version': JOURNAL_VERSION,
            'last_success': marker_data['scopes'],
            'attempted_packages': {},
            'dirty_by_scope': {scope_key: ['shared-types@1.0.0']},
        }))
        calls = self.run_cargo()
        clean_calls = [call for call in calls if call[0] == 'clean']
        last_clean = clean_calls[-1]
        self.assertIn('shared-types', last_clean)
        self.assertNotIn('vendor', last_clean)
        self.assertTrue(marker.is_file())
        self.assertFalse(journal.exists())

        marker_data = json.loads(marker.read_text())
        marker.unlink()
        journal.write_text(json.dumps({
            'version': JOURNAL_VERSION,
            'last_success': marker_data['scopes'],
            'attempted_packages': {},
            'dirty_by_scope': {scope_key: ['shared-types@1.0.0']},
        }))
        calls = self.run_cargo()
        clean_calls = [call for call in calls if call[0] == 'clean']
        last_clean = clean_calls[-1]
        self.assertIn('shared-types', last_clean)
        self.assertNotIn('vendor', last_clean)
        self.assertTrue(marker.is_file())
        self.assertFalse(journal.exists())

    # NGG-265
    def test_overlapping_target_scope_failure_retry_cleans_union_dirty_and_retains_vendor(self):
        target_x = 'aarch64-unknown-linux-musl'
        target_y = 'x86_64-unknown-linux-musl'
        single = ['build', '--release', '--target', target_x]
        overlap = ['build', '--release', '--target', target_x, '--target', target_y]

        self.run_cargo(arguments=overlap)
        self.assertEqual(self.clean_count(), 1)
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse((self.root / 'target' / '.gitvane-recovery-v1').exists())

        self.source.write_text('version B')
        os.utime(self.source, (1, 1))
        self.run_cargo(succeeds=False, FAIL_BUILD='1', arguments=overlap)
        self.assertEqual(self.clean_count(), 2)
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())
        journal = self.root / 'target' / '.gitvane-recovery-v1'
        self.assertTrue(journal.is_file())

        calls = self.run_cargo(arguments=single)
        self.assertEqual(self.clean_count(), 3)
        clean_calls = [call for call in calls if call[0] == 'clean']
        clean_x = clean_calls[-1]
        self.assertIn('shared-types', clean_x)
        self.assertNotIn('vendor', clean_x)
        marker = json.loads((self.root / 'target' / '.gitvane-source-v2').read_text())
        self.assertEqual(len(marker['scopes']), 1, 'Only successfully built scope X is in marker')
        self.assertTrue(journal.is_file(), 'Journal state must be retained for untouched scope/target Y')
        journal_data = json.loads(journal.read_text())
        self.assertTrue(bool(journal_data['dirty_by_scope']), 'Dirty ownership for untouched scope preserved')

        calls_retry = self.run_cargo(arguments=overlap)
        self.assertEqual(self.clean_count(), 4, 'Retry X,Y must clean remaining dirty artifacts')
        clean_calls_retry = [call for call in calls_retry if call[0] == 'clean']
        clean_xy = clean_calls_retry[-1]
        self.assertIn('shared-types', clean_xy)
        self.assertNotIn('vendor', clean_xy)
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse(journal.exists(), 'Journal retired after all dirty scopes discharged')

    # NGG-265
    def test_failed_config_change_then_revert_retains_dirty_and_cleans_workspace(self):
        configuration = self.root / '.cargo'
        configuration.mkdir(exist_ok=True)
        config_path = configuration / 'config.toml'

        config_path.write_text('# config A\n[env]\nTEST_VAR = "A"\n')
        self.run_cargo()
        self.assertEqual(self.clean_count(), 1)
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse((self.root / 'target' / '.gitvane-recovery-v1').exists())

        config_path.write_text('# config B\n[env]\nTEST_VAR = "B"\n')
        self.source.write_text('version B')
        os.utime(self.source, (1, 1))
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.assertEqual(self.clean_count(), 2)
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())
        journal = self.root / 'target' / '.gitvane-recovery-v1'
        self.assertTrue(journal.is_file())
        journal_data = json.loads(journal.read_text())
        self.assertTrue(bool(journal_data['dirty_by_scope']))

        config_path.write_text('# config A\n[env]\nTEST_VAR = "A"\n')
        os.utime(config_path, (1, 1))
        self.source.write_text('version A')
        os.utime(self.source, (1, 1))

        # NGG-265
        calls = self.run_cargo()
        self.assertEqual(self.clean_count(), 3)
        clean_calls = [call for call in calls if call[0] == 'clean']
        last_clean = clean_calls[-1]
        self.assertIn('shared-types', last_clean)
        self.assertIn('ngg', last_clean)
        self.assertIn('vendor', last_clean)
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertTrue(journal.is_file(), 'Config B dirty must be retained in journal until covered')
        journal_data = json.loads(journal.read_text())
        self.assertTrue(bool(journal_data['dirty_by_scope']))
        retained_scope = next(iter(journal_data['dirty_by_scope']))
        self.assertIn('shared-types@1.0.0', journal_data['dirty_by_scope'][retained_scope])
        self.assertIn('vendor@1.0.0', journal_data['dirty_by_scope'][retained_scope])
        b_config_digest = hashlib.sha256(b'# config B\n[env]\nTEST_VAR = "B"\n').hexdigest()
        self.assertIn(b_config_digest, retained_scope)

        config_path.write_text('# config B\n[env]\nTEST_VAR = "B"\n')
        self.run_cargo()
        self.assertTrue((self.root / 'target' / '.gitvane-source-v2').is_file())
        self.assertFalse(journal.exists(), 'Journal retired after config B covered')

    # NGG-265
    def test_malformed_and_truncated_journal_refuses_to_run(self):
        target = self.root / 'target'
        target.mkdir(parents=True, exist_ok=True)
        journal = target / '.gitvane-recovery-v1'
        tag = target / 'CACHEDIR.TAG'
        tag.write_bytes(b'Signature: 8a477f597d28d172789f06886806bc55\n')

        cases = [
            b'',
            b'{"last_success": {',
            b'not json at all',
            b'["array", "not", "dict"]',
            b'{"version": 3, "last_success": {}, "attempted_packages": {}, "dirty_by_scope": {}}',
            b'{"version": 1, "last_success": "not a dict", "attempted_packages": {}, "dirty_by_scope": {}}',
            b'{"version": 1, "last_success": {}, "attempted_packages": "not a dict", "dirty_by_scope": {}}',
            b'{"version": 1, "last_success": {}, "attempted_packages": {}, "dirty_by_scope": "not a dict"}',
            b'{"version": 1, "last_success": {"not json scope": {"packages": {}}}, "attempted_packages": {}, "dirty_by_scope": {}}',
            b'{"version": 1, "last_success": {}, "attempted_packages": {}, "dirty_by_scope": {"not json scope": ["shared-types@1.0.0"]}}',
            b'{"version": 1, "last_success": {}, "attempted_packages": {}, "dirty_by_scope": {"{\\"selectors\\": \\"not a list\\"}": ["shared-types@1.0.0"]}}',
            b'{"version": 1, "last_success": {}, "attempted_packages": {}, "dirty_by_scope": {"{\\"selectors\\": [\\"--profile\\"]}": ["shared-types@1.0.0"]}}',
        ]
        for content in cases:
            journal.write_bytes(content)
            result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                    env=self.env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(journal.read_bytes(), content)
            self.assertFalse((self.root / 'calls.jsonl').exists())

        journal.unlink()
        protected = self.root / 'protected-journal'
        protected.write_text('{}')
        journal.symlink_to(protected)
        result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(protected.read_text(), '{}')
        self.assertFalse((self.root / 'calls.jsonl').exists())

    # NGG-265
    def test_malformed_marker_refuses_to_run(self):
        target = self.root / 'target'
        target.mkdir(parents=True, exist_ok=True)
        marker = target / '.gitvane-source-v2'
        tag = target / 'CACHEDIR.TAG'
        tag.write_bytes(b'Signature: 8a477f597d28d172789f06886806bc55\n')

        cases = [
            b'',
            b'{"scopes": {',
            b'not json',
            b'{"scopes": "not a dict"}',
            b'{"scopes": {"not json scope": {"packages": {}}}}',
            b'{"scopes": {"{\\"selectors\\": \\"not a list\\"}": {"packages": {}}}}',
        ]
        for content in cases:
            marker.write_bytes(content)
            result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                    env=self.env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(marker.read_bytes(), content)
            self.assertFalse((self.root / 'calls.jsonl').exists())


class SourceRootsCoverWorkspaceMembers(unittest.TestCase):
    def source_roots(self):
        text = SCRIPT.read_text()
        match = re.search(r'SOURCE_ROOTS = (\(.*?\))', text, re.DOTALL)
        self.assertIsNotNone(match, 'SOURCE_ROOTS literal not found in cargo_snapshot.py')
        roots = ast.literal_eval(match.group(1))
        self.assertGreater(len(roots), 0)
        return roots

    def workspace_members(self):
        manifest = tomllib.loads((REPO_ROOT / 'Cargo.toml').read_text())
        members = manifest['workspace']['members']
        self.assertGreater(len(members), 0)
        expanded = []
        for member in members:
            matches = sorted(REPO_ROOT.glob(member)) if '*' in member else [REPO_ROOT / member]
            expanded.extend(path.relative_to(REPO_ROOT).as_posix() for path in matches)
        self.assertGreater(len(expanded), 0)
        return expanded

    def test_every_workspace_member_is_covered_by_a_source_root(self):
        members = self.workspace_members()
        roots = self.source_roots()
        for member in members:
            covered = any(member == root or member.startswith(root + '/') for root in roots)
            self.assertTrue(covered, member)
