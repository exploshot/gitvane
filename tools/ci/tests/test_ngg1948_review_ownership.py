import os
import unittest
from pathlib import Path


ROOT = Path(os.environ.get("NGG1948_REVIEW_SOURCE_ROOT", Path(__file__).resolve().parents[3]))


class ReviewOwnershipTests(unittest.TestCase):
    def test_model_pool_failure_uses_agent_store(self):
        panel = (ROOT / "src/components/organisms/GcAgentHistoryPanel.vue").read_text()
        runs = (ROOT / "src/stores/agentRuns.ts").read_text()
        tasks = (ROOT / "src/stores/backgroundTasks.ts").read_text()
        request = tasks.split("function createStatusRequest", 1)[1].split("function observeNotices", 1)[0]

        self.assertIn("agentRuns.loadModelPool", panel)
        self.assertNotIn("getModelPoolObservability", panel)
        self.assertNotIn("observeNotices", panel)
        self.assertIn("async function loadModelPool", runs)
        self.assertIn("getModelPoolObservability(runId)", runs)
        self.assertIn("publishMessage: false,", request)

    def test_remote_discovery_failure_uses_remote_store(self):
        directory = (ROOT / "src/composables/useRemoteDirectoryBrowser.ts").read_text()
        hosts = (ROOT / "src/composables/useSshConfigHosts.ts").read_text()
        operations = (ROOT / "src/stores/remoteDiscoveryOperations.ts").read_text()
        tasks = (ROOT / "src/stores/backgroundTasks.ts").read_text()
        handle = tasks.split("function createTrackingHandle", 1)[1].split("function dismiss", 1)[0]

        self.assertIn("operations.listDirectory", directory)
        self.assertIn("operations.listHosts", hosts)
        self.assertNotIn("commands.listRemoteDirectory", directory)
        self.assertNotIn("messages.add", hosts)
        self.assertIn("commands.listRemoteDirectory(request)", operations)
        self.assertIn("commands.listSshConfigHosts()", operations)
        self.assertIn("fail(id, message, retry, false, code)", handle)
        self.assertIn("createTrackingHandle()", (ROOT / "src/composables/useBackgroundTaskHandle.ts").read_text())

    def test_supersession_and_oid_rules(self):
        insights = (ROOT / "src/stores/repositoryInsights.ts").read_text()
        oid = (ROOT / "src/constants/oid.ts").read_text()
        consumers = [
            ROOT / "src/composables/fetchOutcome.ts",
            ROOT / "src/composables/pushWarnings.ts",
            ROOT / "src/composables/useRepositoryCommands.ts",
        ]

        self.assertIn("isJobSuperseded(error)", insights)
        self.assertIn("isJobSuperseded(reason)", insights)
        self.assertIn("FULL_OID_PATTERN", oid)
        self.assertEqual(len(consumers), 3)
        for consumer in consumers:
            with self.subTest(consumer=consumer.name):
                source = consumer.read_text()
                self.assertIn("FULL_OID_PATTERN", source)
                self.assertNotIn("{40}", source)


if __name__ == "__main__":
    unittest.main()
