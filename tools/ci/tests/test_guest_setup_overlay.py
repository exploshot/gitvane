import hashlib
import os
import struct
import zlib
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

INPUTS = (
    'nix/agent-guest-image.nix',
    'nix/guest-task-service.c',
)


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
IMAGE = ROOT / 'nix/agent-guest-image.nix'
GIT_DIRECTORY = '.gitvane-guest-git'
FIXTURE_CHILD = 2165
CRASH_EXIT = 77
MIN_MERGE_EVENTS = 30
MIN_GIT_OBJECTS = 6
MIN_MERGE_RENAMES = 6
MIN_GIT_WORKTREE_ENTRIES = 3
INDEX_VERSION = 2
INDEX_FIELDS = 10
INDEX_MODE_FIELD = 6
INDEX_ALIGNMENT = 8
REGULAR_FILE_MODE = 0o100644
FAULT_PREFIX = 'merge-event:'


def setup_harness_source():
    service = SERVICE.read_text()
    start = service.index('static int prepare_setup_output_directory(')
    end = service.index('static int task_memory_ceiling(', start)
    bundle_start = service.index('static int conflict_bundle_path(', start, end)
    overlay_start = service.index('static int remove_overlay_entry(', bundle_start, end)
    setup = service[start:bundle_start] + service[overlay_start:end]
    defines = '\n'.join(line for line in service.splitlines()
                        if line.startswith(('#define TASK_ROOT ', '#define SETUP_STAGE_NAME ',
                                            '#define SETUP_STAGE_PREFIX ',
                                            '#define SETUP_COPY_STAGE_PREFIX ',
                                            '#define SETUP_MERGE_STAGE_PREFIX ',
                                            '#define SETUP_CLEANUP_STAGE_PREFIX ',
                                            '#define SETUP_MERGE_NEXT ',
                                            '#define SETUP_MERGE_OLD ',
                                            '#define SETUP_MERGE_INSTALL ',
                                            '#define SETUP_MERGE_DELETE ',
                                            '#define SETUP_MERGE_BUILDING ',
                                            '#define SETUP_MERGE_READY ',
                                            '#define SETUP_MERGE_SETTLED ',
                                            '#define SETUP_COPY_STAGE_MODE ',
                                            '#define SETUP_OUTPUT_DIRECTORY ',
                                            '#define SETUP_OUTPUT_TMP ', '#define SETUP_OUTPUT_UPPER ',
                                            '#define SETUP_OUTPUT_WORK ',
                                            '#define SETUP_COMPLETE_MARKER ',
                                            '#define SETUP_COMPLETE_VALUE ',
                                            '#define SETUP_AGENT_NAME_PREFIX ',
                                            '#define SETUP_AGENT_PREFIX ',
                                            '#define SETUP_AGENT_UPPER ',
                                            '#define SETUP_AGENT_WORK ',
                                            '#define SETUP_AGENT_GIT_LOWER ',
                                            '#define GUEST_GIT_DIRECTORY ',
                                            '#define GUEST_GIT_FILE ',
                                            '#define GUEST_GIT_OBJECTS ',
                                            '#define SETUP_COPY_BYTES ',
                                            '#define SETUP_DIRECTORY_MODE ',
                                            '#define SETUP_PERMISSION_BITS ',
                                            '#define SETUP_PRESERVED_MODE_BITS ',
                                            '#define SETUP_DEPENDENCY_ROOT ',
                                            '#define SETUP_OVERLAY_OPTIONS_BYTES ',
                                            '#define SETUP_STAGE_PATH_BYTES ',
                                            '#define OVERLAY_FAILURE_',
                                            '#define TASK_CGROUP_PREFIX ',
                                            '#define TASK_CGROUP_PATH_BYTES ',
                                            '#define TASK_CGROUP_SETTLE_MS ',
                                            '#define POLL_INTERVAL_MS ',
                                            '#define MILLISECONDS_PER_SECOND ',
                                            '#define NANOSECONDS_PER_MILLISECOND ')))
    return '\n'.join((defines, r'''
#define _GNU_SOURCE
#ifdef __APPLE__
#define st_atim st_atimespec
#define st_mtim st_mtimespec
#endif
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <dirent.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#define CLONE_NEWNS 1
#define MS_REC 2
#define MS_PRIVATE 4
#define MS_BIND 8
#define MS_REMOUNT 16
#define MS_RDONLY 32
#define MS_NODEV 64
#define MS_NOSUID 128
#define FIXTURE_CHILD 2165
static uid_t unmapped_uid = (uid_t)-1;
static int reject_unmapped_owner;
#define PREVIEW_UID (unmapped_uid == (uid_t)-1 ? getuid() : unmapped_uid)
#define PREVIEW_GID getgid()
struct task { char *environment[2]; uint8_t agent_setup_overlay; };
static const char *host_root;
static int mount_namespace;
static int overlay_namespace;
static int stage_descriptor = -1;
static int stage_namespace;
static int saw_stage_bind;
static int saw_readonly;
static int saw_tmp_bind;
static int saw_overlay;
static int fail_overlay_read;
static int fail_overlay_write;
static int fail_overlay_symlink;
static int fail_overlay_directory;
static int opaque_overlay;
static int fail_overlay_commit;
static int fail_overlay_rollback;
static int fail_overlay_cleanup;
static int fail_stage_cleanup;
static int crash_after_first_install;
static int crash_after_building_unlink;
static int commit_failed;
static int rollback_failures;
static int overlay_installs;
static int ownership_expected;
static int ownership_preserved;
static int kill_descriptor = -1;
static pid_t background_writer = -1;
static int kill_requested;
static int events_reads_after_kill;
static int mapped_path(const char *guest, char *host, size_t size);
static int monotonic_ms(uint64_t *millis)
{
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) { return -1; }
    *millis = (uint64_t)now.tv_sec * MILLISECONDS_PER_SECOND
        + (uint64_t)now.tv_nsec / NANOSECONDS_PER_MILLISECOND;
    return 0;
}
static ssize_t fake_read(int descriptor, void *bytes, size_t size)
{
    if (fail_overlay_read) {
        fail_overlay_read = 0;
        errno = EIO;
        return -1;
    }
    return read(descriptor, bytes, size);
}
static ssize_t fake_write(int descriptor, const void *bytes, size_t size)
{
    if (descriptor == kill_descriptor) {
        if (size != 1 || *(const char *)bytes != '1'
            || background_writer <= 0 || kill(background_writer, SIGKILL) != 0) {
            return -1;
        }
        kill_requested = 1;
        kill_descriptor = -1;
        return 1;
    }
    if (fail_overlay_write == 1) {
        fail_overlay_write = 2;
        return write(descriptor, bytes, size / 2);
    }
    if (fail_overlay_write == 2) {
        fail_overlay_write = 0;
        errno = EIO;
        return -1;
    }
    return write(descriptor, bytes, size);
}
static int fake_symlinkat(const char *link, int directory, const char *name)
{
    if (fail_overlay_symlink) {
        errno = EIO;
        return -1;
    }
    return symlinkat(link, directory, name);
}
static int fake_openat(int directory, const char *name, int flags, ...)
{
    if (fail_overlay_directory && strcmp(name, "tracked.txt") == 0
        && (flags & O_DIRECTORY) != 0) {
        fail_overlay_directory = 0;
        errno = EIO;
        return -1;
    }
    if ((flags & O_CREAT) == 0) { return openat(directory, name, flags); }
    va_list arguments;
    va_start(arguments, flags);
    mode_t mode = va_arg(arguments, int);
    va_end(arguments);
    return openat(directory, name, flags, mode);
}
static int fake_renameat(int from, const char *source, int to, const char *name)
{
    char path[4096];
    struct stat target;
    struct stat directory;
    int targets_worktree = mapped_path(TASK_ROOT, path, sizeof(path)) == 0
        && stat(path, &target) == 0 && fstat(to, &directory) == 0
        && target.st_dev == directory.st_dev && target.st_ino == directory.st_ino
        && strncmp(source, SETUP_MERGE_STAGE_PREFIX,
            sizeof(SETUP_MERGE_STAGE_PREFIX) - 1) != 0;
    if (fail_overlay_rollback && commit_failed && targets_worktree) {
        rollback_failures++;
        errno = EIO;
        return -1;
    }
    if (targets_worktree && ++overlay_installs == 2 && fail_overlay_commit) {
        commit_failed = 1;
        errno = EIO;
        return -1;
    }
    int renamed = renameat(from, source, to, name);
    if (renamed == 0 && crash_after_first_install && targets_worktree
        && overlay_installs == 1) { _exit(77); }
    return renamed;
}
static int fake_unlinkat(int directory, const char *name, int flags)
{
    if (fail_stage_cleanup && strcmp(name, SETUP_MERGE_READY) == 0) {
        fail_stage_cleanup = 0;
        errno = EIO;
        return -1;
    }
    if (fail_overlay_cleanup && overlay_installs > 0
        && strcmp(name, "tracked.txt") == 0) {
        fail_overlay_cleanup = 0;
        errno = EIO;
        return -1;
    }
    int removed = unlinkat(directory, name, flags);
    if (removed == 0 && crash_after_building_unlink
        && strcmp(name, SETUP_MERGE_BUILDING) == 0) { _exit(77); }
    return removed;
}
static int mapped_path(const char *guest, char *host, size_t size)
{
    int length = snprintf(host, size, "%s%s", host_root, guest);
    return length > 0 && (size_t)length < size ? 0 : -1;
}
static int fake_open(const char *path, int flags)
{
    char host[4096];
    if (strncmp(path, TASK_CGROUP_PREFIX, sizeof(TASK_CGROUP_PREFIX) - 1) == 0) {
        int length = snprintf(host, sizeof(host), "%s/cgroup/%s", host_root,
            strrchr(path, '/') + 1);
        if (length < 0 || (size_t)length >= sizeof(host)) { return -1; }
    } else if (mapped_path(path, host, sizeof(host)) != 0) { return -1; }
    int descriptor = open(host, flags);
    if (descriptor >= 0 && strstr(path, "/cgroup.kill") != NULL) {
        kill_descriptor = descriptor;
    }
    if (descriptor >= 0 && strncmp(path, TASK_ROOT "/" SETUP_STAGE_PREFIX,
            sizeof(TASK_ROOT "/" SETUP_STAGE_PREFIX) - 1) == 0) {
        stage_descriptor = descriptor;
        stage_namespace = mount_namespace;
    }
    return descriptor;
}
static FILE *fake_fopen(const char *path, const char *mode)
{
    if (strncmp(path, TASK_CGROUP_PREFIX, sizeof(TASK_CGROUP_PREFIX) - 1) != 0) {
        return fopen(path, mode);
    }
    char host[4096];
    int length = snprintf(host, sizeof(host), "%s/cgroup/%s", host_root,
        strrchr(path, '/') + 1);
    if (length < 0 || (size_t)length >= sizeof(host)) { return NULL; }
    if (kill_requested && strcmp(strrchr(path, '/') + 1, "cgroup.events") == 0
        && ++events_reads_after_kill == 2) {
        int status;
        if (waitpid(background_writer, &status, 0) != background_writer) { return NULL; }
        background_writer = -1;
        FILE *updated = fopen(host, "w");
        if (updated == NULL) { return NULL; }
        int recorded = fputs("populated 0\n", updated) >= 0;
        int closed = fclose(updated) == 0;
        if (!recorded || !closed) { return NULL; }
    }
    return fopen(host, mode);
}
static int fake_mkdir(const char *path, mode_t mode)
{
    char host[4096];
    return mapped_path(path, host, sizeof(host)) == 0 ? mkdir(host, mode) : -1;
}
static int fake_fchown(int descriptor, uid_t uid, gid_t gid)
{
    (void)descriptor;
    if (reject_unmapped_owner && uid != getuid()) {
        errno = EPERM;
        return -1;
    }
    if (ownership_expected && uid == 4242 && gid == 4243) {
        ownership_preserved++;
    }
    return 0;
}
static int fake_fstatat(int directory, const char *name, struct stat *metadata, int flags)
{
    int result = fstatat(directory, name, metadata, flags);
    if (result == 0 && ownership_expected && strcmp(name, "tracked.txt") == 0) {
        metadata->st_uid = 4242;
        metadata->st_gid = 4243;
    }
    return result;
}
static int fake_unshare(int flags)
{
    if (flags != CLONE_NEWNS) { return -1; }
    mount_namespace++;
    return 0;
}
static ssize_t fake_fgetxattr(int descriptor, const char *name, void *value, size_t size)
{
    if (getenv("NGG_TEST_OPAQUE_OBJECTS") != NULL
        && strcmp(name, "user.overlay.opaque") == 0 && size == 1) {
        char path[SETUP_STAGE_PATH_BYTES];
        struct stat expected;
        struct stat actual;
        int length = snprintf(path, sizeof(path), "%s" SETUP_AGENT_PREFIX
            "%d/" SETUP_AGENT_UPPER "/" GUEST_GIT_DIRECTORY "/objects/pack", host_root, FIXTURE_CHILD);
        if (length < 0 || (size_t)length >= sizeof(path)) { return -1; }
        if (stat(path, &expected) == 0 && fstat(descriptor, &actual) == 0
            && expected.st_dev == actual.st_dev && expected.st_ino == actual.st_ino) {
            *(char *)value = 'y'; return 1;
        }
    }
    if (opaque_overlay && strcmp(name, "user.overlay.opaque") == 0 && size == 1) {
        char guest[4096];
        char host[4096];
        struct stat expected;
        struct stat actual;
        int length = snprintf(guest, sizeof(guest), SETUP_AGENT_PREFIX "%ld/"
            SETUP_AGENT_UPPER, (long)getpid());
        if (length < 0 || (size_t)length >= sizeof(guest)
            || mapped_path(guest, host, sizeof(host)) != 0
            || stat(host, &expected) != 0 || fstat(descriptor, &actual) != 0) {
            return -1;
        }
        if (expected.st_dev == actual.st_dev && expected.st_ino == actual.st_ino) {
            *(char *)value = 'y';
            return 1;
        }
    }
    errno = ENODATA;
    return -1;
}
static int fake_mount(const char *source, const char *target,
    const char *filesystem, unsigned long flags, const void *data)
{
    if (source == NULL && strcmp(target, "/") == 0
        && flags == (MS_REC | MS_PRIVATE)) { return 0; }
    if (source != NULL && strcmp(target, TASK_ROOT) == 0
        && flags == (MS_BIND | MS_REC)) {
        int descriptor = -1;
        if (sscanf(source, "/proc/self/fd/%d", &descriptor) != 1
            || descriptor != stage_descriptor || stage_namespace != mount_namespace) {
            return -1;
        }
        saw_stage_bind++;
        return 0;
    }
    if (source == NULL && strcmp(target, TASK_ROOT) == 0
        && flags == (MS_BIND | MS_REMOUNT | MS_RDONLY)) {
        saw_readonly++;
        return 0;
    }
    if (source != NULL && strcmp(source, SETUP_OUTPUT_TMP) == 0
        && strcmp(target, "/tmp") == 0 && flags == MS_BIND) {
        saw_tmp_bind++;
        return 0;
    }
    enum {
        AGENT_PATH_BYTES = PATH_MAX,
        AGENT_OPTIONS_BYTES = sizeof("lowerdir=" SETUP_OUTPUT_UPPER ":" TASK_ROOT
            ",upperdir=,workdir=,metacopy=off,redirect_dir=off")
            + AGENT_PATH_BYTES + AGENT_PATH_BYTES + AGENT_PATH_BYTES
    };
    char agent_upper[AGENT_PATH_BYTES];
    char agent_work[AGENT_PATH_BYTES];
    char agent_git_lower[AGENT_PATH_BYTES];
    char agent_options[AGENT_OPTIONS_BYTES];
    int upper_length = snprintf(agent_upper, sizeof(agent_upper),
        SETUP_AGENT_PREFIX "%ld/" SETUP_AGENT_UPPER, (long)getpid());
    int work_length = snprintf(agent_work, sizeof(agent_work),
        SETUP_AGENT_PREFIX "%ld/" SETUP_AGENT_WORK, (long)getpid());
    int git_lower_length = snprintf(agent_git_lower, sizeof(agent_git_lower),
        SETUP_AGENT_PREFIX "%ld/" SETUP_AGENT_GIT_LOWER, (long)getpid());
    if (upper_length < 0 || (size_t)upper_length >= sizeof(agent_upper)
        || work_length < 0 || (size_t)work_length >= sizeof(agent_work)
        || git_lower_length < 0
        || (size_t)git_lower_length >= sizeof(agent_git_lower)) { return -1; }
    int options_length = snprintf(agent_options, sizeof(agent_options),
        "lowerdir=%s:" SETUP_OUTPUT_UPPER ":" TASK_ROOT
        ",upperdir=%s,workdir=%s,metacopy=off,redirect_dir=off",
        agent_git_lower, agent_upper, agent_work);
    if (options_length < 0 || (size_t)options_length >= sizeof(agent_options)) { return -1; }
    if (source != NULL && strcmp(source, "overlay") == 0
        && strcmp(target, TASK_ROOT) == 0 && filesystem != NULL
        && strcmp(filesystem, "overlay") == 0 && flags == (MS_NODEV | MS_NOSUID)
        && data != NULL && strcmp(data, saw_stage_bind > saw_overlay
            ? "lowerdir=" TASK_ROOT ",upperdir=" SETUP_OUTPUT_UPPER
                ",workdir=" SETUP_OUTPUT_WORK : agent_options) == 0) {
        if (saw_stage_bind <= saw_overlay) {
            char guest_pointer_path[AGENT_PATH_BYTES];
            char pointer_path[AGENT_PATH_BYTES];
            if (snprintf(guest_pointer_path, sizeof(guest_pointer_path),
                    "%s/.git", agent_git_lower)
                    >= (int)sizeof(guest_pointer_path)
                || mapped_path(guest_pointer_path, pointer_path,
                    sizeof(pointer_path)) != 0) { return -1; }
            int pointer = open(pointer_path, O_RDONLY);
            char bytes[sizeof(GUEST_GIT_FILE)] = { 0 };
            int valid = pointer >= 0
                && read(pointer, bytes, sizeof(bytes))
                    == (ssize_t)(sizeof(GUEST_GIT_FILE) - 1)
                && strcmp(bytes, GUEST_GIT_FILE) == 0;
            if (pointer >= 0 && close(pointer) != 0) { valid = 0; }
            if (!valid) { return -1; }
        }
        overlay_namespace = mount_namespace;
        saw_overlay++;
        return 0;
    }
    return -1;
}

#define FAULT_CRASH_EXIT 77
static int fault_enabled;
static int fault_sequence;
static int fault_target;
static int fault_crash;
static int fault_begin(const char *operation)
{
    if (!fault_enabled) { return 0; }
    fault_sequence++;
    fprintf(stderr, "merge-event:%d:%s\n", fault_sequence, operation);
    if (fault_sequence == fault_target && !fault_crash) { errno = EIO; return -1; }
    return 0;
}
static void fault_end(int succeeded)
{
    if (fault_enabled && succeeded && fault_crash && fault_sequence == fault_target) {
        _exit(FAULT_CRASH_EXIT);
    }
}
static int fault_fsync(int descriptor)
{
    if (fault_begin("fsync") != 0) { return -1; }
    int result = fsync(descriptor);
    fault_end(result == 0);
    return result;
}
static int fault_renameat(int from, const char *source, int to, const char *name)
{
    if (fault_begin("rename") != 0) { return -1; }
    int result = fake_renameat(from, source, to, name);
    fault_end(result == 0);
    return result;
}
static int fault_mkdirat(int directory, const char *name, mode_t mode)
{
    if (fault_begin("mkdir") != 0) { return -1; }
    int result = mkdirat(directory, name, mode);
    fault_end(result == 0 || errno == EEXIST);
    return result;
}
static ssize_t fault_write(int descriptor, const void *bytes, size_t size)
{
    if (fault_begin("write") != 0) { return -1; }
    ssize_t result = fake_write(descriptor, bytes, size);
    fault_end(result >= 0);
    return result;
}
static ssize_t fault_read(int descriptor, void *bytes, size_t size)
{
    if (fault_begin("read") != 0) { return -1; }
    ssize_t result = fake_read(descriptor, bytes, size);
    fault_end(result >= 0);
    return result;
}
#define fsync fault_fsync
#define mkdirat fault_mkdirat
#define open fake_open
#define fopen fake_fopen
#define mkdir fake_mkdir
#define fchown fake_fchown
#define fstatat fake_fstatat
#define unshare fake_unshare
#define mount fake_mount
#define fgetxattr fake_fgetxattr
#define read fault_read
#define write fault_write
#define symlinkat fake_symlinkat
#define openat fake_openat
#define renameat fault_renameat
#define unlinkat fake_unlinkat
''', setup, r'''
#undef fsync
#undef mkdirat
#undef open
#undef fopen
#undef mkdir
#undef fchown
#undef fstatat
#undef unshare
#undef mount
#undef fgetxattr
#undef read
#undef write
#undef symlinkat
#undef openat
#undef renameat
#undef unlinkat
static int guest_path(const char *name, char *host, size_t size)
{
    if (overlay_namespace != mount_namespace) { return -1; }
    int length = snprintf(host, size, "%s" SETUP_OUTPUT_UPPER "/%s", host_root, name);
    return length > 0 && (size_t)length < size ? 0 : -1;
}
static int guest_write(const char *name, const char *content)
{
    char host[4096];
    if (guest_path(name, host, sizeof(host)) != 0) { return -1; }
    int descriptor = open(host, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (descriptor < 0) { return -1; }
    size_t length = strlen(content);
    int written = write(descriptor, content, length) == (ssize_t)length;
    return close(descriptor) == 0 && written ? 0 : -1;
}
static int guest_read(const char *guest, const char *content)
{
    if (strncmp(guest, TASK_ROOT "/", sizeof(TASK_ROOT)) != 0) { return -1; }
    char host[4096];
    if (guest_path(guest + sizeof(TASK_ROOT), host, sizeof(host)) != 0) { return -1; }
    int descriptor = open(host, O_RDONLY);
    if (descriptor < 0) { return -1; }
    char bytes[128] = { 0 };
    ssize_t count = read(descriptor, bytes, sizeof(bytes) - 1);
    return close(descriptor) == 0 && count >= 0 && strcmp(bytes, content) == 0 ? 0 : -1;
}
static int agent_write(const char *name, const char *content)
{
    char host[4096];
    char guest[4096];
    int length = snprintf(guest, sizeof(guest), SETUP_AGENT_PREFIX "%ld/"
        SETUP_AGENT_UPPER "/%s", (long)getpid(), name);
    if (length < 0 || (size_t)length >= sizeof(guest)
        || mapped_path(guest, host, sizeof(host)) != 0) { return -1; }
    int descriptor = open(host, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (descriptor < 0) { return -1; }
    size_t size = strlen(content);
    int written = write(descriptor, content, size) == (ssize_t)size;
    return close(descriptor) == 0 && written ? 0 : -1;
}
static int agent_directory(const char *name)
{
    char host[SETUP_STAGE_PATH_BYTES];
    char guest[SETUP_STAGE_PATH_BYTES];
    int length = snprintf(guest, sizeof(guest), SETUP_AGENT_PREFIX "%ld/"
        SETUP_AGENT_UPPER "/%s", (long)getpid(), name);
    if (length < 0 || (size_t)length >= sizeof(guest)
        || mapped_path(guest, host, sizeof(host)) != 0) { return -1; }
    return mkdir(host, SETUP_DIRECTORY_MODE);
}
static int agent_link(const char *name, const char *target)
{
    char host[4096];
    char guest[4096];
    int length = snprintf(guest, sizeof(guest), SETUP_AGENT_PREFIX "%ld/"
        SETUP_AGENT_UPPER "/%s", (long)getpid(), name);
    if (length < 0 || (size_t)length >= sizeof(guest)
        || mapped_path(guest, host, sizeof(host)) != 0) { return -1; }
    return symlink(target, host);
}
static int record_marker(void)
{
    char host[4096];
    if (mapped_path(SETUP_COMPLETE_MARKER, host, sizeof(host)) != 0) { return -1; }
    int descriptor = open(host, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (descriptor < 0) { return -1; }
    char value = SETUP_COMPLETE_VALUE;
    int written = write(descriptor, &value, 1) == 1;
    return close(descriptor) == 0 && written ? 0 : -1;
}
int main(int argc, char **argv)
{
    if (argc != 2 && argc != 3 && argc != 4) { return 2; }
    host_root = argv[1];
    if (argc >= 3 && strcmp(argv[2], "merge-prebuilt") == 0) {
        fault_enabled = 1;
        const char *target = getenv("NGG_TEST_FAULT");
        const char *crash = getenv("NGG_TEST_CRASH");
        if (target != NULL) { fault_target = atoi(target); }
        fault_crash = crash != NULL;
        int merged = sync_agent_overlay(FIXTURE_CHILD);
        return merged < 0 ? 1 : 0;
    }
    if (argc == 3 && strcmp(argv[2], "stage-copy") == 0) {
        char path[4096];
        if (mapped_path(TASK_ROOT, path, sizeof(path)) != 0) { return 73; }
        int worktree = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
        int next = worktree >= 0 ? openat(worktree,
            SETUP_MERGE_STAGE_PREFIX "123-1/" SETUP_MERGE_NEXT,
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
        int copied = next >= 0 && copy_overlay_entry(worktree, next, "tracked") == 0;
        if (next >= 0 && close(next) != 0) { copied = 0; }
        if (worktree >= 0 && close(worktree) != 0) { copied = 0; }
        return copied ? 0 : 74;
    }
    if (argc == 3 && strcmp(argv[2], "recover") == 0) {
        return recover_agent_overlays() == 0 ? 0 : 70;
    }
    if (argc >= 3 && strcmp(argv[2], "restore") == 0) {
        struct task agent = { .agent_setup_overlay = 1 };
        if (prepare_agent_workspace(&agent) != 0) { return 61; }
        if (mount_namespace != 1 || saw_overlay != 1) { return 62; }
        if (guest_read(TASK_ROOT "/installed.txt", "setup dependency") != 0) { return 63; }
        if (argc == 4) {
            if (strcmp(argv[3], "background-writer") == 0) {
                if (agent_write("tracked.txt", "background edit") != 0) { return 64; }
                char guest[4096];
                char host[4096];
                int length = snprintf(guest, sizeof(guest), SETUP_AGENT_PREFIX "%ld/"
                    SETUP_AGENT_UPPER "/tracked.txt", (long)getpid());
                int ready[2];
                if (length < 0 || (size_t)length >= sizeof(guest)
                    || mapped_path(guest, host, sizeof(host)) != 0
                    || pipe(ready) != 0) { return 64; }
                background_writer = fork();
                if (background_writer == 0) {
                    close(ready[0]);
                    int first = 1;
                    for (;;) {
                        int file = open(host, O_WRONLY);
                        if (file < 0 || write(file, "background edit",
                            sizeof("background edit") - 1)
                            != (ssize_t)(sizeof("background edit") - 1)
                            || close(file) != 0) { _exit(66); }
                        if (first && write(ready[1], "1", 1) != 1) { _exit(67); }
                        first = 0;
                        usleep(1000);
                    }
                }
                close(ready[1]);
                char marker;
                if (background_writer < 0 || read(ready[0], &marker, 1) != 1) {
                    if (background_writer > 0) {
                        kill(background_writer, SIGKILL);
                        waitpid(background_writer, NULL, 0);
                    }
                    return 68;
                }
                close(ready[0]);
                char cgroup[TASK_CGROUP_PATH_BYTES];
                length = snprintf(cgroup, sizeof(cgroup), TASK_CGROUP_PREFIX "%ld",
                    (long)getpid());
                int merged = length > 0 && (size_t)length < sizeof(cgroup)
                    && merge_agent_overlay(cgroup, getpid()) == 0;
                if (background_writer > 0) {
                    kill(background_writer, SIGKILL);
                    waitpid(background_writer, NULL, 0);
                    return 69;
                }
                return merged ? 0 : 69;
            }
            if (strcmp(argv[3], "symlink-create-failure") == 0) {
                if (agent_link("tracked.txt", "replacement") != 0) { return 64; }
                fail_overlay_symlink = 1;
                return sync_agent_overlay(getpid()) == -1 ? 0 : 65;
            }
            if (strcmp(argv[3], "directory-open-failure") == 0) {
                char host[4096];
                char guest[4096];
                int length = snprintf(guest, sizeof(guest), SETUP_AGENT_PREFIX "%ld/"
                    SETUP_AGENT_UPPER "/tracked.txt", (long)getpid());
                if (length < 0 || (size_t)length >= sizeof(guest)
                    || mapped_path(guest, host, sizeof(host)) != 0
                    || mkdir(host, 0700) != 0) { return 64; }
                fail_overlay_directory = 1;
                return sync_agent_overlay(getpid()) == -1 ? 0 : 65;
            }
            if (strcmp(argv[3], "opaque-copy-failure") == 0) {
                if (agent_write("new.txt", "replacement") != 0) { return 64; }
                opaque_overlay = 1;
                fail_overlay_read = 1;
                return sync_agent_overlay(getpid()) == -1 ? 0 : 65;
            }
            if (strcmp(argv[3], "commit-install-failure") == 0) {
                if (agent_write("tracked.txt", "replacement") != 0
                    || agent_write("other.txt", "replacement") != 0) { return 64; }
                fail_overlay_commit = 1;
                return sync_agent_overlay(getpid()) == -1 ? 0 : 65;
            }
            if (strcmp(argv[3], "commit-rollback-failure") == 0) {
                if (agent_write("tracked.txt", "replacement") != 0
                    || agent_write("other.txt", "replacement") != 0) { return 64; }
                fail_overlay_commit = 1;
                fail_overlay_rollback = 1;
                int merged = sync_agent_overlay(getpid());
                if (!commit_failed) { return 65; }
                if (rollback_failures == 0) { return 66; }
                return merged == -2 ? 0 : 67;
            }
            if (strcmp(argv[3], "crash-first-install") == 0) {
                if (agent_write("tracked.txt", "replacement") != 0
                    || agent_write("other.txt", "replacement") != 0) { return 64; }
                crash_after_first_install = 1;
                return sync_agent_overlay(getpid()) == 0 ? 71 : 72;
            }
            if (strcmp(argv[3], "cleanup-failure") == 0) {
                if (agent_write("tracked.txt", "replacement") != 0) { return 64; }
                fail_overlay_cleanup = 1;
                int merged = sync_agent_overlay(getpid());
                return merged == 1 && overlay_installs == 1 ? 0 : 65;
            }
            if (strcmp(argv[3], "stage-cleanup-failure") == 0) {
                if (agent_write("tracked.txt", "replacement") != 0) { return 64; }
                fail_stage_cleanup = 1;
                return sync_agent_overlay(getpid()) == 1 ? 0 : 65;
            }
            if (strcmp(argv[3], "crash-after-building-unlink") == 0) {
                if (agent_write("tracked.txt", "replacement") != 0) { return 64; }
                crash_after_building_unlink = 1;
                return sync_agent_overlay(getpid()) == 0 ? 71 : 72;
            }
            if (strcmp(argv[3], "agent-cleanup-directory") == 0) {
                char guest[4096];
                char host[4096];
                int length = snprintf(guest, sizeof(guest), SETUP_AGENT_PREFIX "%ld/"
                    SETUP_AGENT_UPPER "/" SETUP_CLEANUP_STAGE_PREFIX "payload",
                    (long)getpid());
                if (length < 0 || (size_t)length >= sizeof(guest)
                    || mapped_path(guest, host, sizeof(host)) != 0
                    || mkdir(host, 0700) != 0) { return 64; }
                if (agent_write(SETUP_CLEANUP_STAGE_PREFIX "payload/important.txt",
                    "agent data") != 0
                    || agent_write(SETUP_CLEANUP_STAGE_PREFIX "payload/"
                        SETUP_MERGE_BUILDING, "") != 0) { return 64; }
                return sync_agent_overlay(getpid()) == -1 ? 0 : 65;
            }
            if (strcmp(argv[3], "copy-read-failure") == 0
                || strcmp(argv[3], "copy-write-failure") == 0) {
                if (agent_write("tracked.txt", "restored agent edit") != 0) { return 64; }
                fail_overlay_read = strcmp(argv[3], "copy-read-failure") == 0;
                fail_overlay_write = strcmp(argv[3], "copy-write-failure") == 0;
                return sync_agent_overlay(getpid()) == -1 ? 0 : 65;
            }
            if (strcmp(argv[3], "ownership-preserved") == 0) {
                if (agent_write("tracked.txt", "replacement") != 0) { return 64; }
                ownership_expected = 1;
                return sync_agent_overlay(getpid()) == 0
                    && ownership_preserved == 1 ? 0 : 65;
            }
            if (strcmp(argv[3], "new-entry-inherits-parent-owner") == 0) {
                if (agent_write("created.txt", "new entry") != 0) { return 64; }
                unmapped_uid = getuid() + 1;
                reject_unmapped_owner = 1;
                return sync_agent_overlay(getpid()) == 0 ? 0 : 65;
            }
            if (strcmp(argv[3], "opaque-ownership-preserved") == 0) {
                if (agent_write("tracked.txt", "replacement") != 0) { return 64; }
                char guest[4096];
                char host[4096];
                int length = snprintf(guest, sizeof(guest), SETUP_AGENT_PREFIX "%ld/"
                    SETUP_AGENT_UPPER "/" GUEST_GIT_DIRECTORY, (long)getpid());
                if (length < 0 || (size_t)length >= sizeof(guest)
                    || mapped_path(guest, host, sizeof(host)) != 0
                    || mkdir(host, 0700) != 0
                    || agent_write(GUEST_GIT_DIRECTORY "/HEAD", "updated guest head") != 0) {
                    return 64;
                }
                opaque_overlay = 1;
                ownership_expected = 1;
                return sync_agent_overlay(getpid()) == 0
                    && ownership_preserved == 1 ? 0 : 65;
            }
            if (strcmp(argv[3], "guest-git-commit") == 0) {
                if (agent_directory(GUEST_GIT_DIRECTORY) != 0
                    || agent_directory(GUEST_GIT_DIRECTORY "/" GUEST_GIT_OBJECTS) != 0
                    || agent_directory(GUEST_GIT_DIRECTORY "/" GUEST_GIT_OBJECTS "/bb") != 0
                    || agent_write(GUEST_GIT_DIRECTORY "/" GUEST_GIT_OBJECTS "/bb/new",
                        "new object") != 0
                    || agent_write(GUEST_GIT_DIRECTORY "/HEAD", "committed head") != 0
                    || agent_write("tracked.txt", "replacement") != 0) { return 64; }
                return sync_agent_overlay(getpid()) == 0 ? 0 : 65;
            }
            if (strcmp(argv[3], "git-pointer-edit") == 0) {
                if (agent_write(".git", "malicious pointer") != 0) { return 64; }
                return sync_agent_overlay(getpid()) == -1 ? 0 : 65;
            }
            if (strcmp(argv[3], "git-directory-replace") == 0) {
                if (agent_link(GUEST_GIT_DIRECTORY, "/tmp/elsewhere") != 0) { return 64; }
                return sync_agent_overlay(getpid()) == -1 ? 0 : 65;
            }
            if (agent_link("tracked.txt", argv[3]) != 0
                || sync_agent_overlay(getpid()) != 0) { return 64; }
            return 0;
        }
        if (agent_write("tracked.txt", "restored agent edit") != 0
            || agent_write("agent-edit.txt", "restored new file") != 0
            || sync_agent_overlay(getpid()) != 0) { return 64; }
        return 0;
    }
    char environment[] = SETUP_STAGE_NAME "=" SETUP_STAGE_PREFIX "overlay";
    struct task task = { .environment = { environment, NULL } };
    if (prepare_setup_workspace(&task) != 0 || mount_namespace != 1
        || saw_stage_bind != 1 || saw_readonly != 1 || saw_tmp_bind != 1
        || saw_overlay != 1 || guest_write("installed.txt", "setup dependency") != 0
        || record_marker() != 0) {
        return 3;
    }
    task.agent_setup_overlay = 1;
    if (prepare_agent_workspace(&task) != 0 || mount_namespace != 2
        || saw_overlay != 2 || guest_read(TASK_ROOT "/installed.txt", "setup dependency") != 0
        || agent_write("tracked.txt", "agent edit") != 0
        || agent_write("agent-edit.txt", "new file") != 0
        || sync_agent_overlay(getpid()) != 0) {
        return 4;
    }
    char base[4096];
    if (mapped_path(TASK_ROOT "/" SETUP_STAGE_PREFIX "overlay/installed.txt",
            base, sizeof(base)) != 0 || access(base, F_OK) == 0) {
        return 5;
    }
    return 0;
}
'''))


