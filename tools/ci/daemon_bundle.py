import hashlib
import json
import os
from pathlib import Path
import selectors
import signal
import stat
import struct
import subprocess
import sys
import time
import tomllib

MAX_BINARY_BYTES = 128 * 1024 * 1024
MAX_MANIFEST_BYTES = 4096
MAX_PROCESS_BYTES = 4096
MAX_GUEST_PINS_BYTES = 16384
PROCESS_TIMEOUT_SECONDS = 15
CLEANUP_TIMEOUT_SECONDS = 5
TARGETS = {
    'x86_64-unknown-linux-musl': (62, 'x86_64'),
    'aarch64-unknown-linux-musl': (183, 'aarch64'),
}
MACOS_TARGET = 'aarch64-apple-darwin'
BUNDLE_FILES = ('gitvane-daemon', 'manifest.json')
DAEMON_BUNDLES = 'Contents/Resources/daemon-bundles'
MACHO_MAGIC = b'\xcf\xfa\xed\xfe'
MACHO_CPU_ARM64 = 0x0100000c
MACHO_EXECUTE = 2
MACHO_HEADER_SIZE = 32
MACHO_SEGMENT_64 = 0x19
MACHO_CODE_SIGNATURE = 0x1d
MACHO_SEGMENT_HEADER_SIZE = 72
ELF_HEADER_SIZE = 64
PROGRAM_HEADER_SIZE = 56
PROGRAM_FILE_OFFSET = 8
PROGRAM_FILE_SIZE_OFFSET = 32
PROGRAM_MEMORY_SIZE_OFFSET = 40
PT_LOAD = 1
PT_DYNAMIC = 2
PT_INTERP = 3
DT_NULL = 0
DT_NEEDED = 1


def bounded_process(arguments, timeout=PROCESS_TIMEOUT_SECONDS):
    process = subprocess.Popen(arguments, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               start_new_session=True)
    output = {process.stdout: bytearray(), process.stderr: bytearray()}
    deadline = time.monotonic() + timeout
    drained_and_reaped = False
    try:
        with selectors.DefaultSelector() as selector:
            for stream in output:
                os.set_blocking(stream.fileno(), False)
                selector.register(stream, selectors.EVENT_READ)
            while selector.get_map():
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise ValueError('process timed out, including pipe drainage')
                for key, _ in selector.select(min(remaining, 0.1)):
                    chunk = os.read(key.fileobj.fileno(), MAX_PROCESS_BYTES + 1)
                    if not chunk:
                        selector.unregister(key.fileobj)
                        continue
                    output[key.fileobj].extend(chunk)
                    if len(output[key.fileobj]) > MAX_PROCESS_BYTES:
                        raise ValueError('process output exceeded limit')
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise ValueError('process timed out')
            try:
                exit_code = process.wait(timeout=remaining)
            except subprocess.TimeoutExpired as error:
                raise ValueError('process timed out after pipe drainage') from error
            drained_and_reaped = True
            if exit_code != 0:
                diagnostic = bytes(output[process.stderr]).decode(errors='replace').strip()
                raise ValueError(f'process failed: {diagnostic}')
        return bytes(output[process.stdout])
    finally:
        try:
            if not drained_and_reaped:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                try:
                    process.wait(timeout=CLEANUP_TIMEOUT_SECONDS)
                except subprocess.TimeoutExpired as error:
                    raise ValueError('process cleanup timed out') from error
        finally:
            process.stdout.close()
            process.stderr.close()


