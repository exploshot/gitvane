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
PROFILE_CONTROL = ROOT / 'nix/guest-profile-control.h'
BUNDLE_ENV = 'GITVANE_CONFLICT_BUNDLE_PATH'
BUNDLE_PREFIX = '/worktree/.gitvane-conflict-bundle-'
BUNDLE_SUFFIX = '.json'
NONCE_HEX_BYTES = 64
CONTENT = b'verified bundle'
TEST_BUNDLE_CAP_BYTES = 32 * 1024 * 1024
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
        '#undef BUNDLE_SNAPSHOT_DIRECTORY',
        f'#define BUNDLE_SNAPSHOT_DIRECTORY {json.dumps(str(path.parent))}',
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
        '        int snapshot = open(source, O_RDONLY);',
        '        if (snapshot < 0) { return -1; }',
        '        struct stat metadata = {0}, directory_metadata;',
        '        int descriptor;',
        '        int valid = sscanf(source, "/proc/self/fd/%d", &descriptor) == 1',
        '            && (fcntl(descriptor, F_GETFL) & O_ACCMODE) == O_RDONLY',
        '            && fstat(snapshot, &metadata) == 0',
        '            && stat(BUNDLE_SNAPSHOT_DIRECTORY, &directory_metadata) == 0',
        '            && metadata.st_dev == directory_metadata.st_dev',
        '            && metadata.st_nlink == 0',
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
                'static int drop_agent_capabilities(void)'),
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
        '    uint64_t actual_bytes = 0;',
        '    uint8_t actual_sha256[MOUNT_SHA256_BYTES];',
        '    int result = protect_staged_conflict_bundle(&task,',
        '        staged_conflict_bundle_file(STAGED_CONFLICT_BUNDLE), STAGED_CONFLICT_BUNDLE,',
        '        &actual_bytes, actual_sha256);',
        '    printf("%d %llu %d %llu ", result,',
        '        (unsigned long long)actual_bytes, mount_calls,',
        '        (unsigned long long)MAX_STAGED_CONFLICT_BUNDLE_BYTES);',
        '    for (size_t index = 0; index < MOUNT_SHA256_BYTES; index++) {',
        '        printf("%02x", actual_sha256[index]);',
        '    }',
        '    printf(" %llu %zu %zu\\n", (unsigned long long)snapshot_bytes,',
        '        largest_read, largest_write);',
        '    return 0;',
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
            self.assertGreaterEqual(executed, 7)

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
                input=harness_source(path), text=True, capture_output=True, check=False,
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
            valid = BUNDLE_PREFIX + 'a' * NONCE_HEX_BYTES + BUNDLE_SUFFIX
            cases = (
                ((), '0 -'),
                (('PATH=/bin',), '0 -'),
                ((f'{BUNDLE_ENV}={valid}',), f'0 {valid}'),
                ((f'{BUNDLE_ENV}={valid}', f'{BUNDLE_ENV}={valid}'), '-1'),
                ((f'{BUNDLE_ENV}=/worktree/.gitvane-conflict-bundle.json',), '-1'),
                ((f'{BUNDLE_ENV}={BUNDLE_PREFIX}{"g" * NONCE_HEX_BYTES}{BUNDLE_SUFFIX}',), '-1'),
                ((f'{BUNDLE_ENV}={BUNDLE_PREFIX}{"a" * (NONCE_HEX_BYTES - 1)}{BUNDLE_SUFFIX}',),
                 '-1'),
                ((f'{BUNDLE_ENV}=/tmp/.gitvane-conflict-bundle-{"a" * NONCE_HEX_BYTES}.json',),
                 '-1'),
                ((f'{BUNDLE_ENV}={BUNDLE_PREFIX}{"a" * NONCE_HEX_BYTES}.txt',), '-1'),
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
