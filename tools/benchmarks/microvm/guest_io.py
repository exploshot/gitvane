import json
import mmap
import os
from pathlib import Path
import sys
import time

OUTPUT_WRITE_BYTES = 4096
BYTE_VALUES = 256
MEMORY_CONTENT_BYTE = ord("Z")
SELF_CGROUP = Path("/proc/self/cgroup")
CGROUP_ROOT = Path("/sys/fs/cgroup")
MEMORY_MAX_FILE = "memory.max"
GUEST_MANIFEST = Path("/etc/gitvane/guest-manifest.json")
STDOUT_MODE = "--stdout"
MEMORY_LIMIT_MODE = "--memory-limit"
MEMORY_MODE = "--memory"
MANIFEST_MODE = "--manifest"


def emit_stdout(size, content_byte, output):
    for offset in range(0, size, OUTPUT_WRITE_BYTES):
        count = min(OUTPUT_WRITE_BYTES, size - offset)
        payload = bytes(
            (content_byte + offset + index) % BYTE_VALUES for index in range(count)
        )
        output.write(payload)
    output.flush()


def allocate_memory_chunk(size):
    return bytearray([MEMORY_CONTENT_BYTE]) * size


def exceed_memory(ceiling, step, allocate=allocate_memory_chunk):
    allocations = []
    allocated = 0
    while allocated <= ceiling:
        allocations.append(allocate(step))
        allocated += step
    return allocated


def task_memory_limit(membership=SELF_CGROUP, root=CGROUP_ROOT):
    hierarchy, separator, group = Path(membership).read_text().strip().partition("::")
    if hierarchy != "0" or separator != "::" or not group.startswith("/"):
        raise ValueError("invalid task cgroup membership")
    parts = Path(group).parts[1:]
    if not parts or any(part in (".", "..") for part in parts):
        raise ValueError("invalid task cgroup path")
    return int((Path(root).joinpath(*parts) / MEMORY_MAX_FILE).read_text().strip())


def emit_guest_manifest(path, output):
    output.write(path.read_bytes())
    output.flush()


def measure(path, size, mode, content_byte):
    payload = bytes([content_byte]) * size
    write_start = time.monotonic_ns()
    descriptor = os.open(
        path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode
    )
    with os.fdopen(descriptor, "wb") as output:
        output.write(payload)
        output.flush()
        os.fsync(output.fileno())
        os.fchmod(output.fileno(), mode)
    write_end = time.monotonic_ns()
    read_start = time.monotonic_ns()
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECT | os.O_NOFOLLOW)
    try:
        with mmap.mmap(-1, size) as buffer:
            count = os.readv(descriptor, [buffer])
            if count != size or buffer[:] != payload:
                raise ValueError("guest VirtioFS read differs from written bytes")
    finally:
        os.close(descriptor)
    read_end = time.monotonic_ns()
    return {
        "write_start_ns": write_start,
        "write_end_ns": write_end,
        "read_start_ns": read_start,
        "read_end_ns": read_end,
        "bytes": count,
    }


if __name__ == "__main__":
    if sys.argv[1] == STDOUT_MODE:
        emit_stdout(int(sys.argv[2]), int(sys.argv[3]), sys.stdout.buffer)
    elif sys.argv[1] == MEMORY_LIMIT_MODE:
        print(task_memory_limit())
    elif sys.argv[1] == MEMORY_MODE:
        exceeded = exceed_memory(int(sys.argv[2]), int(sys.argv[3]))
        print(json.dumps({"exceeded_bytes": exceeded}))
    elif sys.argv[1] == MANIFEST_MODE:
        emit_guest_manifest(GUEST_MANIFEST, sys.stdout.buffer)
    else:
        print(
            json.dumps(
                measure(
                    sys.argv[1],
                    int(sys.argv[2]),
                    int(sys.argv[3], 8),
                    int(sys.argv[4]),
                )
            )
        )
