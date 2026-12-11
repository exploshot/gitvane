import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
SHA = ROOT / 'nix/guest-sha256.h'
COMMANDS = ROOT / 'nix/guest-commands.json'
COPY_BYTES = 65536
OLD_BUNDLE_CAP_BYTES = 32 * 1024 * 1024


def section(source, start, end):
    return source[source.index(start):source.index(end, source.index(start))]


def harness_source(path, scratch):
    source = SERVICE.read_text()
    commands = json.loads(COMMANDS.read_text())
    if len(commands) < 2:
        raise ValueError('guest command population is below 2')
    command_array = ', '.join(['NULL'] + [json.dumps(command['path']) for command in commands])
    return '\n'.join([
        '#define _GNU_SOURCE',
        '#include <errno.h>',
        '#include <fcntl.h>',
        '#include <linux/magic.h>',
        '#include <stdint.h>',
        '#include <stdio.h>',
        '#include <stdlib.h>',
        '#include <string.h>',
        '#include <sys/mount.h>',
        '#include <sys/stat.h>',
        '#include <sys/vfs.h>',
        '#include <unistd.h>',
        SHA.read_text(),
        section(source, '#define TASK_PORT', '#define PROFILE_IDENTITY_BYTES'),
        '#undef STAGED_CONFLICT_BUNDLE',
        '#undef SETUP_OUTPUT_DIRECTORY',
        f'#define STAGED_CONFLICT_BUNDLE {json.dumps(str(path))}',
        f'#define SETUP_OUTPUT_DIRECTORY {json.dumps(str(scratch))}',
        f'static const char *const commands[] = {{ {command_array} }};',
        section(source, 'struct task {', 'static uint16_t number16('),
        '#define PROFILE_SEQUENCE_BYTES BUNDLE_LENGTH_BYTES',
        section(source, 'static uint16_t number16(', 'static void wipe_bytes('),
        section(source, 'static int valid_environment(', 'static int residue('),
        r'''static int mount_calls;
static uint64_t expected_snapshot_bytes;
static uint8_t expected_snapshot_digest[MOUNT_SHA256_BYTES];
static uint64_t snapshot_bytes;
static uint64_t snapshot_bytes_since_advice;
static uint64_t snapshot_max_bytes_between_advice;
static uint64_t snapshot_synced;
static uint64_t input_bytes_since_advice;
static uint64_t input_max_bytes_between_advice;
static uint64_t input_advice_calls;
static uint64_t snapshot_advice_calls;
static uint64_t sync_calls;
static const char *failure;
static uint64_t grow_bytes;

static ssize_t tracked_read(int file, void *buffer, size_t length)
{
    if (strcmp(failure, "short-read") == 0 && length > BUNDLE_COPY_BYTES / 8 + 1) {
        length = BUNDLE_COPY_BYTES / 8 + 1;
    }
    ssize_t count = read(file, buffer, length);
    if (count > 0) {
        input_bytes_since_advice += (uint64_t)count;
        if (input_bytes_since_advice > input_max_bytes_between_advice) {
            input_max_bytes_between_advice = input_bytes_since_advice;
        }
    }
    return count;
}

static ssize_t tracked_write(int file, const void *buffer, size_t length)
{
    if (strcmp(failure, "write") == 0) { errno = ENOSPC; return -1; }
    ssize_t count = write(file, buffer, length);
    if (count > 0) {
        snapshot_bytes += (uint64_t)count;
        snapshot_bytes_since_advice += (uint64_t)count;
        if (snapshot_bytes_since_advice > snapshot_max_bytes_between_advice) {
            snapshot_max_bytes_between_advice = snapshot_bytes_since_advice;
        }
    }
    return count;
}

static int tracked_fdatasync(int file)
{
    if (strcmp(failure, "sync") == 0) { errno = EIO; return -1; }
    int result = fdatasync(file);
    if (result == 0) { snapshot_synced = snapshot_bytes; sync_calls++; }
    return result;
}

static int tracked_fadvise(int file, off_t offset, off_t length, int advice)
{
    struct stat metadata;
    if (fstat(file, &metadata) != 0) { return errno; }
    int snapshot = (fcntl(file, F_GETFL) & O_ACCMODE) == O_RDWR;
    if (strcmp(failure, snapshot ? "snapshot-advice" : "source-advice") == 0) {
        return EIO;
    }
    int result = posix_fadvise(file, offset, length, advice);
    if (result != 0 || advice != POSIX_FADV_DONTNEED) { return result; }
    if (snapshot) {
        if (snapshot_synced != snapshot_bytes || offset != 0 || length != 0) {
            return EINVAL;
        }
        snapshot_bytes_since_advice = 0;
        snapshot_advice_calls++;
    } else {
        if (offset != 0 || length != 0) {
            return EINVAL;
        }
        input_bytes_since_advice = 0;
        input_advice_calls++;
    }
    return 0;
}

static int growing_fstat(int file, struct stat *metadata)
{
    int result = fstat(file, metadata);
    if (result != 0 || grow_bytes == 0 || !S_ISREG(metadata->st_mode)
        || metadata->st_nlink != 1) { return result; }
    uint64_t size = grow_bytes;
    grow_bytes = 0;
    if (chmod(STAGED_CONFLICT_BUNDLE, 0600) != 0) { return -1; }
    int writer = open(STAGED_CONFLICT_BUNDLE, O_WRONLY);
    if (writer < 0) { return -1; }
    int grown = ftruncate(writer, (off_t)size);
    int closed = close(writer);
    int restored = chmod(STAGED_CONFLICT_BUNDLE, STAGED_CONFLICT_BUNDLE_MODE);
    return grown == 0 && closed == 0 && restored == 0 ? 0 : -1;
}

static int fake_mount(const char *source, const char *target,
    const char *filesystem, unsigned long flags, const void *data)
{
    mount_calls++;
    if (strcmp(target, STAGED_CONFLICT_BUNDLE) != 0
        || filesystem != NULL || data != NULL) { return -1; }
    if (mount_calls == 1) {
        if (source == NULL || flags != MS_BIND) { return -1; }
        if (strncmp(source, SETUP_AGENT_PREFIX, strlen(SETUP_AGENT_PREFIX)) != 0) {
            return -1;
        }
        int snapshot = open(source, O_RDONLY | O_CLOEXEC);
        if (snapshot < 0) { return -1; }
        struct stat metadata;
        struct statfs filesystem_info;
        int valid = fstat(snapshot, &metadata) == 0
            && S_ISREG(metadata.st_mode) && metadata.st_nlink == 1
            && (metadata.st_mode & 07777) == STAGED_CONFLICT_BUNDLE_MODE
            && metadata.st_size == (off_t)expected_snapshot_bytes
            && fstatfs(snapshot, &filesystem_info) == 0
            && filesystem_info.f_type != TMPFS_MAGIC
            && filesystem_info.f_type != RAMFS_MAGIC
            && snapshot_bytes_since_advice == 0 && input_bytes_since_advice == 0;
        struct mount_sha256_state hash;
        mount_sha256_init(&hash);
        uint8_t buffer[BUNDLE_COPY_BYTES];
        uint64_t bytes = 0;
        while (valid) {
            ssize_t count = read(snapshot, buffer, sizeof(buffer));
            if (count < 0 && errno == EINTR) { continue; }
            if (count < 0) { valid = 0; break; }
            if (count == 0) { break; }
            mount_sha256_update(&hash, buffer, (size_t)count);
            bytes += (uint64_t)count;
        }
        uint8_t digest[MOUNT_SHA256_BYTES];
        mount_sha256_finish(&hash, digest);
        valid = valid && bytes == expected_snapshot_bytes
            && memcmp(digest, expected_snapshot_digest, sizeof(digest)) == 0;
        if (close(snapshot) != 0) { valid = 0; }
        return valid ? 0 : -1;
    }
    return mount_calls == 2 && source == NULL
        && flags == (MS_BIND | MS_REMOUNT | MS_RDONLY) ? 0 : -1;
}
''',
        '#define mount fake_mount',
        '#define read tracked_read',
        '#define write tracked_write',
        '#define fstat growing_fstat',
        '#define fdatasync tracked_fdatasync',
        '#define posix_fadvise tracked_fadvise',
        section(source, 'static int staged_conflict_bundle_file(const char *path)',
                'static int capability_refused('),
        '#undef mount',
        '#undef read',
        '#undef write',
        '#undef fstat',
        '#undef fdatasync',
        '#undef posix_fadvise',
        r'''static int emit_frame(const uint8_t *payload, size_t length)
{
    uint8_t prefix[FRAME_PREFIX_BYTES];
    put32(prefix, (uint32_t)length);
    return fwrite(prefix, 1, sizeof(prefix), stdout) == sizeof(prefix)
        && fwrite(payload, 1, length, stdout) == length ? 0 : -1;
}

int main(int argc, char **argv)
{
    if (argc != 3) { return 2; }
    failure = argv[1];
    grow_bytes = strtoull(argv[2], NULL, 10);
    uint8_t request[MAX_REQUEST_BYTES + FRAME_PREFIX_BYTES];
    size_t length = fread(request, 1, sizeof(request), stdin);
    if (ferror(stdin) || !feof(stdin) || length < FRAME_PREFIX_BYTES
        || number32(request) != length - FRAME_PREFIX_BYTES) { return 2; }
    struct task task = {0};
    if (parse_task(request + FRAME_PREFIX_BYTES,
            (uint32_t)(length - FRAME_PREFIX_BYTES), &task) != 0) { return 2; }
    expected_snapshot_bytes = task.bundle_expected_bytes;
    memcpy(expected_snapshot_digest, task.bundle_expected_sha256, MOUNT_SHA256_BYTES);
    char agent_directory[SETUP_STAGE_PATH_BYTES];
    char snapshot_path[SETUP_STAGE_PATH_BYTES];
    if (snprintf(agent_directory, sizeof(agent_directory), SETUP_AGENT_PREFIX "%ld",
            (long)getpid()) <= 0
        || snprintf(snapshot_path, sizeof(snapshot_path), "%s/" BUNDLE_SNAPSHOT_NAME,
            agent_directory) <= 0
        || mkdir(agent_directory, 0700) != 0) { return 2; }
    uint64_t actual_bundle_bytes = 0;
    uint8_t actual_bundle_sha256[MOUNT_SHA256_BYTES];
    int diagnostic = open("/dev/null", O_WRONLY | O_CLOEXEC);
    if (diagnostic < 0) { return 2; }
    int result = protect_staged_conflict_bundle(&task,
        staged_conflict_bundle_file(STAGED_CONFLICT_BUNDLE), STAGED_CONFLICT_BUNDLE,
        &actual_bundle_bytes, actual_bundle_sha256, diagnostic);
    int snapshot_left = access(snapshot_path, F_OK) == 0;
    if ((snapshot_left && unlink(snapshot_path) != 0) || rmdir(agent_directory) != 0) {
        return 2;
    }
    fprintf(stderr, "{\"status\":%d,\"bytes\":%llu,\"mounts\":%d,"
        "\"copied\":%llu,\"snapshot_max_bytes_between_advice\":%llu,"
        "\"input_max_bytes_between_advice\":%llu,"
        "\"snapshot_advice_calls\":%llu,\"input_advice_calls\":%llu,\"syncs\":%llu,"
        "\"snapshot_left\":%d,\"digest\":\"", result, (unsigned long long)actual_bundle_bytes, mount_calls,
        (unsigned long long)snapshot_bytes,
        (unsigned long long)snapshot_max_bytes_between_advice,
        (unsigned long long)input_max_bytes_between_advice,
        (unsigned long long)snapshot_advice_calls,
        (unsigned long long)input_advice_calls, (unsigned long long)sync_calls,
        snapshot_left);
    for (size_t index = 0; index < MOUNT_SHA256_BYTES; index++) {
        fprintf(stderr, "%02x", actual_bundle_sha256[index]);
    }
    fprintf(stderr, "\"}\n");
    free_task(&task);
    if (result == STAGED_BUNDLE_MISMATCH) {
''',
        section(source, '            uint8_t refusal[BUNDLE_REFUSAL_BYTES];',
                '            send_frame(channel, refusal, sizeof(refusal),'),
        '        return emit_frame(refusal, sizeof(refusal)) == 0 ? 0 : 2;',
        '    }',
        '    const char *frame = result >= 0 ? ACK_FRAME : OVERLAY_FAILED_FRAME;',
        '    return emit_frame((const uint8_t *)frame, ACK_FRAME_BYTES) == 0 ? 0 : 2;',
        '}',
    ])


