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

INPUTS = (
    'nix/agent-guest-image.nix',
    'nix/guest-profile-control.h',
)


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


PROFILE_CONTROL = ROOT / 'nix/guest-profile-control.h'
BUNDLE_ENV = 'GITVANE_CONFLICT_BUNDLE_PATH'
BUNDLE_PATH_PREFIX = '/worktree/.gitvane-conflict-bundle-'
BUNDLE_PATH_SUFFIX = '.json'
NONCE_HEX_BYTES = 64
TEST_BUNDLE_CAP_BYTES = 32 * 1024 * 1024


def snapshot_harness_source(path):
    source = SERVICE.read_text()
    return '\n'.join([
        '#define _GNU_SOURCE',
        '#include <errno.h>',
        '#include <fcntl.h>',
        '#include <dirent.h>',
        '#include <stdint.h>',
        '#include <stdio.h>',
        '#include <stdlib.h>',
        '#include <string.h>',
        '#include <sys/mman.h>',
        '#include <sys/mount.h>',
        '#include <sys/stat.h>',
        '#include <unistd.h>',
        SHA.read_text(),
        section(source, '#define BUNDLE_COPY_BYTES', '#define MAX_PROCESS_CAP'),
        '#undef MAX_STAGED_CONFLICT_BUNDLE_BYTES',
        f'#define MAX_STAGED_CONFLICT_BUNDLE_BYTES {TEST_BUNDLE_CAP_BYTES}ULL',
        section(source, '#define STAGED_CONFLICT_BUNDLE_MODE', '#define SETUP_STAGE_NAME'),
        f'#define SETUP_OUTPUT_DIRECTORY {json.dumps(str(path.parent))}',
        *defined_lines(source, ('SETUP_AGENT_NAME_PREFIX', 'SETUP_AGENT_PREFIX',
                                'SETUP_STAGE_PATH_BYTES')),
        f'#define STAGED_CONFLICT_BUNDLE {json.dumps(str(path))}',
        'struct task {',
        '    uint8_t bundle_present;',
        '    uint64_t bundle_expected_bytes;',
        '    uint8_t bundle_expected_sha256[MOUNT_SHA256_BYTES];',
        '};',
        'static int mount_calls;',
        'static uint64_t expected_snapshot_bytes;',
        'static uint64_t snapshot_bytes;',
        'static int grow_after_inspection;',
        'static int mutate_after_verification;',
        'static int fail_snapshot_chmod;',
        'static int checked_fchmod(int file, mode_t mode) {',
        '    if (fail_snapshot_chmod) { errno = EIO; return -1; }',
        '    return fchmod(file, mode);',
        '}',
        'static size_t largest_read;',
        'static size_t largest_write;',
        'static ssize_t tracked_read(int file, void *buffer, size_t length) {',
        '    if (length > largest_read) { largest_read = length; }',
        '    return read(file, buffer, length);',
        '}',
        'static ssize_t tracked_write(int file, const void *buffer, size_t length) {',
        '    if (length > largest_write) { largest_write = length; }',
        '    ssize_t written = write(file, buffer, length);',
        '    if (written > 0) { snapshot_bytes += (uint64_t)written; }',
        '    return written;',
        '}',
        'static int growing_fstat(int file, struct stat *metadata) {',
        '    int result = fstat(file, metadata);',
        '    if (result != 0 || !grow_after_inspection) { return result; }',
        '    grow_after_inspection = 0;',
        '    if (chmod(STAGED_CONFLICT_BUNDLE, 0600) != 0) { return -1; }',
        '    int writer = open(STAGED_CONFLICT_BUNDLE, O_WRONLY);',
        '    if (writer < 0) { return -1; }',
        '    int grown = ftruncate(writer, MAX_STAGED_CONFLICT_BUNDLE_BYTES + 1);',
        '    int closed = close(writer);',
        '    int restored = chmod(STAGED_CONFLICT_BUNDLE, STAGED_CONFLICT_BUNDLE_MODE);',
        '    return grown == 0 && closed == 0 && restored == 0 ? 0 : -1;',
        '}',
        'static int fake_mount(const char *source, const char *target,',
        '    const char *filesystem, unsigned long flags, const void *data) {',
        '    (void)filesystem; (void)data;',
        '    mount_calls++;',
        '    if (strcmp(target, STAGED_CONFLICT_BUNDLE) != 0) { return -1; }',
        '    if (mount_calls == 1) {',
        '        if (source == NULL || flags != MS_BIND) { return -1; }',
        '        if (strncmp(source, SETUP_AGENT_PREFIX, strlen(SETUP_AGENT_PREFIX)) != 0) {',
        '            return -1;',
        '        }',
        '        int snapshot = open(source, O_RDONLY);',
        '        if (snapshot < 0) { return -1; }',
        '        struct stat metadata = {0}, directory_metadata;',
        '        int valid = fstat(snapshot, &metadata) == 0',
        '            && S_ISREG(metadata.st_mode)',
        '            && stat(SETUP_OUTPUT_DIRECTORY, &directory_metadata) == 0',
        '            && metadata.st_dev == directory_metadata.st_dev',
        '            && metadata.st_nlink == 1',
        '            && (metadata.st_mode & 0777) == STAGED_CONFLICT_BUNDLE_MODE',
        '            && metadata.st_size == (off_t)expected_snapshot_bytes;',
        '        DIR *descriptors = opendir("/proc/self/fd");',
        '        if (descriptors == NULL) { close(snapshot); return -1; }',
        '        struct dirent *entry;',
        '        while ((entry = readdir(descriptors)) != NULL) {',
        '            char *end;',
        '            long candidate = strtol(entry->d_name, &end, 10);',
        '            if (end == entry->d_name || *end != 0) { continue; }',
        '            struct stat candidate_metadata;',
        '            if (fstat((int)candidate, &candidate_metadata) != 0) { valid = 0; break; }',
        '            if (candidate_metadata.st_dev == metadata.st_dev',
        '                && candidate_metadata.st_ino == metadata.st_ino',
        '                && (fcntl((int)candidate, F_GETFL) & O_ACCMODE) != O_RDONLY) {',
        '                valid = 0;',
        '            }',
        '        }',
        '        if (closedir(descriptors) != 0) { valid = 0; }',
        '        if (mutate_after_verification) {',
        '            uint8_t before[MOUNT_SHA256_BYTES], after[MOUNT_SHA256_BYTES];',
        '            uint8_t buffer[BUNDLE_COPY_BYTES];',
        '            struct mount_sha256_state hash;',
        '            mount_sha256_init(&hash);',
        '            ssize_t count;',
        '            while ((count = read(snapshot, buffer, sizeof(buffer))) > 0) {',
        '                mount_sha256_update(&hash, buffer, (size_t)count);',
        '            }',
        '            if (count < 0) { valid = 0; }',
        '            mount_sha256_finish(&hash, before);',
        '            if (chmod(STAGED_CONFLICT_BUNDLE, 0600) != 0) { valid = 0; }',
        '            int writer = open(STAGED_CONFLICT_BUNDLE, O_WRONLY | O_TRUNC);',
        '            if (writer < 0) { valid = 0; }',
        '            else {',
        '                if (write(writer, "changed", 7) != 7) { valid = 0; }',
        '                if (close(writer) != 0) { valid = 0; }',
        '            }',
        '            if (lseek(snapshot, 0, SEEK_SET) != 0) { valid = 0; }',
        '            mount_sha256_init(&hash);',
        '            while ((count = read(snapshot, buffer, sizeof(buffer))) > 0) {',
        '                mount_sha256_update(&hash, buffer, (size_t)count);',
        '            }',
        '            if (count < 0) { valid = 0; }',
        '            mount_sha256_finish(&hash, after);',
        '            if (memcmp(before, after, sizeof(before)) != 0) { valid = 0; }',
        '        }',
        '        if (close(snapshot) != 0) { valid = 0; }',
        '        return valid ? 0 : -1;',
        '    }',
        '    return mount_calls == 2 && source == NULL',
        '        && flags == (MS_BIND | MS_REMOUNT | MS_RDONLY) ? 0 : -1;',
        '}',
        '#define mount fake_mount',
        '#define write tracked_write',
        '#define read tracked_read',
        '#define fstat growing_fstat',
        '#define fchmod checked_fchmod',
        section(source, 'static int staged_conflict_bundle_file(const char *path)',
                'static int capability_refused('),
        'int main(int argc, char **argv) {',
        '    if (argc != 7 || strlen(argv[2]) != MOUNT_SHA256_BYTES * 2) { return 2; }',
        '    struct task task = {0};',
        '    task.bundle_present = (uint8_t)atoi(argv[3]);',
        '    task.bundle_expected_bytes = strtoull(argv[1], NULL, 10);',
        '    expected_snapshot_bytes = task.bundle_expected_bytes;',
        '    grow_after_inspection = atoi(argv[4]);',
        '    mutate_after_verification = atoi(argv[5]);',
        '    fail_snapshot_chmod = atoi(argv[6]);',
        '    for (size_t index = 0; index < MOUNT_SHA256_BYTES; index++) {',
        '        unsigned byte;',
        '        if (sscanf(argv[2] + index * 2, "%2x", &byte) != 1) { return 2; }',
        '        task.bundle_expected_sha256[index] = (uint8_t)byte;',
        '    }',
        '    char agent_directory[SETUP_STAGE_PATH_BYTES];',
        '    char snapshot_path[SETUP_STAGE_PATH_BYTES];',
        '    if (snprintf(agent_directory, sizeof(agent_directory), SETUP_AGENT_PREFIX "%ld",',
        '            (long)getpid()) <= 0',
        '        || snprintf(snapshot_path, sizeof(snapshot_path), "%s/" BUNDLE_SNAPSHOT_NAME,',
        '            agent_directory) <= 0',
        '        || mkdir(agent_directory, 0700) != 0) { return 2; }',
        '    uint64_t actual_bytes = 0;',
        '    uint8_t actual_sha256[MOUNT_SHA256_BYTES];',
        '    int result = protect_staged_conflict_bundle(&task,',
        '        staged_conflict_bundle_file(STAGED_CONFLICT_BUNDLE), STAGED_CONFLICT_BUNDLE,',
        '        &actual_bytes, actual_sha256, STDERR_FILENO);',
        '    int snapshot_left = access(snapshot_path, F_OK) == 0;',
        '    if ((snapshot_left && unlink(snapshot_path) != 0)',
        '        || rmdir(agent_directory) != 0) { return 2; }',
        '    printf("%d %llu %d %llu ", result,',
        '        (unsigned long long)actual_bytes, mount_calls,',
        '        (unsigned long long)MAX_STAGED_CONFLICT_BUNDLE_BYTES);',
        '    for (size_t index = 0; index < MOUNT_SHA256_BYTES; index++) {',
        '        printf("%02x", actual_sha256[index]);',
        '    }',
        '    printf(" %llu %zu %zu\\n", (unsigned long long)snapshot_bytes,',
        '        largest_read, largest_write);',
        '    return snapshot_left ? 3 : 0;',
        '}',
    ])


