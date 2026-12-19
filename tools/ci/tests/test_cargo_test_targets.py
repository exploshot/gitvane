from pathlib import Path
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/ci'))
import cargo_test_targets

CONSOLIDATED = 'store_integration'
DECLARED = {CONSOLIDATED: [], 'a': [], 'b': [], 'f': ['x']}


class GroupingTests(unittest.TestCase):
    def commands(self, *selection, after=()):
        arguments = ['test', '-p', 'store', *selection, *(['--', *after] if after else [])]
        with mock.patch.object(cargo_test_targets, 'declared_test_targets',
                               return_value=DECLARED):
            with mock.patch.object(cargo_test_targets, 'module_exists'):
                return cargo_test_targets.commands(arguments)

    def test_the_first_package_selects_targets_and_the_rest_stay_in_the_command(self):
        arguments = ['test', '-p', 'store', '-p', 'providers', '--test', 'm', '--test', 'a']
        with mock.patch.object(cargo_test_targets, 'declared_test_targets',
                               return_value=DECLARED):
            with mock.patch.object(cargo_test_targets, 'module_exists'):
                commands = cargo_test_targets.commands(arguments)
        self.assertEqual(commands, [['test', '-p', 'store', '-p', 'providers', '--test',
                                     CONSOLIDATED, '--', 'm::'],
                                    ['test', '-p', 'store', '-p', 'providers', '--test', 'a']])

    def test_modules_share_one_command_with_one_filter_each(self):
        self.assertEqual(self.commands('--test', 'm', '--test', 'n'),
                         [['test', '-p', 'store', '--test', CONSOLIDATED, '--', 'm::', 'n::']])

    def test_lib_and_featureless_declared_targets_share_one_command(self):
        self.assertEqual(self.commands('--lib', '--test', 'a', '--test', 'b'),
                         [['test', '-p', 'store', '--lib', '--test', 'a', '--test', 'b']])

    def test_declared_targets_with_different_features_split(self):
        self.assertEqual(self.commands('--test', 'a', '--test', 'f'),
                         [['test', '-p', 'store', '--test', 'a'],
                          ['test', '-p', 'store', '--test', 'f', '--features', 'x']])

    def test_a_single_module_is_unchanged(self):
        self.assertEqual(self.commands('--test', 'm', after=['--skip', 's']),
                         [['test', '-p', 'store', '--test', CONSOLIDATED, '--',
                           'm::', '--skip', 's']])

    def test_a_positional_filter_keeps_modules_apart(self):
        self.assertEqual(self.commands('--test', 'm', '--test', 'n', after=['name']),
                         [['test', '-p', 'store', '--test', CONSOLIDATED, '--', 'm::name'],
                          ['test', '-p', 'store', '--test', CONSOLIDATED, '--', 'n::name']])


if __name__ == '__main__':
    unittest.main()