def staged_entry_fixture(root):
    worktree = root / 'worktree'
    original = worktree / 'tracked'
    (original / 'objects/aa').mkdir(parents=True)
    for name, content in [('HEAD', b'0123456789abcdef\n'), ('index', b'guest index'),
                          ('objects/aa/object', b'guest object')]:
        path = original / name
        path.write_bytes(content)
        path.chmod(0o440)
        os.utime(path, ns=(1_700_000_000_000_000_000, 1_700_000_001_000_000_000))
    next_directory = worktree / '.gitvane-agent-merge-123-1/next'
    next_directory.mkdir(parents=True)
    program = root / 'overlay-harness'
    compiler = shutil.which('cc')
    if compiler is None:
        raise RuntimeError('C compiler required for guest overlay regression')
    subprocess.run(
        [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
         '-x', 'c', '-', '-o', str(program)],
        input=setup_harness_source(), text=True, capture_output=True, check=True,
    )
    subprocess.run([str(program), str(root), 'stage-copy'],
                   capture_output=True, text=True, check=True)
    return original, next_directory / original.name


def write_git_object(directory, kind, content):
    raw = kind.encode() + b' ' + str(len(content)).encode() + b'\0' + content
    digest = hashlib.sha1(raw).hexdigest()
    path = directory / 'objects' / digest[:2] / digest[2:]
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(zlib.compress(raw))
    return digest