def defined_lines(source, names):
    return [line for line in source.splitlines()
            if line.startswith(tuple(f'#define {name} ' for name in names))]


def bundle_path_harness_source():
    source = SERVICE.read_text()
    return '\n'.join([
        '#include <stdio.h>',
        '#include <string.h>',
        *defined_lines(PROFILE_CONTROL.read_text(), ('PROFILE_NONCE_BYTES',)),
        *defined_lines(source, ('TASK_ROOT', 'CONFLICT_BUNDLE_ENV', 'CONFLICT_BUNDLE_PREFIX',
                                'CONFLICT_BUNDLE_SUFFIX', 'CONFLICT_BUNDLE_NONCE_HEX_BYTES')),
        'struct task { const char *environment[4]; };',
        section(source, 'static int conflict_bundle_path(',
                'static int staged_conflict_bundle_file('),
        'int main(int argc, char **argv) {',
        '    if (argc < 1 || argc > 4) { return 2; }',
        '    struct task task = {{NULL, NULL, NULL, NULL}};',
        '    for (int index = 1; index < argc; index++) {',
        '        task.environment[index - 1] = argv[index];',
        '    }',
        '    const char *path = NULL;',
        '    int result = conflict_bundle_path(&task, &path);',
        '    printf("%d %s\\n", result, path == NULL ? "-" : path);',
        '    return 0;',
        '}',
    ])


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
        self.assertIn('O_CREAT | O_EXCL | O_NOFOLLOW | O_RDWR | O_CLOEXEC', source)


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
        self.assertEqual(metrics['snapshot_left'], 0)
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
            *defined_lines(source, ('CAPABILITY_STEP_SECUREBITS',
                                    'CAPABILITY_STEP_NO_NEW_PRIVS',
                                    'CAPABILITY_STEP_CAPSET', 'CAPABILITY_STEP_AMBIENT')),
            section(source, 'static int capability_refused(',
                    'static int remove_overlay_entry('),
            'int main(int argc, char **argv) {',
            '    if (argc < 3) { return 2; }',
            '    int control = open(argv[1], O_RDWR);',
            '    if (control < 0 || close(control) != 0) { return 2; }',
            '    if (drop_agent_capabilities(STDERR_FILENO) != 0) { return 2; }',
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


    def test_descriptor_controls_guest_snapshot_and_size(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / '.gitvane-conflict-bundle.json'
            program = Path(directory) / 'guest-bundle-protection'
            built = subprocess.run(
                [compiler, '-std=c11', '-Werror', '-x', 'c', '-', '-o', str(program)],
                input=snapshot_harness_source(path), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)

            def run(expected=CONTENT, present=True, grow=False, fail_chmod=False):
                result = subprocess.run(
                    [str(program), str(len(expected)), hashlib.sha256(expected).hexdigest(),
                     str(int(present)), str(int(grow)), '0', str(int(fail_chmod))],
                    capture_output=True, text=True, check=False,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                status, size, mounts, cap, digest, copied, largest_read, largest_write = (
                    result.stdout.strip().split())
                self.assertLessEqual(int(largest_read), COPY_BYTES)
                self.assertLessEqual(int(largest_write), COPY_BYTES)
                self.assertLessEqual(int(copied), TEST_BUNDLE_CAP_BYTES)
                self.assertEqual(int(cap), TEST_BUNDLE_CAP_BYTES)
                return int(status), int(size), int(mounts), int(cap), digest

            empty_digest = hashlib.sha256(b'').hexdigest()
            self.assertEqual(run(), (-3, 0, 0, TEST_BUNDLE_CAP_BYTES, empty_digest))
            path.write_bytes(CONTENT)
            path.chmod(0o444)
            self.assertEqual(run(present=False)[:3], (-1, 0, 0))
            self.assertEqual(run(fail_chmod=True)[:3], (-1, len(CONTENT), 0))
            self.assertEqual(run(), (1, len(CONTENT), 2, TEST_BUNDLE_CAP_BYTES,
                                     hashlib.sha256(CONTENT).hexdigest()))
            path.chmod(0o644)
            path.write_bytes(b'changed bundle')
            path.chmod(0o444)
            self.assertEqual(run()[:3], (-3, len(b'changed bundle'), 0))
            self.assertEqual(run()[4], hashlib.sha256(b'changed bundle').hexdigest())
            checked = 0
            for size in (0, 1, HASH_BLOCK_BYTES - HASH_LENGTH_BYTES - 1,
                         HASH_BLOCK_BYTES - HASH_LENGTH_BYTES, HASH_BLOCK_BYTES - 1,
                         HASH_BLOCK_BYTES, HASH_BLOCK_BYTES + 1, COPY_BYTES - 1,
                         COPY_BYTES, COPY_BYTES + 1, TEST_BUNDLE_CAP_BYTES):
                with self.subTest(size=size):
                    content = (CONTENT * (size // len(CONTENT) + 1))[:size]
                    path.chmod(0o644)
                    path.write_bytes(content)
                    path.chmod(0o444)
                    self.assertEqual(run(expected=content),
                                     (1, size, 2, TEST_BUNDLE_CAP_BYTES,
                                      hashlib.sha256(content).hexdigest()))
                    checked += 1
            self.assertGreaterEqual(checked, 11)
            path.chmod(0o644)
            with path.open('wb') as file:
                file.truncate(TEST_BUNDLE_CAP_BYTES + 1)
            path.chmod(0o444)
            self.assertEqual(run(), (-3, TEST_BUNDLE_CAP_BYTES + 1, 0, TEST_BUNDLE_CAP_BYTES,
                                     hashlib.sha256(bytes(TEST_BUNDLE_CAP_BYTES + 1)).hexdigest()))
            path.chmod(0o644)
            path.write_bytes(CONTENT)
            path.chmod(0o444)
            grown = CONTENT + bytes(TEST_BUNDLE_CAP_BYTES + 1 - len(CONTENT))
            self.assertEqual(run(grow=True),
                             (-3, len(grown), 0, TEST_BUNDLE_CAP_BYTES,
                              hashlib.sha256(grown).hexdigest()))


    def test_bundle_snapshot_ack_budget_is_size_based_and_runtime_bounded(self):
        source = SERVICE.read_text()
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        harness = '\n'.join([
            '#include <stdint.h>',
            '#include <stdio.h>',
            '#include <stdlib.h>',
            *defined_lines(source, ('ACK_TIMEOUT_MS', 'BUNDLE_SNAPSHOT_BYTES_PER_SECOND',
                                    'MILLISECONDS_PER_SECOND')),
            'struct task { uint32_t runtime_ms; uint8_t bundle_present;',
            '    uint64_t bundle_expected_bytes; };',
            section(source, 'static uint64_t ack_timeout_ms(', 'static int execute('),
            'int main(int argc, char **argv) {',
            '    if (argc != 4) { return 2; }',
            '    struct task task = { (uint32_t)strtoul(argv[1], NULL, 10),',
            '        (uint8_t)atoi(argv[2]), strtoull(argv[3], NULL, 10) };',
            '    printf("%llu\\n", (unsigned long long)ack_timeout_ms(&task));',
            '    return 0;',
            '}',
        ])
        with tempfile.TemporaryDirectory() as directory:
            program = Path(directory) / 'guest-bundle-ack'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c',
                 '-', '-o', str(program)],
                input=harness, text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            cases = (
                (60000, 0, 32 * 1024 * 1024, 10000),
                (5000, 0, 0, 5000),
                (60000, 1, 0, 10000),
                (60000, 1, 1, 11000),
                (60000, 1, 1024 * 1024, 11000),
                (60000, 1, 1024 * 1024 + 1, 12000),
                (60000, 1, 65 * 1024 * 1024 * 1024, 60000),
                (60000, 1, (1 << 64) - 1, 60000),
            )
            executed = 0
            for runtime, present, size, expected in cases:
                result = subprocess.run(
                    [str(program), str(runtime), str(present), str(size)],
                    capture_output=True, text=True, check=False,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(int(result.stdout.strip()), expected)
                executed += 1
            self.assertGreaterEqual(executed, 8)

    def assert_snapshot_case(self, content, mutate):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / '.gitvane-conflict-bundle.json'
            program = Path(directory) / 'guest-bundle-protection'
            path.write_bytes(content)
            path.chmod(0o444)
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c',
                 '-', '-o', str(program)],
                input=snapshot_harness_source(path), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            digest = hashlib.sha256(content).hexdigest()
            result = subprocess.run(
                [str(program), str(len(content)), digest, '1', '0', str(int(mutate)), '0'],
                capture_output=True, text=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            status, size, mounts, cap, actual, copied, largest_read, largest_write = (
                result.stdout.strip().split())
            self.assertEqual((int(status), int(size), int(mounts), actual),
                             (1, len(content), 2, digest))
            self.assertEqual(int(cap), TEST_BUNDLE_CAP_BYTES)
            self.assertEqual(int(copied), len(content))
            self.assertEqual(int(largest_read), COPY_BYTES)
            self.assertLessEqual(int(largest_write), COPY_BYTES)
            if mutate:
                self.assertEqual(path.read_bytes(), b'changed')

    def test_snapshot_uses_disk_with_bounded_io(self):
        self.assertGreater(TEST_BUNDLE_CAP_BYTES, COPY_BYTES * 2)
        self.assert_snapshot_case(bytes(TEST_BUNDLE_CAP_BYTES), False)

    def test_snapshot_survives_source_mutation_without_writable_descriptors(self):
        self.assert_snapshot_case(CONTENT, True)


class GuestBundlePathTests(unittest.TestCase):
    def test_bundle_path_requires_one_nonce_path_under_the_task_root(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            program = Path(directory) / 'guest-bundle-path'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c',
                 '-', '-o', str(program)],
                input=bundle_path_harness_source(), text=True, capture_output=True,
                check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            valid = BUNDLE_PATH_PREFIX + 'a' * NONCE_HEX_BYTES + BUNDLE_PATH_SUFFIX
            cases = (
                ((), '0 -'),
                (('PATH=/bin',), '0 -'),
                ((f'{BUNDLE_ENV}={valid}',), f'0 {valid}'),
                ((f'{BUNDLE_ENV}={valid}', f'{BUNDLE_ENV}={valid}'), '-1'),
                ((f'{BUNDLE_ENV}=/worktree/.gitvane-conflict-bundle.json',), '-1'),
                ((f'{BUNDLE_ENV}={BUNDLE_PATH_PREFIX}{"g" * NONCE_HEX_BYTES}{BUNDLE_PATH_SUFFIX}',), '-1'),
                ((f'{BUNDLE_ENV}={BUNDLE_PATH_PREFIX}{"a" * (NONCE_HEX_BYTES - 1)}{BUNDLE_PATH_SUFFIX}',),
                 '-1'),
                ((f'{BUNDLE_ENV}=/tmp/.gitvane-conflict-bundle-{"a" * NONCE_HEX_BYTES}.json',),
                 '-1'),
                ((f'{BUNDLE_ENV}={BUNDLE_PATH_PREFIX}{"a" * NONCE_HEX_BYTES}.txt',), '-1'),
            )
            executed = []
            for environment, expected in cases:
                with self.subTest(environment=environment):
                    result = subprocess.run([str(program), *environment],
                                            capture_output=True, text=True, check=False)
                    executed.append(result)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertTrue(result.stdout.strip().startswith(expected))
            self.assertEqual(len(executed), len(cases))
            self.assertGreaterEqual(len(executed), 9)


if __name__ == '__main__':
    unittest.main()
