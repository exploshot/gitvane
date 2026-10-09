import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


SOURCE = Path(__file__).resolve().parents[2] / "benchmarks/microvm/guest_io.py"
SPEC = importlib.util.spec_from_file_location("microvm_guest_io", SOURCE)
guest_io = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guest_io)
IO_BYTES = 4096
IO_MODE = 0o644
IO_BYTE = ord("Z")
TEST_DIRECT_FLAG = 1 << 30


class MicroVmGuestIo(unittest.TestCase):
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
