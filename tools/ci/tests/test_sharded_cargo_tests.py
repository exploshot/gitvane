import importlib.util
import json
from pathlib import Path
import re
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


class ShardedCargoTests(unittest.TestCase):
    def test_ci_parser_accepts_passed_and_ignored_population(self):
        source = (SCRIPT.parents[2] / 'ci/src/index.ts').read_text()
        matcher = re.search(r'output\.matchAll\(/(\^LANE_POPULATION.+\$)/gm\)', source)
        self.assertIsNotNone(matcher)
        sample = ('LANE_POPULATION shard=0 selected=2 accounted=2 '
                  'passed=1 ignored=1 binaries=1')
        population = re.fullmatch(matcher.group(1), sample)
        self.assertIsNotNone(population)
        self.assertEqual(tuple(map(int, population.groups())), (0, 2, 2, 1, 1, 1))

    def test_missing_unpinned_binary_is_rejected(self):
        item = binary('unlisted', 'integration', ['one'])
        with mock.patch.object(shards, 'WORKSPACE_TEST_BINARIES', 2):
            with self.assertRaisesRegex(ValueError, 'expected 2 test binaries'):
                shards.check_pinned_inventory([item], 'workspace', [])

    def test_unapproved_zero_test_binary_is_rejected(self):
        item = binary('unlisted', 'integration', [])
        with mock.patch.object(shards, 'WORKSPACE_TEST_BINARIES', 1), \
                mock.patch.object(shards, 'ZERO_TEST_BINARIES', frozenset()):
            with self.assertRaisesRegex(ValueError, 'zero-test binaries differ'):
                shards.check_pinned_inventory([item], 'workspace', [])

    def test_missing_unpinned_test_is_rejected_by_fixed_total(self):
        item = binary('unlisted', 'integration', ['one'])
        self.assertGreater(len(item['names']), 0)
        with mock.patch.object(shards, 'WORKSPACE_SELECTED_TESTS', 2):
            with self.assertRaisesRegex(ValueError, 'expected 2 selected tests'):
                shards.check_selected_inventory([item], 'workspace', [])

    def test_shard_environment_is_private_and_preserves_git_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            source = base / 'original-home'
            source.mkdir()
            (source / '.gitconfig').write_text('[user]\nname = Test\n')
            with mock.patch.object(shards, 'RUST_TEST_HOME', source), \
                    mock.patch.object(shards.pwd, 'getpwnam') as account, \
                    mock.patch.object(shards.os, 'chown') as chown:
                account.return_value.pw_uid = 123
                account.return_value.pw_gid = 456
                first = shards.shard_environment(base / 'first', True)
                second = shards.shard_environment(base / 'second', True)
            self.assertNotEqual(first['TMPDIR'], second['TMPDIR'])
            self.assertNotEqual(first['HOME'], second['HOME'])
            self.assertNotEqual(first['XDG_DATA_HOME'], second['XDG_DATA_HOME'])
            self.assertEqual((Path(first['HOME']) / '.gitconfig').read_text(),
                             (source / '.gitconfig').read_text())
            self.assertGreater(chown.call_count, 0)

    def test_binary_receives_private_temp_and_home(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            executable = root / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import os\n'
                'from pathlib import Path\n'
                'assert Path(os.environ["TMPDIR"]).is_dir()\n'
                'assert Path(os.environ["HOME"]).is_dir()\n'
                'assert Path(os.environ["XDG_DATA_HOME"]).is_dir()\n'
                'print("test one ... ok")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one'], str(executable))
            item['cwd'] = directory
            environment = shards.shard_environment(root / 'shard', False)
            self.assertEqual(shards.run_binary(item, ['one'], False, environment),
                             (True, 1, 0, 1))

    def test_slow_binary_tests_partition_once(self):
        names = [f'module::test_{index}' for index in range(80)]
        manifest = {'mode': 'workspace', 'skips': [], 'selected': len(names),
                    'binaries': [binary('store', 'store_integration', names)]}
        selections = shards.shard_selections(manifest, 4)
        observed = [name for selection in selections for _, group in selection
                    for name in group]
        self.assertEqual(len(observed), len(names))
        self.assertEqual(set(observed), set(names))
        self.assertTrue(all(selection for selection in selections))

    def test_ordinary_binary_stays_in_one_shard(self):
        names = [f'module::test_{index}' for index in range(10)]
        manifest = {'mode': 'workspace', 'skips': [], 'selected': len(names),
                    'binaries': [binary('agents', 'worker', names)]}
        selections = shards.shard_selections(manifest, 4)
        self.assertEqual(sum(bool(selection) for selection in selections), 1)
        self.assertEqual(sum(len(group) for selection in selections
                             for _, group in selection), len(names))

    def test_lease_selection_excludes_other_feature_tests(self):
        names = ['repository_leases::first', 'lease_gate::second',
                 'other::third']
        selected = shards.selected_names(binary('workspace-runtime',
                                                  'workspace_runtime_integration', names),
                                         'lease', [])
        self.assertEqual(selected, names[:2])

    def test_skipped_only_binary_is_not_executed(self):
        manifest = {'mode': 'workspace', 'skips': ['requires_root'],
                    'selected': 0, 'binaries': [binary('store', 'store_integration',
                                                       ['sql_permissions::requires_root'])]}
        self.assertEqual(shards.shard_selections(manifest, 2), [[], []])

    def test_exact_filters_are_passed_together(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'names = [value for value in sys.argv[1:] '
                'if not value.startswith("--")]\n'
                'assert "--test-threads=1" in sys.argv\n'
                'for name in names: print(f"test {name} ... ok")\n'
                'print(f"test result: ok. {len(names)} passed; 0 failed; '
                '0 ignored; 0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one', 'two'],
                          str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, ['one', 'two'], False),
                             (True, 2, 0, 2))

    def test_workspace_feature_pin_is_selected_for_the_runtime_binary(self):
        runtime = binary('workspace-runtime', 'workspace_runtime_integration',
                         ['lease_gate::one', 'other::two', 'repository_leases::three'])
        other = binary('workspace-runtime', 'runtime_extra', ['other::two'])
        with mock.patch.object(shards, 'WORKSPACE_TEST_BINARIES', 2), \
                mock.patch.object(shards, 'ZERO_TEST_BINARIES', frozenset()), \
                mock.patch.dict(shards.lane_population.CONSOLIDATED_TESTS,
                             {'workspace-runtime': ('workspace_runtime_integration', 2)},
                             clear=True), mock.patch.object(shards.lane_population,
                                                            'FEATURE_TESTS',
                                                            ('workspace-runtime',
                                                             'workspace_runtime_integration',
                                                             'lease-test-support', 3)), \
                mock.patch.object(shards.lane_population, 'FILTERED_TESTS', {}), \
                mock.patch.object(shards.lane_population, 'ADDITIONAL_TESTS', ()), \
                mock.patch.object(shards.lane_population, 'check_discovered_names') as check:
            shards.check_pinned_inventory([runtime, other], 'workspace', [])
        check.assert_called_once_with('workspace-runtime',
                                      'workspace_runtime_integration', 3,
                                      runtime['names'], [('3', '0')],
                                      'lease-test-support', None)

    def test_binary_pin_still_rejects_a_genuine_mismatch(self):
        item = binary('unlisted-package', 'integration', ['one'])
        with self.assertRaisesRegex(ValueError, 'expected 2 discovered tests'):
            shards.check_inventory(item, 2)

    def test_ignored_test_and_filtered_name_are_accounted(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'import sys\n'
                'assert "--test-threads=1" in sys.argv\n'
                'print("test one ... ok")\n'
                'print("test two ... ignored")\n'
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
                'print("test repository_leases::one ... ignored")\n'
                'print("test repository_leases::two ... ok")\n'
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
            path.write_text(json.dumps({'mode': 'lease', 'skips': [],
                                        'selected': len(names), 'binaries': [item]}))
            with self.assertRaisesRegex(ValueError, '1 binaries failed'):
                shards.run(path, 0, 1)

    def test_same_summary_with_wrong_outcome_name_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'harness'
            executable.write_text(
                '#!/usr/bin/env python3\n'
                'print("test other ... ok")\n'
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
                'print("test repository_leases::one ... ok")\n'
                'print("test result: ok. 1 passed; 0 failed; 0 ignored; '
                '0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            first = binary('package', 'first', ['repository_leases::one'],
                           str(executable))
            second = binary('package', 'second', ['repository_leases::one'],
                            str(executable))
            first['cwd'] = second['cwd'] = directory
            manifest = {'mode': 'lease', 'skips': [], 'selected': 2,
                        'binaries': [first, second]}
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(manifest))
            shards.run(path, 0, 1)

    def test_empty_population_fails_before_execution(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps({'mode': 'workspace', 'skips': [],
                                        'selected': 0, 'binaries': []}))
            with self.assertRaisesRegex(ValueError, 'has no selected tests'):
                shards.run(path, 0, 1)

    def test_empty_shard_fails_before_execution(self):
        item = binary('agents', 'worker', ['worker::one'])
        manifest = {'mode': 'workspace', 'skips': [], 'selected': 1,
                    'binaries': [item]}
        selected = shards.shard_for(item, 'worker::one', 2)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'manifest.json'
            path.write_text(json.dumps(manifest))
            with self.assertRaisesRegex(ValueError, 'has no selected tests'):
                shards.run(path, 1 - selected, 2)


if __name__ == '__main__':
    unittest.main()
