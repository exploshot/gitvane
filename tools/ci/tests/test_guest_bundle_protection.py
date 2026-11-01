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
        '            && metadata.st_size == (off_t)strlen("verified bundle");',
        '        close(snapshot);',
        '        return valid ? 0 : -1;',
        '    }',
        '    return mount_calls == 2 && source == NULL',
        '        && flags == (MS_BIND | MS_REMOUNT | MS_RDONLY) ? 0 : -1;',
        '}',
        '#define mount fake_mount',
        section(source, 'static int staged_conflict_bundle_file(void)',
                'static int drop_agent_capabilities(void)'),
        'int main(int argc, char **argv) {',
        '    if (argc != 4 || strlen(argv[2]) != MOUNT_SHA256_BYTES * 2) { return 2; }',
        '    struct task task = {0};',
        '    task.bundle_present = (uint8_t)atoi(argv[3]);',
        '    task.bundle_expected_bytes = strtoull(argv[1], NULL, 10);',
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
        '    putchar(10);',
        '    return 0;',
        '}',
    ])


@unittest.skipUnless(sys.platform == 'linux', 'guest protection harness requires Linux')
class GuestBundleProtectionTests(unittest.TestCase):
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

            def run(expected=CONTENT, present=True):
                result = subprocess.run(
                    [str(program), str(len(expected)), hashlib.sha256(expected).hexdigest(),
                     str(int(present))],
                    capture_output=True, text=True, check=False,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                status, size, mounts, cap, digest = result.stdout.strip().split()
                return int(status), int(size), int(mounts), int(cap), digest

            empty_digest = hashlib.sha256(b'').hexdigest()
            self.assertEqual(run(), (-3, 0, 0, 32 * 1024 * 1024, empty_digest))
            path.write_bytes(CONTENT)
            path.chmod(0o444)
            self.assertEqual(run(present=False)[:3], (-1, 0, 0))
            self.assertEqual(run(), (1, len(CONTENT), 2, 32 * 1024 * 1024,
                                     hashlib.sha256(CONTENT).hexdigest()))
            path.chmod(0o644)
            path.write_bytes(b'changed bundle')
            path.chmod(0o444)
            self.assertEqual(run()[:3], (-3, len(b'changed bundle'), 0))
            self.assertEqual(run()[4], hashlib.sha256(b'changed bundle').hexdigest())
            path.chmod(0o644)
            with path.open('wb') as file:
                file.truncate(32 * 1024 * 1024 + 1)
            path.chmod(0o444)
            self.assertEqual(run()[:3], (-1, 0, 0))


if __name__ == '__main__':
    unittest.main()
