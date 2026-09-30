import importlib.util
import unittest
from pathlib import Path


MODULE_PATH = Path(__file__).resolve().parents[1] / 'lane_population.py'
SPEC = importlib.util.spec_from_file_location('lane_population', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)


class LanePopulationTests(unittest.TestCase):
    def test_issue_source_tests_have_counted_targets(self):
        self.assertFalse(hasattr(module, 'ISSUE_SOURCE_TESTS'))
        self.assertEqual(module.CONSOLIDATED_TESTS['gitvane-core'], ('issue_tracker_origin', 13))
        source = Path(__file__).resolve().parents[3] / 'crates/gitvane-core/tests/issue_tracker_origin.rs'
        self.assertEqual(len(module.DECLARED_TEST.findall(source.read_text())), 13)
        self.assertEqual(module.CONSOLIDATED_TESTS['providers'], ('providers_integration', 593))

    def test_reduced_inventory_without_commit_row_actions_is_rejected(self):
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests([])

    def test_restored_inventory_requires_every_original_test(self):
        names = [f'commit_row_actions::{name}' for name in module.RESTORED_COMMIT_ROW_TESTS]
        self.assertEqual(len(names), 14)
        module.assert_restored_commit_row_tests(names)
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests(names[1:])
