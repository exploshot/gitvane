"""NGG-4143: a gate run continues where an aborted run stopped (per-unit finished markers)."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / 'cargo_snapshot.py'
sys.path.insert(0, str(SCRIPT.parent))
import cargo_units  # noqa: E402

FAKE_CARGO = r'''#!/usr/bin/env python3
import hashlib, json, os, pathlib, signal, sys
root = pathlib.Path.cwd()
args = sys.argv[1:]
options = args[1:args.index('--')] if '--' in args else args[1:]
target = pathlib.Path(os.environ.get('NGG_CARGO_CACHE_TARGET', root / 'target'))
UNITS = ['fx-a', 'fx-b', 'fx-c']
DEPENDENCIES = {'fx-a': [], 'fx-b': ['fx-a'], 'fx-c': ['fx-b']}
def pkg_id(name):
    return f'path+file://{root}/crates/{name}#{name}@0.1.0'
def values(flag):
    found = []
    for index, argument in enumerate(options):
        if argument == flag and index + 1 < len(options):
            found.append(options[index + 1])
        elif argument.startswith(flag + '='):
            found.append(argument.split('=', 1)[1])
    return found
profile = (values('--profile') or ['dev'])[0]
features = sorted(values('--features'))
opt = '3' if profile == 'release' else '0'
mode = 'check' if args[0] in ('check', 'clippy') else ('test' if args[0] == 'test' else 'build')
def target_of(name, kind='lib'):
    return {'kind': [kind], 'crate_types': ['bin' if kind == 'custom-build' else 'lib'],
            'name': 'build-script-build' if kind == 'custom-build' else name.replace('-', '_'),
            'src_path': str(root / 'crates' / name / ('build.rs' if kind == 'custom-build' else 'src/lib.rs'))}
def graph():
    units = []
    scripted = bool(os.environ.get('FAKE_SCRIPT'))
    for name in UNITS:
        base = {'pkg_id': pkg_id(name), 'profile': {'name': profile, 'opt_level': opt}, 'features': features,
                'platform': None, 'is_std': False}
        dependencies = [{'index': UNITS.index(d), 'extern_crate_name': d.replace('-', '_')} for d in DEPENDENCIES[name]]
        units.append(dict(base, target=target_of(name), mode=mode, dependencies=dependencies))
    if scripted:
        base = {'pkg_id': pkg_id('fx-a'), 'profile': {'name': profile, 'opt_level': '0'}, 'features': features,
                'platform': None, 'is_std': False}
        units.append(dict(base, target=target_of('fx-a', 'custom-build'), mode='build', dependencies=[]))
        units.append(dict(base, target=target_of('fx-a', 'custom-build'), mode='run-custom-build',
                          dependencies=[{'index': len(UNITS), 'extern_crate_name': 'build_script_build'}]))
        units[0]['dependencies'].append({'index': len(UNITS) + 1, 'extern_crate_name': 'build_script_build'})
    return {'version': 1, 'units': units, 'roots': [0]}
if '--unit-graph' in args:
    if os.environ.get('FAKE_UNIT_GRAPH_FAIL'):
        sys.exit(1)
    if os.environ.get('CARGO_CACHE_RUSTC_INFO') != '0':
        (target / '.rustc_info.json').write_text('cfg values of RUSTC_BOOTSTRAP')
    print(json.dumps(graph()))
    sys.exit(0)
with (root / 'calls.jsonl').open('a') as log:
    log.write(json.dumps(args) + '\n')
if args[0] == 'metadata':
    members = [pkg_id(n) for n in UNITS]
    packages = [{'id': pkg_id(n), 'name': n, 'version': '0.1.0', 'source': None,
                 'manifest_path': str(root / 'crates' / n / 'Cargo.toml')} for n in UNITS]
    print(json.dumps({'workspace_members': members, 'packages': packages}))
    sys.exit(0)
state = target / 'fake-built'
if args[0] == 'clean':
    for name in values('-p'):
        for entry in state.glob(f'*-{name}.json'):
            entry.unlink()
    sys.exit(0)
state.mkdir(parents=True, exist_ok=True)
def source_signature(name):
    digest = hashlib.sha256()
    for path in sorted((root / 'crates' / name).rglob('*')):
        if path.is_file():
            digest.update(path.read_bytes())
    for dependency in DEPENDENCIES[name]:
        digest.update(source_signature(dependency).encode())
    digest.update(json.dumps([mode, profile, features]).encode())
    return digest.hexdigest()
emitted = 0
def emit(message):
    global emitted
    emitted += 1
    print(json.dumps(message), flush=True)
def wait_for_markers():
    # Cargo keeps compiling while the tracker finishes the earlier crates. Wait for the markers,
    # not for a fixed time: writing them takes longer on a loaded host.
    import time
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and len(list((target / '.gitvane-units-v1').glob('*.json'))) < emitted:
        time.sleep(0.02)
json_output = any(a.startswith('--message-format') and 'json' in a for a in args) or '--message-format' in args
def artifact(name, kind, fresh):
    produced = target / 'deps' / f'{mode}-{name}-{kind}.rlib'
    if not fresh or not produced.exists():
        produced.parent.mkdir(parents=True, exist_ok=True)
        produced.write_text(f'{mode} {name} {kind}')
    return {'reason': 'compiler-artifact', 'package_id': pkg_id(name), 'target': target_of(name, kind),
            'profile': {'opt_level': '0' if kind == 'custom-build' else opt}, 'features': features,
            'fresh': fresh, 'filenames': [str(produced)]}
for name in UNITS:
    if os.environ.get('FAKE_SCRIPT') and name == 'fx-a':
        out = target / 'build' / 'fx-a' / 'out'
        output = out.parent / 'output'
        compiled = (state / 'script-fx-a.json')
        fresh = compiled.exists()
        compiled.write_text('1')
        if json_output:
            emit(artifact('fx-a', 'custom-build', fresh))
        out.mkdir(parents=True, exist_ok=True)
        output.write_text('cargo:rerun-if-changed=data.txt\ncargo:rerun-if-env-changed=FX_VAR\n')
        if json_output:
            emit({'reason': 'build-script-executed', 'package_id': pkg_id('fx-a'), 'out_dir': str(out)})
    record = state / f'{mode}-{name}.json'
    signature = source_signature(name)
    fresh = record.exists() and json.loads(record.read_text()) == signature
    if not fresh:
        if os.environ.get('FAKE_KILL_AT') == name:
            (state / f'partial-{name}').write_text('half written')
            wait_for_markers()
            os.kill(os.getppid(), signal.SIGKILL)
            os.kill(os.getpid(), signal.SIGKILL)
        if os.environ.get('FAKE_FAIL_AT') == name:
            print('error: could not compile', file=sys.stderr)
            sys.exit(101)
        record.write_text(json.dumps(signature))
    if json_output:
        emit(artifact(name, 'lib', fresh))
        with (root / 'units.jsonl').open('a') as units:
            units.write(json.dumps({'unit': name, 'fresh': fresh}) + '\n')
'''

FAKE_RUSTC = '''#!/usr/bin/env python3
import os
print(os.environ.get('FAKE_RUSTC_VERSION', 'rustc 1.98.0 (fixture)'))
'''

TEST_ARGS = ['test', '--locked', '--no-run', '--message-format=json']
CHECK_ARGS = ['check', '--locked', '--message-format=json']


class Lab(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'Cargo.toml').write_text('[workspace]\nmembers = []\n')
        (self.root / 'Cargo.lock').write_text('version = 4\n')
        for name in ('fx-a', 'fx-b', 'fx-c'):
            (self.root / 'crates' / name / 'src').mkdir(parents=True)
            (self.root / 'crates' / name / 'Cargo.toml').write_text(f'[package]\nname = "{name}"\n')
            self.write(name, 'first')
        (self.root / 'crates' / 'fx-a' / 'data.txt').write_text('data one')
        binary = self.root / 'bin'
        binary.mkdir()
        for name, body in (('cargo', FAKE_CARGO), ('rustc', FAKE_RUSTC)):
            (binary / name).write_text(body)
            (binary / name).chmod(0o755)
        self.target = self.root / 'target'
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(('CARGO', 'RUST', 'FAKE_', 'FX_'))}
        self.env['PATH'] = str(binary) + os.pathsep + os.environ['PATH']
        self.env['CARGO_HOME'] = str(self.root / 'cargo-home')
        self.env['NGG_CARGO_CACHE_TARGET'] = str(self.target)

    def write(self, name, text):
        (self.root / 'crates' / name / 'src' / 'lib.rs').write_text(text)

    def snapshot(self, arguments=None, expect=0, target=None, cwd=None, **environment):
        env = dict(self.env, **environment)
        if target is not None:
            env['NGG_CARGO_CACHE_TARGET'] = str(target)
        result = subprocess.run([sys.executable, str(SCRIPT), *(arguments or TEST_ARGS)],
                                cwd=cwd or self.root, env=env, capture_output=True)
        if expect == 'any':
            return result
        if expect == 'killed':
            self.assertEqual(result.returncode, -9, result.stderr)
        else:
            self.assertEqual(result.returncode == 0, expect == 0, result.stderr.decode())
        return result

    def cleaned(self):
        """Packages passed to cargo clean since the last call, as a list of lists."""
        path = self.root / 'calls.jsonl'
        calls = [json.loads(line) for line in path.read_text().splitlines()]
        path.unlink()
        return [[call[index + 1] for index, value in enumerate(call) if value == '-p']
                for call in calls if call[0] == 'clean']

    def fresh(self):
        path = self.root / 'units.jsonl'
        if not path.exists():
            return {}
        seen = {}
        for line in path.read_text().splitlines():
            entry = json.loads(line)
            seen[entry['unit']] = entry['fresh']
        path.unlink()
        return seen

    def markers(self, target=None):
        directory = (target or self.target) / cargo_units.DIRECTORY
        if not directory.is_dir():
            return {}
        return {json.loads(path.read_text())['package']: path for path in directory.glob('*.json')}

    def abort_at(self, name, arguments=None, **environment):
        self.snapshot(arguments, expect='killed', FAKE_KILL_AT=name, **environment)
        self.cleaned()
        self.fresh()
        # Every scenario starts from a run that finished at least one crate before the abort.
        self.assertTrue(self.markers(), 'no finished-unit marker was written before the abort')


class ResumeTests(Lab):
    def test_finished_crate_is_kept_and_crate_in_progress_is_cleaned(self):
        for arguments in (TEST_ARGS, CHECK_ARGS, ['build', '--locked']):
            with self.subTest(arguments=arguments):
                self.setUp()
                self.abort_at('fx-b', arguments)
                self.assertEqual(sorted(self.markers()), ['fx-a@0.1.0'])
                self.snapshot(arguments)
                self.assertEqual(self.cleaned(), [['fx-b', 'fx-c']])
                if '--message-format=json' in arguments:
                    self.assertEqual(self.fresh(), {'fx-a': True, 'fx-b': False, 'fx-c': False})
                self.assertEqual(self.markers(), {})
                self.tearDown_lab()

    def tearDown_lab(self):
        self.temp.cleanup()

    def test_marker_is_written_only_after_the_artifact_message(self):
        self.abort_at('fx-c')
        self.assertEqual(sorted(self.markers()), ['fx-a@0.1.0', 'fx-b@0.1.0'])
        self.snapshot()
        self.assertEqual(self.cleaned(), [['fx-c']])

    def test_chain_of_aborts_keeps_the_first_crate(self):
        self.abort_at('fx-b')
        self.abort_at('fx-c')
        self.assertEqual(sorted(self.markers()), ['fx-a@0.1.0', 'fx-b@0.1.0'])
        self.snapshot()
        self.assertEqual(self.cleaned(), [['fx-c']])

    def test_source_change_of_a_finished_crate_cleans_it_and_its_dependents(self):
        self.abort_at('fx-c')
        self.write('fx-a', 'second')
        self.snapshot()
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])
        self.assertEqual(self.fresh(), {'fx-a': False, 'fx-b': False, 'fx-c': False})

    def test_change_of_a_dependency_cleans_the_dependent_but_not_the_unchanged_crate(self):
        self.abort_at('fx-c')
        self.write('fx-b', 'second')
        self.snapshot()
        self.assertEqual(self.cleaned(), [['fx-b', 'fx-c']])

    def test_change_of_a_file_outside_the_crates_that_the_digest_covers_cleans_everything(self):
        self.abort_at('fx-c')
        (self.root / 'Cargo.lock').write_text('version = 4\n# changed\n')
        self.snapshot()
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])

    def test_features_profile_command_toolchain_and_environment_changes_clean_everything(self):
        variants = {
            'features': (TEST_ARGS + ['--features', 'extra'], {}),
            'profile': (TEST_ARGS + ['--profile', 'release'], {}),
            'command': (CHECK_ARGS, {}),
            'toolchain': (TEST_ARGS, {'FAKE_RUSTC_VERSION': 'rustc 1.99.0 (other)'}),
            'rustflags': (TEST_ARGS, {'RUSTFLAGS': '-C target-cpu=native'}),
            'target-env': (TEST_ARGS, {'CARGO_BUILD_TARGET': 'wasm32-unknown-unknown'}),
        }
        for label, (arguments, environment) in variants.items():
            with self.subTest(label):
                self.setUp()
                self.abort_at('fx-b')
                self.snapshot(arguments, **environment)
                self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])
                self.tearDown_lab()

    def test_unreadable_half_written_or_old_markers_mean_clean(self):
        broken = {
            'garbage': b'\x00\xffnot json',
            'empty': b'',
            'truncated': b'{"format":1,"key":',
            'old format': lambda data: dict(data, format=cargo_units.FORMAT - 1),
            'new format': lambda data: dict(data, format=cargo_units.FORMAT + 1),
            'boolean format': lambda data: dict(data, format=True),
            'key of another file': lambda data: dict(data, key='0' * 64),
            'no package': lambda data: {key: value for key, value in data.items() if key != 'package'},
            'no outputs': lambda data: {key: value for key, value in data.items() if key != 'outputs'},
            'empty outputs': lambda data: dict(data, outputs={}),
            'outputs without a state': lambda data: dict(data, outputs={path: None for path in data['outputs']}),
            'not an object': lambda data: [data],
        }
        for label, damage in broken.items():
            with self.subTest(label):
                self.setUp()
                self.abort_at('fx-b')
                for path in self.markers().values():
                    if isinstance(damage, bytes):
                        path.write_bytes(damage)
                    else:
                        path.write_text(json.dumps(damage(json.loads(path.read_text()))))
                self.snapshot()
                self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])
                self.tearDown_lab()

    def test_marker_without_its_intact_artifact_means_clean(self):
        def truncate(path):
            state = path.stat()
            path.write_bytes(path.read_bytes()[:3])
            os.utime(path, ns=(state.st_atime_ns, state.st_mtime_ns))
        for label, damage in (('missing', Path.unlink), ('truncated', truncate),
                              ('rewritten', lambda path: os.utime(path, ns=(1, 1)))):
            with self.subTest(label):
                self.setUp()
                self.abort_at('fx-b')
                produced, = (self.target / 'deps').glob('*-fx-a-lib.rlib')
                damage(produced)
                self.snapshot()
                self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])
                self.tearDown_lab()

    def test_a_retry_with_another_lease_size_keeps_the_finished_crate(self):
        self.abort_at('fx-b', CARGO_BUILD_JOBS='8', RUST_TEST_THREADS='8')
        self.snapshot(CARGO_BUILD_JOBS='4', RUST_TEST_THREADS='4')
        self.assertEqual(self.cleaned(), [['fx-b', 'fx-c']])

    def test_marker_directory_that_is_not_a_directory_means_clean(self):
        self.abort_at('fx-b')
        directory = self.target / cargo_units.DIRECTORY
        for path in directory.glob('*'):
            path.unlink()
        directory.rmdir()
        directory.write_text('not a directory')
        self.snapshot()
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])

    def test_failed_compile_writes_no_marker_for_the_failed_crate(self):
        self.snapshot(expect=1, FAKE_FAIL_AT='fx-b')
        self.cleaned()
        self.assertEqual(sorted(self.markers()), ['fx-a@0.1.0'])
        self.snapshot()
        self.assertEqual(self.cleaned(), [['fx-b', 'fx-c']])

    def test_unit_graph_failure_means_clean_as_before(self):
        self.abort_at('fx-b')
        self.snapshot(FAKE_UNIT_GRAPH_FAIL='1')
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])

    def test_unit_graph_leaves_no_bootstrap_cfg_values_for_the_build(self):
        self.target.mkdir()
        self.snapshot()
        self.assertFalse((self.target / '.rustc_info.json').exists())

    def test_markers_are_consumed_by_the_next_run_and_dropped_on_success(self):
        self.abort_at('fx-b')
        self.snapshot()
        self.cleaned()
        self.snapshot()
        self.assertEqual(self.cleaned(), [])
        self.assertEqual(self.markers(), {})

    def test_stdout_of_the_tracked_command_is_passed_through_byte_for_byte(self):
        tracked = self.snapshot(CHECK_ARGS)
        self.cleaned()
        lines = tracked.stdout.decode().splitlines()
        self.assertEqual([json.loads(line)['target']['name'] for line in lines], ['fx_a', 'fx_b', 'fx_c'])
        self.assertTrue(tracked.stdout.endswith(b'}\n'))


class LaneTests(Lab):
    def test_clippy_progress_never_marks_a_test_build_as_done(self):
        clippy = ['clippy', '--locked', '--message-format=json']
        self.abort_at('fx-c', clippy)
        self.assertEqual(sorted(self.markers()), ['fx-a@0.1.0', 'fx-b@0.1.0'])
        self.snapshot(TEST_ARGS)
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])
        self.assertEqual(self.fresh(), {'fx-a': False, 'fx-b': False, 'fx-c': False})

    def test_check_progress_never_marks_a_clippy_run_as_done(self):
        self.abort_at('fx-c', CHECK_ARGS)
        self.snapshot(['clippy', '--locked', '--message-format=json'])
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])

    def test_lanes_with_separate_target_directories_do_not_see_each_others_markers(self):
        other = Path(self.temp.name + '-lane')
        self.addCleanup(shutil.rmtree, other, True)
        shutil.copytree(self.root, other, symlinks=True)
        shutil.rmtree(other / 'target', ignore_errors=True)
        (other / 'calls.jsonl').unlink(missing_ok=True)
        self.abort_at('fx-b')
        self.snapshot(TEST_ARGS, cwd=other, target=other / 'target')
        self.assertEqual(self.markers(other / 'target'), {})
        self.assertEqual(sorted(self.markers()), ['fx-a@0.1.0'])
        self.snapshot()
        self.assertEqual(self.cleaned(), [['fx-b', 'fx-c']])

    def test_a_run_by_another_lane_in_the_shared_target_drops_the_markers(self):
        self.abort_at('fx-b')
        self.abort_at('fx-c', CHECK_ARGS)
        self.assertEqual(sorted(self.markers()), ['fx-a@0.1.0', 'fx-b@0.1.0'])
        self.snapshot(TEST_ARGS)
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])

    def test_sources_changed_between_two_runs_on_the_same_volume_are_never_trusted(self):
        self.abort_at('fx-c')
        self.write('fx-a', 'changed by another lane')
        self.snapshot(CHECK_ARGS)
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])
        self.assertEqual(self.markers(), {})


class BuildScriptTests(Lab):
    def abort_with_script(self):
        self.abort_at('fx-b', FAKE_SCRIPT='1', FX_VAR='one')

    def test_build_script_with_unchanged_inputs_is_kept(self):
        self.abort_with_script()
        self.snapshot(FAKE_SCRIPT='1', FX_VAR='one')
        self.assertEqual(self.cleaned(), [['fx-b', 'fx-c']])

    def test_changed_rerun_if_changed_file_cleans_the_crate(self):
        self.abort_with_script()
        (self.root / 'crates' / 'fx-a' / 'data.txt').write_text('data two')
        self.snapshot(FAKE_SCRIPT='1', FX_VAR='one')
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])

    def test_changed_rerun_if_env_changed_variable_cleans_the_crate(self):
        self.abort_with_script()
        self.snapshot(FAKE_SCRIPT='1', FX_VAR='two')
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])

    def test_missing_build_script_output_cleans_the_crate(self):
        self.abort_with_script()
        (self.target / 'build' / 'fx-a' / 'output').unlink()
        self.snapshot(FAKE_SCRIPT='1', FX_VAR='one')
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])

    def test_build_script_without_marker_inputs_means_clean(self):
        self.abort_with_script()
        for path in (self.target / cargo_units.DIRECTORY).glob('*.json'):
            data = json.loads(path.read_text())
            if data['inputs'] is not None:
                data['inputs'] = 'broken'
                path.write_text(json.dumps(data))
        self.snapshot(FAKE_SCRIPT='1', FX_VAR='one')
        self.assertEqual(self.cleaned(), [['fx-a', 'fx-b', 'fx-c']])


class TrackerTests(unittest.TestCase):
    """The library and its test harness: cargo reports two artifacts that look the same."""
    TARGET = {'kind': ['lib'], 'crate_types': ['lib'], 'name': 'fx', 'src_path': '/w/crates/fx/src/lib.rs'}

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.target = Path(temp.name)
        self.produced = self.target / 'libfx.rlib'
        self.produced.write_text('artifact')

    def tracker(self, carried=(), modes=('build', 'test')):
        units = [{'pkg_id': 'fx', 'target': self.TARGET, 'profile': {'opt_level': '0'}, 'features': [],
                  'mode': mode, 'dependencies': []} for mode in modes]
        plan = cargo_units.Plan({'units': units}, Path('/w'), {'fx': ('fx@0.1.0', 'digest', Path('/w/crates/fx'))},
                                'context')
        return cargo_units.Tracker(self.target / cargo_units.DIRECTORY, plan, dict.fromkeys(carried))

    def report(self, tracker, fresh):
        tracker.observe_line(json.dumps({
            'reason': 'compiler-artifact', 'package_id': 'fx', 'target': self.TARGET, 'features': [],
            'profile': {'opt_level': '0'}, 'fresh': fresh, 'filenames': [str(self.produced)]}).encode())
        self.assertFalse(tracker.failed)
        return set(cargo_units.read_markers(tracker.directory))

    def test_no_marker_before_every_unit_of_the_group_was_reported(self):
        tracker = self.tracker()
        self.assertEqual(self.report(tracker, False), set())
        self.assertEqual(self.report(tracker, False), tracker.plan.required['fx@0.1.0'])

    def test_artifact_that_cargo_found_fresh_is_not_vouched_for_without_a_marker(self):
        keys = self.tracker().plan.required['fx@0.1.0']
        for carried in ((), sorted(keys)[:1]):
            for order in ((True, True), (False, True), (True, False)):
                with self.subTest(carried=len(carried), order=order):
                    tracker = self.tracker(carried)
                    self.report(tracker, order[0])
                    self.assertEqual(self.report(tracker, order[1]), set())

    def test_fresh_artifact_with_a_valid_marker_is_marked_again(self):
        keys = self.tracker().plan.required['fx@0.1.0']
        tracker = self.tracker(keys)
        self.report(tracker, True)
        self.assertEqual(self.report(tracker, True), keys)

    def test_output_of_a_build_script_that_was_not_compiled_now_is_not_vouched_for(self):
        script = dict(self.TARGET, kind=['custom-build'], crate_types=['bin'], name='build-script-build')
        unit = {'pkg_id': 'fx', 'target': script, 'profile': {'opt_level': '0'}, 'features': []}
        units = [dict(unit, mode='build', dependencies=[]),
                 dict(unit, mode='run-custom-build', dependencies=[{'index': 0, 'extern_crate_name': 'build_script_build'}])]
        out = self.target / 'build/fx/out'
        out.mkdir(parents=True)
        (out.parent / 'output').write_text('cargo:rerun-if-env-changed=FX_UNSET\n')
        for fresh, marked in ((False, 2), (True, 0)):
            with self.subTest(fresh=fresh):
                plan = cargo_units.Plan({'units': units}, Path('/w'),
                                        {'fx': ('fx@0.1.0', 'digest', Path('/w/crates/fx'))}, 'context')
                tracker = cargo_units.Tracker(self.target / f'markers-{fresh}', plan, {})
                for message in ({'reason': 'compiler-artifact', 'target': script, 'features': [], 'fresh': fresh,
                                 'profile': {'opt_level': '0'}, 'filenames': [str(self.produced)]},
                                {'reason': 'build-script-executed', 'out_dir': str(out)}):
                    tracker.observe_line(json.dumps(dict(message, package_id='fx')).encode())
                self.assertFalse(tracker.failed)
                self.assertEqual(len(list(tracker.directory.glob('*.json'))), marked)

    def test_markers_do_not_wait_for_the_disk(self):
        tracker = self.tracker()
        with mock.patch.object(os, 'fsync', side_effect=AssertionError('fsync blocks the reader of cargo output')):
            self.report(tracker, False)
            self.assertEqual(self.report(tracker, False), tracker.plan.required['fx@0.1.0'])

    def test_package_with_a_unit_of_an_unknown_mode_is_never_finished(self):
        for modes, finished in ((('build',), True), (('build', 'new-mode'), False)):
            with self.subTest(modes):
                plan = self.tracker(modes=modes).plan
                carried = dict.fromkeys(plan.required['fx@0.1.0'])
                self.assertEqual(plan.finished('fx@0.1.0', carried), finished)


class UnitTests(unittest.TestCase):
    def test_key_context_changes_with_every_covered_input(self):
        base = dict(scope='s', command='test', root_digest='r', rustc_version='v', environment={})
        reference = cargo_units.key_context(**base)
        for field, value in (('scope', 't'), ('command', 'check'), ('root_digest', 'q'),
                             ('rustc_version', 'w'), ('environment', {'RUSTFLAGS': '-O'}),
                             ('environment', {'CARGO_PROFILE_DEV_DEBUG': '0'})):
            self.assertNotEqual(cargo_units.key_context(**dict(base, **{field: value})), reference, field)
        self.assertEqual(cargo_units.key_context(**dict(base, environment={'HOME': 'x', 'CARGO_BUILD_JOBS': '3'})),
                         reference)

    def test_atomic_marker_write_leaves_no_temporary_file(self):
        with tempfile.TemporaryDirectory() as name:
            directory = Path(name) / cargo_units.DIRECTORY
            key = hashlib.sha256(b'k').hexdigest()
            cargo_units.write_marker(directory, {
                'format': cargo_units.FORMAT, 'key': key, 'package': 'p', 'inputs': None,
                'outputs': {'deps/p.rlib': [1, 1]}})
            self.assertEqual([path.name for path in directory.iterdir()], [f'{key}.json'])
            self.assertEqual(list(cargo_units.read_markers(directory)), [key])


if __name__ == '__main__':
    unittest.main()
