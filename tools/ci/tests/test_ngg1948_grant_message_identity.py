from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[3]


class GrantMessageIdentityTests(unittest.TestCase):
    def test_repository_grant_identities_are_named(self):
        source = (ROOT / "src/stores/repository.ts").read_text()
        self.assertGreater(source.count("useMessagesStore().add"), 0)
        self.assertIn("REPOSITORY_GRANTS_MESSAGE_IDENTITY", source)
        self.assertNotIn("'repository-grants:", source)
        self.assertNotIn("`repository-grants:", source)

    def test_remote_consent_identities_are_named(self):
        source = (ROOT / "src/stores/remoteWorkers.ts").read_text()
        self.assertGreater(source.count("useMessagesStore().add"), 0)
        self.assertIn("REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY", source)
        self.assertIn("REMOTE_CONSENT_MESSAGE_IDENTITY", source)
        self.assertNotIn("'remote-consent-grants:", source)
        self.assertNotIn("`remote-consent-grants:", source)
        self.assertNotIn("'remote-consent:", source)
        self.assertNotIn("`remote-consent:", source)
