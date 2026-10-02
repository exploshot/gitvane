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

    def test_tauri_wdio_worker_startup_failure_has_no_test_verdict(self):
        output = '[tauri linux #0-0] FAILED in tauri - file:///src/tools/tauri-wdio/tests/repository.e2e.mjs'

        result = module.classify_failure(output)

        self.assertEqual(result['failure_class'], 'gate_unavailable')
        self.assertEqual(result['failures'], [])

    def test_tauri_wdio_spec_failures_are_gate_red_with_named_evidence(self):
        output = '\n'.join((
            '[tauri linux #0-0] ✖ stages the selected hunk',
            '[tauri linux #0-0] 1) repository workflow stages the selected hunk',
            '[tauri linux #0-0] FAILED in tauri - file:///src/tools/tauri-wdio/tests/repository.e2e.mjs',
        ))

        result = module.classify_failure(output)

        self.assertEqual(result['failure_class'], 'gate_red')
        self.assertEqual(len(result['failures']), 2)
        self.assertIn('[tauri linux #0-0] ✖ stages the selected hunk', result['failures'])
        self.assertIn(
            '[tauri linux #0-0] 1) repository workflow stages the selected hunk',
            result['failures'],
        )
        self.assertNotIn(
            '[tauri linux #0-0] FAILED in tauri - file:///src/tools/tauri-wdio/tests/repository.e2e.mjs',
            result['failures'],
        )


if __name__ == '__main__':
    unittest.main()
