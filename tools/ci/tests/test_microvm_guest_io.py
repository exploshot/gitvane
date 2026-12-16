import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from io import BytesIO
from unittest.mock import patch

INPUTS = (
    'tools/benchmarks/microvm/guest_io.py',
)


SOURCE = Path(__file__).resolve().parents[2] / "benchmarks/microvm/guest_io.py"
SPEC = importlib.util.spec_from_file_location("microvm_guest_io", SOURCE)
guest_io = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guest_io)
IO_BYTES = 4096
IO_MODE = 0o644
IO_BYTE = ord("Z")
TEST_DIRECT_FLAG = 1 << 30
OUTPUT_BYTES = 3 * 16384 + 17
MEMORY_CEILING_BYTES = 5 * 4096
MEMORY_STEP_BYTES = 4096


class MicroVmGuestIo(unittest.TestCase):
    def test_guest_manifest_read_emits_exact_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "guest-manifest.json"
            expected = b'{"arch":"x86_64-linux","packages":[{"name":"busybox"}]}\n'
            path.write_bytes(expected)
            output = BytesIO()
            guest_io.emit_guest_manifest(path, output)
            self.assertEqual(output.getvalue(), expected)

    def test_guest_manifest_read_fails_when_missing(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(FileNotFoundError):
                guest_io.emit_guest_manifest(Path(directory) / "missing", BytesIO())

    def test_memory_limit_reads_the_task_cgroup(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            group = root / "gitvane-task-123"
            group.mkdir()
            (group / "memory.max").write_text(str(MEMORY_CEILING_BYTES))
            membership = root / "self.cgroup"
            membership.write_text("0::/gitvane-task-123\n")
            self.assertEqual(
                guest_io.task_memory_limit(membership, root), MEMORY_CEILING_BYTES
            )

    def test_stdout_payload_exceeds_frame_and_preserves_order(self):
        output = BytesIO()
        guest_io.emit_stdout(OUTPUT_BYTES, IO_BYTE, output)
        expected = bytes((IO_BYTE + index) % 256 for index in range(OUTPUT_BYTES))
        self.assertEqual(output.getvalue(), expected)
        self.assertGreater(OUTPUT_BYTES, 16384)

    def test_memory_probe_reaches_past_ceiling(self):
        allocations = []

        def allocate(size):
            allocations.append(size)
            if sum(allocations) > MEMORY_CEILING_BYTES:
                raise MemoryError
            return bytearray(size)

        with self.assertRaises(MemoryError):
            guest_io.exceed_memory(
                MEMORY_CEILING_BYTES, MEMORY_STEP_BYTES, allocate
            )
        self.assertGreater(sum(allocations), MEMORY_CEILING_BYTES)
        self.assertTrue(all(size == MEMORY_STEP_BYTES for size in allocations))

    def test_existing_file_is_not_truncated(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "payload"
            path.write_bytes(b"original bytes")
            with self.assertRaises(FileExistsError):
                guest_io.measure(str(path), IO_BYTES, IO_MODE, IO_BYTE)
            self.assertEqual(path.read_bytes(), b"original bytes")

    def test_existing_symlink_does_not_overwrite_target(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "target"
            target.write_bytes(b"original bytes")
            path = Path(directory) / "payload"
            path.symlink_to(target)
            with self.assertRaises(FileExistsError):
                guest_io.measure(str(path), IO_BYTES, IO_MODE, IO_BYTE)
            self.assertTrue(path.is_symlink())
            self.assertEqual(target.read_bytes(), b"original bytes")

    def test_successful_read_requests_direct_io(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "payload"
            original_open = os.open
            direct_flags = []
            write_flags = []

            def inspect_open(name, flags, mode=0o777):
                if flags & TEST_DIRECT_FLAG:
                    direct_flags.append(flags)
                    flags &= ~TEST_DIRECT_FLAG
                if flags & os.O_WRONLY:
                    write_flags.append(flags)
                return original_open(name, flags, mode)

            with patch.object(guest_io.os, "O_DIRECT", TEST_DIRECT_FLAG, create=True):
                with patch.object(guest_io.os, "open", side_effect=inspect_open):
                    timing = guest_io.measure(str(path), IO_BYTES, IO_MODE, IO_BYTE)

            self.assertEqual(timing["bytes"], IO_BYTES)
            self.assertEqual(path.read_bytes(), bytes([IO_BYTE]) * IO_BYTES)
            self.assertGreaterEqual(len(write_flags), 1)
            self.assertTrue(all(flags & os.O_EXCL for flags in write_flags))
            self.assertGreaterEqual(len(direct_flags), 1)
            self.assertTrue(all(flags & os.O_NOFOLLOW for flags in direct_flags))


if __name__ == "__main__":
    unittest.main()
