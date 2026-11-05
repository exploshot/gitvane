import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from guest_bundle_delivery import (
    COMMANDS, COPY_BYTES, OLD_BUNDLE_CAP_BYTES, ROOT, SERVICE, SHA,
    compile_harness, harness_source, run_harness, section,
)
from guest_cli_resume import WORKSPACE_AGENT_GIT, cli_request


CONTENT = b'verified bundle'
HASH_BLOCK_BYTES = 64
HASH_LENGTH_BYTES = 8
MEBIBYTE = 1024 * 1024
LARGE_PAYLOAD_BYTES = 33 * MEBIBYTE
LARGER_PAYLOAD_BYTES = 65 * MEBIBYTE
BUNDLE_PREFIX = (
    b'{"node":{"stackId":"stack-2138","operationId":"operation-2138",'
    b'"branchName":"feature/conflict"},"paths":[{"path":"src/lib.rs",'
    b'"stages":{"ancestor":{"oid":"ancestor","mode":33188,"content":"'
)
BUNDLE_SUFFIX = b'"},"ours":null,"theirs":null}}]}'
IMAGE = ROOT / 'nix/agent-guest-image.nix'


def scratch_permissions():
    image = IMAGE.read_text()
    values = []
    for name in ('scratchDeviceUid', 'scratchDeviceGid', 'scratchDeviceMode'):
        matches = re.findall(r'^  ' + name + r' = "?([0-9]+)"?;$', image, re.MULTILINE)
        if len(matches) != 1:
            raise ValueError(f'{name}: expected 1 definition, actual {len(matches)}')
        values.append(int(matches[0], 8 if name.endswith('Mode') else 10))
    return values


def write_bundle(path, payload_bytes):
    if path.exists():
        path.chmod(0o644)
    digest = hashlib.sha256()
    size = 0
    with path.open('wb') as file:
        file.write(BUNDLE_PREFIX)
        digest.update(BUNDLE_PREFIX)
        size += len(BUNDLE_PREFIX)
        remaining = payload_bytes
        while remaining:
            block = b'A' * min(remaining, COPY_BYTES)
            file.write(block)
            digest.update(block)
            size += len(block)
            remaining -= len(block)
        file.write(BUNDLE_SUFFIX)
        digest.update(BUNDLE_SUFFIX)
        size += len(BUNDLE_SUFFIX)
    path.chmod(0o444)
    return size, digest.digest()


def file_digest(path):
    with path.open('rb') as file:
        return hashlib.file_digest(file, 'sha256').digest()


def request_for(size, digest, present=True):
    commands = json.loads(COMMANDS.read_text())
    if len(commands) < 2:
        raise ValueError('guest command population is below 2')
    paths = [command['path'] for command in commands]
    request = cli_request(
        paths.index('/bin/codex') + 1, ['exec', '-'],
        (size, digest) if present else None, WORKSPACE_AGENT_GIT,
    )
    return struct.pack('>I', len(request)) + request


class GuestBundleHarnessSourceTests(unittest.TestCase):
    def test_harness_extracts_production_parser_snapshot_and_refusal(self):
        source = harness_source(Path('/workspace/staged'), Path('/workspace/scratch'))
        self.assertIn('static int parse_task(', source)
        self.assertIn('static int protect_staged_conflict_bundle(', source)
        self.assertIn('uint8_t refusal[BUNDLE_REFUSAL_BYTES];', source)
        self.assertIn('O_TMPFILE | O_EXCL | O_RDWR | O_CLOEXEC', source)


    def test_scratch_device_is_inaccessible_before_runtime_ready(self):
        image = IMAGE.read_text()
        uid, gid, mode = scratch_permissions()
        self.assertGreater(uid, 0)
        self.assertGreater(gid, 0)
        self.assertEqual(mode, 0)
        mount = image.index('${busybox}/bin/mount -t ext4 /dev/vdb /scratch')
        owner = image.index('${busybox}/bin/chown ${toString scratchDeviceUid}:${toString scratchDeviceGid} /dev/vdb', mount)
        permissions = image.index('${busybox}/bin/chmod ${scratchDeviceMode} /dev/vdb', owner)
        ready = image.index('${busybox}/bin/touch /run/gitvane/runtime-ready', permissions)
        self.assertLess(mount, owner)
        self.assertLess(owner, permissions)
        self.assertLess(permissions, ready)


