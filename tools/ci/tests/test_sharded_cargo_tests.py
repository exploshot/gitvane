import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / 'sharded_cargo_tests.py'
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location('sharded_cargo_tests', SCRIPT)
shards = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(shards)


def binary(package, target, names, executable='/usr/bin/true'):
    return {'package': package, 'target': target, 'names': names,
            'executable': executable, 'cwd': '/tmp'}


class ShardedCargoTests(unittest.TestCase):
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
                'names = [value for value in sys.argv[1:] if value != "--exact"]\n'
                'print(f"running {len(names)} tests")\n'
                'print(f"test result: ok. {len(names)} passed; 0 failed; '
                '0 ignored; 0 measured; 0 filtered out; finished in 0.00s")\n'
            )
            executable.chmod(0o755)
            item = binary('store', 'store_integration', ['one', 'two'],
                          str(executable))
            item['cwd'] = directory
            self.assertEqual(shards.run_binary(item, ['one', 'two'], False),
                             (True, 2))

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
