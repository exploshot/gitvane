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
MAX_PROCESS_BYTES = 4096
PROCESS_TIMEOUT_SECONDS = 15
CLEANUP_TIMEOUT_SECONDS = 5
TARGETS = {
    'x86_64-unknown-linux-musl': (62, 'x86_64'),
    'aarch64-unknown-linux-musl': (183, 'aarch64'),
}
ELF_HEADER_SIZE = 64
PROGRAM_HEADER_SIZE = 56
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
                raise ValueError('process failed')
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
    loads = 0
    for index in range(phnum):
        header = phoff + index * phentsize
        segment_type = struct.unpack_from('<I', data, header)[0]
        offset = struct.unpack_from('<Q', data, header + 8)[0]
        size = struct.unpack_from('<Q', data, header + 32)[0]
        if offset + size > len(data):
            raise ValueError('ELF segment exceeds file')
        if segment_type == PT_INTERP:
            raise ValueError('ELF requires a dynamic interpreter')
        if segment_type == PT_LOAD and size > 0:
            loads += 1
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
    if loads == 0:
        raise ValueError('ELF has no populated load segment')


def read_probe(binary, target, expected_version):
    identity = json.loads(bounded_process([str(binary), '--probe']))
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


def produce(directory, target, expected_version):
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
    verify_elf(data, target)
    identity = read_probe(binary, target, expected_version)
    with binary.open('rb') as stream:
        after_probe = stream.read(MAX_BINARY_BYTES + 1)
    if after_probe != data:
        raise ValueError('daemon binary changed during probe')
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


def main():
    if len(sys.argv) != 5:
        raise ValueError('usage: daemon_bundle.py <directory> <target> <Cargo.toml> <verifier>')
    directory, target, cargo_manifest, verifier = sys.argv[1:]
    with open(cargo_manifest, 'rb') as stream:
        expected_version = tomllib.load(stream)['workspace']['package']['version']
    produce(directory, target, expected_version)
    bounded_process([verifier, directory, target, expected_version])


if __name__ == '__main__':
    main()
