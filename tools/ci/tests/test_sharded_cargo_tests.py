import importlib.util
import getpass
import io
import json
from contextlib import redirect_stdout
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock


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

    def test_check_executed_fails_without_records(self):
        data = manifest('workspace', [binary('store', 'store_integration', ['one'])])
        data['rootTests'] = []
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(data))
            self.records.mkdir()
            with self.assertRaisesRegex(ValueError, 'no executed-test records'):
                shards.check_executed(path, self.records)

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
                        mock.patch.object(shards.lane_population, 'TARGET_ROOT', target), \
                        mock.patch.object(shards.lane_population, 'COPY_ROOT', copied), \
                        mock.patch.object(shards, 'run_binary', return_value=result) as run, \
                        mock.patch.object(shards, 'MIN_TEST_BINARIES', {'workspace': 1}), \
                        mock.patch.object(shards, 'MIN_SELECTED_TESTS', {'workspace': 0}), \
                        mock.patch.dict(shards.lane_population.ADDED_TEST_NAMES, {}, clear=True), \
                        mock.patch.dict(shards.lane_population.REQUIRED_TEST_NAMES, {}, clear=True):
                    with self.assertRaises(ValueError) as caught:
                        shards.run_root(path)
                    self.assertEqual(str(caught.exception),
                                     f'root-only test did not pass: {root_test}')
                    self.assertEqual(run.call_args.args[0]['executable'], str(snapshot))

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


if __name__ == '__main__':
    unittest.main()
