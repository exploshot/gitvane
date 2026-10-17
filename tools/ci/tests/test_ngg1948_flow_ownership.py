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
        self.assertIn("flowOperations.recordRunHistory(", composable)
        self.assertIn("recordExecutionFailures(executions)", store)


if __name__ == "__main__":
    unittest.main()
