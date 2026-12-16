import importlib.util
import struct
import tempfile
import unittest
from pathlib import Path

INPUTS = (
    'tools/ci/verify_static_elf.py',
)


SCRIPT = Path(__file__).resolve().parents[1] / 'verify_static_elf.py'
SPEC = importlib.util.spec_from_file_location('verify_static_elf', SCRIPT)
verifier = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verifier)


def elf(machine, interpreter=False, needed=False):
    entry_count = 2 if interpreter or needed else 1
    program_offset = verifier.ELF_HEADER_SIZE
    data_offset = program_offset + entry_count * verifier.PROGRAM_HEADER_SIZE
    data = bytearray(data_offset + verifier.DYNAMIC_ENTRY_SIZE * 2)
    data[:4] = verifier.ELF_MAGIC
    data[4:7] = bytes((verifier.ELF_CLASS_64, verifier.ELF_LITTLE_ENDIAN, verifier.ELF_VERSION))
    struct.pack_into('<HH', data, 16, 2, machine)
    struct.pack_into('<Q', data, 32, program_offset)
    struct.pack_into('<HH', data, 54, verifier.PROGRAM_HEADER_SIZE, entry_count)
    struct.pack_into('<IIQQQQQQ', data, program_offset, verifier.PT_LOAD, 5, 0, 0, 0, len(data), len(data), 1)
    if interpreter:
        struct.pack_into('<IIQQQQQQ', data, program_offset + verifier.PROGRAM_HEADER_SIZE,
                         verifier.PT_INTERP, 4, data_offset, 0, 0, 1, 1, 1)
    if needed:
        struct.pack_into('<IIQQQQQQ', data, program_offset + verifier.PROGRAM_HEADER_SIZE,
                         verifier.PT_DYNAMIC, 4, data_offset, 0, 0,
                         verifier.DYNAMIC_ENTRY_SIZE * 2, verifier.DYNAMIC_ENTRY_SIZE * 2, 8)
        struct.pack_into('<QQ', data, data_offset, verifier.DT_NEEDED, 1)
        struct.pack_into('<QQ', data, data_offset + verifier.DYNAMIC_ENTRY_SIZE, verifier.DT_NULL, 0)
    return data


class StaticElfTests(unittest.TestCase):
    def test_matching_static_executable_passes(self):
        for architecture, machine in (('x86_64-linux', 62), ('aarch64-linux', 183)):
            with self.subTest(architecture=architecture), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / 'test-bin'
                path.write_bytes(elf(machine))
                verifier.verify(path, architecture)

    def test_loader_and_shared_library_are_rejected(self):
        for feature in ('interpreter', 'needed'):
            with self.subTest(feature=feature), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / 'test-bin'
                path.write_bytes(elf(183, interpreter=feature == 'interpreter', needed=feature == 'needed'))
                with self.assertRaisesRegex(ValueError, 'dynamic loader|shared library'):
                    verifier.verify(path, 'aarch64-linux')

    def test_wrong_machine_and_truncated_header_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'test-bin'
            path.write_bytes(elf(62))
            with self.assertRaisesRegex(ValueError, 'architecture mismatch'):
                verifier.verify(path, 'aarch64-linux')
            path.write_bytes(b'\x7fELF')
            with self.assertRaisesRegex(ValueError, 'complete ELF'):
                verifier.verify(path, 'x86_64-linux')


if __name__ == '__main__':
    unittest.main()