def verify_elf(data, target):
    machine, _ = TARGETS[target]
    if len(data) < ELF_HEADER_SIZE or data[:7] != b'\x7fELF\x02\x01\x01':
        raise ValueError('expected little-endian ELF64')
    kind, actual_machine, version = struct.unpack_from('<HHI', data, 16)
    phoff = struct.unpack_from('<Q', data, 32)[0]
    ehsize, phentsize, phnum = struct.unpack_from('<HHH', data, 52)
    if (kind not in (2, 3) or actual_machine != machine or version != 1
            or ehsize != ELF_HEADER_SIZE or phentsize != PROGRAM_HEADER_SIZE
            or phnum == 0 or phnum == 65535 or phoff < ELF_HEADER_SIZE
            or phoff + phnum * phentsize > len(data)):
        raise ValueError('invalid ELF architecture or program header table')
    loads = []
    for index in range(phnum):
        header = phoff + index * phentsize
        segment_type = struct.unpack_from('<I', data, header)[0]
        offset = struct.unpack_from('<Q', data, header + PROGRAM_FILE_OFFSET)[0]
        size = struct.unpack_from('<Q', data, header + PROGRAM_FILE_SIZE_OFFSET)[0]
        if offset + size > len(data):
            raise ValueError('ELF segment exceeds file')
        if segment_type == PT_INTERP:
            raise ValueError('ELF requires a dynamic interpreter')
        if segment_type == PT_LOAD and size > 0:
            memory_size = struct.unpack_from('<Q', data, header + PROGRAM_MEMORY_SIZE_OFFSET)[0]
            if size > memory_size:
                raise ValueError('ELF load segment exceeds mapped memory')
            loads.append((offset, offset + size))
        if segment_type == PT_DYNAMIC:
            if size == 0 or size % 16 != 0:
                raise ValueError('invalid ELF dynamic table')
            terminated = False
            for entry in range(offset, offset + size, 16):
                tag = struct.unpack_from('<q', data, entry)[0]
                if tag == DT_NEEDED:
                    raise ValueError('ELF requires a shared library')
                if tag == DT_NULL:
                    terminated = True
                    break
            if not terminated:
                raise ValueError('unterminated ELF dynamic table')
    if not loads:
        raise ValueError('ELF has no populated load segment')
    return loads


def verify_macho(data):
    if len(data) < MACHO_HEADER_SIZE or data[:4] != MACHO_MAGIC:
        raise ValueError('expected little-endian Mach-O 64')
    cpu, _, kind, commands, command_bytes, _, _ = struct.unpack_from('<IIIIIII', data, 4)
    if (cpu != MACHO_CPU_ARM64 or kind != MACHO_EXECUTE or commands == 0
            or command_bytes < commands * 8
            or MACHO_HEADER_SIZE + command_bytes > len(data)):
        raise ValueError('invalid Mach-O executable header')
    offset = MACHO_HEADER_SIZE
    end = offset + command_bytes
    segments = 0
    signatures = 0
    for _ in range(commands):
        if offset + 8 > end:
            raise ValueError('truncated Mach-O load command')
        kind, size = struct.unpack_from('<II', data, offset)
        if size < 8 or offset + size > end:
            raise ValueError('invalid Mach-O load command')
        if kind == MACHO_SEGMENT_64:
            if size < MACHO_SEGMENT_HEADER_SIZE:
                raise ValueError('invalid Mach-O segment')
            segments += 1
        if kind == MACHO_CODE_SIGNATURE:
            if size != 16:
                raise ValueError('invalid Mach-O code signature command')
            signature_offset, signature_size = struct.unpack_from('<II', data, offset + 8)
            if signature_size == 0 or signature_offset < end or signature_offset + signature_size > len(data):
                raise ValueError('invalid Mach-O code signature range')
            signatures += 1
        offset += size
    if offset != end or segments == 0:
        raise ValueError('Mach-O load commands do not fill header')
    if signatures != 1:
        raise ValueError('Mach-O must contain one code signature')


def read_probe(output, target, expected_version):
    identity = json.loads(output)
    keys = {'schemaVersion', 'product', 'binaryVersion', 'protocolVersion', 'os', 'arch'}
    if (not isinstance(identity, dict) or set(identity) != keys
            or type(identity['schemaVersion']) is not int or identity['schemaVersion'] != 1
            or identity['product'] != 'gitvane-daemon'
            or identity['binaryVersion'] != expected_version
            or type(identity['protocolVersion']) is not int
            or not 0 < identity['protocolVersion'] <= 65535
            or identity['os'] != 'linux' or identity['arch'] != TARGETS[target][1]):
        raise ValueError('probe identity does not match artifact')
    return identity