def write_git_revision(directory, content, parent=None):
    blob = write_git_object(directory, 'blob', content)
    tree = write_git_object(directory, 'tree',
                            b'100644 tracked.txt\0' + bytes.fromhex(blob))
    commit = f'tree {tree}\n'
    if parent is not None:
        commit += f'parent {parent}\n'
    commit += ('author Test <test@example.invalid> 1700000000 +0000\n'
               'committer Test <test@example.invalid> 1700000000 +0000\n\nfixture\n')
    head = write_git_object(directory, 'commit', commit.encode())
    (directory / 'HEAD').write_text(head + '\n')
    fields = [0] * INDEX_FIELDS
    fields[INDEX_MODE_FIELD] = REGULAR_FILE_MODE
    fields[-1] = len(content)
    name = b'tracked.txt'
    entry = struct.pack(f'>{INDEX_FIELDS}I', *fields) + bytes.fromhex(blob)
    entry += struct.pack('>H', len(name)) + name + b'\0'
    entry += b'\0' * (-len(entry) % INDEX_ALIGNMENT)
    index = struct.pack('>4sII', b'DIRC', INDEX_VERSION, 1) + entry
    (directory / 'index').write_bytes(index + hashlib.sha1(index).digest())
    return head


def git_merge_fixture(root):
    worktree = root / 'worktree'
    git_directory = worktree / GIT_DIRECTORY
    git_directory.mkdir(parents=True)
    (git_directory / 'refs').mkdir()
    (worktree / '.git').write_text(f'gitdir: {GIT_DIRECTORY}\n')
    original = b'original\n'
    replacement = b'replacement\n'
    (worktree / 'tracked.txt').write_bytes(original)
    base = write_git_revision(git_directory, original)
    upper = root / f'scratch/agent-setup-output/agent-{FIXTURE_CHILD}/upper'
    incoming = upper / GIT_DIRECTORY
    incoming.mkdir(parents=True)
    write_git_revision(incoming, replacement, base)
    (upper / 'tracked.txt').write_bytes(replacement)
    (git_directory / 'objects/pack').mkdir()
    (git_directory / 'objects/pack/retained').write_bytes(b'existing object storage')
    (incoming / 'objects/pack').mkdir()
    (incoming / 'objects/pack/incoming').write_bytes(b'new object storage')
    return worktree, upper


