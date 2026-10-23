import struct
import sys
from pathlib import Path


ELF_MAGIC = b'\x7fELF'
ELF_CLASS_64 = 2
ELF_LITTLE_ENDIAN = 1
ELF_VERSION = 1
ELF_HEADER_SIZE = 64
PROGRAM_HEADER_SIZE = 56
DYNAMIC_ENTRY_SIZE = 16
EXECUTABLE_TYPES = {2, 3}
PT_LOAD = 1
PT_DYNAMIC = 2
PT_INTERP = 3
DT_NULL = 0
DT_NEEDED = 1
MACHINES = {
    'x86_64-linux': 62,
    'aarch64-linux': 183,
    'x86_64-unknown-linux-musl': 62,
    'aarch64-unknown-linux-musl': 183,
}


def verify(path, architecture):
    expected_machine = MACHINES.get(architecture)
    if expected_machine is None:
        raise ValueError(f'unsupported ELF architecture: {architecture}')
    size = path.stat().st_size
    with path.open('rb') as executable:
        header = executable.read(ELF_HEADER_SIZE)
        if len(header) != ELF_HEADER_SIZE or header[:4] != ELF_MAGIC:
            raise ValueError('test binary is not a complete ELF executable')
        if header[4:7] != bytes((ELF_CLASS_64, ELF_LITTLE_ENDIAN, ELF_VERSION)):
            raise ValueError('test binary is not 64-bit little-endian ELF')
        kind, machine = struct.unpack_from('<HH', header, 16)
        if kind not in EXECUTABLE_TYPES or machine != expected_machine:
            raise ValueError('test binary ELF type or architecture mismatch')
        program_offset = struct.unpack_from('<Q', header, 32)[0]
        entry_size, entry_count = struct.unpack_from('<HH', header, 54)
        if entry_size != PROGRAM_HEADER_SIZE or entry_count == 0:
            raise ValueError('test binary has no valid program headers')
        if program_offset + entry_size * entry_count > size:
            raise ValueError('test binary program headers exceed file size')
        load_count = 0
        dynamic_sections = []
        for index in range(entry_count):
            executable.seek(program_offset + index * entry_size)
            program = executable.read(entry_size)
            kind, _, offset, _, _, length, _, _ = struct.unpack('<IIQQQQQQ', program)
            if offset + length > size:
                raise ValueError('test binary program segment exceeds file size')
            if kind == PT_INTERP:
                raise ValueError('test binary requires a dynamic loader')
            if kind == PT_LOAD:
                load_count += 1
            if kind == PT_DYNAMIC:
                dynamic_sections.append((offset, length))
        if load_count == 0:
            raise ValueError('test binary has no loadable segment')
        for offset, length in dynamic_sections:
            if length == 0 or length % DYNAMIC_ENTRY_SIZE != 0:
                raise ValueError('test binary has an invalid dynamic section')
            executable.seek(offset)
            terminated = False
            for _ in range(length // DYNAMIC_ENTRY_SIZE):
                tag, _ = struct.unpack('<QQ', executable.read(DYNAMIC_ENTRY_SIZE))
                if tag == DT_NEEDED:
                    raise ValueError('test binary requires a shared library')
                if tag == DT_NULL:
                    terminated = True
                    break
            if not terminated:
                raise ValueError('test binary dynamic section is unterminated')


if __name__ == '__main__':
    try:
        verify(Path(sys.argv[1]), sys.argv[2])
    except (IndexError, OSError, ValueError) as error:
        raise SystemExit(f'static test binary verification failed: {error}') from error
