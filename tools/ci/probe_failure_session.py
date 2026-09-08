import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import uuid

SESSION_TIMEOUT_SECONDS = 180
INSPECTION_TIMEOUT_SECONDS = 180
TERMINATION_GRACE_SECONDS = 10
FAILURE_MARKERS = (
    "[probe-failed] FAILED",
    "[probe-stalled] INCOMPLETE",
    "PROBE_INTENTIONAL_FAILURE",
)
QUIESCENT_MARKER = "PROBE_REMOTE_PRODUCER_QUIESCENT"


def run(target, run_id, timeout):
    with tempfile.TemporaryFile(mode="w+") as output:
        started = time.monotonic()
        process = subprocess.Popen(
            ["make", "--no-print-directory", target, f"PROBE_ID={run_id}"],
            stdout=output,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        try:
            status = process.wait(timeout=timeout)
        except subprocess.TimeoutExpired as cause:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=TERMINATION_GRACE_SECONDS)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()
            output.seek(0)
            sys.stderr.write(output.read())
            raise RuntimeError(f"{target} did not terminate within {timeout}s; probe failed") from cause
        output.seek(0)
        text = output.read()
        sys.stdout.write(text)
        return status, time.monotonic() - started, text


def main():
    run_id = uuid.uuid4().hex
    lock = Path(subprocess.check_output(
        ["git", "rev-parse", "--git-path", "gate.lock"], text=True,
    ).strip())
    if lock.exists():
        raise RuntimeError("gate.lock already exists; do not run this probe alongside verification")
    status, elapsed, output = run("_ci-failure-session", run_id, SESSION_TIMEOUT_SECONDS)
    if status == 0:
        raise RuntimeError("intentional failure returned success")
    missing = [marker for marker in FAILURE_MARKERS if marker not in output]
    if missing:
        raise RuntimeError(f"failure was not the intended two-lane scenario: missing {missing}")
    if lock.exists():
        raise RuntimeError("failed Dagger session left Make gate.lock held")
    status, inspection_elapsed, inspection = run(
        "_ci-inspect-failure-session", run_id, INSPECTION_TIMEOUT_SECONDS,
    )
    if status != 0 or QUIESCENT_MARKER not in inspection:
        raise RuntimeError("remote producer shutdown was not verified")
    if lock.exists():
        raise RuntimeError("inspection left Make gate.lock held")
    print(f"PROBE PASSED: failure exited in {elapsed:.2f}s; remote heartbeat stopped; "
          f"inspection {inspection_elapsed:.2f}s; gate.lock released. No release gate evidence written.")


if __name__ == "__main__":
    main()
