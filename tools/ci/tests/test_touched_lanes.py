import importlib.util
from pathlib import Path
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]

spec = importlib.util.spec_from_file_location('touched_lanes', ROOT / 'tools/ci/touched_lanes.py')
touched_lanes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(touched_lanes)


class TouchedLanesSpecTests(unittest.TestCase):
    def spec(self, required):
        def git(command, *_arguments):
            return {'merge-base': 'merge-base-sha', 'rev-parse': 'head-sha'}[command]

        with mock.patch.object(touched_lanes, 'git', side_effect=git) as commands, \
                mock.patch.object(touched_lanes, 'requirements', return_value=required) as derive:
            result = touched_lanes.spec('origin/main', 'HEAD')
        commands.assert_any_call('merge-base', 'origin/main', 'HEAD')
        derive.assert_called_once_with('merge-base-sha', 'head-sha')
        return result

    def test_the_spec_lists_each_package_with_comma_joined_targets(self):
        self.assertEqual(self.spec({'store': ['lib', 'cache'], 'agents': ['lease']}),
                         'store:lib,cache agents:lease')

    def test_a_range_touching_no_package_prints_an_empty_spec(self):
        self.assertEqual(self.spec({}), '')


if __name__ == '__main__':
    unittest.main()
