import ast
from pathlib import Path
import re
import unittest

INPUTS = (
    'ci/src/index.ts',
    'crates/shared-types/src/remote_protocol.rs',
)


ROOT = Path(__file__).resolve().parents[2]


class RemoteProtocolVersionTests(unittest.TestCase):
    def test_cross_tree_inputs_are_mounted_in_ci_test_lane(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        matches = re.findall(r'^const CI_TEST_SOURCE = (\[[^\]]+\])$', source, re.MULTILINE)
        self.assertEqual(len(matches), 1)
        mounted = ast.literal_eval(matches[0])
        self.assertGreater(len(mounted), 0)
        self.assertIn('crates/shared-types/src/remote_protocol.rs', mounted)


if __name__ == '__main__':
    unittest.main()
