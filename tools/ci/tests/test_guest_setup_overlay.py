import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
IMAGE = ROOT / 'nix/agent-guest-image.nix'
PROFILE_CONTROL = ROOT / 'nix/guest-profile-control.h'


def setup_harness_source():
    service = SERVICE.read_text()
    profile_control = PROFILE_CONTROL.read_text()
    start = service.index('static int prepare_setup_output_directory(')
    end = service.index('static int task_memory_ceiling(', start)
    setup = service[start:end]
    defines = '\n'.join(line for line in (profile_control + '\n' + service).splitlines()
                        if line.startswith(('#define TASK_ROOT ', '#define SETUP_STAGE_NAME ',
                                            '#define PROFILE_NONCE_BYTES ',
                                            '#define CONFLICT_BUNDLE_ENV ',
                                            '#define CONFLICT_BUNDLE_PREFIX ',
                                            '#define CONFLICT_BUNDLE_SUFFIX ',
                                            '#define CONFLICT_BUNDLE_NONCE_HEX_BYTES ',
                                            '#define CAPABILITY_WORD_BITS ',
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
                                            '#define SETUP_COPY_BYTES ',
                                            '#define SETUP_DIRECTORY_MODE ',
                                            '#define SETUP_PERMISSION_BITS ',
                                            '#define SETUP_PRESERVED_MODE_BITS ',
                                            '#define SETUP_DEPENDENCY_ROOT ',
                                            '#define SETUP_OVERLAY_OPTIONS_BYTES ',
                                            '#define SETUP_STAGE_PATH_BYTES ',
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
#ifndef __APPLE__
#include <linux/capability.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#else
#define PR_CAPBSET_DROP 1
#define PR_SET_NO_NEW_PRIVS 2
#define CAP_SYS_ADMIN 21
#define CAP_SYS_PTRACE 19
#define _LINUX_CAPABILITY_VERSION_3 0x20080522
#define _LINUX_CAPABILITY_U32S_3 2
#define SYS_capget 1
#define SYS_capset 2
struct __user_cap_header_struct { unsigned version; int pid; };
struct __user_cap_data_struct { unsigned effective; unsigned permitted; unsigned inheritable; };
#endif
#define CLONE_NEWNS 1
#define MS_REC 2
#define MS_PRIVATE 4
#define MS_BIND 8
#define MS_REMOUNT 16
#define MS_RDONLY 32
#define MS_NODEV 64
#define MS_NOSUID 128
#define MS_NOEXEC 256
#define PREVIEW_UID getuid()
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
static int bundle_descriptor = -1;
static int saw_bundle_bind;
static int saw_bundle_readonly;
static int saw_capability_drop;
static int fail_bundle_bind;
static int fail_bundle_remount;
static int fail_bundle_capability;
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
static int fake_prctl(int option, ...)
{
    if (fail_bundle_capability) { errno = EPERM; return -1; }
    if (option == PR_CAPBSET_DROP || option == PR_SET_NO_NEW_PRIVS) {
        saw_capability_drop++;
        return 0;
    }
    return -1;
}
static long fake_syscall(long number, ...)
{
    va_list arguments;
    va_start(arguments, number);
    struct __user_cap_header_struct *header = va_arg(arguments,
        struct __user_cap_header_struct *);
    struct __user_cap_data_struct *capabilities = va_arg(arguments,
        struct __user_cap_data_struct *);
    va_end(arguments);
    if (header == NULL || capabilities == NULL) { return -1; }
    if (number == SYS_capget) {
        memset(capabilities, 0xff,
            sizeof(*capabilities) * _LINUX_CAPABILITY_U32S_3);
        return 0;
    }
    if (number == SYS_capset) {
        unsigned admin = 1U << (CAP_SYS_ADMIN % CAPABILITY_WORD_BITS);
        unsigned ptrace = 1U << (CAP_SYS_PTRACE % CAPABILITY_WORD_BITS);
        unsigned index = CAP_SYS_ADMIN / CAPABILITY_WORD_BITS;
        return (capabilities[index].effective | capabilities[index].permitted
            | capabilities[index].inheritable) & (admin | ptrace) ? -1 : 0;
    }
    return -1;
}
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
    if (descriptor >= 0 && strncmp(path, CONFLICT_BUNDLE_PREFIX,
            sizeof(CONFLICT_BUNDLE_PREFIX) - 1) == 0) {
        bundle_descriptor = descriptor;
    }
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
    if (strncmp(target, CONFLICT_BUNDLE_PREFIX,
            sizeof(CONFLICT_BUNDLE_PREFIX) - 1) == 0) {
        if (source != NULL && flags == MS_BIND) {
            int descriptor = -1;
            char host[4096];
            struct stat held;
            struct stat named;
            if (sscanf(source, "/proc/self/fd/%d", &descriptor) != 1
                || descriptor != bundle_descriptor
                || mapped_path(target, host, sizeof(host)) != 0
                || fstat(descriptor, &held) != 0 || stat(host, &named) != 0
                || held.st_dev != named.st_dev || held.st_ino != named.st_ino) {
                return -1;
            }
            saw_bundle_bind++;
            return fail_bundle_bind ? -1 : 0;
        }
        if (source == NULL && flags == (MS_BIND | MS_REMOUNT | MS_RDONLY
                | MS_NOSUID | MS_NODEV | MS_NOEXEC) && saw_bundle_bind == 1) {
            saw_bundle_readonly++;
            return fail_bundle_remount ? -1 : 0;
        }
        return -1;
    }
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
#define open fake_open
#define fopen fake_fopen
#define mkdir fake_mkdir
#define fchown fake_fchown
#define fstatat fake_fstatat
#define unshare fake_unshare
#define mount fake_mount
#define fgetxattr fake_fgetxattr
#define read fake_read
#define write fake_write
#define symlinkat fake_symlinkat
#define openat fake_openat
#define renameat fake_renameat
#define unlinkat fake_unlinkat
#define prctl fake_prctl
#define syscall fake_syscall
''', setup, r'''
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
#undef prctl
#undef syscall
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
    if (argc == 3 && strcmp(argv[2], "bundle-absent") == 0) {
        struct task agent = { .environment = { NULL }, .agent_setup_overlay = 1 };
        return prepare_agent_workspace(&agent) == 0 && saw_overlay == 1
            && saw_bundle_bind == 0 && saw_bundle_readonly == 0
            && saw_capability_drop == 0 ? 0 : 82;
    }
    if (argc == 3 && strncmp(argv[2], "bundle", sizeof("bundle") - 1) == 0) {
        char environment[sizeof(CONFLICT_BUNDLE_ENV "=" CONFLICT_BUNDLE_PREFIX)
            + CONFLICT_BUNDLE_NONCE_HEX_BYTES + sizeof(CONFLICT_BUNDLE_SUFFIX)];
        char nonce[CONFLICT_BUNDLE_NONCE_HEX_BYTES + 1];
        memset(nonce, 'a', CONFLICT_BUNDLE_NONCE_HEX_BYTES);
        nonce[CONFLICT_BUNDLE_NONCE_HEX_BYTES] = 0;
        if (snprintf(environment, sizeof(environment), CONFLICT_BUNDLE_ENV "="
                CONFLICT_BUNDLE_PREFIX "%s" CONFLICT_BUNDLE_SUFFIX, nonce)
                >= (int)sizeof(environment)) { return 80; }
        struct task agent = { .environment = { environment, NULL },
            .agent_setup_overlay = 1 };
        fail_bundle_bind = strcmp(argv[2], "bundle-bind-failure") == 0;
        fail_bundle_remount = strcmp(argv[2], "bundle-remount-failure") == 0;
        fail_bundle_capability = strcmp(argv[2], "bundle-capability-failure") == 0;
        int result = prepare_agent_workspace(&agent);
        int success = strcmp(argv[2], "bundle") == 0;
        if ((result == 0) != success || saw_overlay != 1
            || saw_bundle_bind != 1
            || saw_bundle_readonly != (fail_bundle_bind ? 0 : 1)
            || saw_capability_drop != (success ? 3 : 0)) { return 81; }
        return 0;
    }
    if (argc == 3 && strcmp(argv[2], "recover") == 0) {
        return recover_agent_overlays() == 0 ? 0 : 70;
    }
    if (argc >= 3 && strcmp(argv[2], "restore") == 0) {
        struct task agent = { .agent_setup_overlay = 1 };
        if (prepare_agent_workspace(&agent) != 0) { return 61; }
        if (mount_namespace != 1 || saw_overlay != 1 || saw_bundle_bind != 0
            || saw_bundle_readonly != 0 || saw_capability_drop != 0) { return 62; }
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
                int stopped = length > 0 && (size_t)length < sizeof(cgroup)
                    && stop_task_cgroup(cgroup) == 0;
                if (background_writer > 0) {
                    kill(background_writer, SIGKILL);
                    waitpid(background_writer, NULL, 0);
                    return 69;
                }
                if (!stopped || sync_agent_overlay(getpid()) != 0) { return 69; }
                return 0;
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


class GuestSetupOverlayTests(unittest.TestCase):
    def test_conflict_bundle_is_descriptor_bound_readonly_and_fail_closed(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'worktree').mkdir()
            (root / 'run/gitvane').mkdir(parents=True)
            upper = root / 'scratch/agent-setup-output/upper'
            upper.mkdir(parents=True, mode=0o700)
            upper.parent.chmod(0o700)
            (upper.parent / 'complete').write_text('1')
            program = root / 'overlay-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=setup_harness_source(), text=True, capture_output=True,
                check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            bundle = root / 'worktree' / ('.gitvane-conflict-bundle-'
                                           + 'a' * 64 + '.json')
            bundle.write_text('{"conflicts":[]}')
            cases = ('bundle', 'bundle-bind-failure', 'bundle-remount-failure',
                     'bundle-capability-failure', 'bundle-absent')
            executed = []
            for case in cases:
                with self.subTest(case=case):
                    result = subprocess.run([str(program), str(root), case],
                                            capture_output=True, text=True,
                                            check=False)
                    executed.append(result)
                    self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(len(executed), 5)
            self.assertEqual(bundle.read_text(), '{"conflicts":[]}')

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
        self.assertEqual(execute.count('stop_task_cgroup(cgroup)'), 2)
        self.assertLess(execute.index('stop_task_cgroup(cgroup)'),
                        execute.index('sync_agent_overlay(child)'))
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
                'static int send_inbox_doorbell(', 1)[0].split('if (dropped > 0)', 1)[1]
            self.assertLess(service.index('sync_agent_overlay(child)'),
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
            self.assertIn('if (merge_result < 0) { code = 126; }', service)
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
