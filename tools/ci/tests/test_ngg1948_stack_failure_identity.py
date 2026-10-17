import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]


class StackFailureIdentityTests(unittest.TestCase):
    def test_create_failure_identities_come_from_constants(self):
        constants = (ROOT / "src/constants/stackView.ts").read_text()
        store = (ROOT / "src/stores/stacks.ts").read_text()
        identities = re.findall(r"(?:name|branch): '(?:name|branch)'", constants)
        self.assertEqual(len(identities), 2)
        self.assertIn("STACK_CREATE_FAILURE_IDENTITY.name", store)
        self.assertIn("STACK_CREATE_FAILURE_IDENTITY.branch", store)
        self.assertNotRegex(
            store,
            r"recordStackUiFailure\(repoPath, STACK_VIEW_COPY.createStackProgress, '(?:name|branch)'",
        )


if __name__ == "__main__":
    unittest.main()