class GuestSetupOverlayTests(unittest.TestCase):
    def assert_git_consistent(self, worktree):
        environment = dict(os.environ, GIT_OPTIONAL_LOCKS='0')
        for arguments in (['fsck', '--no-reflogs'],
                          ['diff', '--exit-code'], ['diff', '--cached', '--exit-code']):
            result = subprocess.run(['git', '-C', str(worktree), *arguments],
                                    env=environment, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        objects = list((worktree / GIT_DIRECTORY / 'objects').rglob('*'))
        self.assertGreaterEqual(len(objects), MIN_GIT_OBJECTS)
        entries = list(worktree.iterdir())
        self.assertGreaterEqual(len(entries), MIN_GIT_WORKTREE_ENTRIES)
        self.assertFalse([path for path in entries if path.name.startswith(
            ('.gitvane-agent-merge-', '.gitvane-agent-cleanup-'))])

    def run_git_faults(self, crash):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False)
            self.assertEqual(built.returncode, 0, built.stderr)
            baseline = root / 'baseline'
            worktree, _ = git_merge_fixture(baseline)
            environment = dict(os.environ)
            result = subprocess.run([str(program), str(baseline), 'merge-prebuilt'],
                                    env=environment, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assert_git_consistent(worktree)
            events = [line.split(':') for line in result.stderr.splitlines()
                      if line.startswith(FAULT_PREFIX)]
            self.assertGreaterEqual(len(events), MIN_MERGE_EVENTS)
            for _, sequence, operation in events:
                with self.subTest(sequence=sequence, operation=operation, crash=crash):
                    trial = root / f'trial-{sequence}'
                    worktree, _ = git_merge_fixture(trial)
                    fault_environment = dict(environment, NGG_TEST_FAULT=sequence)
                    if crash:
                        fault_environment['NGG_TEST_CRASH'] = '1'
                    result = subprocess.run([str(program), str(trial), 'merge-prebuilt'],
                                            env=fault_environment, capture_output=True,
                                            text=True, check=False)
                    if crash:
                        self.assertEqual(result.returncode, CRASH_EXIT, result.stderr)
                    else:
                        self.assertIn(result.returncode, (0, 1), result.stderr)
                    recovered = subprocess.run([str(program), str(trial), 'recover'],
                                               capture_output=True, text=True, check=False)
                    self.assertEqual(recovered.returncode, 0, recovered.stderr)
                    self.assert_git_consistent(worktree)
                    self.assertEqual((worktree / GIT_DIRECTORY / 'objects/pack/retained')
                                     .read_bytes(), b'existing object storage')

    def test_opaque_objects_survive_and_each_rename_syncs_its_parent(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False)
            self.assertEqual(built.returncode, 0, built.stderr)
            worktree, _ = git_merge_fixture(root)
            retained = worktree / GIT_DIRECTORY / 'objects/pack/retained'
            original = retained.stat()
            result = subprocess.run([str(program), str(root), 'merge-prebuilt'],
                                    env=dict(os.environ, NGG_TEST_OPAQUE_OBJECTS='1'),
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(retained.stat().st_ino, original.st_ino)
            self.assertEqual(retained.read_bytes(), b'existing object storage')
            self.assert_git_consistent(worktree)
            events = [line.split(':')[2] for line in result.stderr.splitlines()
                      if line.startswith(FAULT_PREFIX)]
            self.assertGreaterEqual(len(events), MIN_MERGE_EVENTS)
            renames = [index for index, operation in enumerate(events) if operation == 'rename']
            self.assertGreaterEqual(len(renames), MIN_MERGE_RENAMES)
            for index in renames:
                self.assertEqual(events[index + 1], 'fsync')

    def test_git_metadata_and_worktree_recover_after_each_merge_crash(self):
        self.run_git_faults(crash=True)

    def test_git_metadata_and_worktree_agree_after_each_merge_failure(self):
        self.run_git_faults(crash=False)

    def test_merge_preparation_copies_entries_without_shared_inodes(self):
        with tempfile.TemporaryDirectory() as directory:
            original, staged = staged_entry_fixture(Path(directory))
            files = [path for path in original.rglob('*') if path.is_file()]
            self.assertEqual(len(files), 3)
            for source in files:
                with self.subTest(path=source.relative_to(original)):
                    target = staged / source.relative_to(original)
                    before = source.stat()
                    after = target.stat()
                    self.assertEqual(before.st_nlink, 1)
                    self.assertEqual(after.st_nlink, 1)
                    self.assertNotEqual((before.st_dev, before.st_ino),
                                        (after.st_dev, after.st_ino))
                    self.assertEqual(before.st_mode, after.st_mode)
                    self.assertEqual((before.st_uid, before.st_gid),
                                     (after.st_uid, after.st_gid))
                    self.assertEqual(before.st_mtime_ns, after.st_mtime_ns)
                    self.assertEqual(source.read_bytes(), target.read_bytes())

    def test_guest_git_commit_merges_in_place_without_copying_objects(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            worktree = root / 'worktree'
            guest_gitdir = worktree / '.gitvane-guest-git'
            worktree.mkdir()
            (worktree / 'tracked.txt').write_text('original')
            existing = {}
            for prefix in ('aa', 'ab', 'ac'):
                folder = guest_gitdir / 'objects' / prefix
                folder.mkdir(parents=True)
                for index in range(4):
                    path = folder / f'object-{index}'
                    path.write_text(f'{prefix} object {index}')
                    existing[path] = (path.stat().st_ino, path.read_text())
            (guest_gitdir / 'HEAD').write_text('base head')
            self.assertGreaterEqual(len(existing), 12)
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore', 'guest-git-commit'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((worktree / 'tracked.txt').read_text(), 'replacement')
            self.assertEqual((guest_gitdir / 'HEAD').read_text(), 'committed head')
            self.assertEqual((guest_gitdir / 'objects/bb/new').read_text(), 'new object')
            for path, (inode, content) in existing.items():
                with self.subTest(path=path.relative_to(guest_gitdir)):
                    self.assertEqual(path.stat().st_ino, inode)
                    self.assertEqual(path.read_text(), content)
            objects = {path for path in (guest_gitdir / 'objects').rglob('*') if path.is_file()}
            self.assertEqual(objects, set(existing) | {guest_gitdir / 'objects/bb/new'})
            worktree_entries = list(worktree.iterdir())
            self.assertGreaterEqual(len(worktree_entries), 2)
            stages = [path.name for path in worktree_entries
                      if path.name.startswith(('.gitvane-agent-merge-',
                                               '.gitvane-agent-cleanup-',
                                               '.gitvane-agent-copy-'))]
            self.assertEqual(stages, [])

    def test_replaced_file_keeps_existing_owner(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore',
                                     'ownership-preserved'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'replacement')

    def test_new_entry_inherits_parent_owner_not_unmapped_uid(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore',
                                     'new-entry-inherits-parent-owner'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'worktree/created.txt').read_text(), 'new entry')

    def test_opaque_replacement_keeps_existing_owner(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'worktree/.git').write_text('gitdir: /host/gitdir\n')
            guest_gitdir = root / 'worktree/.gitvane-guest-git'
            guest_gitdir.mkdir()
            (guest_gitdir / 'HEAD').write_text('guest head')
            (guest_gitdir / 'objects').mkdir()
            (guest_gitdir / 'objects/keep').write_text('base object')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore',
                                     'opaque-ownership-preserved'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'replacement')
            self.assertEqual((root / 'worktree/.git').read_text(), 'gitdir: /host/gitdir\n')
            self.assertEqual((guest_gitdir / 'HEAD').read_text(), 'updated guest head')
            self.assertEqual((guest_gitdir / 'objects/keep').read_text(), 'base object')
            refused = subprocess.run([str(program), str(root), 'restore',
                                      'git-pointer-edit'],
                                     capture_output=True, text=True, check=False)
            self.assertEqual(refused.returncode, 0, refused.stderr)
            self.assertEqual((root / 'worktree/.git').read_text(), 'gitdir: /host/gitdir\n')
            refused_directory = subprocess.run([str(program), str(root), 'restore',
                                                'git-directory-replace'],
                                               capture_output=True, text=True, check=False)
            self.assertEqual(refused_directory.returncode, 0, refused_directory.stderr)
            self.assertEqual((guest_gitdir / 'HEAD').read_text(), 'updated guest head')

    def test_background_writer_stops_before_agent_overlay_merge(self):
        service = SERVICE.read_text()
        execute = service.split('static int execute(', 1)[1].split(
            'static int send_inbox_doorbell(', 1)[0]
        self.assertEqual(execute.count('merge_agent_overlay(cgroup, child)'), 2)
        self.assertNotIn('stop_task_cgroup(', execute)
        merge = service.split('static int merge_agent_overlay(', 1)[1].split(
            'static int task_memory_ceiling(', 1)[0]
        self.assertLess(merge.index('stop_task_cgroup(cgroup, &cgroup_step) == 0'),
                        merge.index('sync_agent_overlay(child)'))
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            cgroup = root / 'cgroup'
            cgroup.mkdir()
            (cgroup / 'cgroup.kill').write_text('')
            (cgroup / 'cgroup.events').write_text('populated 1\n')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore',
                                     'background-writer'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(),
                             'background edit')
            self.assertEqual((cgroup / 'cgroup.events').read_text(), 'populated 0\n')

    def test_template_boot_defers_scratch_mount_until_guest_task(self):
        image = IMAGE.read_text()
        runtime = image.split('  runtimeMount = pkgs.writeScript', 1)[1].split(
            '  init = pkgs.writeScript', 1)[0]
        boot = image.split('  init = pkgs.writeScript', 1)[1].split(
            '  startService = pkgs.writeScript', 1)[0]
        self.assertIn('mount -t ext4 /dev/vdb /scratch', runtime)
        self.assertIn('mount -t overlay overlay', runtime)
        self.assertLess(runtime.index('mkfs.ext4 -F -q /dev/vdb'),
                        runtime.index('${busybox}/bin/sync'))
        self.assertLess(runtime.index('${busybox}/bin/sync'),
                        runtime.index('mount -t ext4 /dev/vdb /scratch'))
        self.assertNotIn('/dev/vdb', boot)
        self.assertNotIn('store-overlay', boot)
        service = SERVICE.read_text()
        function = service.split('static int prepare_runtime_mount(void)', 1)[1].split(
            'static int serve_inbox_doorbell(', 1)[0]
        dispatch = service.split('static int serve_task(', 1)[1].split(
            'static int serve_listener(', 1)[0]
        self.assertIn('int mounted = prepare_runtime_mount();', dispatch)
        self.assertIn('int recovered = mounted == 0 ? recover_agent_overlays() : -1;',
                      dispatch)
        self.assertIn('"runtime mount failed" : "overlay recovery failed"', dispatch)
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            marker = root / 'runtime-ready'
            mount = root / 'runtime-mount'
            mount.write_text(f'#!/bin/sh\n: > "{marker}"\n')
            mount.chmod(0o700)
            program = root / 'mount-harness'
            source = '\n'.join((
                '#define _GNU_SOURCE',
                '#include <unistd.h>',
                '#include <sys/wait.h>',
                '#include <stdio.h>',
                f'#define RUNTIME_MOUNT_PROGRAM "{mount}"',
                f'#define RUNTIME_MOUNT_MARKER "{marker}"',
                'static int prepare_runtime_mount(void)' + function,
                'int main(void) {',
                '  if (access(RUNTIME_MOUNT_MARKER, F_OK) == 0) return 1;',
                '  if (prepare_runtime_mount() != 0) return 2;',
                '  if (access(RUNTIME_MOUNT_MARKER, F_OK) != 0) return 3;',
                '  if (unlink(RUNTIME_MOUNT_PROGRAM) != 0) return 4;',
                '  return prepare_runtime_mount() == 0 ? 0 : 5;',
                '}',
            ))
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=source, text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program)], capture_output=True,
                                    text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_restored_scratch_failure_reports_runtime_stage(self):
        image = IMAGE.read_text()
        offset = re.findall(r'  scratchMagicOffset = (\d+);', image)
        magic = re.findall(r'  scratchMagicHex = "([0-9a-f]+)";', image)
        self.assertEqual(len(offset), 1)
        self.assertEqual(len(magic), 1)
        offset = int(offset[0])
        magic_bytes = bytes.fromhex(magic[0])
        runtime = image.split('  runtimeMount = pkgs.writeScript', 1)[1].split(
            '  init = pkgs.writeScript', 1)[0]
        runtime = runtime.split('    step scratch-permissions', 1)[0]
        cases = ((False, True, 'scratch-format'),
                 (False, False, 'scratch-mount'),
                 (True, False, 'scratch-mount'))
        for formatted, fail_format, failed_stage in cases:
            with self.subTest(formatted=formatted, fail_format=fail_format), \
                    tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                disk = root / 'scratch.raw'
                contents = bytearray(offset + len(magic_bytes))
                if formatted:
                    contents[offset:offset + len(magic_bytes)] = magic_bytes
                disk.write_bytes(contents)
                marker = root / 'formatted'
                format_command = 'false' if fail_format else f'printf formatted > {marker}'
                script = runtime.replace('${busybox}/bin/dd', 'dd').replace(
                    '${busybox}/bin/od', 'od').replace('${busybox}/bin/tr', 'tr').replace(
                    'if=/dev/vdb', f'if={disk}').replace(
                    '${toString scratchMagicOffset}', str(offset)).replace(
                    '${scratchMagicHex}', magic[0]).replace(
                    '${pkgs.e2fsprogs}/bin/mkfs.ext4 -F -q /dev/vdb',
                    format_command).replace(
                    '${busybox}/bin/sync', 'true').replace(
                    '${busybox}/bin/mount -t ext4 /dev/vdb /scratch', 'false')
                result = subprocess.run(['/bin/sh'], input=script, text=True,
                                        capture_output=True, check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f'gitvane-runtime: failed at {failed_stage}', result.stderr)
                self.assertIn('scratch-restore' if formatted else 'scratch-format',
                              result.stdout)
                self.assertEqual(marker.exists(), not formatted and not fail_format)

    def test_setup_output_stays_isolated_and_agent_edit_survives_teardown(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree/.gitvane-setup-overlay').mkdir(parents=True)
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            (root / 'scratch').mkdir()
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root)], capture_output=True,
                                    text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'scratch/agent-setup-output/upper/installed.txt').read_text(),
                             'setup dependency')
            self.assertFalse((root / 'worktree/.gitvane-setup-overlay/installed.txt').exists())
            self.assertFalse((root / 'worktree/installed.txt').exists())
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'agent edit')
            self.assertEqual((root / 'worktree/agent-edit.txt').read_text(), 'new file')

    def test_restored_setup_prepares_fresh_mount_and_reaches_agent(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue((root / 'scratch/agent-setup-output/work').is_dir())
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'restored agent edit')
            self.assertEqual((root / 'worktree/agent-edit.txt').read_text(), 'restored new file')
            self.assertFalse((root / 'worktree/installed.txt').exists())

    def test_long_agent_symlink_survives_overlay_teardown(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            target = '../' * 100 + 'target'
            self.assertGreaterEqual(len(target), 256)
            result = subprocess.run([str(program), str(root), 'restore', target],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').readlink().as_posix(), target)

    def test_failed_agent_copy_preserves_tracked_file(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            for failure in ('copy-read-failure', 'copy-write-failure'):
                with self.subTest(failure=failure):
                    (root / 'worktree/tracked.txt').write_text('original')
                    result = subprocess.run([str(program), str(root), 'restore', failure],
                                            capture_output=True, text=True, check=False)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'original')
                    self.assertEqual({path.name for path in (root / 'worktree').iterdir()},
                                     {'tracked.txt'})

    def test_failed_agent_merge_preserves_replaced_entries(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            for failure in ('symlink-create-failure', 'directory-open-failure',
                            'opaque-copy-failure'):
                with self.subTest(failure=failure):
                    (root / 'worktree/tracked.txt').write_text('original')
                    result = subprocess.run([str(program), str(root), 'restore', failure],
                                            capture_output=True, text=True, check=False)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'original')
                    self.assertEqual({path.name for path in (root / 'worktree').iterdir()},
                                     {'tracked.txt'})

    def test_failed_agent_commit_rolls_back_prior_entries(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('first original')
            (root / 'worktree/other.txt').write_text('second original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore',
                                     'commit-install-failure'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'first original')
            self.assertEqual((root / 'worktree/other.txt').read_text(), 'second original')
            self.assertEqual({path.name for path in (root / 'worktree').iterdir()},
                             {'tracked.txt', 'other.txt'})
            self.assertEqual(len(list((upper.parent).glob('agent-*'))), 1)

    def test_failed_commit_and_rollback_retains_recovery_sources(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('first original')
            (root / 'worktree/other.txt').write_text('second original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore',
                                     'commit-rollback-failure'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            agents = list(upper.parent.glob('agent-*'))
            self.assertEqual(len(agents), 1)
            self.assertEqual((agents[0] / 'upper/tracked.txt').read_text(), 'replacement')
            stages = list((root / 'worktree').glob('.gitvane-agent-merge-*'))
            self.assertEqual(len(stages), 1)
            self.assertEqual((stages[0] / 'old/tracked.txt').read_text(),
                             'first original')
            self.assertEqual((stages[0] / 'old/other.txt').read_text(),
                             'second original')
            service = SERVICE.read_text().split('static int execute(', 1)[1].split(
                'static int send_inbox_doorbell(', 1)[0].split('if (budget.dropped > 0)', 1)[1]
            self.assertLess(service.index('merge_agent_overlay(cgroup, child)'),
                            service.index('uint8_t terminal['))
            self.assertIn('residue(cgroup) || merge_result != 0', service)

    def test_guest_crash_recovers_partial_merge_before_next_task(self):
        service = SERVICE.read_text()
        listener = service.split('static int serve_listener(', 1)[1].split('int main(', 1)[0]
        task = service.split('static int serve_task(', 1)[1].split(
            'static int serve_listener(', 1)[0]
        self.assertIn('int recovered = recover_agent_overlays();', listener)
        self.assertIn('if (recovered != 0) { close(listener); return 1; }', listener)
        self.assertLess(listener.index('int recovered = recover_agent_overlays();'),
                        listener.index('close(active_channel); active_channel = -1;'))
        self.assertLess(listener.index('if (recovered != 0) { close(listener); return 1; }'),
                        listener.index('struct pollfd incoming[2]'))
        self.assertIn('int recovered = mounted == 0 ? recover_agent_overlays() : -1;', task)
        self.assertIn('if (mounted != 0 || recovered != 0)', task)
        self.assertLess(task.index('recover_agent_overlays()'),
                        task.index('access(task->program'))
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('first original')
            (root / 'worktree/other.txt').write_text('second original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            crashed = subprocess.run([str(program), str(root), 'restore',
                                      'crash-first-install'],
                                     capture_output=True, text=True, check=False)
            self.assertEqual(crashed.returncode, 77, crashed.stderr)
            before = [(root / 'worktree/tracked.txt').read_text(),
                      (root / 'worktree/other.txt').read_text()]
            self.assertEqual(before.count('replacement'), 1)
            stages = list((root / 'worktree').glob('.gitvane-agent-merge-*'))
            self.assertEqual(len(stages), 1)
            self.assertTrue((stages[0] / 'ready').is_file())
            recovered = subprocess.run([str(program), str(root), 'recover'],
                                       capture_output=True, text=True, check=False)
            self.assertEqual(recovered.returncode, 0, recovered.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'replacement')
            self.assertEqual((root / 'worktree/other.txt').read_text(), 'replacement')
            self.assertEqual(len(list((root / 'worktree').glob('.gitvane-agent-merge-*'))), 0)
            again = subprocess.run([str(program), str(root), 'recover'],
                                   capture_output=True, text=True, check=False)
            self.assertEqual(again.returncode, 0, again.stderr)

    def test_interrupted_stage_cleanup_is_safe_to_resume(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            incomplete = subprocess.run([str(program), str(root), 'restore',
                                         'stage-cleanup-failure'],
                                        capture_output=True, text=True, check=False)
            self.assertEqual(incomplete.returncode, 0, incomplete.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'replacement')
            cleanup = list((root / 'worktree').glob('.gitvane-agent-cleanup-*'))
            self.assertEqual(len(cleanup), 1)
            resumed = subprocess.run([str(program), str(root), 'recover'],
                                     capture_output=True, text=True, check=False)
            self.assertEqual(resumed.returncode, 0, resumed.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'replacement')
            self.assertEqual(len(list((root / 'worktree').glob('.gitvane-agent-cleanup-*'))), 0)

    def test_cleanup_recovers_crash_after_building_marker_removal(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            crashed = subprocess.run([str(program), str(root), 'restore',
                                      'crash-after-building-unlink'],
                                     capture_output=True, text=True, check=False)
            self.assertEqual(crashed.returncode, 77, crashed.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'replacement')
            cleanup = list((root / 'worktree').glob('.gitvane-agent-cleanup-*'))
            self.assertEqual(len(cleanup), 1)
            self.assertEqual(list(cleanup[0].iterdir()), [])
            recovered = subprocess.run([str(program), str(root), 'recover'],
                                       capture_output=True, text=True, check=False)
            self.assertEqual(recovered.returncode, 0, recovered.stderr)
            self.assertEqual(len(list((root / 'worktree').glob('.gitvane-agent-cleanup-*'))), 0)
            again = subprocess.run([str(program), str(root), 'recover'],
                                   capture_output=True, text=True, check=False)
            self.assertEqual(again.returncode, 0, again.stderr)

    def test_agent_cleanup_directory_cannot_be_committed_as_a_stage(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore',
                                     'agent-cleanup-directory'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            agents = list(upper.parent.glob('agent-*'))
            self.assertEqual(len(agents), 1)
            self.assertEqual((agents[0] / 'upper/.gitvane-agent-cleanup-payload'
                              / 'important.txt').read_text(), 'agent data')
            self.assertFalse((root / 'worktree/.gitvane-agent-cleanup-payload').exists())

    def test_recovery_preserves_unmarked_cleanup_directory(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cleanup = root / 'worktree/.gitvane-agent-cleanup-payload'
            cleanup.mkdir(parents=True, mode=0o700)
            (cleanup / 'important.txt').write_text('agent data')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            recovered = subprocess.run([str(program), str(root), 'recover'],
                                       capture_output=True, text=True, check=False)
            self.assertEqual(recovered.returncode, 0, recovered.stderr)
            self.assertEqual((cleanup / 'important.txt').read_text(), 'agent data')

    def test_post_commit_cleanup_failure_reports_residue_without_failing_edits(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper / 'installed.txt').write_text('setup dependency')
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore',
                                     'cleanup-failure'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'replacement')
            agents = list(upper.parent.glob('agent-*'))
            self.assertEqual(len(agents), 1)
            service = SERVICE.read_text().split('static int execute(', 1)[1].split(
                'static int send_inbox_doorbell(', 1)[0]
            self.assertNotIn('if (merge_result < 0) { code = 126; }', service)
            self.assertIn('merge_result = merge_agent_overlay(cgroup, child);', service)
            self.assertIn('residue(cgroup) || merge_result != 0', service)

    def test_restored_setup_without_recorded_output_refuses_agent(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'worktree/tracked.txt').write_text('original')
            (root / 'run/gitvane').mkdir(parents=True)
            output = root / 'scratch/agent-setup-output'
            output.mkdir(parents=True, mode=0o700)
            (output / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program), str(root), 'restore'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 61, result.stderr)
            self.assertEqual((root / 'worktree/tracked.txt').read_text(), 'original')


if __name__ == '__main__':
    unittest.main()
