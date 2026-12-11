import os
import unittest
from pathlib import Path


WORKER_PATH = Path(__file__).resolve().parents[2] / "crates/store/src/sql/worker.rs"
WORKER = Path(os.environ.get("FLOW_LOCK_WAIT_WORKER", WORKER_PATH)).read_text()


class FlowLockWaitTests(unittest.TestCase):
    def test_distinct_lock_paths_have_single_flight_blocking_waiters(self):
        coordinator_start = WORKER.find("struct FlowExecutionLockCoordinator {")
        worker_start = WORKER.find("fn run_flow_execution_lock_wait(")
        wait_start = WORKER.find("async fn wait_for_flow_execution_lock<T: Send + 'static>")
        wait_end = WORKER.find("#[cfg(not(unix))]", wait_start)
        self.assertGreaterEqual(coordinator_start, 0)
        self.assertGreater(worker_start, coordinator_start)
        self.assertGreater(wait_start, worker_start)
        self.assertGreater(wait_end, wait_start)

        coordinator = WORKER[coordinator_start:worker_start]
        worker = WORKER[worker_start:wait_start]
        wait = WORKER[wait_start:wait_end]
        self.assertIn("waits: HashMap<PathBuf, FlowExecutionLockWaitState>", coordinator)
        self.assertIn("running: bool", coordinator)
        self.assertIn("lock_path: PathBuf", worker)
        self.assertIn("FlockOperation::LockExclusive", worker)
        self.assertIn("wait.waiters.pop_front()", worker)
        self.assertIn("state.waits.remove(&lock_path)", worker)
        self.assertNotIn("NonBlockingLockExclusive", worker)
        self.assertNotIn("wait_timeout", worker)
        self.assertNotIn("sleep", worker)
        self.assertRegex(wait, r"state\s*\.waits\s*\.entry\(lock_path\.clone\(\)\)")
        self.assertIn("if !wait.running", wait)
        self.assertIn("wait.running = true", wait)
        self.assertEqual(wait.count("std::thread::Builder::new()"), 1)
        self.assertRegex(wait, r"receiver\s*\.await")
        self.assertNotIn("spawn_blocking", wait)
