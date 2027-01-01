import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))
from tools.ci.guest_licence_coverage import uncovered


class GuestLicenceCoverageTest(unittest.TestCase):
    def test_accepts_names_that_a_collected_text_covers(self):
        self.assertEqual(uncovered({'bash-5.3', 'glibc-2.42-bin'}, ['bash-5.3', 'glibc-2.42', 'musl-1.2']), [])

    def test_names_a_component_without_a_text(self):
        self.assertEqual(uncovered({'bash-5.3', 'zlib-1.3'}, ['bash-5.3', 'musl-1.2']), ['zlib-1.3'])

    def test_demands_a_text_for_toolchain_and_wrapper_names(self):
        names = {'cargo-x-1.0', 'rustc-9.0', 'gcc-wrapper-9.0', 'gitvane-egress-1'}
        self.assertEqual(uncovered(names, ['cargo-1.98.0', 'rustc-1.98.0', 'musl-1.2']),
                         ['cargo-x-1.0', 'gcc-wrapper-9.0', 'rustc-9.0'])

    def test_demands_the_text_of_the_statically_linked_musl(self):
        self.assertEqual(uncovered({'bash-5.3'}, ['bash-5.3']), ['musl'])

    def test_refuses_to_pass_on_nothing(self):
        for names, components in ((set(), ['musl-1.2']), ({'bash-5.3'}, [])):
            with self.subTest(names=names), self.assertRaisesRegex(ValueError, 'nothing to check'):
                uncovered(names, components)


if __name__ == '__main__':
    unittest.main()
