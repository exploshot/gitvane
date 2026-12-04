import importlib.util
from pathlib import Path
import unittest


MODULE_PATH = Path(__file__).resolve().parents[2] / 'agent-queue/agentq_gate.py'
ROOT = Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location('agentq_gate', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)


class AgentqGateTests(unittest.TestCase):
    def test_classifier_is_in_the_rust_gate_source_filter(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        rust_source = source.split('const RUST_SOURCE = [', 1)[1].split(']', 1)[0]

        self.assertIn("'tools/agent-queue/agentq_gate.py'", rust_source)


if __name__ == '__main__':
    unittest.main()
