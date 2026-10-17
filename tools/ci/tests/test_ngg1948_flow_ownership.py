import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]


class FlowOwnershipTests(unittest.TestCase):
    def test_flow_notices_are_owned_by_store_actions(self):
        composable = (ROOT / "src/composables/useFlowWorkspace.ts").read_text()
        store = (ROOT / "src/stores/flowWorkspaceOperations.ts").read_text()
        self.assertNotIn("observeNotices(", composable)
        self.assertIn("flowOperations.loadExecutions(", composable)
        self.assertIn("flowOperations.loadRunReceipts(", composable)
        self.assertIn("flowOperations.loadLinkedExecution(", composable)
        self.assertNotIn("flowOperations.recordRunHistory(", composable)
        self.assertIn("recordExecutionFailures(executions)", store)

    def test_run_history_failure_is_published_by_the_reading_store(self):
        panel = (ROOT / "src/components/organisms/GcAgentHistoryPanel.vue").read_text()
        agent_runs = (ROOT / "src/stores/agentRuns.ts").read_text()
        self.assertIn("agentRuns.loadRunHistory(", panel)
        self.assertNotIn("getAgentRunDetail(", panel)
        self.assertIn("const detail = await getAgentRunDetail(", agent_runs)
        self.assertIn("useMessagesStore().add({ key: JSON.stringify(['agent-run-history'", agent_runs)


if __name__ == "__main__":
    unittest.main()