def compile_harness(path, scratch, program):
    compiler = shutil.which('cc')
    if compiler is None:
        raise RuntimeError('guest bundle harness requires cc')
    built = subprocess.run(
        [compiler, '-std=c11', '-Werror', '-x', 'c', '-', '-o', str(program)],
        input=harness_source(path, scratch), text=True, capture_output=True, check=False,
    )
    if built.returncode != 0:
        raise RuntimeError(built.stderr)


def run_harness(program, request, failure='none', grow=0):
    return subprocess.run(
        [str(program), failure, str(grow)], input=request, capture_output=True, check=False,
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('staged_path', type=Path)
    parser.add_argument('request_path', type=Path)
    arguments = parser.parse_args()
    if sys.platform != 'linux':
        raise RuntimeError('guest bundle delivery harness requires Linux')
    staged = arguments.staged_path.resolve()
    with tempfile.TemporaryDirectory(dir=staged.parent) as directory:
        scratch = Path(directory)
        program = scratch / 'guest-bundle-delivery'
        compile_harness(staged, scratch, program)
        result = run_harness(program, arguments.request_path.read_bytes())
        sys.stdout.buffer.write(result.stdout)
        sys.stderr.buffer.write(result.stderr)
        return result.returncode


if __name__ == '__main__':
    raise SystemExit(main())
