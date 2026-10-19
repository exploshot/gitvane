import os
import unittest
from pathlib import Path


WORKER_PATH = Path(__file__).resolve().parents[2] / "crates/store/src/sql/worker.rs"
WORKER = Path(os.environ.get("FLOW_LOCK_WAIT_WORKER", WORKER_PATH)).read_text()


class FlowLockWaitTests(unittest.TestCase):
    def test_distinct_lock_paths_share_one_cancel_aware_worker(self):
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
        self.assertIn("self.receiver.close()", coordinator)
        self.assertIn("self.coordinator.changed.notify_one()", coordinator)
        self.assertIn("try_acquire_flow_execution_file_lock(lock_path, wait.operation)", worker)
        self.assertIn("wait.waiters.pop_front()", worker)
        self.assertIn("state.waits.retain", worker)
        self.assertIn("state.running = false", worker)
        self.assertNotIn("FlockOperation::LockExclusive", worker)
        self.assertRegex(wait, r"state\s*\.waits\s*\.entry\(lock_path\.clone\(\)\)")
        self.assertIn("if !state.running", wait)
        self.assertEqual(wait.count("std::thread::Builder::new()"), 1)
        self.assertRegex(wait, r"waiter\.receiver\)\s*\.await")
        self.assertNotIn("spawn_blocking", wait)
