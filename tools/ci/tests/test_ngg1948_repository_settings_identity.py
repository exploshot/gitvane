import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]


class RepositorySettingsIdentityTests(unittest.TestCase):
    def test_task_identities_come_from_constants(self):
        constants = (ROOT / "src/constants/repositoryRefresh.ts").read_text()
        store = (ROOT / "src/stores/repository.ts").read_text()
        identities = re.findall(
            r"(?:read|structuralMerge|osSandboxAgents): '(?:repository-settings-read|structural-merge-setting|os-sandbox-setting)'",
            constants,
        )
        self.assertEqual(len(identities), 3)
        self.assertIn("identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.read", store)
        self.assertIn("identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.structuralMerge", store)
        self.assertIn("identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.osSandboxAgents", store)
        self.assertNotRegex(store, r"identityKey: '(?:repository-settings-read|structural-merge-setting|os-sandbox-setting)'")


if __name__ == "__main__":
    unittest.main()
