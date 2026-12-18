import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[3]

spec = importlib.util.spec_from_file_location('touched_lanes', ROOT / 'tools/ci/touched_lanes.py')
touched_lanes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(touched_lanes)


class FakeHook:
    MAIN_REF = 'refs/heads/main'
    COMMIT_PEEL = '^{commit}'

    class Update:
        def __init__(self, local, local_name, remote, remote_name):
            self.local_name = local_name
            self.remote_name = remote_name

    def __init__(self, required):
        self.required = required
        self.updates = []
        self.commands = []

    def git(self, *arguments):
        self.commands.append(arguments)
        return 'merge-base-sha' if arguments[0] == 'merge-base' else 'head-sha'

    def lane_requirements(self, update):
        self.updates.append(update)
        return self.required


class TouchedLanesSpecTests(unittest.TestCase):
    def test_the_spec_lists_each_package_with_comma_joined_targets(self):
        hook = FakeHook({'store': ['lib', 'cache'], 'agents': ['lease']})
        self.assertEqual(touched_lanes.spec(hook, 'origin/main', 'HEAD'), 'store:lib,cache agents:lease')

    def test_the_range_starts_at_the_merge_base_with_the_remote(self):
        hook = FakeHook({'store': ['lib']})
        touched_lanes.spec(hook, 'origin/main', 'HEAD')
        self.assertEqual(len(hook.updates), 1)
        self.assertEqual(hook.updates[0].remote_name, 'merge-base-sha')
        self.assertEqual(hook.updates[0].local_name, 'head-sha')
        self.assertIn(('merge-base', 'origin/main', 'HEAD'), hook.commands)

    def test_a_range_touching_no_package_prints_an_empty_spec(self):
        self.assertEqual(touched_lanes.spec(FakeHook({}), 'origin/main', 'HEAD'), '')

    def test_the_real_hook_exposes_what_the_spec_needs(self):
        hook = touched_lanes.load_hook()
        for name in ('Update', 'MAIN_REF', 'COMMIT_PEEL', 'git', 'lane_requirements'):
            self.assertTrue(hasattr(hook, name), name)


if __name__ == '__main__':
    unittest.main()
