import os
import unittest
from pathlib import Path


WORKER_PATH = Path(__file__).resolve().parents[2] / "crates/store/src/sql/worker.rs"
WORKER = Path(os.environ.get("FLOW_LOCK_WAIT_WORKER", WORKER_PATH)).read_text()


class FlowLockWaitTests(unittest.TestCase):
    def test_wait_uses_one_blocking_thread_per_lock_path(self):
        wait_start = WORKER.find("async fn wait_for_flow_execution_lock<T: Send + 'static>")
        wait_end = WORKER.find("#[cfg(not(unix))]", wait_start)
        self.assertGreaterEqual(wait_start, 0)
        self.assertGreater(wait_end, wait_start)
        wait = WORKER[wait_start:wait_end]
        self.assertIn("wait.waiters.push_back(sender)", wait)
        self.assertIn("if !wait.running", wait)
        self.assertIn("std::thread::Builder::new()", wait)
        self.assertRegex(wait, r"receiver\s*\.await")
        self.assertNotIn("spawn_blocking", wait)
        self.assertNotIn("tokio::time", wait)

        blocking_start = WORKER.find("fn run_flow_execution_lock_wait(")
        self.assertGreaterEqual(blocking_start, 0)
        blocking = WORKER[blocking_start:wait_start]
        self.assertIn("FlockOperation::LockExclusive", blocking)
        self.assertIn("wait.waiters.pop_front()", blocking)
        self.assertIn("wait.running = false", blocking)
        self.assertNotIn("sleep", blocking)

        self.assertNotIn("FLOW_EXECUTION_EOF_RECHECK_INTERVAL", WORKER)
        self.assertNotIn("open_flow_execution_lock_wake", WORKER)
        self.assertNotIn("observe_flow_execution_driver_eof_for_test", WORKER)
        self.assertNotIn("observe_flow_execution_decision_eof_for_test", WORKER)
