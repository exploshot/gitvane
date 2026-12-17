import importlib.util
import re
import string
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
HOSTILE = ('a b', 'a\tb', ' ', 'a;b', 'a/b', '../a', 'a\nb', '$(x)')
VALID = ('gitvane-cli', 'git_engine', 'store2')

spec = importlib.util.spec_from_file_location('gate_lane_package', ROOT / 'tools/ci/gate.py')
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class LanePackageSingleSource(unittest.TestCase):
    def test_makefile_holds_no_second_charset(self):
        makefile = (ROOT / 'Makefile').read_text()
        self.assertNotIn('PACKAGE_NAME_CHARS', makefile)
        self.assertNotIn('strip-chars', makefile)
        self.assertEqual(len(re.findall(r'--lane-package=\$\(call shell-quote,\$\(LANE_PACKAGE\)\)', makefile)), 2)

    def test_gate_rejects_every_hostile_name_and_accepts_valid_ones(self):
        for name in HOSTILE:
            self.assertTrue(set(name) - set(string.ascii_letters + string.digits + '_-'), repr(name))
        for name in VALID:
            self.assertFalse(set(name) - set(string.ascii_letters + string.digits + '_-'), repr(name))
        for name in HOSTILE:
            with self.assertRaises(ValueError, msg=repr(name)):
                gate.lane_package_name(name)
        for name in VALID:
            self.assertEqual(gate.lane_package_name(name), name)
        self.assertEqual(gate.lane_package_name(''), '')

    def test_settings_validates_the_package_before_any_fact(self):
        class Args:
            action = 'settings'
            silence_seconds = 5
            space_mark = '@SP@'
            dagger_names = []
            git_paths = False
        for name in HOSTILE:
            args = Args()
            args.lane_package = name
            self.assertEqual(gate.settings(args), 1, repr(name))


if __name__ == '__main__':
    unittest.main()
