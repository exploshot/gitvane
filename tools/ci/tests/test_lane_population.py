import importlib.util
import hashlib
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'lane_population.py'
SPEC = importlib.util.spec_from_file_location('lane_population', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)


class LanePopulationTests(unittest.TestCase):
    def test_issue_source_tests_have_counted_targets(self):
        self.assertFalse(hasattr(module, 'ISSUE_SOURCE_TESTS'))
        self.assertEqual(module.CONSOLIDATED_TESTS['git-engine'], ('git_engine_integration', 1899))
        self.assertEqual(module.FILTERED_TESTS['git-engine'][1], 1898)
        self.assertEqual(module.CONSOLIDATED_TESTS['gitvane-core'], ('issue_tracker_origin', 15))
        source = Path(__file__).resolve().parents[3] / 'crates/gitvane-core/tests/issue_tracker_origin.rs'
        self.assertEqual(len(module.DECLARED_TEST.findall(source.read_text())), 15)
        self.assertEqual(module.CONSOLIDATED_TESTS['ngg'], ('ngg_integration', 392))
        self.assertEqual(module.CONSOLIDATED_TESTS['providers'], ('providers_integration', 611))
        self.assertEqual(module.CONSOLIDATED_TESTS['store'], ('store_integration', 605))
        self.assertEqual(module.FILTERED_TESTS['store'][1], 604)

    def test_consolidated_population_uses_only_the_approved_targets(self):
        with mock.patch.object(module, 'assert_discovered') as discovered:
            module.consolidated()
        self.assertEqual(discovered.call_count, 11)
        self.assertEqual(
            discovered.call_args_list[0].args,
            ('git-engine', 'git_engine_integration', 1899),
        )
        code = module.assert_discovered.__code__
        self.assertEqual(
            code.co_varnames[:code.co_argcount],
            ('package', 'target', 'expected', 'features', 'skip', 'launcher'),
        )

    def test_reduced_inventory_without_commit_row_actions_is_rejected(self):
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests([])

    def test_restored_inventory_requires_every_original_test(self):
        names = [f'commit_row_actions::{name}' for name in module.RESTORED_COMMIT_ROW_TESTS]
        self.assertEqual(len(names), 14)
        module.assert_restored_commit_row_tests(names)
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests(names[1:])

    def test_new_workspace_runtime_test_name_changes_the_inventory_digest(self):
        name = 'branch_hygiene::cleanup_plan_keeps_patch_and_tree_equivalent_landed_branches'
        listing = f'{name}: test\n\n1 test, 0 benchmarks\n'
        empty_digest = hashlib.sha256(b'').hexdigest()
        with mock.patch.object(module, 'cargo', return_value=listing):
            with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'workspace-runtime': empty_digest}):
                with self.assertRaisesRegex(ValueError, 'discovered test names differ'):
                    module.assert_discovered(
                        'workspace-runtime', 'workspace_runtime_integration', 1,
                    )

    def test_renamed_push_test_is_approved_by_the_inventory_digest(self):
        name = 'help::push_help_describes_source_and_destination'
        listing = f'{name}: test\n\n1 test, 0 benchmarks\n'
        digest = hashlib.sha256(name.rsplit('::', 1)[-1].encode()).hexdigest()
        with mock.patch.object(module, 'cargo', return_value=listing):
            with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'gitvane-cli': digest}):
                module.assert_discovered('gitvane-cli', 'gitvane_cli_integration', 1)
