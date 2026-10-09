import json
import mmap
import os
import sys
import time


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