def produce(directory, target, expected_version, probe_output, expected_pins=None):
    if target not in TARGETS:
        raise ValueError('unsupported daemon target')
    directory = Path(directory)
    if {path.name for path in directory.iterdir()} != {'gitvane-daemon'}:
        raise ValueError('fresh bundle must contain only gitvane-daemon')
    binary = directory / 'gitvane-daemon'
    metadata = binary.lstat()
    if (not stat.S_ISREG(metadata.st_mode) or not metadata.st_mode & 0o111
            or not 0 < metadata.st_size <= MAX_BINARY_BYTES):
        raise ValueError('invalid daemon binary file')
    with binary.open('rb') as stream:
        data = stream.read(MAX_BINARY_BYTES + 1)
    if len(data) != metadata.st_size:
        raise ValueError('daemon binary changed or exceeds size limit')
    loads = verify_elf(data, target)
    if expected_pins is not None and (not expected_pins or not any(
            expected_pins in data[start:end] for start, end in loads)):
        raise ValueError('daemon binary does not embed expected guest pins')
    identity = read_probe(probe_output, target, expected_version)
    with binary.open('rb') as stream:
        after_probe = stream.read(MAX_BINARY_BYTES + 1)
    if after_probe != data:
        raise ValueError('daemon binary changed during validation')
    manifest = {
        'schemaVersion': 1,
        'product': 'gitvane-daemon',
        'binaryVersion': identity['binaryVersion'],
        'protocolVersion': identity['protocolVersion'],
        'target': target,
        'byteLength': len(data),
        'sha256': hashlib.sha256(data).hexdigest(),
    }
    with (directory / 'manifest.json').open('x', encoding='utf-8') as stream:
        json.dump(manifest, stream, indent=2)
        stream.write('\n')
    return manifest


def produce_macos(directory, expected_version, native_probe):
    directory = Path(directory)
    if {path.name for path in directory.iterdir()} != {'gitvane-daemon'}:
        raise ValueError('fresh bundle must contain only gitvane-daemon')
    binary = directory / 'gitvane-daemon'
    metadata = binary.lstat()
    if (not stat.S_ISREG(metadata.st_mode) or not metadata.st_mode & 0o111
            or not 0 < metadata.st_size <= MAX_BINARY_BYTES):
        raise ValueError('invalid daemon binary file')
    with binary.open('rb') as stream:
        data = stream.read(MAX_BINARY_BYTES + 1)
    if len(data) != metadata.st_size:
        raise ValueError('daemon binary changed or exceeds size limit')
    verify_macho(data)
    identity = json.loads(bounded_process([str(native_probe), '--probe']))
    keys = {'schemaVersion', 'product', 'binaryVersion', 'protocolVersion', 'os', 'arch'}
    if (not isinstance(identity, dict) or set(identity) != keys
            or type(identity['schemaVersion']) is not int or identity['schemaVersion'] != 1
            or identity['product'] != 'gitvane-daemon'
            or identity['binaryVersion'] != expected_version
            or type(identity['protocolVersion']) is not int
            or not 0 < identity['protocolVersion'] <= 65535
            or identity['os'] != 'linux' or identity['arch'] not in ('x86_64', 'aarch64')):
        raise ValueError('native build probe identity does not match source')
    with binary.open('rb') as stream:
        if stream.read(MAX_BINARY_BYTES + 1) != data:
            raise ValueError('daemon binary changed during probe')
    manifest = {
        'schemaVersion': 1,
        'product': 'gitvane-daemon',
        'binaryVersion': identity['binaryVersion'],
        'protocolVersion': identity['protocolVersion'],
        'target': MACOS_TARGET,
        'byteLength': len(data),
        'sha256': hashlib.sha256(data).hexdigest(),
    }
    with (directory / 'manifest.json').open('x', encoding='utf-8') as stream:
        json.dump(manifest, stream, indent=2)
        stream.write('\n')
    return manifest


