import json
import os
import pathlib
import re
import subprocess
import sys


TEST_NAME = "live_guest_share_transfer_times_real_repository_fixture"
REPORT = re.compile(r"NGG_MICROVM_TRANSFER files=(\d+) bytes=(\d+) elapsed_ns=(\d+)")
NANOSECONDS_PER_SECOND = 1_000_000_000
BYTES_PER_MEBIBYTE = 1024 * 1024


def main():
    if len(sys.argv) != 3:
        raise SystemExit("usage: throughput.py AGENTS_TEST_BINARY REAL_REPOSITORY")
    binary = pathlib.Path(sys.argv[1]).resolve(strict=True)
    repository = pathlib.Path(sys.argv[2]).resolve(strict=True)
    if not repository.is_dir() or not (repository / ".git").exists():
        raise SystemExit("a real non-bare repository fixture is required")
    environment = os.environ.copy()
    environment["NGG_MICROVM_REAL_REPOSITORY"] = str(repository)
    completed = subprocess.run(
        [str(binary), TEST_NAME, "--ignored", "--nocapture"],
        check=True,
        capture_output=True,
        text=True,
        env=environment,
    )
    matches = [match for line in completed.stdout.splitlines()
               if (match := REPORT.fullmatch(line)) is not None]
    if len(matches) != 1:
        raise SystemExit(completed.stdout + completed.stderr)
    files, byte_count, elapsed_ns = map(int, matches[0].groups())
    if files <= 0 or byte_count <= 0 or elapsed_ns <= 0:
        raise SystemExit("empty or untimed transfer")
    result = {
        "repository": str(repository),
        "files": files,
        "bytes": byte_count,
        "elapsed_ns": elapsed_ns,
        "mebibytes_per_second": byte_count * NANOSECONDS_PER_SECOND
        / elapsed_ns
        / BYTES_PER_MEBIBYTE,
    }
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
