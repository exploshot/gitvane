import importlib.util
import getpass
import io
import json
import os
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
import re
import sys
import tempfile
import unittest
from unittest import mock

INPUTS = (
    'ci/src/index.ts',
    'ci/src/sharded_cargo_paths.json',
    'tools/ci/sharded_cargo_tests.py',
)


SCRIPT = Path(__file__).resolve().parents[1] / 'sharded_cargo_tests.py'
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location('sharded_cargo_tests', SCRIPT)
shards = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(shards)


def binary(package, target, names, executable='/usr/bin/true'):
    return {'package': package, 'target': target, 'names': names,
            'executable': executable, 'cwd': '/tmp'}


def manifest(mode, binaries, skips=()):
    return {'mode': mode, 'skips': list(skips),
            'selected': sum(len(shards.selected_names(item, mode, skips))
                            for item in binaries),
            'built': [{key: value for key, value in item.items() if key != 'names'}
                      for item in binaries], 'binaries': binaries}


class ShardedCargoTests(unittest.TestCase):
    def setUp(self):
        records = tempfile.TemporaryDirectory()
        self.addCleanup(records.cleanup)
        self.records = Path(records.name) / 'executed'
        patcher = mock.patch.object(shards, 'EXECUTED_DIRECTORY', self.records)
        patcher.start()
        self.addCleanup(patcher.stop)
        source_home = Path(records.name) / 'source-home'
        source_home.mkdir()
        (source_home / '.gitconfig').write_text('')
        self.passthrough_user_switch = mock.patch.object(
            shards.rust_test_runner, 'unprivileged_command',
            side_effect=lambda command, environment: command)
        for patcher in (
                mock.patch.dict(shards.os.environ, {
                    'RUST_TEST_HOME': str(source_home),
                    'RUST_TEST_USER': getpass.getuser()}),
                self.passthrough_user_switch):
            patcher.start()
            self.addCleanup(patcher.stop)

    def test_shards_and_serial_write_executed_records_that_check_executed_sums(self):
        ordinary = binary('store', 'store_integration', ['ordinary', 'timed_one'])
        data = manifest('workspace', [ordinary])
        data['serialSelected'] = 1
        data['rootTests'] = []
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            with mock.patch.dict(shards.lane_population.SERIAL_BUDGET_TESTS,
                                 {'store/store_integration': ('timed_one',)}, clear=True), \
                    mock.patch.object(shards, 'validate_manifest_executables'), \
                    mock.patch.object(shards, 'shard_environment', return_value={}), \
                    mock.patch.object(shards, 'run_binary', return_value=(True, 1, 0, 1)), \
                    redirect_stdout(io.StringIO()):
                shards.run(path, 0, 1)
                shards.run_serial(path)
                self.assertEqual(sorted(item.name for item in self.records.iterdir()),
                                 ['serial.log', 'shard-0.log'])
                shards.check_executed(path, self.records)
                (self.records / 'serial.log').unlink()
                with self.assertRaisesRegex(ValueError, 'expected 2, executed 1'):
                    shards.check_executed(path, self.records)

    def test_check_executed_sums_a_bin_and_test_target_sharing_a_name(self):
        data = manifest('workspace', [binary('gitvane-daemon', 'verify_daemon_bundle', []),
                                      binary('gitvane-daemon', 'verify_daemon_bundle', ['a', 'b'])])
        data['rootTests'] = []
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            self.records.mkdir()
            record = self.records / 'shard-0.log'
            record.write_text('LANE_TARGET gitvane-daemon/verify_daemon_bundle executed=0\n'
                              'LANE_TARGET gitvane-daemon/verify_daemon_bundle executed=2\n')
            with redirect_stdout(io.StringIO()):
                shards.check_executed(path, self.records)
                record.write_text('LANE_TARGET gitvane-daemon/verify_daemon_bundle executed=1\n')
                with self.assertRaisesRegex(ValueError, 'expected 2, executed 1'):
                    shards.check_executed(path, self.records)

    def test_check_executed_fails_without_records(self):
        data = manifest('workspace', [binary('store', 'store_integration', ['one'])])
        data['rootTests'] = []
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            self.records.mkdir()
            with self.assertRaisesRegex(ValueError, 'no executed-test records'):
                shards.check_executed(path, self.records)

    def test_unprivileged_binary_preserves_limits_and_shard_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            environment = {'TMPDIR': directory, 'HOME': f'{directory}/home',
                           'XDG_DATA_HOME': f'{directory}/data'}
            item = binary('store', 'store_integration', ['one'])

            def launch(command, **kwargs):
                self.assertEqual(command[0], 'limit-preserving-runner')
                self.assertEqual(kwargs['env']['RUST_TEST_THREADS'], '4')
                for name, value in environment.items():
                    self.assertEqual(kwargs['env'][name], value)
                Path(command[command.index('--logfile') + 1]).write_text('ok one\n')
                return mock.Mock(returncode=0, stdout=(
                    'test result: ok. 1 passed; 0 failed; 0 ignored; '
                    '0 measured; 0 filtered out; finished in 0.00s\n'))

            with mock.patch.dict(shards.os.environ, {'RUST_TEST_USER': 'test-user', 'RUST_TEST_THREADS': '4'}), \
                    mock.patch.object(shards.pwd, 'getpwnam', return_value=mock.Mock()), \
                    mock.patch.object(shards.os, 'chown'), \
                    mock.patch.object(shards.rust_test_runner, 'unprivileged_command',
                                      side_effect=lambda args, env: ['limit-preserving-runner', *args]) as build, \
                    mock.patch.object(shards.subprocess, 'run', side_effect=launch):
                self.assertEqual(shards.run_binary(item, ['one'], True, environment),
                                 (True, 1, 0, 1))
            build.assert_called_once()
            self.assertEqual(build.call_args.args[1], environment)
            self.assertEqual(build.call_args.args[0][:3], ['/usr/bin/true', 'one', '--exact'])

    def test_prepare_emits_rendered_diagnostic_on_failed_build(self):
        rendered = 'error[E0001]: test target failed to compile\n'
        message = {'reason': 'compiler-message',
                   'message': {'rendered': rendered}}
        process = mock.Mock(stdout=[json.dumps(message)])
        process.wait.return_value = 101
        stderr = io.StringIO()
        with mock.patch.object(shards, 'package_metadata', return_value={}), \
                mock.patch.object(shards.subprocess, 'Popen', return_value=process) as launch, \
                redirect_stderr(stderr):
            with self.assertRaisesRegex(ValueError, 'cargo test --no-run exited 101'):
                shards.prepare('unused.json', 'workspace')
        self.assertEqual(stderr.getvalue(), rendered)
        launch.assert_called_once_with(
            [sys.executable, str(shards.SNAPSHOT), 'test', '--locked',
             '--workspace', '--exclude', 'ngg', '--no-fail-fast', '--no-run',
             '--message-format=json'],
            stdout=shards.subprocess.PIPE, text=True)

    def test_package_prepare_compiles_only_the_selected_target(self):
        process = mock.Mock(stdout=[])
        process.wait.return_value = 101
        root_test = {'package': 'store', 'target': 'store_integration',
                     'name': 'sql_permissions::requires_root'}
        with mock.patch.object(shards, 'package_metadata', return_value={}), \
                mock.patch.object(shards.subprocess, 'Popen', return_value=process) as launch:
            with self.assertRaisesRegex(ValueError, 'cargo test --no-run exited 101'):
                shards.prepare('unused.json', 'package', [root_test],
                               'store', 'store_integration')
        launch.assert_called_once_with(
            [sys.executable, str(shards.SNAPSHOT), 'test', '--locked',
             '-p', 'store', '--test', 'store_integration', '--no-run',
             '--message-format=json'],
            stdout=shards.subprocess.PIPE, text=True)

    def test_copy_root_is_shared_with_ci_and_cache_is_unmounted(self):
        root = SCRIPT.parents[2]
        config = root / 'ci/src/sharded_cargo_paths.json'
        source = (root / 'ci/src/index.ts').read_text()
        self.assertEqual(shards.COPY_ROOT,
                         Path(json.loads(config.read_text())['copyRoot']))
        self.assertIn("import shardPaths from './sharded_cargo_paths.json'", source)
        self.assertIn('const SHARDED_TEST_COPY_ROOT = shardPaths.copyRoot', source)
        self.assertIn('.withoutMount(CARGO_TARGET_PATH)', source)
        self.assertIn('prepared.directory(`${SHARDED_TEST_COPY_ROOT}/${inventory.mode}`)',
                      source)
        self.assertIn(".withExec(['chown', '-R', RUST_TEST_USER, CARGO_TARGET_PATH])",
                      source)
        self.assertIn("'ci/src/sharded_cargo_paths.json'", source)

    def test_prepare_snapshots_artifact_paths_without_rewriting_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            target = root / 'target'
            deps = target / 'debug/deps'
            deps.mkdir(parents=True)
            executable = deps / 'store-hash'
            executable.write_text('binary')
            executable.chmod(0o755)
            sidecar = target / 'debug/gv'
            sidecar.write_text('sidecar')
            sidecar.chmod(0o755)
            out_dir = target / 'debug/build/ngg-hash/out'
            out_dir.mkdir(parents=True)
            capability = out_dir / 'capabilities.json'
            capability.write_text('{}')
            unreported = target / 'debug/unreported'
            unreported.write_text('unreported')
            unreported.chmod(0o755)
            library = deps / 'libsample.so'
            library.write_text('library')
            fingerprint = target / 'debug/.fingerprint/sample'
            fingerprint.parent.mkdir(parents=True)
            fingerprint.write_text('fingerprint')
            incremental = target / 'debug/incremental/sample'
            incremental.parent.mkdir(parents=True)
            incremental.write_text('incremental')
            artifact = {'reason': 'compiler-artifact', 'executable': str(executable),
                        'profile': {'test': True}, 'package_id': 'store-id',
                        'target': {'name': 'store_integration', 'kind': ['test']}}
            sidecar_artifact = {'reason': 'compiler-artifact',
                                'executable': str(sidecar),
                                'profile': {'test': False},
                                'target': {'name': 'gv', 'kind': ['bin']}}
            build_script = {'reason': 'build-script-executed',
                            'out_dir': str(out_dir)}
            process = mock.Mock(stdout=[json.dumps(item) for item in
                                        (artifact, sidecar_artifact, build_script)])
            process.wait.return_value = 0
            output = root / 'manifest.json'
            copied = root / 'copied'
            with mock.patch.object(shards, 'TARGET_ROOT', target), \
                    mock.patch.object(shards, 'COPY_ROOT', copied), \
                    mock.patch.object(shards, 'package_metadata', return_value={
                        'store-id': {'name': 'store',
                                     'manifest_path': '/src/crates/store/Cargo.toml',
                                     'targets': [{'name': 'store_integration',
                                                  'kind': ['test']}]}}), \
                    mock.patch.object(shards.subprocess, 'Popen', return_value=process), \
                    mock.patch.object(shards, 'test_names',
                                      return_value=['one', 'other']), \
                    mock.patch.object(shards, 'MIN_TEST_BINARIES', {'package': 1}), \
                    mock.patch.object(shards.lane_population, 'pinned_population',
                                      return_value=2):
                shards.prepare(output, 'package', [{'package': 'store',
                                                    'target': 'store_integration',
                                                    'name': 'one'}],
                               package='store', target='store_integration')
                data = json.loads(output.read_text())
                shards.validate_manifest_executables(data)
            recorded = Path(data['binaries'][0]['executable'])
            self.assertEqual(recorded, executable)
            self.assertEqual(data['built'][0]['executable'], str(recorded))
            snapshot = copied / 'package'
            self.assertEqual((snapshot / 'debug/deps/store-hash').read_text(),
                             executable.read_text())
            self.assertEqual((snapshot / 'debug/gv').read_text(),
                             sidecar.read_text())
            self.assertEqual((snapshot / 'debug/build/ngg-hash/out/capabilities.json').read_text(),
                             capability.read_text())
            self.assertTrue((snapshot / 'tmp').is_dir())
            self.assertFalse((snapshot / 'debug/unreported').exists())
            self.assertFalse((snapshot / 'debug/deps/libsample.so').exists())
            self.assertFalse((snapshot / 'debug/.fingerprint').exists())
            self.assertFalse((snapshot / 'debug/incremental').exists())

    def test_manifest_rejects_external_path_even_when_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            copied = root / 'copied'
            runtime = copied / 'workspace'
            runtime.mkdir(parents=True)
            external = root / 'outside'
            external.write_text('binary')
            external.chmod(0o755)
            item = binary('store', 'store_integration',
                          ['repository_leases::one'], str(external))
            with mock.patch.object(shards, 'TARGET_ROOT', root / 'target'), \
                    mock.patch.object(shards, 'COPY_ROOT', copied):
                with self.assertRaises(ValueError) as caught:
                    shards.validate_manifest_executables(manifest('workspace', [item]))
            self.assertEqual(str(caught.exception),
                             f'test executable is outside the target directory: {external}')

    def test_shard_rejects_missing_snapshot_executable_with_manifest_path(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            target = root / 'target'
            executable = target / 'debug/deps/harness'
            executable.parent.mkdir(parents=True)
            executable.write_text('binary')
            executable.chmod(0o755)
            copied = root / 'copied'
            (copied / 'workspace').mkdir(parents=True)
            item = binary('store', 'store_integration',
                          ['repository_leases::one'], str(executable))
            path = root / 'manifest.json'
            path.write_text(json.dumps(manifest('workspace', [item])))
            with mock.patch.object(shards, 'TARGET_ROOT', target), \
                    mock.patch.object(shards, 'COPY_ROOT', copied), \
                    mock.patch.object(shards, 'run_binary') as run_binary:
                with self.assertRaises(ValueError) as caught:
                    shards.run(path, 0, 1)
            self.assertEqual(str(caught.exception),
                             f'missing test executable from target snapshot: {executable}')
            run_binary.assert_not_called()

    def test_snapshot_binary_runs_at_original_target_path(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            target = root / 'target'
            copied = root / 'copied'
            runtime = copied / 'workspace'
            executable = target / 'debug/deps/harness'
            executable.parent.mkdir(parents=True)
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import os\n'
                'import sys\n'
                'from pathlib import Path\n'
                'assert os.environ["LD_LIBRARY_PATH"].startswith(os.environ["TARGET_PATH"])\n'
                'Path(sys.argv[sys.argv.index("--logfile") + 1]).write_text('
                '"ok repository_leases::one\\n")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            snapshot = runtime / 'debug/deps/harness'
            snapshot.parent.mkdir(parents=True)
            snapshot.write_text(executable.read_text())
            snapshot.chmod(0o755)
            item = binary('store', 'store_integration',
                          ['repository_leases::one'], str(executable))
            path = root / 'manifest.json'
            path.write_text(json.dumps(manifest('workspace', [item])))
            with mock.patch.object(shards, 'TARGET_ROOT', target), \
                    mock.patch.object(shards, 'COPY_ROOT', copied), \
                    mock.patch.dict(shards.os.environ,
                                    {'TARGET_PATH': str(target)}):
                shards.run(path, 0, 1)

    def test_zero_accounted_tests_fail(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            copied = root / 'copied'
            runtime = copied / 'workspace'
            target = root / 'target'
            executable = target / 'debug/deps/harness'
            executable.parent.mkdir(parents=True)
            executable.write_text('binary')
            executable.chmod(0o755)
            snapshot = runtime / 'debug/deps/harness'
            snapshot.parent.mkdir(parents=True)
            snapshot.write_text('binary')
            snapshot.chmod(0o755)
            item = binary('store', 'store_integration',
                          ['repository_leases::one'], str(executable))
            path = root / 'manifest.json'
            path.write_text(json.dumps(manifest('workspace', [item])))
            with mock.patch.object(shards, 'TARGET_ROOT', target), \
                    mock.patch.object(shards, 'COPY_ROOT', copied), \
                    mock.patch.object(shards, 'run_binary',
                                      return_value=(True, 0, 0, 0)):
                with self.assertRaisesRegex(ValueError,
                                            '0 tests accounted, expected 1'):
                    shards.run(path, 0, 1)

    def test_package_floor_is_the_pinned_population_less_the_skips(self):
        pinned = shards.lane_population.pinned_population('store', 'store_integration')
        self.assertGreater(pinned, 0)
        self.assertLess(pinned, 2000)
        names = [f'module::test_{index}' for index in range(pinned)]
        item = binary('store', 'store_integration', names)
        self.assertEqual(shards.check_discovery([item], [item], 'package', []), pinned)
        shrunk = binary('store', 'store_integration', names[:-1])
        with self.assertRaisesRegex(ValueError, f'minimum {pinned}'):
            shards.check_discovery([shrunk], [shrunk], 'package', [])
        empty = binary('store', 'store_integration', [])
        with self.assertRaisesRegex(ValueError, f'minimum {pinned}'):
            shards.check_discovery([empty], [empty], 'package', [])

    def test_package_floor_refuses_an_unpinned_target(self):
        item = binary('store', 'unpinned_target', ['one'])
        with self.assertRaisesRegex(ValueError, 'no single pinned test population'):
            shards.check_discovery([item], [item], 'package', [])

    def test_root_only_exclusion_requires_discovered_lane_identity(self):
        item = binary('store', 'store_integration',
                      ['sql_permissions::requires_root', 'sql_permissions::ordinary'])
        roots = [{'package': 'store', 'target': 'store_integration',
                  'name': 'sql_permissions::requires_root'}]
        with mock.patch.object(shards, 'MIN_TEST_BINARIES', {'workspace': 1}), \
                mock.patch.object(shards, 'MIN_SELECTED_TESTS', {'workspace': 1}), \
                mock.patch.dict(shards.lane_population.ADDED_TEST_NAMES, {}, clear=True), \
                mock.patch.dict(shards.lane_population.REQUIRED_TEST_NAMES, {}, clear=True):
            self.assertEqual(shards.check_discovery([item], [item], 'workspace',
                                                    ['requires_root'], roots), 1)
            with self.assertRaisesRegex(ValueError, 'root-only test identities differ'):
                shards.check_discovery([item], [item], 'workspace',
                                       ['requires_root'], [])

    def test_package_root_only_exclusion_and_outcome_are_accounted(self):
        item = binary('store', 'store_integration',
                      ['sql_permissions::requires_root', 'sql_permissions::ordinary',
                       'sql_permissions::another'])
        root_test = {'package': 'store', 'target': 'store_integration',
                     'name': 'sql_permissions::requires_root'}
        data = manifest('package', [item], ['requires_root'])
        data['rootTests'] = [root_test]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            with mock.patch.object(shards, 'validate_manifest_executables'), \
                    mock.patch.object(shards, 'run_binary', return_value=(True, 1, 0, 1)) as runner, \
                    mock.patch.object(shards, 'MIN_TEST_BINARIES', {'package': 1}), \
                    mock.patch.object(shards.lane_population, 'pinned_population',
                                      return_value=2), \
                    redirect_stdout(io.StringIO()):
                shards.run_root(path)
                runner.assert_called_once_with(item, [root_test['name']], False)
                data['rootTests'] = []
                path.write_text(json.dumps(data))
                with self.assertRaisesRegex(ValueError, 'root-only test inventory is empty'):
                    shards.run_root(path)

    def test_root_only_ignored_or_missing_outcome_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            target = root / 'target'
            executable = target / 'debug/deps/harness'
            executable.parent.mkdir(parents=True)
            executable.write_text('binary')
            executable.chmod(0o755)
            copied = root / 'copied'
            snapshot = copied / 'workspace/debug/deps/harness'
            snapshot.parent.mkdir(parents=True)
            snapshot.write_text('binary')
            snapshot.chmod(0o755)
            item = binary('store', 'store_integration',
                          ['sql_permissions::requires_root'], str(executable))
            data = manifest('workspace', [item], ['requires_root'])
            root_test = {'package': 'store', 'target': 'store_integration',
                         'name': 'sql_permissions::requires_root'}
            data['rootTests'] = [root_test]
            path = root / 'manifest.json'
            path.write_text(json.dumps(data))
            for result in ((True, 0, 1, 1), (True, 0, 0, 0)):
                with self.subTest(result=result), \
                        mock.patch.object(shards, 'TARGET_ROOT', target), \
                        mock.patch.object(shards, 'COPY_ROOT', copied), \
                        mock.patch.object(shards, 'run_binary', return_value=result), \
                        mock.patch.object(shards, 'MIN_TEST_BINARIES', {'workspace': 1}), \
                        mock.patch.object(shards, 'MIN_SELECTED_TESTS', {'workspace': 0}), \
                        mock.patch.dict(shards.lane_population.ADDED_TEST_NAMES, {}, clear=True), \
                        mock.patch.dict(shards.lane_population.REQUIRED_TEST_NAMES, {}, clear=True):
                    with self.assertRaises(ValueError) as caught:
                        shards.run_root(path)
                    self.assertEqual(str(caught.exception),
                                     f'root-only test did not pass: {root_test}')

    def test_ci_parser_accepts_passed_and_ignored_population(self):
        source = (SCRIPT.parents[2] / 'ci/src/index.ts').read_text()
        matcher = re.search(r'output\.matchAll\(/(\^LANE_POPULATION.+\$)/gm\)', source)
        self.assertIsNotNone(matcher)
        sample = ('LANE_POPULATION shard=0 selected=2 accounted=2 '
                  'passed=1 ignored=1 binaries=1')
        population = re.fullmatch(matcher.group(1), sample)
        self.assertIsNotNone(population)
        self.assertEqual(tuple(map(int, population.groups())), (0, 2, 2, 1, 1, 1))

    def test_built_binary_missing_from_discovery_fails(self):
        first = binary('package', 'first', ['one'], '/tmp/first')
        second = binary('package', 'second', ['two'], '/tmp/second')
        data = manifest('workspace', [first])
        data['built'].append({key: value for key, value in second.items()
                              if key != 'names'})
        with self.assertRaisesRegex(ValueError, 'binary identities differ'):
            shards.check_partition(data, shards.shard_selections(data, 1))

    def test_missing_discovered_test_replaced_by_extra_fails(self):
        item = binary('package', 'first', ['one', 'two'])
        data = manifest('workspace', [item])
        selections = [[(item, ['one', 'three'])]]
        self.assertEqual(len(item['names']), len(selections[0][0][1]))
        with self.assertRaisesRegex(ValueError, 'test identities differ'):
            shards.check_partition(data, selections)

    def test_test_assigned_to_two_shards_fails(self):
        item = binary('package', 'first', ['one'])
        data = manifest('workspace', [item])
        selections = [[(item, ['one'])], [(item, ['one'])]]
        with self.assertRaisesRegex(ValueError, 'test identities differ'):
            shards.check_partition(data, selections)

    def test_shard_environment_is_private_and_preserves_git_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            source = base / 'original-home'
            source.mkdir()
            (source / '.gitconfig').write_text('[user]\nname = Test\n')
            with mock.patch.dict(shards.os.environ,
                                 {'RUST_TEST_USER': 'test-runner',
                                  'RUST_TEST_HOME': str(source)}), \
                    mock.patch.object(shards.pwd, 'getpwnam') as account, \
                    mock.patch.object(shards.os, 'chown') as chown:
                account.return_value.pw_uid = 123
                account.return_value.pw_gid = 456
                first = shards.shard_environment(base / 'first', True)
                second = shards.shard_environment(base / 'second', True)
            self.assertNotEqual(first['TMPDIR'], second['TMPDIR'])
            self.assertNotEqual(first['HOME'], second['HOME'])
            self.assertNotEqual(first['XDG_DATA_HOME'], second['XDG_DATA_HOME'])
            self.assertNotEqual(first['XDG_RUNTIME_DIR'], second['XDG_RUNTIME_DIR'])
            self.assertNotEqual(first['GITVANE_DATA_DIR'], second['GITVANE_DATA_DIR'])
            self.assertNotEqual(first['GITVANE_DAEMON_RUNTIME_BASE'],
                                second['GITVANE_DAEMON_RUNTIME_BASE'])
            self.assertTrue(all(Path(path).is_dir() for path in first.values()))
            self.assertTrue(all(Path(path).is_dir() for path in second.values()))
            self.assertEqual(Path(first['XDG_RUNTIME_DIR']).stat().st_mode & 0o777,
                             shards.RUNTIME_DIRECTORY_MODE)
            self.assertEqual(Path(first['GITVANE_DAEMON_RUNTIME_BASE']).stat().st_mode & 0o777,
                             shards.RUNTIME_DIRECTORY_MODE)
            owned = {call.args[0] for call in chown.call_args_list}
            self.assertTrue({Path(first[name]) for name in ('TMPDIR', 'HOME',
                                                             'XDG_RUNTIME_DIR',
                                                             'GITVANE_DATA_DIR',
                                                             'GITVANE_DAEMON_RUNTIME_BASE')} <= owned)
            self.assertEqual((Path(first['HOME']) / '.gitconfig').read_text(),
                             (source / '.gitconfig').read_text())
            self.assertGreater(chown.call_count, 0)

    def test_two_runnable_shards_receive_distinct_temp_and_home(self):
        items = [binary('store', f'integration_{index}',
                        [f'repository_leases::test_{index}'])
                 for index in range(2)]
        data = manifest('workspace', items)
        environments = []

        def run_binary(_binary, _names, _unprivileged, environment):
            environments.append(environment)
            return True, 1, 0, 1

        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            with mock.patch.object(shards, 'validate_manifest_executables'), \
                    mock.patch.object(shards, 'run_binary', side_effect=run_binary), \
                    redirect_stdout(io.StringIO()):
                shards.run(path, 0, 2)
                shards.run(path, 1, 2)
        self.assertEqual(len(environments), 2)
        for name in ('TMPDIR', 'HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR',
                     'GITVANE_DATA_DIR', 'GITVANE_DAEMON_RUNTIME_BASE'):
            self.assertNotEqual(environments[0][name], environments[1][name])

    def test_binary_receives_private_temp_and_home(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            executable = root / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import os\n'
                'import sys\n'
                'from pathlib import Path\n'
                'assert Path(os.environ["TMPDIR"]).is_dir()\n'
                'assert Path(os.environ["HOME"]).is_dir()\n'
                'assert Path(os.environ["XDG_DATA_HOME"]).is_dir()\n'
                'assert Path(os.environ["XDG_RUNTIME_DIR"]).is_dir()\n'
                'assert Path(os.environ["GITVANE_DATA_DIR"]).is_dir()\n'
                'assert Path(os.environ["GITVANE_DAEMON_RUNTIME_BASE"]).is_dir()\n'
                'print("test one ... ok")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
                'Path(sys.argv[sys.argv.index("--logfile") + 1]).write_text("ok one\\n")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one'], str(executable))
            item['cwd'] = directory
            environment = shards.shard_environment(root / 'shard', False)
            self.assertEqual(shards.run_binary(item, ['one'], False, environment),
                             (True, 1, 0, 1))

    def test_empty_inherited_data_dir_is_unset_for_test_binary(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import os\n'
                'import sys\n'
                'from pathlib import Path\n'
                'assert "GITVANE_DATA_DIR" not in os.environ\n'
                'Path(sys.argv[sys.argv.index("--logfile") + 1]).write_text("ok one\\n")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one'], str(executable))
            item['cwd'] = directory
            with mock.patch.dict(shards.os.environ, {'GITVANE_DATA_DIR': ''}):
                self.assertEqual(shards.run_binary(item, ['one'], False),
                                 (True, 1, 0, 1))

    def test_binary_without_summary_reports_key_status_and_output(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'print("binary stopped before summary")\n'
                'sys.exit(137)\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one'], str(executable))
            item['cwd'] = directory
            output = io.StringIO()
            with redirect_stdout(output):
                result = shards.run_binary(item, ['one'], False)
            self.assertEqual(result, (False, 0, 0, 0))
            self.assertIn('store/store_integration: missing final test summary; '
                          'exit status 137; summary count 0',
                          output.getvalue())
            self.assertIn('last output lines:', output.getvalue())
            self.assertIn('binary stopped before summary', output.getvalue())

    def test_nested_child_summary_uses_final_harness_summary(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'from pathlib import Path\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 1 filtered out; finished in 0.00s")\n'
                'Path(sys.argv[sys.argv.index("--logfile") + 1]).write_text('
                '"ok one\\nok two\\n")\n'
                'print("test result: ok. 2 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.01s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one', 'two'], str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, item['names'], False),
                             (True, 2, 0, 2))

    def test_serial_budget_phase_runs_pinned_names_and_accounts_them(self):
        item = binary('store', 'store_integration', ['timed_one', 'timed_two', 'ordinary'])
        data = manifest('workspace', [item])
        data['serialSelected'] = 2
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            output = io.StringIO()
            with mock.patch.dict(shards.lane_population.SERIAL_BUDGET_TESTS,
                                 {'store/store_integration': ('timed_one', 'timed_two')},
                                 clear=True), \
                    mock.patch.object(shards, 'validate_manifest_executables'), \
                    mock.patch.object(shards, 'shard_environment', return_value={}), \
                    mock.patch.object(shards, 'run_binary', return_value=(True, 1, 0, 1)) as run_binary, \
                    redirect_stdout(output):
                selections = shards.shard_selections(data, 2)
                shards.check_partition(data, selections)
                self.assertEqual(selections[0][0][1], ['ordinary'])
                shards.run_serial(path)
            self.assertEqual([call.args[1] for call in run_binary.call_args_list],
                             [['timed_one'], ['timed_two']])
            self.assertIn('LANE_POPULATION serial selected=2 accounted=2 passed=2 ignored=0',
                          output.getvalue())

    def test_unknown_pinned_budget_name_fails_serial_phase(self):
        item = binary('store', 'store_integration', ['ordinary'])
        data = manifest('workspace', [item])
        data['serialSelected'] = 1
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            with mock.patch.dict(shards.lane_population.SERIAL_BUDGET_TESTS,
                                 {'store/store_integration': ('missing_budget_test',)},
                                 clear=True), \
                    mock.patch.object(shards, 'validate_manifest_executables'), \
                    self.assertRaisesRegex(ValueError, 'missing_budget_test'):
                shards.run_serial(path)

    def test_binary_and_tests_partition_once(self):
        names = [f'module::test_{index}' for index in range(80)]
        data = manifest('workspace', [binary('store', 'store_integration', names)])
        selections = shards.shard_selections(data, 4)
        observed = [name for selection in selections for _, group in selection
                    for name in group]
        self.assertEqual(len(observed), len(names))
        self.assertEqual(set(observed), set(names))
        self.assertEqual(sum(bool(selection) for selection in selections), 1)
        shards.check_partition(data, selections)

    def test_ordinary_binary_stays_in_one_shard(self):
        names = [f'module::test_{index}' for index in range(10)]
        data = manifest('workspace', [binary('agents', 'worker', names)])
        selections = shards.shard_selections(data, 4)
        self.assertEqual(sum(bool(selection) for selection in selections), 1)
        self.assertEqual(sum(len(group) for selection in selections
                             for _, group in selection), len(names))

    def test_skipped_only_binary_is_not_executed(self):
        data = manifest('workspace', [binary('store', 'store_integration',
                                            ['sql_permissions::requires_root']),
                                      binary('agents', 'worker', ['worker::one'])],
                        ['requires_root'])
        selections = shards.shard_selections(data, 2)
        self.assertEqual(len(selections), 1)
        self.assertEqual(sum(len(selection) for selection in selections), 2)
        self.assertEqual(sum(len(names) for selection in selections
                             for _, names in selection), 1)
        shards.check_partition(data, selections)

    def test_one_binary_with_two_requested_shards_executes_every_test(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'names = sys.argv[1:sys.argv.index("--exact")]\n'
                'assert "--exact" in sys.argv\n'
                'for name in names: print(f"test {name} ... ok")\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"".join(f"ok {name}\\n" for name in names))\n'
                'print(f"test result: ok. {len(names)} passed; 0 failed; '
                '0 ignored; 0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('workspace-runtime', 'workspace_runtime_integration',
                          ['repository_leases::one', 'lease_gate::two'],
                          str(executable))
            item['cwd'] = directory
            data = manifest('workspace', [item])
            selections = shards.shard_selections(data, 2)
            self.assertEqual(len(selections), 1)
            self.assertEqual([sum(len(names) for _, names in selection)
                              for selection in selections], [2])
            shards.check_partition(data, selections)
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            output = io.StringIO()
            with redirect_stdout(output), \
                    mock.patch.object(shards, 'validate_manifest_executables'):
                shards.run(path, 0, 2)
            self.assertIn('test repository_leases::one ... ok', output.getvalue())
            self.assertIn('test lease_gate::two ... ok', output.getvalue())
            self.assertIn('shard=0 selected=2 accounted=2 passed=2', output.getvalue())

    def test_n_binaries_with_more_requested_shards_yields_n_nonempty_shards(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'names = sys.argv[1:sys.argv.index("--exact")]\n'
                'for name in names: print(f"test {name} ... ok")\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"".join(f"ok {name}\\n" for name in names))\n'
                'print(f"test result: ok. {len(names)} passed; 0 failed; '
                '0 ignored; 0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            items = [binary('workspace-runtime', f'lease_{index}',
                            [f'repository_leases::test_{index}'], str(executable))
                     for index in range(3)]
            for item in items:
                item['cwd'] = directory
            data = manifest('workspace', items)
            selections = shards.shard_selections(data, 5)
            self.assertEqual(len(selections), len(items))
            self.assertEqual([sum(len(names) for _, names in selection)
                              for selection in selections], [1] * len(items))
            shards.check_partition(data, selections)
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            outputs = []
            for index in range(len(items)):
                output = io.StringIO()
                with redirect_stdout(output), \
                        mock.patch.object(shards, 'validate_manifest_executables'):
                    shards.run(path, index, 5)
                outputs.append(output.getvalue())
            for item in items:
                self.assertEqual(sum(f'test {item["names"][0]} ... ok' in output
                                     for output in outputs), 1)
            self.assertEqual(sum('selected=1 accounted=1 passed=1' in output
                                 for output in outputs), len(items))

    def test_exact_filters_preserve_the_allocated_thread_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import os, sys\n'
                'names = sys.argv[1:sys.argv.index("--exact")]\n'
                'assert os.environ["RUST_TEST_THREADS"] == "4"\n'
                'assert not any(arg.startswith("--test-threads") for arg in sys.argv)\n'
                'for name in names: print(f"test {name} ... ok")\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"".join(f"ok {name}\\n" for name in names))\n'
                'print(f"test result: ok. {len(names)} passed; 0 failed; '
                '0 ignored; 0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one', 'two'],
                          str(executable))
            item['cwd'] = directory
            with mock.patch.dict(os.environ, {'RUST_TEST_THREADS': '4'}):
                self.assertEqual(shards.run_binary(item, ['one', 'two'], False),
                                 (True, 2, 0, 2))

    def test_unprivileged_binary_restores_limits_after_switching_user(self):
        self.passthrough_user_switch.stop()
        def execute(command, **kwargs):
            self.assertEqual(command[:5], ['runuser', '-u', 'test-runner', '--', 'env'])
            self.assertEqual(command[6:9], [sys.executable, str(shards.rust_test_runner.SCRIPT),
                                             shards.rust_test_runner.RESTORE_NOFILE])
            self.assertGreater(int(command[9]), 0)
            self.assertEqual(command[10:13], ['/usr/bin/true', 'one', 'two'])
            self.assertEqual(command[13], '--exact')
            self.assertEqual(kwargs['cwd'], '/tmp')
            self.assertEqual(kwargs['env']['CARGO_MANIFEST_DIR'], '/tmp')
            logfile = Path(command[command.index('--logfile') + 1])
            logfile.write_text('ok one\nok two\n')
            return mock.Mock(returncode=0, stdout=(
                'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; '
                '0 filtered out; finished in 0.00s\n'))

        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.dict(shards.os.environ, {'RUST_TEST_USER': 'test-runner'}), \
                mock.patch.object(shards.pwd, 'getpwnam'), \
                mock.patch.object(shards.os, 'chown'), \
                mock.patch.object(shards.subprocess, 'run', side_effect=execute) as launch:
            item = binary('store', 'store_integration', ['one', 'two'])
            self.assertEqual(shards.run_binary(item, item['names'], True, {'TMPDIR': directory}),
                             (True, 2, 0, 2))
            launch.assert_called_once()

    def test_ssh_bootstrap_serializes_shared_resource_uploads(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'from pathlib import Path\n'
                'assert sys.argv.count("--test-threads=1") == 1\n'
                'import os\n'
                'assert os.environ["RUST_TEST_THREADS"] == "4"\n'
                'names = sys.argv[1:sys.argv.index("--exact")]\n'
                'for name in names: print(f"test {name} ... ok")\n'
                'Path(sys.argv[sys.argv.index("--logfile") + 1]).write_text('
                '"".join(f"ok {name}\\n" for name in names))\n'
                'print(f"test result: ok. {len(names)} passed; 0 failed; '
                '0 ignored; 0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('providers-remote', 'ssh_bootstrap', ['one', 'two'],
                          str(executable))
            item['cwd'] = directory
            with mock.patch.dict(os.environ, {'RUST_TEST_THREADS': '4'}):
                self.assertEqual(shards.run_binary(item, item['names'], False),
                                 (True, 2, 0, 2))
            source = (SCRIPT.parents[2] / 'ci/src/index.ts').read_text()
            self.assertIn("const REMOTE_BOOTSTRAP_TEST = 'ssh_bootstrap'", source)
            calls = [line for line in source.splitlines()
                     if '.withExec([...LANE_POPULATION' in line and "'--test', REMOTE_BOOTSTRAP_TEST" in line]
            self.assertEqual(len(calls), 1)
            self.assertIn("'--test', REMOTE_BOOTSTRAP_TEST, '--no-fail-fast', '--', '--test-threads=1'", calls[0])
            self.assertNotIn("'ssh_launcher'", calls[0])
            self.assertIn("const resourceBootstrapTest = packageName === REMOTE_LIVE_PACKAGE && testTarget === REMOTE_BOOTSTRAP_TEST", source)
            self.assertIn("resourceBootstrapTest ? ['--', ...(filter.length === 0 ? [] : [filter]), '--test-threads=1']", source)

    def test_required_test_must_be_selected(self):
        item = binary('git-engine', 'integration', ['required::one', 'other::two'])
        with mock.patch.dict(shards.lane_population.REQUIRED_TEST_NAMES,
                             {'git-engine': ('required::one',)}, clear=True), \
                mock.patch.dict(shards.lane_population.ADDED_TEST_NAMES, {}, clear=True), \
                mock.patch.object(shards, 'MIN_TEST_BINARIES', {'workspace': 1}), \
                mock.patch.object(shards, 'MIN_SELECTED_TESTS', {'workspace': 1}):
            self.assertEqual(shards.check_discovery([item], [item],
                                                    'workspace', []), 2)
            with self.assertRaisesRegex(ValueError, 'required tests absent'):
                shards.check_discovery([item], [item], 'workspace', ['one'])

    def test_phase4_added_test_must_be_selected(self):
        item = binary('git-engine', 'integration', ['graph_pages::new', 'other::two'])
        with mock.patch.dict(shards.lane_population.REQUIRED_TEST_NAMES, {}, clear=True), \
                mock.patch.dict(shards.lane_population.ADDED_TEST_NAMES,
                                {'git-engine': ('graph_pages::new',)}, clear=True), \
                mock.patch.object(shards, 'MIN_TEST_BINARIES', {'workspace': 1}), \
                mock.patch.object(shards, 'MIN_SELECTED_TESTS', {'workspace': 1}):
            self.assertEqual(shards.check_discovery([item], [item],
                                                    'workspace', []), 2)
            with self.assertRaisesRegex(ValueError, 'required tests absent'):
                shards.check_discovery([item], [item], 'workspace', ['new'])

    def test_ignored_test_and_filtered_name_are_accounted(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'assert not any(arg.startswith("--test-threads") for arg in sys.argv)\n'
                'print("test one ... ok")\n'
                'print("test two ... ignored")\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"ok one\\nignored two\\n")\n'
                'print("test result: ok. 1 passed; 0 failed; 1 ignored; '
                '0 measured; 1 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one', 'two', 'three'],
                          str(executable))
            item['cwd'] = directory
            with mock.patch.dict(shards.lane_population.EXPECTED_IGNORED_TESTS,
                                 {'store/store_integration': ('two',)}):
                self.assertEqual(shards.run_binary(item, ['one', 'two'], False),
                                 (True, 1, 1, 2))

    def test_newly_ignored_test_fails_without_changing_discovery(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'print("test repository_leases::one ... ignored")\n'
                'print("test repository_leases::two ... ok")\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"ignored repository_leases::one\\nok repository_leases::two\\n")\n'
                'print("test result: ok. 1 passed; 0 failed; 1 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            names = ['repository_leases::one', 'repository_leases::two']
            item = binary('store', 'store_integration', names,
                          str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, names, False),
                             (False, 1, 1, 2))
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(manifest('workspace', [item])))
            with self.assertRaisesRegex(ValueError, '1 binaries failed'), \
                    mock.patch.object(shards, 'validate_manifest_executables'):
                shards.run(path, 0, 1)

    def test_same_summary_with_wrong_outcome_name_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'print("test other ... ok")\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"ok other\\n")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one'], str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, ['one'], False),
                             (False, 1, 0, 1))

    def test_interleaved_child_output_still_accounts_every_test(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'sys.stdout.write("test one ... ")\n'
                'print("child output")\n'
                'print("ok")\n'
                'print("test two ... ok")\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"ok one\\nok two\\n")\n'
                'print("test result: ok. 2 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one', 'two'],
                          str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, ['one', 'two'], False),
                             (True, 2, 0, 2))

    def test_libtest_logfile_status_variants_parse(self):
        with tempfile.TemporaryDirectory() as directory:
            logfile = Path(directory) / 'outcomes.log'
            names = ['one', 'two', 'three', 'four', 'five', 'six']
            logfile.write_text(
                'ok one <0.001s>\n'
                'failed two\n'
                'failed: assertion mismatch three\n'
                'failed (time limit exceeded) four\n'
                'ignored: requires root five\n'
                '         1,234 ns/iter (+/- 12) six\n'
            )
            self.assertEqual(shards.logfile_outcomes(logfile, names),
                             list(zip(names, ['ok', 'failed', 'failed',
                                              'failed', 'ignored', 'bench'])))

    def test_summary_logfile_count_mismatch_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"ok one\\n")\n'
                'print("test result: ok. 2 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one', 'two'],
                          str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, ['one', 'two'], False),
                             (False, 2, 0, 2))

    def test_missing_logfile_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'print("test one ... ok")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one'], str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, ['one'], False),
                             (False, 1, 0, 1))

    def test_unparseable_logfile_line_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"passed one\\n")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one'], str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, ['one'], False),
                             (False, 1, 0, 1))

    def test_same_name_in_separate_binaries_is_counted_twice(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'print("test repository_leases::one ... ok")\n'
                'open(sys.argv[sys.argv.index("--logfile") + 1], "w").write('
                '"ok repository_leases::one\\n")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            first = binary('package', 'first', ['repository_leases::one'],
                           str(executable))
            second = binary('package', 'second', ['repository_leases::one'],
                            str(executable))
            first['cwd'] = second['cwd'] = directory
            data = manifest('workspace', [first, second])
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            with mock.patch.object(shards, 'validate_manifest_executables'):
                shards.run(path, 0, 1)

    def test_empty_population_fails_before_execution(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(manifest('workspace', [])))
            with self.assertRaisesRegex(ValueError, 'no binaries with selected tests'):
                shards.run(path, 0, 1)

    def test_shard_index_above_effective_count_fails_before_execution(self):
        item = binary('agents', 'worker', ['worker::one'])
        data = manifest('workspace', [item])
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            with self.assertRaisesRegex(ValueError, 'invalid shard index'):
                shards.run(path, 1, 2)


if __name__ == '__main__':
    unittest.main()