def verify_exported(directory, expected_version, target=MACOS_TARGET, refresh_signed=False):
    directory = Path(directory)
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError('invalid daemon bundle directory')
    if {path.name for path in directory.iterdir()} != set(BUNDLE_FILES):
        raise ValueError('daemon bundle has unexpected entries')
    binary = directory / 'gitvane-daemon'
    metadata = binary.lstat()
    if (not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1
            or not metadata.st_mode & 0o111
            or not 0 < metadata.st_size <= MAX_BINARY_BYTES):
        raise ValueError('invalid daemon binary')
    manifest_path = directory / 'manifest.json'
    manifest_metadata = manifest_path.lstat()
    if (not stat.S_ISREG(manifest_metadata.st_mode)
            or (not refresh_signed and manifest_metadata.st_nlink != 1)
            or not 0 < manifest_metadata.st_size <= MAX_MANIFEST_BYTES):
        raise ValueError('invalid daemon manifest')
    with binary.open('rb') as stream:
        data = stream.read(MAX_BINARY_BYTES + 1)
    if target == MACOS_TARGET:
        verify_macho(data)
    else:
        verify_elf(data, target)
    with manifest_path.open('rb') as stream:
        manifest = json.loads(stream.read(MAX_MANIFEST_BYTES + 1))
    keys = {'schemaVersion', 'product', 'binaryVersion', 'protocolVersion',
            'target', 'byteLength', 'sha256'}
    if (not isinstance(manifest, dict) or set(manifest) != keys
            or type(manifest['schemaVersion']) is not int or manifest['schemaVersion'] != 1
            or manifest['product'] != 'gitvane-daemon'
            or manifest['binaryVersion'] != expected_version
            or type(manifest['protocolVersion']) is not int
            or not 0 < manifest['protocolVersion'] <= 65535
            or manifest['target'] != target
            or type(manifest['byteLength']) is not int
            or not 0 < manifest['byteLength'] <= MAX_BINARY_BYTES
            or type(manifest['sha256']) is not str
            or len(manifest['sha256']) != 64
            or any(character not in '0123456789abcdef' for character in manifest['sha256'])
            or len(data) != metadata.st_size
            or (not refresh_signed and manifest['byteLength'] != len(data))
            or (not refresh_signed and manifest['sha256'] != hashlib.sha256(data).hexdigest())):
        raise ValueError('daemon manifest does not match its binary')
    if refresh_signed:
        manifest['byteLength'] = len(data)
        manifest['sha256'] = hashlib.sha256(data).hexdigest()
        replacement = directory / 'manifest.new.json'
        with replacement.open('x', encoding='utf-8') as stream:
            json.dump(manifest, stream, indent=2)
            stream.write('\n')
        os.replace(replacement, manifest_path)
    return manifest


def main():
    if len(sys.argv) == 4 and sys.argv[1] in ('--verify-macos', '--refresh-signed-macos'):
        with open(sys.argv[3], 'rb') as stream:
            expected_version = tomllib.load(stream)['workspace']['package']['version']
        verify_exported(sys.argv[2], expected_version,
                        refresh_signed=sys.argv[1] == '--refresh-signed-macos')
        return
    if len(sys.argv) not in (6, 7):
        raise ValueError('usage: daemon_bundle.py <directory> <target> <Cargo.toml> <verifier> <probe-output> [expected-pins]')
    directory, target, cargo_manifest, verifier = sys.argv[1:5]
    with open(cargo_manifest, 'rb') as stream:
        expected_version = tomllib.load(stream)['workspace']['package']['version']
    if target == MACOS_TARGET:
        if len(sys.argv) != 6:
            raise ValueError('macOS daemon bundle does not accept expected guest pins')
        produce_macos(directory, expected_version, sys.argv[5])
    elif target in TARGETS:
        if len(sys.argv) != 7:
            raise ValueError('Linux daemon bundle requires expected guest pins')
        with open(sys.argv[6], 'rb') as stream:
            expected_pins = stream.read(MAX_GUEST_PINS_BYTES + 1)
        if not expected_pins or len(expected_pins) > MAX_GUEST_PINS_BYTES:
            raise ValueError('expected guest pins file is empty or too large')
        with open(sys.argv[5], 'rb') as stream:
            probe_output = stream.read(MAX_PROCESS_BYTES + 1)
        if len(probe_output) > MAX_PROCESS_BYTES:
            raise ValueError('probe output exceeded limit')
        produce(directory, target, expected_version, probe_output, expected_pins)
    else:
        raise ValueError('unsupported daemon target or missing native probe')
    bounded_process([verifier, directory, target, expected_version])


if __name__ == '__main__':
    main()
