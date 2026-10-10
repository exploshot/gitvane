import importlib.util
from pathlib import Path
import re
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[3]
RUNNER = ROOT / 'tools/benchmarks/microvm/run_live_tests.py'
SESSION = ROOT / 'crates/agents/tests/agents/session.rs'
SPEC = importlib.util.spec_from_file_location('run_live_tests', RUNNER)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)
IGNORED_LIVE_TEST = re.compile(
    r'(?m)^#\[tokio::test(?:\([^\n]*\))?\]\n#\[ignore\]\nasync fn (live_[a-z_]+)\('
)


class MicroVmLiveRunner(unittest.TestCase):
    def test_runner_covers_every_ignored_live_session_test(self):
        names = IGNORED_LIVE_TEST.findall(SESSION.read_text())
        self.assertGreaterEqual(len(names), 2)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(set(runner.LIVE_TESTS), {f'session::{name}' for name in names})
        self.assertEqual(len(runner.LIVE_TESTS), len(names))

    def test_runner_executes_each_live_test_exactly_once(self):
        self.assertGreaterEqual(len(runner.LIVE_TESTS), 2)
        with patch.object(runner.subprocess, 'run') as run:
            runner.run_live_tests('/tmp/agents_integration')
        self.assertEqual(run.call_count, len(runner.LIVE_TESTS))
        self.assertEqual(
            [call.args[0] for call in run.call_args_list],
            [
                ['/tmp/agents_integration', '--ignored', '--exact', name, '--nocapture']
                for name in runner.LIVE_TESTS
            ],
        )
        self.assertTrue(all(call.kwargs == {'check': True} for call in run.call_args_list))
