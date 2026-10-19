import os
from pathlib import Path
import unittest


WORKER_PATH = Path(__file__).resolve().parents[2] / "crates/store/src/sql/worker.rs"
WORKER = Path(os.environ.get("FLOW_LOCK_WAIT_WORKER", WORKER_PATH)).read_text()


class FlowLockWaitTests(unittest.TestCase):
    def test_release_signals_replace_timed_probes(self):
        wait_start = WORKER.find("async fn wait_for_flow_execution_lock<T: Send")
        wait_end = WORKER.find("#[cfg(not(unix))]", wait_start)
        self.assertGreaterEqual(wait_start, 0)
        self.assertGreater(wait_end, wait_start)
        wait = WORKER[wait_start:wait_end]

        self.assertRegex(wait, r"watcher\s*\.watch\(directory, RecursiveMode::NonRecursive\)")
        self.assertIn("if let Some(lock) = acquire(&path, id)?", wait)
        self.assertIn("changed = released.changed()", wait)
        self.assertIn("event = events.recv()", wait)
        self.assertIn("ready = wake.readable()", wait)
        registered = wait.find(".watch(directory, RecursiveMode::NonRecursive)")
        wake_reader = wait.find("let wake = open_flow_execution_lock_wake", registered)
        recheck = wait.find("if let Some(lock) = acquire(&path, id)?", wake_reader)
        self.assertGreater(wake_reader, registered)
        self.assertGreater(recheck, wake_reader)
        release_start = WORKER.find("fn notify_flow_execution_lock_release(")
        release_end = WORKER.find("#[cfg(unix)]", release_start)
        self.assertGreater(release_end, release_start)
        release = WORKER[release_start:release_end]
        self.assertTrue("rustix::io::write(wake, &[FLOW_EXECUTION_LOCK_RELEASE_MARKER])" in release)
        self.assertTrue(
            "rustix::io::write(&notification, &[FLOW_EXECUTION_LOCK_RELEASE_MARKER])" in release
        )
        for guard in ("FlowExecutionDriverLock", "FlowExecutionDecisionLock"):
            drop_start = WORKER.find(f"impl Drop for {guard}")
            drop_end = WORKER.find("#[cfg(unix)]", drop_start)
            self.assertGreater(drop_end, drop_start)
            dropped = WORKER[drop_start:drop_end]
            unlocked = dropped.find("release_flow_execution_file_lock(&self.lock)")
            notified = dropped.find("notify_flow_execution_lock_release(")
            closed = dropped.find("drop(self.wake.take())")
            self.assertGreater(notified, unlocked)
            self.assertGreater(closed, notified)
        self.assertNotIn("FLOW_EXECUTION_LOCK_PROBE_INTERVAL", WORKER)
        self.assertNotIn("FlowExecutionLockMonitor", WORKER)
        self.assertIn(
            "() = async { tokio::time::sleep(FLOW_EXECUTION_EOF_RECHECK_INTERVAL).await }, if !wake_open => {}",
            wait,
        )
        self.assertEqual(wait.count("tokio::time::sleep("), 1)
        self.assertNotIn("spawn_blocking", wait)
        self.assertNotRegex(wait, r"recv_timeout|interval\(")
