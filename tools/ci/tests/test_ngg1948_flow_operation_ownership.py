import os
import re
import unittest
from pathlib import Path


ROOT = Path(os.environ.get("NGG1948_FLOW_SOURCE_ROOT", Path(__file__).resolve().parents[3]))


class FlowOperationOwnershipTests(unittest.TestCase):
    def test_flow_composables_call_named_store_actions(self):
        workspace = (ROOT / "src/composables/useFlowWorkspace.ts").read_text()
        designer = (ROOT / "src/composables/useFlowDesigner.ts").read_text()
        store = (ROOT / "src/stores/flowWorkspaceOperations.ts").read_text()

        self.assertNotIn("from '@/api/flows'", workspace)
        self.assertNotIn("runWorkspaceOperation", workspace)
        self.assertNotIn("runDesignerOperation", designer)
        self.assertNotIn("flowOperations.run(", workspace)
        self.assertNotIn("flowOperations.run(", designer)
        self.assertIn("import { FlowApiError } from '@/api/flows'", designer)

        required = {
            "listLibrary", "openFlowRecord", "createFromBuiltin", "importYaml",
            "duplicate", "setArchived", "saveDraftAndList", "saveVersion",
            "startExecution", "decideCheckpoint", "validateDraft", "renderYaml",
            "inspectYaml", "exportVersionYaml", "runSimulation",
        }
        actions = set(re.findall(r"^  function (\w+)\(", store, re.MULTILINE))
        self.assertGreaterEqual(len(actions), len(required))
        self.assertEqual(required - actions, set())
        self.assertIn("return { listLibrary", store)
        self.assertIn("() => listFlows()", store)
        self.assertIn("() => getFlow(id)", store)
        self.assertIn("await saveFlowDraft(definition)", store)
        self.assertIn("() => startFlowExecution(flowId, version, packageValue)", store)


if __name__ == "__main__":
    unittest.main()