@unittest.skipUnless(sys.platform == 'linux', 'guest protection harness requires Linux')
class GuestBundleProtectionTests(unittest.TestCase):
    def test_incremental_sha256_matches_hashlib(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        source = '\n'.join([
            '#include <stdio.h>',
            '#include <stdlib.h>',
            SHA.read_text(),
            f'#define TEST_INPUT_BYTES {COPY_BYTES * 2}',
            'int main(int argc, char **argv) {',
            '    if (argc != 2) { return 2; }',
            '    size_t chunk = (size_t)strtoull(argv[1], NULL, 10);',
            '    if (chunk == 0 || chunk > TEST_INPUT_BYTES) { return 2; }',
            '    uint8_t input[TEST_INPUT_BYTES];',
            '    size_t length = fread(input, 1, sizeof(input), stdin);',
            '    if (ferror(stdin) || !feof(stdin)) { return 2; }',
            '    struct mount_sha256_state hash;',
            '    mount_sha256_init(&hash);',
            '    mount_sha256_update(&hash, NULL, 0);',
            '    for (size_t offset = 0; offset < length;) {',
            '        size_t count = length - offset < chunk ? length - offset : chunk;',
            '        mount_sha256_update(&hash, input + offset, count);',
            '        offset += count;',
            '    }',
            '    uint8_t digest[MOUNT_SHA256_BYTES];',
            '    mount_sha256_finish(&hash, digest);',
            '    for (size_t index = 0; index < sizeof(digest); index++) {',
            '        printf("%02x", digest[index]);',
            '    }',
            '    putchar(32);',
            '    mount_sha256(input, length, digest);',
            '    for (size_t index = 0; index < sizeof(digest); index++) {',
            '        printf("%02x", digest[index]);',
            '    }',
            '    putchar(10);',
            '    return 0;',
            '}',
        ])
        with tempfile.TemporaryDirectory() as directory:
            program = Path(directory) / 'guest-sha256'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c',
                 '-', '-o', str(program)],
                input=source, text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            checked = 0
            for size in (0, 1, HASH_BLOCK_BYTES - HASH_LENGTH_BYTES - 1,
                         HASH_BLOCK_BYTES - HASH_LENGTH_BYTES, HASH_BLOCK_BYTES - 1,
                         HASH_BLOCK_BYTES, HASH_BLOCK_BYTES + 1, HASH_BLOCK_BYTES * 2 - 1,
                         HASH_BLOCK_BYTES * 2, COPY_BYTES - 1, COPY_BYTES, COPY_BYTES + 1):
                content = (CONTENT * (size // len(CONTENT) + 1))[:size]
                expected = hashlib.sha256(content).hexdigest()
                for chunk in (1, HASH_LENGTH_BYTES - 1, HASH_BLOCK_BYTES - 1,
                              HASH_BLOCK_BYTES, HASH_BLOCK_BYTES + 1, COPY_BYTES):
                    with self.subTest(size=size, chunk=chunk):
                        result = subprocess.run(
                            [str(program), str(chunk)], input=content,
                            capture_output=True, check=False,
                        )
                        checked += 1
                        self.assertEqual(result.returncode, 0, result.stderr)
                        digests = result.stdout.decode().split()
                        self.assertGreaterEqual(len(digests), 2)
                        self.assertEqual(digests, [expected, expected])

            self.assertGreaterEqual(checked, 72)

    def assert_delivery(self, program, request, expected_frame, failure='none', grow=0):
        result = run_harness(program, request, failure=failure, grow=grow)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertGreaterEqual(len(result.stdout), 8)
        length = struct.unpack('>I', result.stdout[:4])[0]
        self.assertEqual(length, len(result.stdout) - 4)
        self.assertEqual(result.stdout[4:8], expected_frame)
        metrics = json.loads(result.stderr)
        self.assertLessEqual(metrics['snapshot_max_bytes_between_advice'], COPY_BYTES)
        self.assertLessEqual(metrics['input_max_bytes_between_advice'], COPY_BYTES)
        return result.stdout[4:], metrics

    def test_bundles_above_32_mib_verify_digest_and_issue_advice_after_each_copy(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            scratch = Path(directory)
            path = scratch / '.gitvane-conflict-bundle.json'
            program = scratch / 'guest-bundle-protection'
            compile_harness(path, scratch, program)
            checked = 0
            for payload_bytes in (LARGE_PAYLOAD_BYTES, LARGER_PAYLOAD_BYTES):
                with self.subTest(payload_bytes=payload_bytes):
                    size, digest = write_bundle(path, payload_bytes)
                    self.assertGreater(size, OLD_BUNDLE_CAP_BYTES)
                    _, metrics = self.assert_delivery(program, request_for(size, digest), b'ACK1')
                    checked += 1
                    self.assertEqual(metrics['bytes'], size)
                    self.assertEqual(metrics['copied'], size)
                    self.assertEqual(metrics['digest'], digest.hex())
                    self.assertEqual(metrics['mounts'], 2)
                    self.assertGreater(metrics['snapshot_advice_calls'], OLD_BUNDLE_CAP_BYTES // COPY_BYTES)
                    self.assertEqual(metrics['snapshot_advice_calls'], metrics['syncs'])
                    self.assertEqual(metrics['input_advice_calls'], metrics['syncs'])
                    self.assertEqual(metrics['snapshot_max_bytes_between_advice'], COPY_BYTES)
                    self.assertEqual(metrics['input_max_bytes_between_advice'], COPY_BYTES)
            self.assertGreaterEqual(checked, 2)

    def test_corrupted_large_staged_bundle_returns_actual_digest_in_guest_refusal(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            scratch = Path(directory)
            path = scratch / '.gitvane-conflict-bundle.json'
            program = scratch / 'guest-bundle-protection'
            compile_harness(path, scratch, program)
            size, digest = write_bundle(path, LARGE_PAYLOAD_BYTES)
            self.assertGreater(size, OLD_BUNDLE_CAP_BYTES)
            path.chmod(0o644)
            with path.open('r+b') as file:
                file.seek(size // 2)
                file.write(b'B')
            path.chmod(0o444)
            actual = file_digest(path)
            self.assertNotEqual(actual, digest)
            frame, metrics = self.assert_delivery(program, request_for(size, digest), b'BND1')
            self.assertEqual(frame, b'BND1' + struct.pack('>Q', size) + actual)
            self.assertEqual(metrics['digest'], actual.hex())
            self.assertEqual(metrics['mounts'], 0)
            self.assertEqual(metrics['status'], -3)

    def test_descriptor_controls_missing_file_growth_and_sha_boundaries(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            scratch = Path(directory)
            path = scratch / '.gitvane-conflict-bundle.json'
            program = scratch / 'guest-bundle-protection'
            compile_harness(path, scratch, program)
            digest = hashlib.sha256(CONTENT).digest()
            request = request_for(len(CONTENT), digest)
            frame, metrics = self.assert_delivery(program, request, b'BND1')
            self.assertEqual(frame, b'BND1' + struct.pack('>Q', 0) + hashlib.sha256(b'').digest())
            self.assertEqual(metrics['mounts'], 0)
            path.write_bytes(CONTENT)
            path.chmod(0o444)
            _, metrics = self.assert_delivery(program, request_for(len(CONTENT), digest, False), b'MNT1')
            self.assertEqual(metrics['mounts'], 0)
            grown_size = COPY_BYTES * 2 + 1
            frame, metrics = self.assert_delivery(program, request, b'BND1', grow=grown_size)
            self.assertEqual(frame, b'BND1' + struct.pack('>Q', grown_size) + file_digest(path))
            self.assertLessEqual(metrics['copied'], len(CONTENT))
            checked = 0
            for size in (0, 1, HASH_BLOCK_BYTES - HASH_LENGTH_BYTES - 1,
                         HASH_BLOCK_BYTES - HASH_LENGTH_BYTES, HASH_BLOCK_BYTES - 1,
                         HASH_BLOCK_BYTES, HASH_BLOCK_BYTES + 1, COPY_BYTES - 1,
                         COPY_BYTES, COPY_BYTES + 1):
                with self.subTest(size=size):
                    content = (CONTENT * (size // len(CONTENT) + 1))[:size]
                    path.chmod(0o644)
                    path.write_bytes(content)
                    path.chmod(0o444)
                    digest = hashlib.sha256(content).digest()
                    _, metrics = self.assert_delivery(program, request_for(size, digest), b'ACK1')
                    checked += 1
                    self.assertEqual(metrics['copied'], size)
                    self.assertEqual(metrics['digest'], digest.hex())
            self.assertGreaterEqual(checked, 10)

    def test_short_reads_reclaim_unaligned_source_pages(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            scratch = Path(directory)
            path = scratch / '.gitvane-conflict-bundle.json'
            program = scratch / 'guest-bundle-protection'
            compile_harness(path, scratch, program)
            size, digest = write_bundle(path, COPY_BYTES * 3)
            _, metrics = self.assert_delivery(
                program, request_for(size, digest), b'ACK1', failure='short-read',
            )
            self.assertGreaterEqual(metrics['input_advice_calls'], 24)
            self.assertEqual(metrics['input_advice_calls'], metrics['snapshot_advice_calls'])
            self.assertEqual(metrics['input_max_bytes_between_advice'], COPY_BYTES // 8 + 1)
            self.assertEqual(metrics['digest'], digest.hex())

    @unittest.skipUnless(os.geteuid() == 0, 'device alias capability regression requires root')
    def test_capability_drop_blocks_scratch_device_alias_mutation(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        source = SERVICE.read_text()
        uid, gid, mode = scratch_permissions()
        harness = '\n'.join([
            '#define _GNU_SOURCE',
            '#include <errno.h>',
            '#include <fcntl.h>',
            '#include <linux/capability.h>',
            '#include <linux/securebits.h>',
            '#include <stdio.h>',
            '#include <sys/prctl.h>',
            '#include <sys/stat.h>',
            '#include <sys/syscall.h>',
            '#include <unistd.h>',
            section(source, 'static int drop_agent_capabilities(void)',
                    'static int remove_overlay_entry('),
            'int main(int argc, char **argv) {',
            '    if (argc < 3) { return 2; }',
            '    int control = open(argv[1], O_RDWR);',
            '    if (control < 0 || close(control) != 0) { return 2; }',
            '    if (drop_agent_capabilities() != 0) { return 2; }',
            '    unsigned checked = 0;',
            '    for (int index = 1; index < argc; index++) {',
            '        errno = 0;',
            '        if (open(argv[index], O_RDWR) >= 0 || errno != EACCES) { return 3; }',
            '        errno = 0;',
            '        if (chmod(argv[index], 0600) == 0 || errno != EPERM) { return 4; }',
            '        errno = 0;',
            '        if (chown(argv[index], 0, 0) == 0 || errno != EPERM) { return 5; }',
            '        struct stat metadata;',
            '        if (stat(argv[index], &metadata) != 0',
            f'            || metadata.st_uid != {uid} || metadata.st_gid != {gid}',
            f'            || (metadata.st_mode & 07777) != {mode}) {{ return 6; }}',
            '        checked++;',
            '    }',
            '    printf("%u\\n", checked);',
            '    return checked >= 2 ? 0 : 7;',
            '}',
        ])
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            scratch = Path(directory)
            device = scratch / 'device'
            alias = scratch / 'device-alias'
            device.write_bytes(CONTENT)
            alias.hardlink_to(device)
            os.chown(device, uid, gid)
            device.chmod(mode)
            program = scratch / 'scratch-device-protection'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c',
                 '-', '-o', str(program)],
                input=harness, text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run(
                [str(program), str(device), str(alias)],
                text=True, capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            checked = int(result.stdout)
            self.assertGreaterEqual(checked, 2)
            self.assertEqual(checked, 2)

    def test_storage_and_reclamation_failures_refuse_before_mounting(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as directory:
            scratch = Path(directory)
            path = scratch / '.gitvane-conflict-bundle.json'
            program = scratch / 'guest-bundle-protection'
            compile_harness(path, scratch, program)
            size, digest = write_bundle(path, COPY_BYTES * 2)
            checked = 0
            for failure in ('write', 'sync', 'snapshot-advice', 'source-advice'):
                with self.subTest(failure=failure):
                    _, metrics = self.assert_delivery(
                        program, request_for(size, digest), b'MNT1', failure=failure,
                    )
                    checked += 1
                    self.assertEqual(metrics['mounts'], 0)
                    self.assertEqual(metrics['status'], -1)
            self.assertGreaterEqual(checked, 4)


if __name__ == '__main__':
    unittest.main()
