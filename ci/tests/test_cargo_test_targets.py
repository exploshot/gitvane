import importlib.util
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('cargo_test_targets', ROOT / 'tools/ci/cargo_test_targets.py')
targets = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(targets)


class ConsolidatedTargetSelection(unittest.TestCase):
    def test_two_named_targets_keep_their_module_filters(self):
        selected = targets.commands([
            'test', '--locked', '-p', 'git-engine', '--test', 'local_pull_request',
            '--test', 'review_diff_evidence', '--no-fail-fast',
        ])
        self.assertEqual(len(selected), 2)
        self.assertEqual([command[-1] for command in selected],
                         ['local_pull_request::', 'review_diff_evidence::'])
        for command in selected:
            self.assertIn('git_engine_integration', command)
            self.assertIn('--no-fail-fast', command)

    def test_exact_filter_is_qualified_by_former_crate_root(self):
        selected = targets.commands([
            'test', '-p', 'store', '--test', 'sql_permissions', '--',
            'an_app_data_directory_owned_by_another_user_is_refused', '--exact',
        ])
        self.assertEqual(len(selected), 1)
        self.assertEqual(selected[0][-2:],
                         ['sql_permissions::an_app_data_directory_owned_by_another_user_is_refused',
                          '--exact'])

    def test_positional_benchmark_filter_is_qualified(self):
        selected = targets.commands([
            'test', '--release', '-p', 'git-engine', '--test', 'stack_restack',
            'representative::measure_project_histories', '--', '--exact', '--ignored',
        ])
        self.assertIn('stack_restack::representative::measure_project_histories', selected[0])

    def test_lib_and_integration_targets_remain_separate(self):
        selected = targets.commands([
            'test', '-p', 'ngg', '--lib', '--test', 'repository_scope_coverage',
        ])
        self.assertEqual(len(selected), 2)
        self.assertIn('--lib', selected[0])
        self.assertIn('ngg_integration', selected[1])

    def test_mcp_feature_target_selects_feature_module(self):
        selected = targets.commands([
            'test', '-p', 'ngg', '--features', 'mcp-bridge',
            '--test', 'mcp_authentication',
        ])
        self.assertEqual(len(selected), 1)
        self.assertIn('ngg_integration', selected[0])
        self.assertEqual(selected[0][-1], 'mcp_authentication::')

    def test_missing_source_target_fails_closed(self):
        with self.assertRaises(ValueError):
            targets.commands(['test', '-p', 'store', '--test', 'not_a_test'])

    def test_workspace_test_still_uses_cargo_discovery(self):
        arguments = ['test', '--locked', '--workspace', '--no-fail-fast']
        self.assertEqual(targets.commands(arguments), [arguments])
