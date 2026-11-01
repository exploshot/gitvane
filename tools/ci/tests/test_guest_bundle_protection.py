import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
SHA = ROOT / 'nix/guest-sha256.h'
CONTENT = b'verified bundle'
BUNDLE_CAP_BYTES = 32 * 1024 * 1024
HASH_BLOCK_BYTES = 64
HASH_LENGTH_BYTES = 8
COPY_BYTES = 65536


def section(source, start, end):
    return source[source.index(start):source.index(end, source.index(start))]


def harness_source(path):
    source = SERVICE.read_text()
    return '\n'.join([
        '#define _GNU_SOURCE',
        '#include <errno.h>',
        '#include <fcntl.h>',
        '#include <linux/memfd.h>',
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
        section(source, '#define STAGED_CONFLICT_BUNDLE_MODE', '#define SETUP_STAGE_NAME'),
        '#define SETUP_STAGE_PATH_BYTES 256',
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
        'static ssize_t tracked_write(int file, const void *buffer, size_t length) {',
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
        '        int snapshot = open(source, O_RDONLY);',
        '        if (snapshot < 0) { return -1; }',
        '        struct stat metadata;',
        '        int valid = fstat(snapshot, &metadata) == 0',
        '            && metadata.st_size == (off_t)expected_snapshot_bytes',
        '            && fcntl(snapshot, F_GET_SEALS)',
        '                == (F_SEAL_WRITE | F_SEAL_GROW | F_SEAL_SHRINK | F_SEAL_SEAL);',
        '        close(snapshot);',
        '        return valid ? 0 : -1;',
        '    }',
        '    return mount_calls == 2 && source == NULL',
        '        && flags == (MS_BIND | MS_REMOUNT | MS_RDONLY) ? 0 : -1;',
        '}',
        '#define mount fake_mount',
        '#define write tracked_write',
        '#define fstat growing_fstat',
        section(source, 'static int staged_conflict_bundle_file(void)',
                'static int drop_agent_capabilities(void)'),
        'int main(int argc, char **argv) {',
        '    if (argc != 5 || strlen(argv[2]) != MOUNT_SHA256_BYTES * 2) { return 2; }',
        '    struct task task = {0};',
        '    task.bundle_present = (uint8_t)atoi(argv[3]);',
        '    task.bundle_expected_bytes = strtoull(argv[1], NULL, 10);',
        '    expected_snapshot_bytes = task.bundle_expected_bytes;',
        '    grow_after_inspection = atoi(argv[4]);',
        '    for (size_t index = 0; index < MOUNT_SHA256_BYTES; index++) {',
        '        unsigned byte;',
        '        if (sscanf(argv[2] + index * 2, "%2x", &byte) != 1) { return 2; }',
        '        task.bundle_expected_sha256[index] = (uint8_t)byte;',
        '    }',
        '    uint64_t actual_bytes = 0;',
        '    uint8_t actual_sha256[MOUNT_SHA256_BYTES];',
        '    int result = protect_staged_conflict_bundle(&task,',
        '        staged_conflict_bundle_file(), &actual_bytes, actual_sha256);',
        '    printf("%d %llu %d %llu ", result,',
        '        (unsigned long long)actual_bytes, mount_calls,',
        '        (unsigned long long)MAX_STAGED_CONFLICT_BUNDLE_BYTES);',
        '    for (size_t index = 0; index < MOUNT_SHA256_BYTES; index++) {',
        '        printf("%02x", actual_sha256[index]);',
        '    }',
        '    printf(" %llu\\n", (unsigned long long)snapshot_bytes);',
        '    return 0;',
        '}',
    ])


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
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertEqual(result.stdout.decode().split(), [expected, expected])

    def test_descriptor_controls_guest_snapshot_and_size(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / '.gitvane-conflict-bundle.json'
            program = Path(directory) / 'guest-bundle-protection'
            built = subprocess.run(
                [compiler, '-std=c11', '-Werror', '-x', 'c', '-', '-o', str(program)],
                input=harness_source(path), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)

            def run(expected=CONTENT, present=True, grow=False):
                result = subprocess.run(
                    [str(program), str(len(expected)), hashlib.sha256(expected).hexdigest(),
                     str(int(present)), str(int(grow))],
                    capture_output=True, text=True, check=False,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                status, size, mounts, cap, digest, copied = result.stdout.strip().split()
                self.assertLessEqual(int(copied), BUNDLE_CAP_BYTES)
                self.assertEqual(int(cap), BUNDLE_CAP_BYTES)
                return int(status), int(size), int(mounts), int(cap), digest

            empty_digest = hashlib.sha256(b'').hexdigest()
            self.assertEqual(run(), (-3, 0, 0, BUNDLE_CAP_BYTES, empty_digest))
            path.write_bytes(CONTENT)
            path.chmod(0o444)
            self.assertEqual(run(present=False)[:3], (-1, 0, 0))
            self.assertEqual(run(), (1, len(CONTENT), 2, BUNDLE_CAP_BYTES,
                                     hashlib.sha256(CONTENT).hexdigest()))
            path.chmod(0o644)
            path.write_bytes(b'changed bundle')
            path.chmod(0o444)
            self.assertEqual(run()[:3], (-3, len(b'changed bundle'), 0))
            self.assertEqual(run()[4], hashlib.sha256(b'changed bundle').hexdigest())
            for size in (0, 1, HASH_BLOCK_BYTES - HASH_LENGTH_BYTES - 1,
                         HASH_BLOCK_BYTES - HASH_LENGTH_BYTES, HASH_BLOCK_BYTES - 1,
                         HASH_BLOCK_BYTES, HASH_BLOCK_BYTES + 1, COPY_BYTES - 1,
                         COPY_BYTES, COPY_BYTES + 1, BUNDLE_CAP_BYTES):
                with self.subTest(size=size):
                    content = (CONTENT * (size // len(CONTENT) + 1))[:size]
                    path.chmod(0o644)
                    path.write_bytes(content)
                    path.chmod(0o444)
                    self.assertEqual(run(expected=content),
                                     (1, size, 2, BUNDLE_CAP_BYTES,
                                      hashlib.sha256(content).hexdigest()))
            path.chmod(0o644)
            with path.open('wb') as file:
                file.truncate(BUNDLE_CAP_BYTES + 1)
            path.chmod(0o444)
            self.assertEqual(run(), (-3, BUNDLE_CAP_BYTES + 1, 0, BUNDLE_CAP_BYTES,
                                     hashlib.sha256(bytes(BUNDLE_CAP_BYTES + 1)).hexdigest()))
            path.chmod(0o644)
            path.write_bytes(CONTENT)
            path.chmod(0o444)
            grown = CONTENT + bytes(BUNDLE_CAP_BYTES + 1 - len(CONTENT))
            self.assertEqual(run(grow=True),
                             (-3, len(grown), 0, BUNDLE_CAP_BYTES,
                              hashlib.sha256(grown).hexdigest()))


if __name__ == '__main__':
    unittest.main()
