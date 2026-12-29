#include <errno.h>
#include <stddef.h>
#include <poll.h>
#include <stdint.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/resource.h>
#include <sys/sysinfo.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <fcntl.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <sys/mount.h>
#include <sys/mman.h>
#include <sys/xattr.h>
#include <sched.h>
#include <dirent.h>
#include <grp.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include <linux/vm_sockets.h>
#include <linux/capability.h>
#include <linux/securebits.h>
#include <sys/syscall.h>

#define TASK_PORT 1024
#define MAX_REQUEST_BYTES 524288
#define MAX_INPUT_BYTES 262144
#define MAX_OUTPUT_BYTES 1048576
#define OUTPUT_CHUNK_BYTES 16384
#define OUTPUT_STREAM_COUNT 2
#define STDOUT_FRAME_KIND 1
#define STDERR_FRAME_KIND 2
#define OUTPUT_KEEP 0
#define OUTPUT_SEND 1
#define OUTPUT_DROP 2
#define OUTPUT_WRITE_CHUNK_BYTES 4096
#define FRAME_PREFIX_BYTES 4
#define MAX_ARGUMENTS 64
#define MAX_ENVIRONMENT 64
#define MAX_VALUE_BYTES 4096
#define HEADER_BYTES 20
#define CLI_HEADER_BYTES 22
#define BUNDLE_LENGTH_BYTES 8
#define BUNDLE_HEADER_BYTES (CLI_HEADER_BYTES + BUNDLE_LENGTH_BYTES + MOUNT_SHA256_BYTES)
#define BUNDLE_REFUSAL_FRAME "BND1"
#define BUNDLE_REFUSAL_BYTES (sizeof(BUNDLE_REFUSAL_FRAME) - 1 + BUNDLE_LENGTH_BYTES + MOUNT_SHA256_BYTES)
#define BUNDLE_COPY_BYTES 65536
#define REQUEST_MAGIC "GVT1"
#define CLI_REQUEST_MAGIC "GVT2"
#define BUNDLE_REQUEST_MAGIC "GVT3"
#define MAX_PROCESS_CAP 4096
#define PROCESS_CAP_OFFSET 17
#define PREVIEW_FLAG_OFFSET 19
#define CLI_CLAUDE_PROGRAM "/bin/claude"
#define CLI_CODEX_PROGRAM "/bin/codex"
#define CLI_ANTIGRAVITY_PROGRAM "/bin/agy"
#define ACCOUNT_DEVICE "/dev/vdj"
#define ACCOUNT_LAUNCHER "/etc/gitvane/account-launch.py"
#define ACCOUNT_LAUNCHER_ARGUMENTS 3
#define PYTHON_PROGRAM "/bin/python3"
#define MAX_RESUME_SESSION_BYTES 256
#define RESUME_ARGUMENTS 2
#define MAX_OUTPUT_UPDATES 256
#define RESERVED_OUTPUT_UPDATES 2
#define MIN_OUTPUT_UPDATES 68
#define MAX_RUNTIME_MS (24U * 60U * 60U * 1000U)
#define POLL_INTERVAL_MS 100
#define ACK_TIMEOUT_MS 10000
#define BUNDLE_SNAPSHOT_BYTES_PER_SECOND (1024ULL * 1024ULL)
#define REQUEST_READ_DEADLINE_MS 2000
#define LAUNCH_RETRY_WINDOW_MS 2000
#define OUTPUT_FRAME_DRAIN_MS 1000
#define TRUNCATION_FRAME_DRAIN_MS 1000
#define TERMINAL_FRAME_DRAIN_MS 1000
#define TERMINAL_EXPIRY_SIGNAL_MS 1000
#define TIMEOUT_FRAME_KIND 5
#define EXIT_FRAME_KIND 3
#define EXIT_FRAME_BYTES 6
#define TASK_CLEANUP_FAILURE_MARKER 0
#define ACK_FRAME "ACK1"
#define ACK_FRAME_BYTES (sizeof(ACK_FRAME) - 1)
#define UNAVAILABLE_FRAME "UNA1"
#define UNAVAILABLE_FRAME_BYTES (sizeof(UNAVAILABLE_FRAME) - 1)
#define OVERLAY_FAILED_FRAME "MNT1"
#define OVERLAY_FAILED_FRAME_BYTES (sizeof(OVERLAY_FAILED_FRAME) - 1)
#define DISPATCH_FAILED_FRAME "LCH1"
#define DISPATCH_FAILED_FRAME_BYTES (sizeof(DISPATCH_FAILED_FRAME) - 1)
#define BUSY_FRAME "BUS1"
#define BUSY_FRAME_BYTES (sizeof(BUSY_FRAME) - 1)
#define CANCEL_FRAME "\0\0\0\004CAN1"
#define CANCEL_FRAME_BYTES (sizeof(CANCEL_FRAME) - 1)
#define TASK_STREAM_COUNT 5
#define CONTROL_STREAM_INDEX 3
#define INPUT_STREAM_INDEX 4
#define INPUT_PACKET_DATA 1
#define INPUT_PACKET_CLOSE 2
#define INPUT_PACKET_BYTES 4096
#define MILLISECONDS_PER_SECOND 1000
#define NANOSECONDS_PER_MILLISECOND 1000000
#define FRAME_TIMEOUT 1
#define OUTPUT_TIMEOUT 2
#define FRAME_PARTIAL_TIMEOUT 3
#define TASK_ROOT "/worktree"
#define CONFLICT_BUNDLE_ENV "GITVANE_CONFLICT_BUNDLE_PATH"
#define CONFLICT_BUNDLE_PREFIX TASK_ROOT "/.gitvane-conflict-bundle-"
#define CONFLICT_BUNDLE_SUFFIX ".json"
#define CONFLICT_BUNDLE_NONCE_HEX_BYTES (PROFILE_NONCE_BYTES * 2)
#define STAGED_CONFLICT_BUNDLE_MODE 0444
#define BUNDLE_SNAPSHOT_NAME "conflict-bundle"
#define BUNDLE_SNAPSHOT_MODE 0600
#define STAGED_BUNDLE_MISSING -1
#define STAGED_BUNDLE_OPEN_FAILED -2
#define STAGED_BUNDLE_MISMATCH -3
#define BUNDLE_STEP_UNEXPECTED_FILE "unexpected open failure"
#define BUNDLE_STEP_UNANNOUNCED "file without announcement"
#define BUNDLE_STEP_FSTAT "fstat"
#define BUNDLE_STEP_NOT_REGULAR "not regular or linked"
#define BUNDLE_STEP_NEGATIVE_SIZE "negative size"
#define BUNDLE_STEP_MODE "mode (errno is mode bits)"
#define BUNDLE_STEP_SNAPSHOT_OPEN "snapshot open"
#define BUNDLE_STEP_READ "read"
#define BUNDLE_STEP_FADVISE_SOURCE "fadvise source"
#define BUNDLE_STEP_WRITE "snapshot write"
#define BUNDLE_STEP_FDATASYNC "fdatasync"
#define BUNDLE_STEP_FADVISE_SNAPSHOT "fadvise snapshot"
#define BUNDLE_STEP_CLOSE_SOURCE "close source"
#define BUNDLE_STEP_FCHMOD "fchmod"
#define BUNDLE_STEP_FSYNC "fsync"
#define BUNDLE_STEP_SNAPSHOT_PATH "snapshot path"
#define BUNDLE_STEP_CLOSE_SNAPSHOT "close snapshot"
#define BUNDLE_STEP_BIND_SOURCE "bind source"
#define BUNDLE_STEP_BIND_TARGET "bind target"
#define BUNDLE_STEP_BIND "bind mount"
#define BUNDLE_STEP_REMOUNT "read-only remount"
#define BUNDLE_STEP_SNAPSHOT_UNLINK "snapshot unlink"
#define CAPABILITY_STEP_SECUREBITS "securebits"
#define CAPABILITY_STEP_NO_NEW_PRIVS "no new privileges"
#define CAPABILITY_STEP_CAPSET "capset"
#define CAPABILITY_STEP_AMBIENT "ambient raise"
#define SETUP_STAGE_NAME "GITVANE_SETUP_STAGE"
#define SETUP_STAGE_PREFIX ".gitvane-setup-"
#define SETUP_OUTPUT_DIRECTORY "/scratch/agent-setup-output"
#define SETUP_OUTPUT_TMP "/scratch/agent-setup-output/tmp"
#define SETUP_OUTPUT_UPPER "/scratch/agent-setup-output/upper"
#define SETUP_OUTPUT_WORK "/scratch/agent-setup-output/work"
#define SETUP_COMPLETE_MARKER "/scratch/agent-setup-output/complete"
#define SETUP_COMPLETE_VALUE '1'
#define SETUP_AGENT_NAME_PREFIX "agent-"
#define SETUP_AGENT_PREFIX SETUP_OUTPUT_DIRECTORY "/" SETUP_AGENT_NAME_PREFIX
#define SETUP_AGENT_UPPER "upper"
#define SETUP_AGENT_WORK "work"
#define SETUP_AGENT_GIT_LOWER "git-lower"
#define GUEST_GIT_DIRECTORY ".gitvane-guest-git"
#define GUEST_GIT_FILE "gitdir: /worktree/.gitvane-guest-git\n"
#define GUEST_GIT_OBJECTS "objects"
#define GUEST_GIT_CONFIG_COUNT "1"
#define GUEST_GIT_SAFE_KEY "safe.directory"
#define GUEST_GIT_SAFE_VALUE TASK_ROOT
#define SETUP_COPY_BYTES 65536
#define SETUP_COPY_STAGE_PREFIX ".gitvane-agent-copy-"
#define SETUP_MERGE_STAGE_PREFIX ".gitvane-agent-merge-"
#define SETUP_CLEANUP_STAGE_PREFIX ".gitvane-agent-cleanup-"
#define SETUP_MERGE_NEXT "next"
#define SETUP_MERGE_OLD "old"
#define SETUP_MERGE_INSTALL "install"
#define SETUP_MERGE_DELETE "delete"
#define SETUP_MERGE_BUILDING "building"
#define SETUP_MERGE_READY "ready"
#define SETUP_MERGE_SETTLED "settled"
#define SETUP_COPY_STAGE_MODE 0600
#define SETUP_DIRECTORY_MODE 0700
#define SETUP_PERMISSION_BITS 0777
#define SETUP_PRESERVED_MODE_BITS 07777
#define RUNTIME_MOUNT_PROGRAM "/etc/gitvane/runtime-mount"
#define RUNTIME_MOUNT_MARKER "/run/gitvane/runtime-ready"
#define SETUP_OVERLAY_OPTIONS_BYTES 512
#define SETUP_STAGE_PATH_BYTES 256
#define OVERLAY_FAILURE_ENTRY_BYTES 64
#define OVERLAY_FAILURE_PRINTABLE_FIRST 0x21
#define OVERLAY_FAILURE_PRINTABLE_LAST 0x7e
#define OVERLAY_FAILURE_MASK '?'
#define OVERLAY_FAILURE_UNRECORDED "unrecorded"
#define OVERLAY_FAILURE_NO_ENTRY "-"
#define WORKSPACE_PREVIEW 1
#define WORKSPACE_SETUP 2
#define WORKSPACE_AGENT_OVERLAY 3
#define WORKSPACE_AGENT_GIT 4
#define PREVIEW_ROOT "/scratch"
#define PREVIEW_MARKER "/run/gitvane/preview-initialized"
#define PREVIEW_COPY_PROGRAM "/bin/cp"
#define PREVIEW_CHOWN_PROGRAM "/bin/chown"
#define TASK_CGROUP_PREFIX "/sys/fs/cgroup/gitvane-task-"
#define TASK_CGROUP_PATH_BYTES 128
#define TASK_CGROUP_SETTLE_MS 1000
#define PROCESS_CAP_EXIT_CODE 125
#define PROFILE_IDENTITY_BYTES (PROFILE_SESSION_BYTES + PROFILE_NONCE_BYTES)
#define PROFILE_REPLY_BYTES (PROFILE_FRAME_METADATA_BYTES + sizeof(PROFILE_INSTALLED) \
    + sizeof(PROFILE_CLAUDE) - 2)

struct profile_state {
    uint8_t identity[PROFILE_IDENTITY_BYTES];
    const char *cli;
    const char *file;
    int directory;
    int installed;
    int handshaken;
    int capability_received;
};

#define SESSION_ROOT "/worktree"
#define SESSION_FILESYSTEM "virtiofs"
#define SESSION_SHARE_TAG "gitvane-worktree"
#ifndef SESSION_MOUNTINFO
#define SESSION_MOUNTINFO "/proc/self/mountinfo"
#endif
#define SESSION_MOUNTINFO_LINE_BYTES 4096
#define SESSION_CHALLENGE_PREFIX ".gitvane-share-"
#define SESSION_ID_BYTES PROFILE_SESSION_BYTES
#define SESSION_NONCE_BYTES PROFILE_NONCE_BYTES
#define SESSION_CHALLENGE_HEX_BYTES (SESSION_NONCE_BYTES * 2)
#define SESSION_OUTPUT_REGISTRATION "output"
#define SESSION_READY_MESSAGE "gitvane-service: session ready\n"
#define report_step_to(channel, step) dprintf((channel), "gitvane-service: task %s\n", (step))
#define report_step(step) report_step_to(STDERR_FILENO, (step))
#define report_exit(code) fprintf(stderr, "gitvane-service: task exit status %d\n", (code))

#define TASK_MEMORY_MIN_RESERVE_BYTES (128ULL * 1024ULL * 1024ULL)
#define TASK_MEMORY_RESERVE_DIVISOR 4ULL

struct task {
    const char *program;
    char *arguments[MAX_ARGUMENTS + 2];
    char *environment[MAX_ENVIRONMENT + 1];
    uint8_t *input;
    uint32_t input_length;
    uint32_t runtime_ms;
    uint16_t output_updates;
    uint16_t max_processes;
    uint8_t preview;
    uint8_t setup;
    uint8_t agent_overlay;
    uint8_t agent_setup_overlay;
    uint8_t bundle_present;
    uint64_t bundle_expected_bytes;
    uint8_t bundle_expected_sha256[MOUNT_SHA256_BYTES];
};

static uint16_t number16(const uint8_t *bytes)
{
    return (uint16_t)(((uint16_t)bytes[0] << 8) | bytes[1]);
}

static uint32_t number32(const uint8_t *bytes)
{
    return ((uint32_t)bytes[0] << 24) | ((uint32_t)bytes[1] << 16)
        | ((uint32_t)bytes[2] << 8) | bytes[3];
}

static void put32(uint8_t *bytes, uint32_t value)
{
    bytes[0] = (uint8_t)(value >> 24);
    bytes[1] = (uint8_t)(value >> 16);
    bytes[2] = (uint8_t)(value >> 8);
    bytes[3] = (uint8_t)value;
}

static uint64_t number64(const uint8_t *bytes)
{
    uint64_t value = 0;
    for (size_t index = 0; index < PROFILE_SEQUENCE_BYTES; index++) {
        value = (value << 8) | bytes[index];
    }
    return value;
}

static void put64(uint8_t *bytes, uint64_t value)
{
    for (size_t index = 0; index < PROFILE_SEQUENCE_BYTES; index++) {
        bytes[PROFILE_SEQUENCE_BYTES - 1 - index] = (uint8_t)(value >> (index * 8));
    }
}

static void wipe_bytes(void *data, size_t length)
{
    volatile uint8_t *bytes = data;
    for (size_t index = 0; index < length; index++) { bytes[index] = 0; }
}

static int monotonic_ms(uint64_t *millis);

static int read_all_until(int fd, void *buffer, size_t length,
    uint64_t deadline_ms)
{
    uint8_t *bytes = buffer;
    for (size_t offset = 0; offset < length;) {
        uint64_t now_ms;
        if (monotonic_ms(&now_ms) != 0 || now_ms >= deadline_ms) { return -1; }
        int wait_ms = (int)(deadline_ms - now_ms < POLL_INTERVAL_MS
            ? deadline_ms - now_ms : POLL_INTERVAL_MS);
        struct pollfd stream = { .fd = fd, .events = POLLIN };
        int ready = poll(&stream, 1, wait_ms);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0 || stream.revents & (POLLERR | POLLNVAL)) { return -1; }
        if (ready == 0 || !(stream.revents & (POLLIN | POLLHUP))) { continue; }
        if (monotonic_ms(&now_ms) != 0 || now_ms >= deadline_ms) { return -1; }
        ssize_t count = recv(fd, bytes + offset, length - offset, MSG_DONTWAIT);
        if (count > 0) { offset += (size_t)count; continue; }
        if (count < 0 && (errno == EINTR || errno == EAGAIN
            || errno == EWOULDBLOCK)) { continue; }
        return -1;
    }
    uint64_t now_ms;
    return monotonic_ms(&now_ms) == 0 && now_ms < deadline_ms ? 0 : -1;
}

static int monotonic_ms(uint64_t *millis)
{
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) { return -1; }
    *millis = (uint64_t)now.tv_sec * MILLISECONDS_PER_SECOND
        + now.tv_nsec / NANOSECONDS_PER_MILLISECOND;
    return 0;
}

static int send_frame(int fd, const void *payload, uint32_t length,
    uint64_t deadline_ms)
{
    if (length > OUTPUT_CHUNK_BYTES + 1) { return -1; }
    uint8_t frame[OUTPUT_CHUNK_BYTES + 1 + FRAME_PREFIX_BYTES];
    put32(frame, length);
    memcpy(frame + FRAME_PREFIX_BYTES, payload, length);
    size_t total = (size_t)length + FRAME_PREFIX_BYTES;
    for (size_t offset = 0; offset < total;) {
        uint64_t now_ms;
        if (monotonic_ms(&now_ms) != 0) { return -1; }
        if (now_ms >= deadline_ms) {
            return offset == 0 ? FRAME_TIMEOUT : FRAME_PARTIAL_TIMEOUT;
        }
        int wait_ms = (int)(deadline_ms - now_ms < POLL_INTERVAL_MS
            ? deadline_ms - now_ms : POLL_INTERVAL_MS);
        struct pollfd stream = { .fd = fd, .events = POLLOUT };
        int ready = poll(&stream, 1, wait_ms);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0 || stream.revents & (POLLERR | POLLHUP | POLLNVAL)) {
            return -1;
        }
        if (ready == 0 || !(stream.revents & POLLOUT)) { continue; }
        if (monotonic_ms(&now_ms) != 0) { return -1; }
        if (now_ms >= deadline_ms) {
            return offset == 0 ? FRAME_TIMEOUT : FRAME_PARTIAL_TIMEOUT;
        }
        size_t remaining = total - offset;
        size_t chunk = remaining < OUTPUT_WRITE_CHUNK_BYTES
            ? remaining : OUTPUT_WRITE_CHUNK_BYTES;
        ssize_t count = write(fd, frame + offset, chunk);
        if (count > 0) { offset += (size_t)count; continue; }
        if (count < 0 && (errno == EINTR || errno == EAGAIN
            || errno == EWOULDBLOCK)) { continue; }
        return -1;
    }
    return 0;
}

static int send_timeout_frame(int channel, uint64_t deadline_ms)
{
    uint8_t timeout[1] = { TIMEOUT_FRAME_KIND };
    return send_frame(channel, timeout, sizeof(timeout), deadline_ms);
}

static void clear_profile(struct profile_state *state)
{
    if (state->directory >= 0) {
        if (state->installed) { unlinkat(state->directory, state->file, 0); }
        close(state->directory);
    }
    wipe_bytes(state->identity, sizeof(state->identity));
    state->directory = -1;
    state->installed = 0;
    state->handshaken = 0;
    state->capability_received = 0;
    state->cli = NULL;
    state->file = NULL;
}

static void expire_profile(struct profile_state *state)
{
    if (state->installed) {
        unlinkat(state->directory, state->file, 0);
        close(state->directory);
        state->directory = -1;
        state->installed = 0;
    }
}

static int install_profile(struct profile_state *state, const char *cli,
    const char *file, const uint8_t *credential, size_t length)
{
    int root = open(PROFILE_ROOT, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (root < 0) { return -1; }
    if (mkdirat(root, cli, PROFILE_DIRECTORY_MODE) != 0 && errno != EEXIST) {
        close(root); return -1;
    }
    int directory = openat(root, cli, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    close(root);
    if (directory < 0) { return -1; }
    struct stat metadata;
    if (fstat(directory, &metadata) != 0 || metadata.st_uid != geteuid()
        || (metadata.st_mode & 0777) != PROFILE_DIRECTORY_MODE) {
        close(directory); return -1;
    }
    int output = openat(directory, file,
        O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, PROFILE_FILE_MODE);
    if (output < 0) { close(directory); return -1; }
    size_t offset = 0;
    while (offset < length) {
        ssize_t written = write(output, credential + offset, length - offset);
        if (written < 0 && errno == EINTR) { continue; }
        if (written <= 0) { break; }
        offset += (size_t)written;
    }
    int closed = close(output);
    if (offset != length || closed != 0) {
        unlinkat(directory, file, 0);
        close(directory);
        return -1;
    }
    state->directory = directory;
    state->cli = cli;
    state->file = file;
    state->installed = 1;
    return 0;
}

static int valid_profile_bytes(const uint8_t *credential, size_t length)
{
    if (memchr(credential, '\0', length) != NULL) { return 0; }
    size_t start = 0;
    size_t end = length;
    while (start < end && (credential[start] == ' ' || credential[start] == '\t'
        || credential[start] == '\r' || credential[start] == '\n')) { start++; }
    while (end > start && (credential[end - 1] == ' ' || credential[end - 1] == '\t'
        || credential[end - 1] == '\r' || credential[end - 1] == '\n')) { end--; }
    return end - start >= 2 && credential[start] == '{' && credential[end - 1] == '}';
}

static int valid_control_frame(const uint8_t *frame, uint32_t length)
{
    if (length < PROFILE_FRAME_METADATA_BYTES
        || length > PROFILE_FRAME_METADATA_BYTES + PROFILE_FRAME_MAX_PAYLOAD_BYTES
        || frame[0] != PROFILE_FRAME_VERSION || frame[1] != PROFILE_FRAME_CHANNEL
        || number64(frame + PROFILE_SEQUENCE_OFFSET) == 0
        || number64(frame + PROFILE_SEQUENCE_OFFSET) == UINT64_MAX) { return 0; }
    for (size_t index = 0; index < PROFILE_SESSION_BYTES; index++) {
        uint8_t digit = frame[2 + index];
        if (!((digit >= '0' && digit <= '9')
            || (digit >= 'a' && digit <= 'f'))) { return 0; }
    }
    return 1;
}

static int session_mount_report(const char *mountinfo_path)
{
    FILE *mountinfo = fopen(mountinfo_path, "r");
    if (mountinfo == NULL) { return -1; }
    char line[SESSION_MOUNTINFO_LINE_BYTES];
    int matches = 0;
    while (fgets(line, sizeof(line), mountinfo) != NULL) {
        char mount_point[256];
        if (sscanf(line, "%*s %*s %*s %*s %255s", mount_point) != 1
            || strcmp(mount_point, SESSION_ROOT) != 0) { continue; }
        char *separator = strstr(line, " - ");
        char filesystem[32];
        char tag[256];
        if (separator == NULL
            || sscanf(separator + 3, "%31s %255s", filesystem, tag) != 2
            || strcmp(filesystem, SESSION_FILESYSTEM) != 0
            || strcmp(tag, SESSION_SHARE_TAG) != 0) {
            (void)fclose(mountinfo);
            return -1;
        }
        matches++;
    }
    int failed = ferror(mountinfo);
    if (fclose(mountinfo) != 0) { failed = 1; }
    return !failed && matches == 1 ? 0 : -1;
}

static void session_challenge(const uint8_t *identity, const char *share_root,
    char challenge[SESSION_CHALLENGE_HEX_BYTES + 1])
{
    static const char digits[] = "0123456789abcdef";
    char name[sizeof(SESSION_CHALLENGE_PREFIX) + SESSION_CHALLENGE_HEX_BYTES];
    char *name_hex = name + sizeof(SESSION_CHALLENGE_PREFIX) - 1;
    memcpy(name, SESSION_CHALLENGE_PREFIX, sizeof(SESSION_CHALLENGE_PREFIX) - 1);
    for (size_t index = 0; index < SESSION_NONCE_BYTES; index++) {
        uint8_t byte = identity[SESSION_ID_BYTES + index];
        name_hex[index * 2] = digits[byte >> 4];
        name_hex[index * 2 + 1] = digits[byte & 15];
    }
    name_hex[SESSION_CHALLENGE_HEX_BYTES] = '\0';
    challenge[0] = '\0';
    int directory = open(share_root, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (directory < 0) { return; }
    int file = openat(directory, name, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    close(directory);
    if (file < 0) { return; }
    struct stat metadata;
    if (fstat(file, &metadata) != 0 || !S_ISREG(metadata.st_mode)
        || metadata.st_size != SESSION_NONCE_BYTES) {
        close(file); return;
    }
    uint8_t bytes[SESSION_NONCE_BYTES];
    size_t count = 0;
    while (count < sizeof(bytes)) {
        ssize_t received = read(file, bytes + count, sizeof(bytes) - count);
        if (received <= 0) { close(file); return; }
        count += (size_t)received;
    }
    uint8_t extra;
    ssize_t excess = read(file, &extra, 1);
    close(file);
    if (excess != 0) { return; }
    for (size_t index = 0; index < SESSION_NONCE_BYTES; index++) {
        challenge[index * 2] = digits[bytes[index] >> 4];
        challenge[index * 2 + 1] = digits[bytes[index] & 15];
    }
    challenge[SESSION_CHALLENGE_HEX_BYTES] = '\0';
}

static int handshake_control(int channel, const uint8_t *frame, uint32_t length,
    struct profile_state *state, uint64_t deadline_ms)
{
    report_step("session hello received");
    if (!valid_control_frame(frame, length) || state->handshaken
        || number64(frame + PROFILE_SEQUENCE_OFFSET) != PROFILE_HELLO_SEQUENCE
        || length != PROFILE_FRAME_METADATA_BYTES + sizeof(PROFILE_HELLO) - 1
            + PROFILE_MANIFEST_DIGEST_BYTES + MOUNT_SHA256_HEX_BYTES
        || memcmp(frame + PROFILE_PAYLOAD_OFFSET, PROFILE_HELLO,
            sizeof(PROFILE_HELLO) - 1) != 0) { return -1; }
    char digest[PROFILE_MANIFEST_DIGEST_BYTES + 1];
    struct stat metadata;
    const uint8_t *digest_bytes = frame + PROFILE_PAYLOAD_OFFSET + sizeof(PROFILE_HELLO) - 1;
    for (size_t index = 0; index < PROFILE_MANIFEST_DIGEST_BYTES; index++) {
        uint8_t digit = digest_bytes[index];
        if (!((digit >= '0' && digit <= '9')
            || (digit >= 'a' && digit <= 'f'))) { return -1; }
        digest[index] = (char)digit;
    }
    digest[PROFILE_MANIFEST_DIGEST_BYTES] = '\0';
    const uint8_t *expected = digest_bytes + PROFILE_MANIFEST_DIGEST_BYTES;
    for (size_t index = 0; index < MOUNT_SHA256_HEX_BYTES; index++) {
        uint8_t digit = expected[index];
        if (!((digit >= '0' && digit <= '9')
            || (digit >= 'a' && digit <= 'f'))) { return -1; }
    }
    int root = open(PROFILE_WORKTREE_ROOT,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (root < 0) { return -1; }
    int challenge = openat(root, PROFILE_MOUNT_NONCE_FILE,
        O_RDONLY | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC);
    int valid = fstat(root, &metadata) == 0 && S_ISDIR(metadata.st_mode)
        && challenge >= 0 && fstat(challenge, &metadata) == 0 && S_ISREG(metadata.st_mode)
        && (metadata.st_mode & 0777) == PROFILE_MOUNT_NONCE_MODE
        && metadata.st_nlink == 1 && metadata.st_size == MOUNT_SHA256_BYTES;
    char challenge_hex[MOUNT_SHA256_HEX_BYTES + 1];
    if (valid) {
        uint8_t bytes[MOUNT_SHA256_BYTES + 1];
        size_t offset = 0;
        while (offset < MOUNT_SHA256_BYTES) {
            ssize_t received = read(challenge, bytes + offset, MOUNT_SHA256_BYTES - offset);
            if (received < 0 && errno == EINTR) { continue; }
            if (received <= 0) { valid = 0; break; }
            offset += (size_t)received;
        }
        if (valid) {
            ssize_t extra;
            do { extra = read(challenge, bytes + MOUNT_SHA256_BYTES, 1); }
            while (extra < 0 && errno == EINTR);
            if (extra != 0) { valid = 0; }
        }
        const char digits[] = "0123456789abcdef";
        if (valid) {
            uint8_t hash[MOUNT_SHA256_BYTES];
            mount_sha256(bytes, MOUNT_SHA256_BYTES, hash);
            for (size_t index = 0; index < MOUNT_SHA256_BYTES; index++) {
                challenge_hex[index * 2] = digits[hash[index] >> PROFILE_HEX_NIBBLE_BITS];
                challenge_hex[index * 2 + 1] = digits[hash[index] & PROFILE_HEX_LOW_NIBBLE];
            }
            challenge_hex[MOUNT_SHA256_HEX_BYTES] = '\0';
            uint8_t difference = 0;
            for (size_t index = 0; index < MOUNT_SHA256_HEX_BYTES; index++) {
                difference |= (uint8_t)(challenge_hex[index] ^ expected[index]);
            }
            if (difference != 0) { valid = 0; }
        }
    }
    if (challenge >= 0) { close(challenge); }
    close(root);
    if (!valid) { return -1; }
    if (session_mount_report(SESSION_MOUNTINFO) != 0) { return -1; }
    char share_challenge[SESSION_CHALLENGE_HEX_BYTES + 1];
    session_challenge(frame + 2, PROFILE_WORKTREE_ROOT, share_challenge);
    fprintf(stderr, "gitvane-service: task mount report tag=%s mount_point=%s filesystem=%s\n",
        SESSION_SHARE_TAG, SESSION_ROOT, SESSION_FILESYSTEM);
    report_step("session mount verified");
    char payload[PROFILE_HANDSHAKE_REPLY_BYTES];
    int used = snprintf(payload, sizeof(payload),
        "{\"version\":%d,\"session_id\":\"%.*s\",\"nonce\":[",
        PROFILE_FRAME_VERSION, PROFILE_SESSION_BYTES, (const char *)(frame + 2));
    if (used < 0 || (size_t)used >= sizeof(payload)) { return -1; }
    for (size_t index = 0; index < PROFILE_NONCE_BYTES; index++) {
        int written = snprintf(payload + used, sizeof(payload) - (size_t)used,
            "%s%u", index == 0 ? "" : ",", frame[2 + PROFILE_SESSION_BYTES + index]);
        if (written < 0 || (size_t)written >= sizeof(payload) - (size_t)used) { return -1; }
        used += written;
    }
    int written = snprintf(payload + used, sizeof(payload) - (size_t)used,
        "],\"manifest_digest\":\"%s\",\"mount_root\":{\"sha256\":\"%s\",\"mount_point\":\"%s\",\"filesystem\":\"%s\",\"tag\":\"%s\",\"challenge\":\"%s\"}}",
        digest, challenge_hex, SESSION_ROOT, SESSION_FILESYSTEM,
        SESSION_SHARE_TAG, share_challenge);
    if (written < 0 || (size_t)written >= sizeof(payload) - (size_t)used) { return -1; }
    used += written;
    uint8_t reply[PROFILE_FRAME_METADATA_BYTES + PROFILE_HANDSHAKE_REPLY_BYTES];
    memcpy(reply, frame, PROFILE_FRAME_METADATA_BYTES);
    put64(reply + PROFILE_SEQUENCE_OFFSET, number64(frame + PROFILE_SEQUENCE_OFFSET) + 1);
    memcpy(reply + PROFILE_PAYLOAD_OFFSET, payload, (size_t)used);
    if (send_frame(channel, reply, PROFILE_FRAME_METADATA_BYTES + (uint32_t)used,
        deadline_ms) != 0) { return -1; }
    memcpy(state->identity, frame + 2, PROFILE_IDENTITY_BYTES);
    state->handshaken = 1;
    report_step("session handshake sent");
    return 0;
}

static int output_registration(const uint8_t *frame, uint32_t length,
    const struct profile_state *state)
{
    int stdio = length == PROFILE_FRAME_METADATA_BYTES
        && frame[1] == PROFILE_OUTPUT_CHANNEL;
    int control = length == PROFILE_FRAME_METADATA_BYTES
            + sizeof(SESSION_OUTPUT_REGISTRATION) - 1
        && frame[1] == PROFILE_FRAME_CHANNEL
        && memcmp(frame + PROFILE_PAYLOAD_OFFSET, SESSION_OUTPUT_REGISTRATION,
            sizeof(SESSION_OUTPUT_REGISTRATION) - 1) == 0;
    return state->handshaken && (stdio || control)
        && frame[0] == PROFILE_FRAME_VERSION
        && number64(frame + PROFILE_SEQUENCE_OFFSET) == PROFILE_HELLO_SEQUENCE
        && memcmp(frame + 2, state->identity, PROFILE_IDENTITY_BYTES) == 0 ? 0 : -1;
}

static int profile_control(int channel, const uint8_t *frame, uint32_t length,
    struct profile_state *state, uint64_t deadline_ms)
{
    if (!valid_control_frame(frame, length)) { return -1; }
    const uint8_t *identity = frame + 2;
    if ((state->handshaken || state->cli != NULL)
        && memcmp(state->identity, identity, PROFILE_IDENTITY_BYTES) != 0) {
        return -1;
    }
    const uint8_t *payload = frame + PROFILE_PAYLOAD_OFFSET;
    size_t payload_length = length - PROFILE_PAYLOAD_OFFSET;
    const char *cli = NULL;
    const char *file = NULL;
    const char *ack = NULL;
    if (payload_length > sizeof(PROFILE_INSTALL)
        && memcmp(payload, PROFILE_INSTALL, sizeof(PROFILE_INSTALL) - 1) == 0) {
        size_t name_offset = sizeof(PROFILE_INSTALL);
        size_t name_length = payload[sizeof(PROFILE_INSTALL) - 1];
        if (name_length == 0 || name_length > PROFILE_MAX_CLI_BYTES
            || payload_length <= name_offset + name_length || state->cli != NULL) { return -1; }
        const uint8_t *name = payload + name_offset;
        if (name_length == sizeof(PROFILE_CODEX) - 1
            && memcmp(name, PROFILE_CODEX, name_length) == 0) {
            cli = PROFILE_CODEX; file = PROFILE_CODEX_FILE;
        } else if (name_length == sizeof(PROFILE_CLAUDE) - 1
            && memcmp(name, PROFILE_CLAUDE, name_length) == 0) {
            cli = PROFILE_CLAUDE; file = PROFILE_CLAUDE_FILE;
        } else { return -1; }
        const uint8_t *credential = name + name_length;
        size_t credential_length = payload_length - name_offset - name_length;
        if (!valid_profile_bytes(credential, credential_length)
            || install_profile(state, cli, file, credential, credential_length) != 0) {
            return -1;
        }
        memcpy(state->identity, identity, PROFILE_IDENTITY_BYTES);
        ack = PROFILE_INSTALLED;
    } else if (payload_length > sizeof(PROFILE_REVOKE) - 1
        && memcmp(payload, PROFILE_REVOKE, sizeof(PROFILE_REVOKE) - 1) == 0) {
        cli = state->cli;
        size_t name_length = payload_length - (sizeof(PROFILE_REVOKE) - 1);
        if (cli == NULL || name_length != strlen(cli)
            || memcmp(payload + sizeof(PROFILE_REVOKE) - 1, cli, name_length) != 0) { return -1; }
        if (state->installed && unlinkat(state->directory, state->file, 0) != 0) {
            return -1;
        }
        if (state->installed) {
            close(state->directory);
            state->directory = -1;
            state->installed = 0;
        }
        ack = PROFILE_REVOKED;
    } else { return -1; }
    uint8_t reply[PROFILE_REPLY_BYTES];
    size_t ack_length = strlen(ack);
    size_t cli_length = strlen(cli);
    size_t reply_length = PROFILE_FRAME_METADATA_BYTES + ack_length + cli_length;
    if (reply_length > sizeof(reply)) { return -1; }
    memcpy(reply, frame, PROFILE_FRAME_METADATA_BYTES);
    put64(reply + PROFILE_SEQUENCE_OFFSET,
        number64(frame + PROFILE_SEQUENCE_OFFSET) + 1);
    memcpy(reply + PROFILE_PAYLOAD_OFFSET, ack, ack_length);
    memcpy(reply + PROFILE_PAYLOAD_OFFSET + ack_length, cli, cli_length);
    int result = send_frame(channel, reply, (uint32_t)reply_length, deadline_ms);
    if (!state->installed) {
        state->cli = NULL;
        state->file = NULL;
    }
    return result;
}

static int session_control(int channel, const uint8_t *frame, uint32_t length,
    struct profile_state *state, uint64_t deadline_ms)
{
    if (!state->handshaken) {
        return handshake_control(channel, frame, length, state, deadline_ms);
    }
    if (!valid_control_frame(frame, length)
        || memcmp(frame + 2, state->identity, PROFILE_IDENTITY_BYTES) != 0) { return -1; }
    const uint8_t *payload = frame + PROFILE_PAYLOAD_OFFSET;
    size_t payload_length = length - PROFILE_PAYLOAD_OFFSET;
    if (payload_length > sizeof(PROFILE_CAPABILITY) - 1
        && memcmp(payload, PROFILE_CAPABILITY, sizeof(PROFILE_CAPABILITY) - 1) == 0) {
        if (state->capability_received
            || number64(frame + PROFILE_SEQUENCE_OFFSET) != PROFILE_CAPABILITY_SEQUENCE) {
            return -1;
        }
        state->capability_received = 1;
        return 0;
    }
    if (state->capability_received
        && ((payload_length == sizeof(PROFILE_STDIN_CLOSED) - 1
            && memcmp(payload, PROFILE_STDIN_CLOSED, payload_length) == 0)
            || (payload_length == sizeof(PROFILE_EXIT) - 1
                && memcmp(payload, PROFILE_EXIT, payload_length) == 0))) {
        return 0;
    }
    return state->capability_received
        ? profile_control(channel, frame, length, state, deadline_ms) : -1;
}

static int valid_environment(const char *value)
{
    const unsigned char *name = (const unsigned char *)value;
    if (!((*name >= 'A' && *name <= 'Z') || (*name >= 'a' && *name <= 'z')
        || *name == '_')) {
        return 0;
    }
    for (; *name != '='; name++) {
        if (*name == '\0' || !((*name >= 'A' && *name <= 'Z')
            || (*name >= 'a' && *name <= 'z') || (*name >= '0' && *name <= '9')
            || *name == '_')) {
            return 0;
        }
    }
    return 1;
}

static char *field(uint8_t **cursor, const uint8_t *end)
{
    if ((size_t)(end - *cursor) < 2) {
        return NULL;
    }
    uint16_t length = number16(*cursor);
    *cursor += 2;
    if (length > MAX_VALUE_BYTES || (size_t)(end - *cursor) < length
        || memchr(*cursor, '\0', length) != NULL) {
        return NULL;
    }
    char *value = malloc((size_t)length + 1);
    if (value == NULL) {
        return NULL;
    }
    memcpy(value, *cursor, length);
    value[length] = '\0';
    *cursor += length;
    return value;
}

static int valid_utf8(const uint8_t *bytes, size_t length)
{
    for (size_t index = 0; index < length;) {
        uint8_t first = bytes[index];
        if (first < 0x80) { index++; continue; }
        size_t count = first >= 0xc2 && first <= 0xdf ? 2
            : first >= 0xe0 && first <= 0xef ? 3
            : first >= 0xf0 && first <= 0xf4 ? 4 : 0;
        if (count == 0 || length - index < count) { return 0; }
        for (size_t part = 1; part < count; part++) {
            if ((bytes[index + part] & 0xc0) != 0x80) { return 0; }
        }
        uint8_t second = bytes[index + 1];
        if ((first == 0xe0 && second < 0xa0)
            || (first == 0xed && second >= 0xa0)
            || (first == 0xf0 && second < 0x90)
            || (first == 0xf4 && second >= 0x90)) { return 0; }
        index += count;
    }
    return 1;
}

static int valid_session_id(const uint8_t *bytes, size_t length)
{
    if (length == 0 || length > MAX_RESUME_SESSION_BYTES) { return 0; }
    for (size_t index = 0; index < length; index++) {
        uint8_t value = bytes[index];
        if ((value >= 'A' && value <= 'Z')
            || (value >= 'a' && value <= 'z')
            || (value >= '0' && value <= '9')) { continue; }
        if (index == 0 || (value != '.' && value != '_' && value != '-')) {
            return 0;
        }
    }
    return 1;
}

static int cli_program(const char *program)
{
    return strcmp(program, CLI_CLAUDE_PROGRAM) == 0
        || strcmp(program, CLI_CODEX_PROGRAM) == 0
        || strcmp(program, CLI_ANTIGRAVITY_PROGRAM) == 0;
}

static int parse_task(uint8_t *bytes, uint32_t length, struct task *task)
{
    int bundle = length >= BUNDLE_HEADER_BYTES
        && memcmp(bytes, BUNDLE_REQUEST_MAGIC, sizeof(BUNDLE_REQUEST_MAGIC) - 1) == 0;
    int cli = bundle || (length >= CLI_HEADER_BYTES
        && memcmp(bytes, CLI_REQUEST_MAGIC, sizeof(CLI_REQUEST_MAGIC) - 1) == 0);
    if (length < HEADER_BYTES || (!cli
            && memcmp(bytes, REQUEST_MAGIC, sizeof(REQUEST_MAGIC) - 1) != 0)
        || bytes[4] == 0 || bytes[4] >= sizeof(commands) / sizeof(commands[0])
        || bytes[5] > MAX_ARGUMENTS || bytes[6] > MAX_ENVIRONMENT) {
        return -1;
    }
    task->program = commands[bytes[4]];
    if (cli && !cli_program(task->program)) { return -1; }
    task->arguments[0] = (char *)task->program;
    task->input_length = number32(bytes + 7);
    task->runtime_ms = number32(bytes + 11);
    task->output_updates = number16(bytes + 15);
    task->max_processes = number16(bytes + PROCESS_CAP_OFFSET);
    task->preview = bytes[PREVIEW_FLAG_OFFSET] == WORKSPACE_PREVIEW;
    task->setup = bytes[PREVIEW_FLAG_OFFSET] == WORKSPACE_SETUP;
    task->agent_setup_overlay = bytes[PREVIEW_FLAG_OFFSET] == WORKSPACE_AGENT_OVERLAY;
    task->agent_overlay = task->agent_setup_overlay
        || bytes[PREVIEW_FLAG_OFFSET] == WORKSPACE_AGENT_GIT;
    if (task->input_length > MAX_INPUT_BYTES
        || task->runtime_ms == 0 || task->runtime_ms > MAX_RUNTIME_MS
        || task->output_updates < MIN_OUTPUT_UPDATES
        || task->output_updates > MAX_OUTPUT_UPDATES
        || task->max_processes == 0 || task->max_processes > MAX_PROCESS_CAP
        || bytes[PREVIEW_FLAG_OFFSET] > WORKSPACE_AGENT_GIT
        || (bundle && !task->agent_overlay)
        || (cli && bytes[PREVIEW_FLAG_OFFSET] != 0 && !task->agent_overlay)) {
        return -1;
    }
    uint16_t resume_length = cli ? number16(bytes + HEADER_BYTES) : 0;
    if (resume_length != 0 && bytes[5] > MAX_ARGUMENTS - RESUME_ARGUMENTS) { return -1; }
    uint8_t *cursor = bytes + (bundle ? BUNDLE_HEADER_BYTES
        : cli ? CLI_HEADER_BYTES : HEADER_BYTES);
    if (bundle) {
        task->bundle_present = 1;
        task->bundle_expected_bytes =
            ((uint64_t)number32(bytes + CLI_HEADER_BYTES) << 32)
            | number32(bytes + CLI_HEADER_BYTES + sizeof(uint32_t));
        memcpy(task->bundle_expected_sha256,
            bytes + CLI_HEADER_BYTES + BUNDLE_LENGTH_BYTES,
            MOUNT_SHA256_BYTES);
    }
    const uint8_t *end = bytes + length;
    for (uint8_t index = 0; index < bytes[5]; index++) {
        task->arguments[index + 1] = field(&cursor, end);
        if (task->arguments[index + 1] == NULL
            || (cli && !valid_utf8((uint8_t *)task->arguments[index + 1],
                strlen(task->arguments[index + 1])))) {
            return -1;
        }
    }
    for (uint8_t index = 0; index < bytes[6]; index++) {
        task->environment[index] = field(&cursor, end);
        if (task->environment[index] == NULL
            || !valid_environment(task->environment[index])
            || (cli && !valid_utf8((uint8_t *)task->environment[index],
                strlen(task->environment[index])))) {
            return -1;
        }
    }
    if (cli && resume_length != 0) {
        if ((size_t)(end - cursor) < resume_length
            || !valid_session_id(cursor, resume_length)) { return -1; }
        char *session = malloc((size_t)resume_length + 1);
        if (session == NULL) { return -1; }
        memcpy(session, cursor, resume_length);
        session[resume_length] = '\0';
        cursor += resume_length;
        uint8_t argument_count = bytes[5];
        if (strcmp(task->program, CLI_CODEX_PROGRAM) == 0) {
            if (argument_count == 0
                || strcmp(task->arguments[argument_count], "-") != 0) {
                free(session); return -1;
            }
            free(task->arguments[argument_count]);
            task->arguments[argument_count] = strdup("resume");
            task->arguments[argument_count + 1] = session;
            task->arguments[argument_count + 2] = strdup("-");
        } else {
            task->arguments[argument_count + 1] = strdup(
                strcmp(task->program, CLI_ANTIGRAVITY_PROGRAM) == 0
                    ? "--conversation" : "--resume");
            task->arguments[argument_count + 2] = session;
        }
        if (task->arguments[argument_count] == NULL
            || task->arguments[argument_count + 1] == NULL
            || task->arguments[argument_count + 2] == NULL) { return -1; }
    }
    if ((size_t)(end - cursor) != task->input_length) {
        return -1;
    }
    if (cli && !valid_utf8(cursor, task->input_length)) { return -1; }
    task->input = cursor;
    return 0;
}

static void free_task(struct task *task)
{
    for (size_t index = 1; index < MAX_ARGUMENTS + 2; index++) {
        free(task->arguments[index]);
    }
    for (size_t index = 0; index < MAX_ENVIRONMENT + 1; index++) {
        free(task->environment[index]);
    }
}

static int residue(const char *cgroup)
{
    char path[TASK_CGROUP_PATH_BYTES];
    int length = snprintf(path, sizeof(path), "%s/cgroup.procs", cgroup);
    if (length < 0 || (size_t)length >= sizeof(path)) { return 1; }
    FILE *file = fopen(path, "r");
    if (file == NULL) { return 1; }
    long process;
    int found = fscanf(file, "%ld", &process) == 1;
    int failed = ferror(file);
    fclose(file);
    return found || failed;
}

struct output_buffer {
    uint8_t frame[OUTPUT_CHUNK_BYTES + 1];
    uint32_t length;
};

struct output_budget {
    uint32_t sent;
    uint32_t buffered;
    uint16_t frames;
    uint16_t frame_limit;
    uint16_t pending_streams;
    uint64_t dropped;
};

static void output_drop(struct output_budget *budget, uint64_t bytes)
{
    budget->dropped = UINT64_MAX - budget->dropped < bytes
        ? UINT64_MAX : budget->dropped + bytes;
}

static uint32_t output_chunks_needed(uint32_t bytes)
{
    return bytes / OUTPUT_CHUNK_BYTES + (bytes % OUTPUT_CHUNK_BYTES != 0);
}

static int output_disposition(const struct output_budget *budget,
    uint32_t length, int final_flush)
{
    if (length == 0) { return OUTPUT_KEEP; }
    int complete = final_flush || length == OUTPUT_CHUNK_BYTES;
    if (budget->frames >= budget->frame_limit) {
        return complete ? OUTPUT_DROP : OUTPUT_KEEP;
    }
    if (complete) { return OUTPUT_SEND; }
    uint32_t unsent = MAX_OUTPUT_BYTES - budget->sent - length;
    uint32_t reserved = output_chunks_needed(unsent) + budget->pending_streams;
    uint32_t spare = (uint32_t)(budget->frame_limit - budget->frames) - 1;
    return spare >= reserved ? OUTPUT_SEND : OUTPUT_KEEP;
}

static int output_settle(int channel, struct output_buffer *buffer,
    struct output_budget *budget, int final_flush, uint64_t deadline_ms)
{
    int disposition = output_disposition(budget, buffer->length, final_flush);
    if (disposition == OUTPUT_KEEP) { return 1; }
    if (disposition == OUTPUT_SEND) {
        int sent_frame = send_frame(channel, buffer->frame, buffer->length + 1,
            deadline_ms);
        if (sent_frame != 0) {
            return sent_frame == FRAME_TIMEOUT ? OUTPUT_TIMEOUT : -1;
        }
        budget->sent += buffer->length;
        budget->frames++;
    } else {
        output_drop(budget, buffer->length);
    }
    budget->buffered -= buffer->length;
    buffer->length = 0;
    return 1;
}

static int output_finish(int channel, struct output_buffer *buffer,
    struct output_budget *budget, uint64_t deadline_ms)
{
    int settled = output_settle(channel, buffer, budget, 1, deadline_ms);
    if (settled == 1) { budget->pending_streams--; }
    return settled;
}

static int output(int channel, struct output_buffer *buffer,
    struct output_budget *budget, int fd, uint64_t deadline_ms)
{
    ssize_t count = read(fd, buffer->frame + 1 + buffer->length,
        OUTPUT_CHUNK_BYTES - buffer->length);
    if (count < 0 && errno == EINTR) { return 1; }
    if (count < 0) { return -1; }
    if (count == 0) {
        int finished = output_finish(channel, buffer, budget, deadline_ms);
        return finished == 1 ? 0 : finished;
    }
    uint32_t room = MAX_OUTPUT_BYTES - budget->sent - budget->buffered;
    uint32_t accepted = (size_t)count < room ? (uint32_t)count : room;
    buffer->length += accepted;
    budget->buffered += accepted;
    output_drop(budget, (uint64_t)count - accepted);
    return output_settle(channel, buffer, budget, 0, deadline_ms);
}

static int process_cap_exceeded(const char *cgroup)
{
    char events[TASK_CGROUP_PATH_BYTES];
    int length = snprintf(events, sizeof(events), "%s/pids.events", cgroup);
    if (length < 0 || (size_t)length >= sizeof(events)) { return -1; }
    FILE *file = fopen(events, "r");
    if (file == NULL) { return -1; }
    unsigned long long count = 0;
    int read = fscanf(file, "max %llu", &count);
    fclose(file);
    return read == 1 ? count > 0 : -1;
}

static int prepare_preview_workspace(void)
{
    if (access(PREVIEW_MARKER, F_OK) == 0) { return 0; }
    if (errno != ENOENT) { return -1; }
    pid_t copy = fork();
    if (copy == 0) {
        execl(PREVIEW_COPY_PROGRAM, "cp", "-a", "/worktree/.",
            PREVIEW_ROOT, (char *)NULL);
        _exit(127);
    }
    if (copy < 0) { return -1; }
    int status;
    pid_t reaped;
    do { reaped = waitpid(copy, &status, 0); } while (reaped < 0 && errno == EINTR);
    if (reaped != copy || !WIFEXITED(status) || WEXITSTATUS(status) != 0) { return -1; }
    pid_t owner = fork();
    if (owner == 0) {
        execl(PREVIEW_CHOWN_PROGRAM, "chown", "-R", PREVIEW_OWNER,
            PREVIEW_ROOT, (char *)NULL);
        _exit(127);
    }
    if (owner < 0) { return -1; }
    do { reaped = waitpid(owner, &status, 0); } while (reaped < 0 && errno == EINTR);
    if (reaped != owner || !WIFEXITED(status) || WEXITSTATUS(status) != 0) { return -1; }
    int marker = open(PREVIEW_MARKER, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (marker < 0) { return -1; }
    return close(marker);
}

static int prepare_setup_output_directory(const char *path)
{
    if (mkdir(path, 0700) != 0 && errno != EEXIST) {
        dprintf(STDERR_FILENO, "gitvane-service: setup mkdir %s errno %d\n", path, errno);
        return -1;
    }
    int directory = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (directory < 0) {
        dprintf(STDERR_FILENO, "gitvane-service: setup open %s errno %d\n", path, errno);
        return -1;
    }
    struct stat metadata;
    if (fstat(directory, &metadata) != 0) {
        int failure = errno;
        close(directory);
        dprintf(STDERR_FILENO, "gitvane-service: setup stat %s errno %d\n", path, failure);
        return -1;
    }
    if (!S_ISDIR(metadata.st_mode)
        || (metadata.st_uid != 0 && metadata.st_uid != PREVIEW_UID)
        || (metadata.st_mode & 0777) != 0700) {
        close(directory);
        dprintf(STDERR_FILENO, "gitvane-service: setup directory %s invalid\n", path);
        return -1;
    }
    if (fchown(directory, PREVIEW_UID, PREVIEW_GID) != 0) {
        int failure = errno;
        close(directory);
        dprintf(STDERR_FILENO, "gitvane-service: setup chown %s errno %d\n", path, failure);
        return -1;
    }
    if (close(directory) != 0) {
        dprintf(STDERR_FILENO, "gitvane-service: setup close %s errno %d\n", path, errno);
        return -1;
    }
    return 0;
}

static int setup_mount_failure(const char *step)
{
    dprintf(STDERR_FILENO, "gitvane-service: setup %s errno %d\n", step, errno);
    return -1;
}

static int prepare_setup_workspace(const struct task *task)
{
    const char *stage = NULL;
    size_t key_length = sizeof(SETUP_STAGE_NAME) - 1;
    for (size_t index = 0; task->environment[index] != NULL; index++) {
        const char *entry = task->environment[index];
        if (strncmp(entry, SETUP_STAGE_NAME "=", key_length + 1) == 0) {
            if (stage != NULL) {
                errno = EINVAL;
                return setup_mount_failure("stage duplicate");
            }
            stage = entry + key_length + 1;
        }
    }
    if (stage == NULL || strncmp(stage, SETUP_STAGE_PREFIX,
            sizeof(SETUP_STAGE_PREFIX) - 1) != 0) {
        errno = EINVAL;
        return setup_mount_failure("stage name");
    }
    const char *suffix = stage + sizeof(SETUP_STAGE_PREFIX) - 1;
    if (*suffix == '\0') {
        errno = EINVAL;
        return setup_mount_failure("stage suffix");
    }
    for (const char *cursor = suffix; *cursor != '\0'; cursor++) {
        if ((*cursor < 'a' || *cursor > 'z')
            && (*cursor < 'A' || *cursor > 'Z')
            && (*cursor < '0' || *cursor > '9')
            && *cursor != '-' && *cursor != '_') {
            errno = EINVAL;
            return setup_mount_failure("stage suffix");
        }
    }
    char path[SETUP_STAGE_PATH_BYTES];
    int length = snprintf(path, sizeof(path), TASK_ROOT "/%s", stage);
    if (length < 0 || (size_t)length >= sizeof(path)) {
        errno = ENAMETOOLONG;
        return setup_mount_failure("stage path");
    }
    if (unshare(CLONE_NEWNS) != 0) {
        return setup_mount_failure("namespace");
    }
    if (mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL) != 0) {
        return setup_mount_failure("private mounts");
    }
    int directory = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (directory < 0) { return setup_mount_failure("stage open"); }
    char source[SETUP_STAGE_PATH_BYTES];
    length = snprintf(source, sizeof(source), "/proc/self/fd/%d", directory);
    if (length < 0 || (size_t)length >= sizeof(source)) {
        close(directory);
        errno = ENAMETOOLONG;
        return setup_mount_failure("stage descriptor");
    }
    if (mount(source, TASK_ROOT, NULL, MS_BIND | MS_REC, NULL) != 0) {
        int failure = errno;
        close(directory);
        errno = failure;
        return setup_mount_failure("stage bind");
    }
    if (mount(NULL, TASK_ROOT, NULL, MS_BIND | MS_REMOUNT | MS_RDONLY, NULL) != 0) {
        int failure = errno;
        close(directory);
        errno = failure;
        return setup_mount_failure("stage readonly");
    }
    if (close(directory) != 0) { return setup_mount_failure("stage close"); }
    if (prepare_setup_output_directory(SETUP_OUTPUT_DIRECTORY) != 0
        || prepare_setup_output_directory(SETUP_OUTPUT_TMP) != 0
        || prepare_setup_output_directory(SETUP_OUTPUT_UPPER) != 0
        || prepare_setup_output_directory(SETUP_OUTPUT_WORK) != 0) { return -1; }
    if (mount(SETUP_OUTPUT_TMP, "/tmp", NULL, MS_BIND, NULL) != 0) {
        return setup_mount_failure("temporary bind");
    }
    char options[SETUP_OVERLAY_OPTIONS_BYTES];
    length = snprintf(options, sizeof(options), "lowerdir=" TASK_ROOT
        ",upperdir=" SETUP_OUTPUT_UPPER ",workdir=" SETUP_OUTPUT_WORK);
    if (length < 0 || (size_t)length >= sizeof(options)) {
        errno = ENAMETOOLONG;
        return setup_mount_failure("overlay options");
    }
    if (mount("overlay", TASK_ROOT, "overlay", MS_NODEV | MS_NOSUID, options) != 0) {
        return setup_mount_failure("overlay mount");
    }
    return 0;
}

static int valid_setup_overlay_directory(const char *path)
{
    int directory = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (directory < 0) { return -1; }
    struct stat metadata;
    int valid = fstat(directory, &metadata) == 0 && S_ISDIR(metadata.st_mode)
        && metadata.st_uid == PREVIEW_UID && (metadata.st_mode & 0777) == 0700;
    int closed = close(directory);
    return valid && closed == 0 ? 0 : -1;
}

static int setup_complete(void)
{
    int marker = open(SETUP_COMPLETE_MARKER, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (marker < 0) { return -1; }
    struct stat metadata;
    char value;
    int valid = fstat(marker, &metadata) == 0 && S_ISREG(metadata.st_mode)
        && metadata.st_size == (off_t)sizeof(value)
        && read(marker, &value, sizeof(value)) == (ssize_t)sizeof(value)
        && value == SETUP_COMPLETE_VALUE;
    int closed = close(marker);
    return valid && closed == 0 ? 0 : -1;
}

static int prepare_agent_workspace(const struct task *task)
{
    if ((task->agent_setup_overlay && setup_complete() != 0)
        || (task->agent_setup_overlay
            && valid_setup_overlay_directory(SETUP_OUTPUT_UPPER) != 0)
        || prepare_setup_output_directory(SETUP_OUTPUT_DIRECTORY) != 0
        || prepare_setup_output_directory(SETUP_OUTPUT_UPPER) != 0
        || prepare_setup_output_directory(SETUP_OUTPUT_WORK) != 0
        || valid_setup_overlay_directory(SETUP_OUTPUT_DIRECTORY) != 0
        || valid_setup_overlay_directory(SETUP_OUTPUT_UPPER) != 0
        || valid_setup_overlay_directory(SETUP_OUTPUT_WORK) != 0
        || unshare(CLONE_NEWNS) != 0
        || mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL) != 0) { return -1; }
    char directory[SETUP_STAGE_PATH_BYTES];
    char upper[SETUP_STAGE_PATH_BYTES];
    char work[SETUP_STAGE_PATH_BYTES];
    char git_lower[SETUP_STAGE_PATH_BYTES];
    int length = snprintf(directory, sizeof(directory), SETUP_AGENT_PREFIX "%ld",
        (long)getpid());
    if (length < 0 || (size_t)length >= sizeof(directory)) { return -1; }
    length = snprintf(upper, sizeof(upper), "%s/" SETUP_AGENT_UPPER, directory);
    if (length < 0 || (size_t)length >= sizeof(upper)) { return -1; }
    length = snprintf(work, sizeof(work), "%s/" SETUP_AGENT_WORK, directory);
    if (length < 0 || (size_t)length >= sizeof(work)
        || mkdir(directory, SETUP_DIRECTORY_MODE) != 0
        || mkdir(upper, SETUP_DIRECTORY_MODE) != 0
        || mkdir(work, SETUP_DIRECTORY_MODE) != 0) { return -1; }
    length = snprintf(git_lower, sizeof(git_lower), "%s/" SETUP_AGENT_GIT_LOWER,
        directory);
    if (length < 0 || (size_t)length >= sizeof(git_lower)
        || mkdir(git_lower, SETUP_DIRECTORY_MODE) != 0) { return -1; }
    int lower = open(git_lower, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int pointer = lower >= 0 ? openat(lower, ".git",
        O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
        SETUP_COPY_STAGE_MODE) : -1;
    int written = pointer >= 0
        && write(pointer, GUEST_GIT_FILE, sizeof(GUEST_GIT_FILE) - 1)
            == (ssize_t)(sizeof(GUEST_GIT_FILE) - 1);
    if (pointer >= 0 && close(pointer) != 0) { written = 0; }
    if (lower >= 0 && close(lower) != 0) { written = 0; }
    if (!written) { return -1; }
    char options[SETUP_OVERLAY_OPTIONS_BYTES];
    length = snprintf(options, sizeof(options), "lowerdir=%s:%s" TASK_ROOT
        ",upperdir=%s,workdir=%s,metacopy=off,redirect_dir=off",
        git_lower, task->agent_setup_overlay ? SETUP_OUTPUT_UPPER ":" : "",
        upper, work);
    if (length < 0 || (size_t)length >= sizeof(options)
        || mount("overlay", TASK_ROOT, "overlay",
            MS_NODEV | MS_NOSUID, options) != 0) {
        return -1;
    }
    return 0;
}

struct overlay_failure {
    const char *step;
    char entry[OVERLAY_FAILURE_ENTRY_BYTES];
    int error;
};

static struct overlay_failure overlay_failure;

static int overlay_refused(const char *step, const char *entry, int error)
{
    if (overlay_failure.step != NULL) { return 0; }
    overlay_failure.step = step;
    overlay_failure.error = error;
    size_t length = 0;
    while (entry != NULL && entry[length] != '\0'
        && length + 1 < sizeof(overlay_failure.entry)) {
        unsigned char byte = (unsigned char)entry[length];
        overlay_failure.entry[length] = byte >= OVERLAY_FAILURE_PRINTABLE_FIRST
            && byte <= OVERLAY_FAILURE_PRINTABLE_LAST ? (char)byte : OVERLAY_FAILURE_MASK;
        length++;
    }
    overlay_failure.entry[length] = '\0';
    return 0;
}

static int overlay_step(int succeeded, const char *step, const char *entry)
{
    return succeeded ? 1 : overlay_refused(step, entry, errno);
}

static int conflict_bundle_path(const struct task *task, const char **path)
{
    const char *bundle = NULL;
    for (size_t index = 0; task->environment[index] != NULL; index++) {
        const char *entry = task->environment[index];
        if (strncmp(entry, CONFLICT_BUNDLE_ENV "=", sizeof(CONFLICT_BUNDLE_ENV)) == 0) {
            if (bundle != NULL) { return -1; }
            bundle = entry + sizeof(CONFLICT_BUNDLE_ENV);
        }
    }
    *path = bundle;
    if (bundle == NULL) { return 0; }
    const size_t prefix = sizeof(CONFLICT_BUNDLE_PREFIX) - 1;
    const size_t suffix = sizeof(CONFLICT_BUNDLE_SUFFIX) - 1;
    if (strncmp(bundle, CONFLICT_BUNDLE_PREFIX, prefix) != 0
        || strlen(bundle) != prefix + CONFLICT_BUNDLE_NONCE_HEX_BYTES + suffix
        || strcmp(bundle + prefix + CONFLICT_BUNDLE_NONCE_HEX_BYTES,
            CONFLICT_BUNDLE_SUFFIX) != 0) { return -1; }
    for (size_t index = 0; index < CONFLICT_BUNDLE_NONCE_HEX_BYTES; index++) {
        char value = bundle[prefix + index];
        if (!((value >= '0' && value <= '9')
            || (value >= 'a' && value <= 'f')
            || (value >= 'A' && value <= 'F'))) { return -1; }
    }
    return 0;
}

static int staged_conflict_bundle_file(const char *path)
{
    if (path == NULL) { return STAGED_BUNDLE_MISSING; }
    int file = open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    return file >= 0 ? file
        : errno == ENOENT ? STAGED_BUNDLE_MISSING : STAGED_BUNDLE_OPEN_FAILED;
}

static int bundle_refused(int diagnostic, const char *step, int error, int first,
    int second)
{
    dprintf(diagnostic, "gitvane-service: task bundle %s errno %d\n", step, error);
    if (first >= 0) { close(first); }
    if (second >= 0) { close(second); }
    return -1;
}

static void discard_snapshot(int diagnostic, const char *snapshot_path)
{
    if (unlink(snapshot_path) != 0) {
        bundle_refused(diagnostic, BUNDLE_STEP_SNAPSHOT_UNLINK, errno, -1, -1);
    }
}

static int snapshot_refused(int diagnostic, const char *step, int error,
    const char *snapshot_path, int first, int second)
{
    discard_snapshot(diagnostic, snapshot_path);
    return bundle_refused(diagnostic, step, error, first, second);
}

static int protect_staged_conflict_bundle(const struct task *task, int file,
    const char *path, uint64_t *actual_bytes, uint8_t actual_sha256[MOUNT_SHA256_BYTES],
    int diagnostic)
{
    *actual_bytes = 0;
    mount_sha256(NULL, 0, actual_sha256);
    if (file < 0) {
        if (task->bundle_present) { return STAGED_BUNDLE_MISMATCH; }
        return file == STAGED_BUNDLE_MISSING ? 0
            : bundle_refused(diagnostic, BUNDLE_STEP_UNEXPECTED_FILE, 0, -1, -1);
    }
    if (!task->bundle_present) {
        return bundle_refused(diagnostic, BUNDLE_STEP_UNANNOUNCED, 0, file, -1);
    }
    struct stat metadata;
    if (fstat(file, &metadata) != 0) {
        return bundle_refused(diagnostic, BUNDLE_STEP_FSTAT, errno, file, -1);
    }
    if (!S_ISREG(metadata.st_mode) || metadata.st_nlink != 1) {
        return bundle_refused(diagnostic, BUNDLE_STEP_NOT_REGULAR, 0, file, -1);
    }
    if (metadata.st_size < 0) {
        return bundle_refused(diagnostic, BUNDLE_STEP_NEGATIVE_SIZE, 0, file, -1);
    }
    mode_t staged_mode = metadata.st_mode & 0777;
    char snapshot_path[SETUP_STAGE_PATH_BYTES];
    int length = snprintf(snapshot_path, sizeof(snapshot_path),
        SETUP_AGENT_PREFIX "%ld/" BUNDLE_SNAPSHOT_NAME, (long)getpid());
    if (length <= 0 || (size_t)length >= sizeof(snapshot_path)) {
        return bundle_refused(diagnostic, BUNDLE_STEP_SNAPSHOT_PATH, 0, file, -1);
    }
    int snapshot = open(snapshot_path,
        O_CREAT | O_EXCL | O_NOFOLLOW | O_RDWR | O_CLOEXEC, BUNDLE_SNAPSHOT_MODE);
    if (snapshot < 0) {
        return bundle_refused(diagnostic, BUNDLE_STEP_SNAPSHOT_OPEN, errno, file, -1);
    }
    struct mount_sha256_state hash;
    mount_sha256_init(&hash);
    uint8_t buffer[BUNDLE_COPY_BYTES];
    for (;;) {
        ssize_t read_bytes = read(file, buffer, sizeof(buffer));
        if (read_bytes < 0 && errno == EINTR) { continue; }
        if (read_bytes < 0 || (uint64_t)read_bytes
            > UINT64_MAX - *actual_bytes) {
            return snapshot_refused(diagnostic, BUNDLE_STEP_READ, errno,
                snapshot_path, file, snapshot);
        }
        if (read_bytes == 0) { break; }
        mount_sha256_update(&hash, buffer, (size_t)read_bytes);
        *actual_bytes += (uint64_t)read_bytes;
        int advice = posix_fadvise(file, 0, 0, POSIX_FADV_DONTNEED);
        if (advice != 0) {
            return snapshot_refused(diagnostic, BUNDLE_STEP_FADVISE_SOURCE, advice,
                snapshot_path, file, snapshot);
        }
        if (*actual_bytes > task->bundle_expected_bytes) { continue; }
        size_t offset = 0;
        while (offset < (size_t)read_bytes) {
            ssize_t written = write(snapshot, buffer + offset, (size_t)read_bytes - offset);
            if (written < 0 && errno == EINTR) { continue; }
            if (written <= 0) {
                return snapshot_refused(diagnostic, BUNDLE_STEP_WRITE, errno,
                    snapshot_path, file, snapshot);
            }
            offset += (size_t)written;
        }
        if (fdatasync(snapshot) != 0) {
            return snapshot_refused(diagnostic, BUNDLE_STEP_FDATASYNC, errno,
                snapshot_path, file, snapshot);
        }
        advice = posix_fadvise(snapshot, 0, 0, POSIX_FADV_DONTNEED);
        if (advice != 0) {
            return snapshot_refused(diagnostic, BUNDLE_STEP_FADVISE_SNAPSHOT, advice,
                snapshot_path, file, snapshot);
        }
    }
    if (close(file) != 0) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_CLOSE_SOURCE, errno,
            snapshot_path, -1, snapshot);
    }
    mount_sha256_finish(&hash, actual_sha256);
    if (task->bundle_expected_bytes != *actual_bytes
        || memcmp(task->bundle_expected_sha256, actual_sha256,
            MOUNT_SHA256_BYTES) != 0) {
        close(snapshot);
        discard_snapshot(diagnostic, snapshot_path);
        return STAGED_BUNDLE_MISMATCH;
    }
    if (fchmod(snapshot, STAGED_CONFLICT_BUNDLE_MODE) != 0) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_FCHMOD, errno,
            snapshot_path, snapshot, -1);
    }
    if (fsync(snapshot) != 0) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_FSYNC, errno,
            snapshot_path, snapshot, -1);
    }
    if (close(snapshot) != 0) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_CLOSE_SNAPSHOT, errno,
            snapshot_path, -1, -1);
    }
    if (staged_mode != STAGED_CONFLICT_BUNDLE_MODE) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_MODE, (int)staged_mode,
            snapshot_path, -1, -1);
    }
    struct stat bind_source;
    if (lstat(snapshot_path, &bind_source) != 0) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_BIND_SOURCE, errno,
            snapshot_path, -1, -1);
    }
    if (!S_ISREG(bind_source.st_mode) || bind_source.st_nlink != 1) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_BIND_SOURCE, 0,
            snapshot_path, -1, -1);
    }
    struct stat bind_target;
    if (path == NULL || lstat(path, &bind_target) != 0) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_BIND_TARGET,
            path == NULL ? 0 : errno, snapshot_path, -1, -1);
    }
    if (!S_ISREG(bind_target.st_mode)) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_BIND_TARGET, 0,
            snapshot_path, -1, -1);
    }
    if (mount(snapshot_path, path, NULL, MS_BIND, NULL) != 0) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_BIND, errno, snapshot_path,
            -1, -1);
    }
    if (mount(NULL, path, NULL, MS_BIND | MS_REMOUNT | MS_RDONLY, NULL) != 0) {
        return snapshot_refused(diagnostic, BUNDLE_STEP_REMOUNT, errno,
            snapshot_path, -1, -1);
    }
    if (unlink(snapshot_path) != 0) {
        return bundle_refused(diagnostic, BUNDLE_STEP_SNAPSHOT_UNLINK, errno, -1, -1);
    }
    return 1;
}

static int capability_refused(int diagnostic, const char *step)
{
    dprintf(diagnostic, "gitvane-service: task capability %s errno %d\n", step, errno);
    return -1;
}

static int drop_agent_capabilities(int diagnostic)
{
    struct __user_cap_header_struct header = {
        .version = _LINUX_CAPABILITY_VERSION_3, .pid = 0
    };
    struct __user_cap_data_struct data[_LINUX_CAPABILITY_U32S_3] = {0};
    // Bwrap maps uid 0 into its user namespace only with CAP_SETFCAP
    data[CAP_TO_INDEX(CAP_SETFCAP)].effective = CAP_TO_MASK(CAP_SETFCAP);
    data[CAP_TO_INDEX(CAP_SETFCAP)].permitted = CAP_TO_MASK(CAP_SETFCAP);
    data[CAP_TO_INDEX(CAP_SETFCAP)].inheritable = CAP_TO_MASK(CAP_SETFCAP);
    if (prctl(PR_SET_SECUREBITS, SECBIT_NOROOT | SECBIT_NOROOT_LOCKED) != 0) {
        return capability_refused(diagnostic, CAPABILITY_STEP_SECUREBITS);
    }
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0) {
        return capability_refused(diagnostic, CAPABILITY_STEP_NO_NEW_PRIVS);
    }
    if (syscall(SYS_capset, &header, data) != 0) {
        return capability_refused(diagnostic, CAPABILITY_STEP_CAPSET);
    }
    if (prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_RAISE, CAP_SETFCAP, 0, 0) != 0) {
        return capability_refused(diagnostic, CAPABILITY_STEP_AMBIENT);
    }
    return 0;
}

static int drop_shell_capabilities(int diagnostic)
{
    struct __user_cap_header_struct header = {
        .version = _LINUX_CAPABILITY_VERSION_3, .pid = 0
    };
    struct __user_cap_data_struct none[_LINUX_CAPABILITY_U32S_3] = {0};
    if (drop_agent_capabilities(diagnostic) != 0) { return -1; }
    return syscall(SYS_capset, &header, none) == 0
        ? 0 : capability_refused(diagnostic, CAPABILITY_STEP_CAPSET);
}

static const char *account_home(const struct task *task)
{
    if (strcmp(task->program, CLI_ANTIGRAVITY_PROGRAM) == 0) { return ACCOUNT_ANTIGRAVITY_HOME; }
    if (access(ACCOUNT_DEVICE, F_OK) != 0) { return NULL; }
    if (strcmp(task->program, CLI_CLAUDE_PROGRAM) == 0) { return ACCOUNT_CLAUDE_HOME; }
    return strcmp(task->program, CLI_CODEX_PROGRAM) == 0 ? ACCOUNT_CODEX_HOME : NULL;
}

static int mount_account(const struct task *task, const char *home)
{
    if (home == NULL) { return 0; }
    if (task->preview || task->setup
        || (!task->agent_overlay
            && (unshare(CLONE_NEWNS) != 0
                || mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL) != 0))) {
        return -1;
    }
    return mount(ACCOUNT_DEVICE, home, "ext4", MS_NODEV | MS_NOSUID | MS_SYNCHRONOUS, NULL);
}

static void start_program(const struct task *task, const char *home)
{
    if (home == NULL) {
        execv(task->program, task->arguments);
        return;
    }
    char *arguments[ACCOUNT_LAUNCHER_ARGUMENTS + MAX_ARGUMENTS + 2] = {
        PYTHON_PROGRAM, "-I", ACCOUNT_LAUNCHER
    };
    memcpy(arguments + ACCOUNT_LAUNCHER_ARGUMENTS, task->arguments, sizeof(task->arguments));
    execv(PYTHON_PROGRAM, arguments);
}

static int remove_overlay_entry(int directory, const char *name)
{
    struct stat metadata;
    if (fstatat(directory, name, &metadata, AT_SYMLINK_NOFOLLOW) != 0) {
        return errno == ENOENT ? 0 : -1;
    }
    if (!S_ISDIR(metadata.st_mode)) { return unlinkat(directory, name, 0); }
    int child = openat(directory, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (child < 0) { return -1; }
    DIR *entries = fdopendir(child);
    if (entries == NULL) { close(child); return -1; }
    struct dirent *entry;
    for (;;) {
        errno = 0;
        entry = readdir(entries);
        if (entry == NULL) {
            if (errno != 0) { closedir(entries); return -1; }
            break;
        }
        if (strcmp(entry->d_name, ".") != 0 && strcmp(entry->d_name, "..") != 0
            && remove_overlay_entry(child, entry->d_name) != 0) {
            closedir(entries);
            return -1;
        }
    }
    if (closedir(entries) != 0) { return -1; }
    return unlinkat(directory, name, AT_REMOVEDIR);
}

static int overlay_directory_opaque(int directory)
{
    char value;
    const char *names[] = { "trusted.overlay.opaque", "user.overlay.opaque" };
    for (size_t index = 0; index < sizeof(names) / sizeof(names[0]); index++) {
        ssize_t size = fgetxattr(directory, names[index], &value, sizeof(value));
        if (size == 1) { return value == 'y' ? 1 : 0; }
        if (size >= 0 || (errno != ENODATA && errno != ENOTSUP)) {
            return -1;
        }
    }
    return 0;
}

static char *read_overlay_link(int directory, const char *name, off_t reported_size)
{
    if (reported_size < 0 || (uintmax_t)reported_size >= SIZE_MAX) { return NULL; }
    size_t capacity = (size_t)reported_size + 1;
    char *link = NULL;
    for (;;) {
        char *expanded = realloc(link, capacity);
        if (expanded == NULL) { free(link); return NULL; }
        link = expanded;
        ssize_t size = readlinkat(directory, name, link, capacity);
        if (size < 0) { free(link); return NULL; }
        if ((size_t)size < capacity) {
            link[size] = '\0';
            return link;
        }
        if (capacity > SIZE_MAX / 2) { free(link); return NULL; }
        capacity *= 2;
    }
}

static unsigned long long overlay_copy_sequence;

static int overlay_original_entry(int original, const char *name, struct stat *metadata)
{
    if (original < 0) { return 0; }
    if (fstatat(original, name, metadata, AT_SYMLINK_NOFOLLOW) == 0) { return 1; }
    return errno == ENOENT ? 0 : -1;
}

static int overlay_entry_owner(int original, int target, const char *name,
    struct stat *owner)
{
    int existed = overlay_original_entry(original, name, owner);
    if (existed == 0 && fstat(original >= 0 ? original : target, owner) != 0) {
        existed = -1;
    }
    overlay_step(existed >= 0, "owner", name);
    return existed;
}

static int sync_overlay_file(int source, int target, int original,
    const char *name, mode_t mode)
{
    struct stat previous;
    if (overlay_entry_owner(original, target, name, &previous) < 0) { return -1; }
    uid_t owner = previous.st_uid;
    gid_t group = previous.st_gid;
    int from = openat(source, name, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (!overlay_step(from >= 0, "open upper file", name)) { return -1; }
    if (++overlay_copy_sequence == 0) {
        overlay_refused("copy sequence", name, EOVERFLOW);
        close(from);
        return -1;
    }
    char stage[SETUP_STAGE_PATH_BYTES];
    int length = snprintf(stage, sizeof(stage), SETUP_COPY_STAGE_PREFIX "%ld-%llu",
        (long)getpid(), overlay_copy_sequence);
    if (length < 0 || (size_t)length >= sizeof(stage)) {
        overlay_refused("stage name", name, ENAMETOOLONG);
        close(from);
        return -1;
    }
    int to = openat(target, stage,
        O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, SETUP_COPY_STAGE_MODE);
    if (!overlay_step(to >= 0, "create stage file", name)) { close(from); return -1; }
    char bytes[SETUP_COPY_BYTES];
    ssize_t count;
    int copied = 1;
    while ((count = read(from, bytes, sizeof(bytes))) > 0) {
        ssize_t offset = 0;
        while (offset < count) {
            ssize_t written = write(to, bytes + offset, (size_t)(count - offset));
            if (written <= 0) { copied = 0; break; }
            offset += written;
        }
        if (!copied) { break; }
    }
    copied = overlay_step(copied && count == 0, "copy", name)
        && overlay_step(fchown(to, owner, group) == 0, "chown", name)
        && overlay_step(fchmod(to, mode & SETUP_PERMISSION_BITS) == 0, "chmod", name)
        && overlay_step(fsync(to) == 0, "fsync", name);
    int from_closed = overlay_step(close(from) == 0, "close upper file", name);
    int to_closed = overlay_step(close(to) == 0, "close stage file", name);
    if (!copied || !from_closed || !to_closed) {
        unlinkat(target, stage, 0);
        return -1;
    }
    if (fstatat(target, name, &previous, AT_SYMLINK_NOFOLLOW) != 0) {
        if (!overlay_step(errno == ENOENT, "stat target", name)) {
            unlinkat(target, stage, 0);
            return -1;
        }
    } else if (S_ISDIR(previous.st_mode)
        && !overlay_step(remove_overlay_entry(target, name) == 0, "remove replaced", name)) {
        unlinkat(target, stage, 0);
        return -1;
    }
    if (!overlay_step(renameat(target, stage, target, name) == 0, "rename", name)) {
        unlinkat(target, stage, 0);
        return -1;
    }
    return overlay_step(fsync(target) == 0, "fsync parent", name) ? 0 : -1;
}

static int compare_overlay_object(int source, int target, const char *name)
{
    int from = openat(source, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    int to = openat(target, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    struct stat metadata;
    int equal = from >= 0 && to >= 0 && fstat(to, &metadata) == 0
        && S_ISREG(metadata.st_mode);
    char incoming[SETUP_COPY_BYTES];
    char existing[SETUP_COPY_BYTES];
    while (equal) {
        ssize_t count = read(from, incoming, sizeof(incoming));
        if (count < 0) { equal = 0; break; }
        ssize_t offset = 0;
        while (offset < count) {
            ssize_t received = read(to, existing + offset, (size_t)(count - offset));
            if (received <= 0) { equal = 0; break; }
            offset += received;
        }
        if (!equal || memcmp(incoming, existing, (size_t)count) != 0) {
            equal = 0; break;
        }
        if (count == 0) {
            equal = read(to, existing, sizeof(existing)) == 0;
            break;
        }
    }
    if (from >= 0 && close(from) != 0) { equal = 0; }
    if (to >= 0 && close(to) != 0) { equal = 0; }
    return equal ? 0 : -1;
}

static int sync_overlay_directory(int source, int target, int original,
    const char *deferred, int objects)
{
    int opaque = overlay_directory_opaque(source);
    if (!overlay_step(opaque >= 0, "opaque", NULL)) { return -1; }
    if (opaque && !objects) {
        DIR *existing = fdopendir(dup(target));
        if (!overlay_step(existing != NULL, "open opaque target", NULL)) { return -1; }
        struct dirent *entry;
        for (;;) {
            errno = 0;
            entry = readdir(existing);
            if (entry == NULL) {
                if (!overlay_step(errno == 0, "read opaque target", NULL)) {
                    closedir(existing);
                    return -1;
                }
                break;
            }
            if (strcmp(entry->d_name, ".") != 0 && strcmp(entry->d_name, "..") != 0
                && !(deferred != NULL && strcmp(entry->d_name, deferred) == 0)
                && !overlay_step(remove_overlay_entry(target, entry->d_name) == 0,
                    "remove opaque", entry->d_name)) {
                closedir(existing);
                return -1;
            }
        }
        if (!overlay_step(closedir(existing) == 0, "close opaque target", NULL)) { return -1; }
    }
    DIR *changes = fdopendir(dup(source));
    if (!overlay_step(changes != NULL, "open upper", NULL)) { return -1; }
    struct dirent *entry;
    for (;;) {
        errno = 0;
        entry = readdir(changes);
        if (entry == NULL) {
            if (!overlay_step(errno == 0, "read upper", NULL)) { closedir(changes); return -1; }
            break;
        }
        const char *name = entry->d_name;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) { continue; }
        if (deferred != NULL && strcmp(name, deferred) == 0) { continue; }
        struct stat metadata;
        if (!overlay_step(fstatat(source, name, &metadata, AT_SYMLINK_NOFOLLOW) == 0,
                "stat upper", name)) {
            closedir(changes);
            return -1;
        }
        if (S_ISCHR(metadata.st_mode) && metadata.st_rdev == 0) {
            if (objects) { continue; }
            if (!overlay_step(remove_overlay_entry(target, name) == 0, "remove whiteout", name)) {
                closedir(changes);
                return -1;
            }
            continue;
        }
        if (S_ISDIR(metadata.st_mode)) {
            struct stat previous;
            int original_exists = overlay_entry_owner(original, target, name, &previous);
            if (original_exists < 0) { closedir(changes); return -1; }
            uid_t owner = previous.st_uid;
            gid_t group = previous.st_gid;
            int prior = -1;
            if (original_exists && S_ISDIR(previous.st_mode)) {
                prior = openat(original, name,
                    O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
                if (!overlay_step(prior >= 0, "open original directory", name)) {
                    closedir(changes);
                    return -1;
                }
            }
            int exists = fstatat(target, name, &previous, AT_SYMLINK_NOFOLLOW) == 0;
            int refused = !overlay_step(exists || errno == ENOENT, "stat target", name)
                || (objects && exists && !S_ISDIR(previous.st_mode)
                    && !overlay_refused("objects type", name, ENOTDIR))
                || (exists && !S_ISDIR(previous.st_mode)
                    && !overlay_step(remove_overlay_entry(target, name) == 0,
                        "remove replaced", name))
                || !overlay_step(mkdirat(target, name,
                    metadata.st_mode & SETUP_PERMISSION_BITS) == 0 || errno == EEXIST,
                    "mkdir", name);
            if (refused) {
                if (prior >= 0) { close(prior); }
                closedir(changes);
                return -1;
            }
            int keep = objects && exists;
            int from = openat(source, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            int to = openat(target, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            int copied = overlay_step(from >= 0, "open upper directory", name)
                && overlay_step(to >= 0, "open target directory", name)
                && (keep || overlay_step(fchown(to, owner, group) == 0, "chown", name))
                && sync_overlay_directory(from, to, prior, NULL, objects) == 0
                && (keep || overlay_step(fchmod(to,
                    metadata.st_mode & SETUP_PERMISSION_BITS) == 0, "chmod", name))
                && overlay_step(fsync(to) == 0, "fsync", name)
                && overlay_step(fsync(target) == 0, "fsync parent", name);
            if (from >= 0) { close(from); }
            if (to >= 0) { close(to); }
            if (prior >= 0 && close(prior) != 0) { copied = 0; }
            if (!copied) { closedir(changes); return -1; }
            continue;
        }
        if (S_ISLNK(metadata.st_mode)) {
            if (objects) {
                overlay_refused("objects symlink", name, ELOOP);
                closedir(changes);
                return -1;
            }
            struct stat previous;
            if (overlay_entry_owner(original, target, name, &previous) < 0) {
                closedir(changes);
                return -1;
            }
            char *link = read_overlay_link(source, name, metadata.st_size);
            if (!overlay_step(link != NULL, "read link", name)) { closedir(changes); return -1; }
            int copied = overlay_step(remove_overlay_entry(target, name) == 0,
                    "remove replaced", name)
                && overlay_step(symlinkat(link, target, name) == 0, "symlink", name)
                && overlay_step(fchownat(target, name, previous.st_uid, previous.st_gid,
                    AT_SYMLINK_NOFOLLOW) == 0, "chown", name)
                && overlay_step(fsync(target) == 0, "fsync parent", name);
            free(link);
            if (!copied) { closedir(changes); return -1; }
            continue;
        }
        if (!S_ISREG(metadata.st_mode)) {
            overlay_refused("unsupported type", name, EINVAL);
            closedir(changes);
            return -1;
        }
        if (objects) {
            struct stat previous;
            int exists = overlay_original_entry(target, name, &previous);
            if (!overlay_step(exists >= 0, "stat object", name)
                || (exists && !overlay_step(compare_overlay_object(source, target, name) == 0,
                    "object differs", name))) {
                closedir(changes); return -1;
            }
            if (exists) { continue; }
        }
        if (sync_overlay_file(source, target, original, name, metadata.st_mode) != 0) {
            closedir(changes);
            return -1;
        }
    }
    return overlay_step(closedir(changes) == 0, "close upper", NULL) ? 0 : -1;
}

struct overlay_change {
    struct overlay_change *next;
    char *name;
    int previous;
    int installed;
};

static void free_overlay_changes(struct overlay_change *changes)
{
    while (changes != NULL) {
        struct overlay_change *next = changes->next;
        free(changes->name);
        free(changes);
        changes = next;
    }
}

static int collect_overlay_changes(int directory, struct overlay_change **changes,
    int original)
{
    int descriptor = openat(directory, ".", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (descriptor < 0) { return -1; }
    DIR *entries = fdopendir(descriptor);
    if (entries == NULL) { close(descriptor); return -1; }
    struct dirent *entry;
    for (;;) {
        errno = 0;
        entry = readdir(entries);
        if (entry == NULL) {
            if (errno != 0) { closedir(entries); return -1; }
            break;
        }
        const char *name = entry->d_name;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) { continue; }
        if (strcmp(name, ".git") == 0) {
            if (original) { continue; }
            overlay_refused("upper git link", name, EPERM);
            closedir(entries);
            return -1;
        }
        if (strcmp(name, GUEST_GIT_DIRECTORY) == 0) {
            struct stat metadata;
            if (!original && (fstatat(directory, name, &metadata, AT_SYMLINK_NOFOLLOW) != 0
                || !S_ISDIR(metadata.st_mode))) {
                overlay_refused("upper guest git type", name, ENOTDIR);
                closedir(entries);
                return -1;
            }
            continue;
        }
        if (strncmp(name, SETUP_MERGE_STAGE_PREFIX,
                sizeof(SETUP_MERGE_STAGE_PREFIX) - 1) == 0
            || strncmp(name, SETUP_CLEANUP_STAGE_PREFIX,
                sizeof(SETUP_CLEANUP_STAGE_PREFIX) - 1) == 0) {
            overlay_refused("upper stage entry", name, EEXIST);
            closedir(entries);
            return -1;
        }
        struct overlay_change *change = *changes;
        while (change != NULL && strcmp(change->name, name) != 0) {
            change = change->next;
        }
        if (change != NULL) { continue; }
        change = calloc(1, sizeof(*change));
        if (change == NULL) { closedir(entries); return -1; }
        change->name = strdup(name);
        if (change->name == NULL) { free(change); closedir(entries); return -1; }
        change->next = *changes;
        *changes = change;
    }
    return closedir(entries) == 0 ? 0 : -1;
}

static int copy_overlay_regular_file(int source, int target, const char *name,
    const struct stat *expected)
{
    int from = openat(source, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    if (from < 0) { return -1; }
    struct stat metadata;
    if (fstat(from, &metadata) != 0 || !S_ISREG(metadata.st_mode)
        || metadata.st_dev != expected->st_dev || metadata.st_ino != expected->st_ino) {
        close(from);
        return -1;
    }
    int to = openat(target, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
        SETUP_COPY_STAGE_MODE);
    if (to < 0) { close(from); return -1; }
    char bytes[SETUP_COPY_BYTES];
    ssize_t count;
    int copied = 1;
    while ((count = read(from, bytes, sizeof(bytes))) > 0) {
        ssize_t offset = 0;
        while (offset < count) {
            ssize_t written = write(to, bytes + offset, (size_t)(count - offset));
            if (written <= 0) { copied = 0; break; }
            offset += written;
        }
        if (!copied) { break; }
    }
    struct timespec times[2] = { metadata.st_atim, metadata.st_mtim };
    copied = overlay_step(copied && count == 0, "copy original", name)
        && overlay_step(fchown(to, metadata.st_uid, metadata.st_gid) == 0,
            "chown original", name)
        && overlay_step(fchmod(to, metadata.st_mode & SETUP_PRESERVED_MODE_BITS) == 0,
            "chmod original", name)
        && overlay_step(futimens(to, times) == 0, "times original", name)
        && overlay_step(fsync(to) == 0, "fsync original", name);
    if (close(from) != 0) { copied = 0; }
    if (close(to) != 0) { copied = 0; }
    if (!copied) { unlinkat(target, name, 0); }
    return copied ? 0 : -1;
}

static int copy_overlay_entry(int source, int target, const char *name)
{
    struct stat metadata;
    if (fstatat(source, name, &metadata, AT_SYMLINK_NOFOLLOW) != 0) { return -1; }
    if (S_ISREG(metadata.st_mode)) {
        return copy_overlay_regular_file(source, target, name, &metadata);
    }
    if (S_ISLNK(metadata.st_mode)) {
        return overlay_step(linkat(source, name, target, name, 0) == 0,
            "link original", name) ? 0 : -1;
    }
    if (!S_ISDIR(metadata.st_mode)) {
        overlay_refused("original type", name, EINVAL);
        return -1;
    }
    if (!overlay_step(mkdirat(target, name, SETUP_DIRECTORY_MODE) == 0,
            "mkdir original", name)) { return -1; }
    int from = openat(source, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int to = openat(target, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (from < 0 || to < 0) {
        if (from >= 0) { close(from); }
        if (to >= 0) { close(to); }
        return -1;
    }
    int descriptor = dup(from);
    if (descriptor < 0) { close(from); close(to); return -1; }
    DIR *entries = fdopendir(descriptor);
    if (entries == NULL) { close(descriptor); close(from); close(to); return -1; }
    int copied = 1;
    struct dirent *entry;
    for (;;) {
        errno = 0;
        entry = readdir(entries);
        if (entry == NULL) {
            if (errno != 0) { copied = 0; }
            break;
        }
        if (strcmp(entry->d_name, ".") != 0 && strcmp(entry->d_name, "..") != 0
            && copy_overlay_entry(from, to, entry->d_name) != 0) {
            copied = 0;
            break;
        }
    }
    if (closedir(entries) != 0) { copied = 0; }
    struct timespec times[2] = { metadata.st_atim, metadata.st_mtim };
    copied = copied
        && overlay_step(fchown(to, metadata.st_uid, metadata.st_gid) == 0,
            "chown original", name)
        && overlay_step(fchmod(to, metadata.st_mode & SETUP_PRESERVED_MODE_BITS) == 0,
            "chmod original", name)
        && overlay_step(futimens(to, times) == 0, "times original", name)
        && overlay_step(fsync(to) == 0, "fsync original", name);
    if (close(from) != 0) { copied = 0; }
    if (close(to) != 0) { copied = 0; }
    return copied ? 0 : -1;
}

static int sync_overlay_parent(int directory, const char *name)
{
    if (strncmp(name, GUEST_GIT_DIRECTORY "/", sizeof(GUEST_GIT_DIRECTORY)) != 0) {
        return fsync(directory);
    }
    int parent = openat(directory, GUEST_GIT_DIRECTORY,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (parent < 0) { return -1; }
    int synced = fsync(parent) == 0;
    return close(parent) == 0 && synced ? 0 : -1;
}

static int sync_overlay_move(int from, int to, const char *name)
{
    return sync_overlay_parent(from, name) == 0
        && sync_overlay_parent(to, name) == 0 ? 0 : -1;
}

static int rollback_overlay_changes(int worktree, int next, int old,
    struct overlay_change *changes)
{
    int restored = 1;
    for (struct overlay_change *change = changes; change != NULL; change = change->next) {
        if (change->installed && (renameat(worktree, change->name, next, change->name) != 0
            || sync_overlay_move(worktree, next, change->name) != 0)) {
            restored = 0;
            continue;
        }
        if (change->previous && (renameat(old, change->name, worktree, change->name) != 0
            || sync_overlay_move(old, worktree, change->name) != 0)) {
            restored = 0;
        }
    }
    return restored ? 0 : -1;
}

static int commit_overlay_changes(int worktree, int next, int old,
    struct overlay_change *changes)
{
    for (struct overlay_change *change = changes; change != NULL; change = change->next) {
        struct stat metadata;
        int failed;
        if (fstatat(worktree, change->name, &metadata, AT_SYMLINK_NOFOLLOW) == 0) {
            failed = !overlay_step(renameat(worktree, change->name, old, change->name) == 0,
                "retire", change->name);
            change->previous = !failed;
            failed = failed || !overlay_step(sync_overlay_move(worktree, old, change->name) == 0,
                "sync retire", change->name);
        } else {
            failed = !overlay_step(errno == ENOENT, "stat worktree", change->name);
        }
        if (!failed && fstatat(next, change->name, &metadata, AT_SYMLINK_NOFOLLOW) == 0) {
            failed = !overlay_step(renameat(next, change->name, worktree, change->name) == 0,
                "install", change->name);
            change->installed = !failed;
            failed = failed || !overlay_step(sync_overlay_move(next, worktree, change->name) == 0,
                "sync install", change->name);
        } else if (!failed) {
            failed = !overlay_step(errno == ENOENT, "stat staged", change->name);
        }
        if (failed) {
            return rollback_overlay_changes(worktree, next, old, changes) == 0 ? -1 : -2;
        }
    }
    return 0;
}

static int overlay_stage_marker(int stage, const char *name)
{
    int marker = openat(stage, name,
        O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, SETUP_COPY_STAGE_MODE);
    if (marker < 0) { return -1; }
    int synced = fsync(marker) == 0;
    int closed = close(marker) == 0;
    return synced && closed && fsync(stage) == 0 ? 0 : -1;
}

static int overlay_stage_has(int stage, const char *name)
{
    struct stat metadata;
    if (fstatat(stage, name, &metadata, AT_SYMLINK_NOFOLLOW) == 0) {
        return S_ISREG(metadata.st_mode) && metadata.st_size == 0 ? 1 : -1;
    }
    return errno == ENOENT ? 0 : -1;
}

static int overlay_stage_empty(int stage)
{
    int descriptor = dup(stage);
    if (descriptor < 0) { return -1; }
    DIR *entries = fdopendir(descriptor);
    if (entries == NULL) { close(descriptor); return -1; }
    int empty = 1;
    struct dirent *entry;
    for (;;) {
        errno = 0;
        entry = readdir(entries);
        if (entry == NULL) {
            if (errno != 0) { empty = -1; }
            break;
        }
        if (strcmp(entry->d_name, ".") != 0 && strcmp(entry->d_name, "..") != 0) {
            empty = 0; break;
        }
    }
    if (closedir(entries) != 0) { empty = -1; }
    return empty;
}

static int remove_overlay_stage(int worktree, const char *name)
{
    int stage = openat(worktree, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (stage < 0) { return -1; }
    int building = overlay_stage_has(stage, SETUP_MERGE_BUILDING);
    if (building < 0 || (building == 0 && overlay_stage_empty(stage) != 1)) {
        close(stage);
        return -1;
    }
    int descriptor = openat(stage, ".", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (descriptor < 0) { close(stage); return -1; }
    DIR *entries = fdopendir(descriptor);
    if (entries == NULL) { close(descriptor); close(stage); return -1; }
    int removed = 1;
    struct dirent *entry;
    for (;;) {
        errno = 0;
        entry = readdir(entries);
        if (entry == NULL) {
            if (errno != 0) { removed = 0; }
            break;
        }
        if (strcmp(entry->d_name, ".") != 0 && strcmp(entry->d_name, "..") != 0
            && strcmp(entry->d_name, SETUP_MERGE_BUILDING) != 0
            && remove_overlay_entry(stage, entry->d_name) != 0) {
            removed = 0; break;
        }
    }
    if (closedir(entries) != 0) { removed = 0; }
    if (removed && building == 1
        && unlinkat(stage, SETUP_MERGE_BUILDING, 0) != 0) { removed = 0; }
    if (close(stage) != 0) { removed = 0; }
    return removed && unlinkat(worktree, name, AT_REMOVEDIR) == 0 ? 0 : -1;
}

static int prepare_overlay_manifest(int stage, int next, int old,
    int worktree, struct overlay_change *changes)
{
    if (mkdirat(stage, SETUP_MERGE_INSTALL, SETUP_DIRECTORY_MODE) != 0
        || mkdirat(stage, SETUP_MERGE_DELETE, SETUP_DIRECTORY_MODE) != 0) { return -1; }
    int install = openat(stage, SETUP_MERGE_INSTALL,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int deletion = openat(stage, SETUP_MERGE_DELETE,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int prepared = install >= 0 && deletion >= 0;
    struct stat git_metadata;
    if (prepared && fstatat(next, GUEST_GIT_DIRECTORY, &git_metadata,
            AT_SYMLINK_NOFOLLOW) == 0) {
        prepared = mkdirat(install, GUEST_GIT_DIRECTORY, SETUP_DIRECTORY_MODE) == 0
            && mkdirat(deletion, GUEST_GIT_DIRECTORY, SETUP_DIRECTORY_MODE) == 0
            && sync_overlay_parent(install, GUEST_GIT_DIRECTORY "/") == 0
            && sync_overlay_parent(deletion, GUEST_GIT_DIRECTORY "/") == 0
            && sync_overlay_parent(old, GUEST_GIT_DIRECTORY "/") == 0;
    } else if (prepared && errno != ENOENT) {
        prepared = 0;
    }
    for (struct overlay_change *change = changes; prepared && change != NULL;
        change = change->next) {
        struct stat metadata;
        int target = -1;
        if (fstatat(next, change->name, &metadata, AT_SYMLINK_NOFOLLOW) == 0) {
            target = install;
        } else if (errno == ENOENT) {
            target = deletion;
        }
        prepared = target >= 0 && overlay_stage_marker(target, change->name) == 0
            && sync_overlay_parent(target, change->name) == 0;
    }
    if (prepared) {
        prepared = fsync(install) == 0 && fsync(deletion) == 0
            && fsync(next) == 0 && fsync(old) == 0 && fsync(worktree) == 0
            && overlay_stage_marker(stage, SETUP_MERGE_READY) == 0;
    }
    if (install >= 0 && close(install) != 0) { prepared = 0; }
    if (deletion >= 0 && close(deletion) != 0) { prepared = 0; }
    return prepared ? 0 : -1;
}

static int recover_overlay_manifest_entries(int worktree, int next, int old,
    int manifest, int installing)
{
    int descriptor = dup(manifest);
    if (descriptor < 0) { return -1; }
    DIR *entries = fdopendir(descriptor);
    if (entries == NULL) { close(descriptor); return -1; }
    int recovered = 1;
    struct dirent *entry;
    for (;;) {
        errno = 0;
        entry = readdir(entries);
        if (entry == NULL) {
            if (errno != 0) { recovered = 0; }
            break;
        }
        const char *name = entry->d_name;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) { continue; }
        if (strcmp(name, GUEST_GIT_DIRECTORY) == 0) {
            int current_git = openat(worktree, name,
                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            int next_git = openat(next, name,
                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            int old_git = openat(old, name,
                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            int manifest_git = openat(manifest, name,
                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            recovered = current_git >= 0 && next_git >= 0 && old_git >= 0
                && manifest_git >= 0
                && recover_overlay_manifest_entries(current_git, next_git, old_git,
                    manifest_git, installing) == 0;
            if (current_git >= 0) { close(current_git); }
            if (next_git >= 0) { close(next_git); }
            if (old_git >= 0) { close(old_git); }
            if (manifest_git >= 0) { close(manifest_git); }
            if (!recovered) { break; }
            continue;
        }
        if (overlay_stage_has(manifest, name) != 1) { recovered = 0; break; }
        struct stat metadata;
        int candidate = fstatat(next, name, &metadata, AT_SYMLINK_NOFOLLOW);
        if (candidate != 0 && errno != ENOENT) { recovered = 0; break; }
        int current = fstatat(worktree, name, &metadata, AT_SYMLINK_NOFOLLOW);
        if (current != 0 && errno != ENOENT) { recovered = 0; break; }
        int previous = fstatat(old, name, &metadata, AT_SYMLINK_NOFOLLOW);
        if (previous != 0 && errno != ENOENT) { recovered = 0; break; }
        if (installing && candidate != 0 && current != 0) {
            recovered = 0; break;
        }
        if (candidate == 0 || !installing) {
            if (previous == 0 && current == 0) { recovered = 0; break; }
            if (previous != 0 && current == 0
                && (renameat(worktree, name, old, name) != 0
                    || sync_overlay_move(worktree, old, name) != 0)) {
                recovered = 0; break;
            }
            if (installing && candidate == 0
                && (renameat(next, name, worktree, name) != 0
                    || sync_overlay_move(next, worktree, name) != 0)) {
                recovered = 0; break;
            }
            if (fsync(worktree) != 0 || fsync(next) != 0 || fsync(old) != 0) {
                recovered = 0; break;
            }
        }
    }
    if (closedir(entries) != 0) { recovered = 0; }
    return recovered ? 0 : -1;
}

static int recover_overlay_stage(int worktree, const char *name)
{
    int stage = openat(worktree, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (stage < 0) { return -1; }
    struct stat metadata;
    int valid = fstat(stage, &metadata) == 0 && metadata.st_uid == geteuid()
        && (metadata.st_mode & 0777) == SETUP_DIRECTORY_MODE;
    int ready = valid ? overlay_stage_has(stage, SETUP_MERGE_READY) : -1;
    int settled = ready >= 0 ? overlay_stage_has(stage, SETUP_MERGE_SETTLED) : -1;
    int building = settled >= 0 ? overlay_stage_has(stage, SETUP_MERGE_BUILDING) : -1;
    int recovered = ready >= 0 && settled >= 0
        && (building == 1 || (building == 0 && ready == 0 && settled == 0
            && overlay_stage_empty(stage) == 1));
    if (recovered && ready == 1 && settled == 0) {
        int next = openat(stage, SETUP_MERGE_NEXT,
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
        int old = openat(stage, SETUP_MERGE_OLD,
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
        int install = openat(stage, SETUP_MERGE_INSTALL,
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
        int deletion = openat(stage, SETUP_MERGE_DELETE,
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
        recovered = next >= 0 && old >= 0 && install >= 0 && deletion >= 0
            && recover_overlay_manifest_entries(worktree, next, old, install, 1) == 0
            && recover_overlay_manifest_entries(worktree, next, old, deletion, 0) == 0
            && overlay_stage_marker(stage, SETUP_MERGE_SETTLED) == 0;
        if (next >= 0) { close(next); }
        if (old >= 0) { close(old); }
        if (install >= 0) { close(install); }
        if (deletion >= 0) { close(deletion); }
    }
    if (close(stage) != 0) { recovered = 0; }
    if (recovered) {
        char cleanup[SETUP_STAGE_PATH_BYTES];
        int length = snprintf(cleanup, sizeof(cleanup), SETUP_CLEANUP_STAGE_PREFIX "%s",
            name + sizeof(SETUP_MERGE_STAGE_PREFIX) - 1);
        recovered = length >= 0 && (size_t)length < sizeof(cleanup)
            && renameat(worktree, name, worktree, cleanup) == 0
            && fsync(worktree) == 0
            && remove_overlay_stage(worktree, cleanup) == 0;
    }
    return recovered ? 0 : -1;
}

static int recover_agent_overlays(void)
{
    int worktree = open(TASK_ROOT, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (worktree < 0) { return -1; }
    int descriptor = dup(worktree);
    if (descriptor < 0) { close(worktree); return -1; }
    DIR *entries = fdopendir(descriptor);
    if (entries == NULL) { close(descriptor); close(worktree); return -1; }
    int recovered = 1;
    struct dirent *entry;
    for (;;) {
        errno = 0;
        entry = readdir(entries);
        if (entry == NULL) {
            if (errno != 0) { recovered = 0; }
            break;
        }
        if (strncmp(entry->d_name, SETUP_MERGE_STAGE_PREFIX,
                sizeof(SETUP_MERGE_STAGE_PREFIX) - 1) == 0) {
            if (recover_overlay_stage(worktree, entry->d_name) != 0) {
                recovered = 0; break;
            }
        } else if (strncmp(entry->d_name, SETUP_CLEANUP_STAGE_PREFIX,
                sizeof(SETUP_CLEANUP_STAGE_PREFIX) - 1) == 0) {
            int cleanup = openat(worktree, entry->d_name,
                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            struct stat metadata;
            int valid = cleanup >= 0 && fstat(cleanup, &metadata) == 0
                && metadata.st_uid == geteuid()
                && (metadata.st_mode & 0777) == SETUP_DIRECTORY_MODE;
            int building = valid ? overlay_stage_has(cleanup, SETUP_MERGE_BUILDING) : 0;
            int empty = valid && building == 0 ? overlay_stage_empty(cleanup) : 0;
            if ((cleanup >= 0 && close(cleanup) != 0) || building < 0 || empty < 0) {
                recovered = 0; break;
            }
            if ((building == 1 || empty == 1)
                && remove_overlay_stage(worktree, entry->d_name) != 0) {
                recovered = 0; break;
            }
        }
    }
    if (closedir(entries) != 0) { recovered = 0; }
    if (close(worktree) != 0) { recovered = 0; }
    return recovered ? 0 : -1;
}

static int merge_guest_git(int upper, int worktree, int next, int old,
    struct overlay_change **changes)
{
    struct stat metadata;
    if (fstatat(upper, GUEST_GIT_DIRECTORY, &metadata, AT_SYMLINK_NOFOLLOW) != 0) {
        return overlay_step(errno == ENOENT, "stat upper guest git", NULL) ? 0 : -1;
    }
    int source = openat(upper, GUEST_GIT_DIRECTORY,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int target = openat(worktree, GUEST_GIT_DIRECTORY,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int objects_source = source >= 0 ? openat(source, GUEST_GIT_OBJECTS,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    int objects_unchanged = source >= 0 && objects_source < 0 && errno == ENOENT;
    int objects_target = objects_source >= 0 && target >= 0 ? openat(target, GUEST_GIT_OBJECTS,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    int opaque = source >= 0 ? overlay_directory_opaque(source) : -1;
    int merged = overlay_step(source >= 0, "open upper guest git", NULL)
        && overlay_step(target >= 0, "open guest git", NULL)
        && (opaque == 0 || overlay_refused("opaque guest git", NULL, EPERM))
        && (objects_unchanged || (overlay_step(objects_target >= 0, "open guest objects", NULL)
            && sync_overlay_directory(objects_source, objects_target, objects_target,
                NULL, 1) == 0
            && overlay_step(fsync(objects_target) == 0, "fsync guest objects", NULL)))
        && overlay_step(fsync(target) == 0, "fsync guest git", NULL)
        && overlay_step(mkdirat(next, GUEST_GIT_DIRECTORY, SETUP_DIRECTORY_MODE) == 0,
            "mkdir staged guest git", NULL)
        && overlay_step(mkdirat(old, GUEST_GIT_DIRECTORY, SETUP_DIRECTORY_MODE) == 0,
            "mkdir retired guest git", NULL);
    int staged = merged ? openat(next, GUEST_GIT_DIRECTORY,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    struct overlay_change *git_changes = NULL;
    merged = merged && overlay_step(staged >= 0, "open staged guest git", NULL)
        && collect_overlay_changes(source, &git_changes, 0) == 0;
    for (struct overlay_change *change = git_changes; merged && change != NULL;
        change = change->next) {
        if (strcmp(change->name, GUEST_GIT_OBJECTS) == 0) { continue; }
        int exists = overlay_original_entry(target, change->name, &metadata);
        merged = overlay_step(exists >= 0, "stat guest git", change->name)
            && (!exists || copy_overlay_entry(target, staged, change->name) == 0);
    }
    merged = merged && sync_overlay_directory(source, staged, target,
        GUEST_GIT_OBJECTS, 0) == 0
        && overlay_step(fsync(staged) == 0, "fsync staged guest git", NULL);
    while (git_changes != NULL) {
        struct overlay_change *change = git_changes;
        git_changes = change->next;
        if (merged && strcmp(change->name, GUEST_GIT_OBJECTS) != 0) {
            char path[SETUP_STAGE_PATH_BYTES];
            int length = snprintf(path, sizeof(path), GUEST_GIT_DIRECTORY "/%s",
                change->name);
            char *prefixed = length > 0 && (size_t)length < sizeof(path)
                ? strdup(path) : NULL;
            if (prefixed != NULL) {
                free(change->name);
                change->name = prefixed;
                change->next = *changes;
                *changes = change;
                continue;
            }
            merged = 0;
        }
        change->next = NULL;
        free_overlay_changes(change);
    }
    if (staged >= 0 && close(staged) != 0) { merged = 0; }
    if (objects_target >= 0 && close(objects_target) != 0) { merged = 0; }
    if (objects_source >= 0 && close(objects_source) != 0) { merged = 0; }
    if (target >= 0 && close(target) != 0) { merged = 0; }
    if (source >= 0 && close(source) != 0) { merged = 0; }
    return merged ? 0 : -1;
}

static int sync_agent_overlay(pid_t child)
{
    char name[SETUP_STAGE_PATH_BYTES];
    memset(&overlay_failure, 0, sizeof(overlay_failure));
    int length = snprintf(name, sizeof(name), SETUP_AGENT_NAME_PREFIX "%ld", (long)child);
    if (length < 0 || (size_t)length >= sizeof(name)) { return -1; }
    int output = open(SETUP_OUTPUT_DIRECTORY, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int run = output >= 0 ? openat(output, name,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    int upper = run >= 0 ? openat(run, SETUP_AGENT_UPPER,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    int worktree = open(TASK_ROOT, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    struct overlay_change *changes = NULL;
    int opaque = upper >= 0 ? overlay_directory_opaque(upper) : -1;
    int prepared = overlay_step(output >= 0, "open output", NULL)
        && overlay_step(run >= 0, "open agent run", NULL)
        && overlay_step(upper >= 0, "open upper", NULL)
        && overlay_step(worktree >= 0, "open worktree", NULL)
        && overlay_step(opaque >= 0, "opaque", NULL)
        && overlay_step(collect_overlay_changes(upper, &changes, 0) == 0, "collect upper", NULL)
        && (!opaque || overlay_step(collect_overlay_changes(worktree, &changes, 1) == 0,
            "collect worktree", NULL));
    char stage[SETUP_STAGE_PATH_BYTES];
    int stage_created = 0;
    if (prepared) {
        if (++overlay_copy_sequence == 0) { prepared = 0; }
        int stage_length = snprintf(stage, sizeof(stage),
            SETUP_MERGE_STAGE_PREFIX "%ld-%llu", (long)getpid(), overlay_copy_sequence);
        if (stage_length < 0 || (size_t)stage_length >= sizeof(stage)) { prepared = 0; }
    }
    if (prepared) {
        stage_created = overlay_step(mkdirat(worktree, stage, SETUP_DIRECTORY_MODE) == 0,
            "mkdir stage", NULL);
        prepared = stage_created;
    }
    int staging = stage_created ? openat(worktree, stage,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    if (prepared) {
        prepared = overlay_step(staging >= 0, "open stage", NULL)
            && overlay_step(overlay_stage_marker(staging, SETUP_MERGE_BUILDING) == 0,
                "building marker", NULL)
            && overlay_step(mkdirat(staging, SETUP_MERGE_NEXT, SETUP_DIRECTORY_MODE) == 0,
                "mkdir next", NULL)
            && overlay_step(mkdirat(staging, SETUP_MERGE_OLD, SETUP_DIRECTORY_MODE) == 0,
                "mkdir old", NULL);
    }
    int next = prepared ? openat(staging, SETUP_MERGE_NEXT,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    int old = prepared ? openat(staging, SETUP_MERGE_OLD,
        O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    prepared = prepared && overlay_step(next >= 0, "open next", NULL)
        && overlay_step(old >= 0, "open old", NULL);
    for (struct overlay_change *change = changes; prepared && !opaque && change != NULL;
        change = change->next) {
        struct stat metadata;
        if (fstatat(worktree, change->name, &metadata, AT_SYMLINK_NOFOLLOW) == 0) {
            prepared = overlay_step(copy_overlay_entry(worktree, next, change->name) == 0,
                "copy original", change->name);
        } else {
            prepared = overlay_step(errno == ENOENT, "stat worktree", change->name);
        }
    }
    if (prepared) {
        prepared = overlay_step(sync_overlay_directory(upper, next, worktree,
                GUEST_GIT_DIRECTORY, 0) == 0, "upper walk", NULL)
            && overlay_step(merge_guest_git(upper, worktree, next, old, &changes) == 0,
                "guest git merge", NULL);
    }
    if (prepared) {
        prepared = overlay_step(prepare_overlay_manifest(staging, next, old, worktree,
            changes) == 0, "manifest", NULL);
    }
    if (upper >= 0) { close(upper); }
    if (run >= 0) { close(run); }
    int committed = prepared ? commit_overlay_changes(worktree, next, old, changes) : -1;
    int cleanup_residue = 0;
    if (prepared && committed != -2
        && !overlay_step(overlay_stage_marker(staging, SETUP_MERGE_SETTLED) == 0,
            "settled marker", NULL)) {
        committed = -2;
    }
    if (committed == 0
        && !overlay_step(remove_overlay_entry(output, name) == 0, "remove agent run", NULL)) {
        cleanup_residue = 1;
    }
    if (next >= 0) { close(next); }
    if (old >= 0) { close(old); }
    if (staging >= 0) { close(staging); }
    if (stage_created && committed != -2) {
        char cleanup[SETUP_STAGE_PATH_BYTES];
        int length = snprintf(cleanup, sizeof(cleanup),
            SETUP_CLEANUP_STAGE_PREFIX "%ld-%llu", (long)getpid(), overlay_copy_sequence);
        if (length < 0 || (size_t)length >= sizeof(cleanup)
            || !overlay_step(renameat(worktree, stage, worktree, cleanup) == 0,
                "rename stage", NULL)
            || !overlay_step(fsync(worktree) == 0, "fsync worktree", NULL)
            || !overlay_step(remove_overlay_stage(worktree, cleanup) == 0,
                "remove stage", NULL)) { cleanup_residue = 1; }
    }
    if (worktree >= 0) { close(worktree); }
    if (output >= 0) { close(output); }
    free_overlay_changes(changes);
    return committed == 0 ? cleanup_residue : committed == -2 ? -2 : -1;
}

static int stop_task_cgroup(const char *cgroup, const char **failed)
{
    char kill_path[TASK_CGROUP_PATH_BYTES];
    char events_path[TASK_CGROUP_PATH_BYTES];
    int kill_length = snprintf(kill_path, sizeof(kill_path), "%s/cgroup.kill", cgroup);
    int events_length = snprintf(events_path, sizeof(events_path), "%s/cgroup.events", cgroup);
    *failed = "cgroup path";
    if (kill_length < 0 || (size_t)kill_length >= sizeof(kill_path)
        || events_length < 0 || (size_t)events_length >= sizeof(events_path)) { return -1; }
    uint64_t started_ms;
    *failed = "cgroup clock";
    if (monotonic_ms(&started_ms) != 0) { return -1; }
    *failed = "cgroup kill open";
    int kill_fd = open(kill_path, O_WRONLY | O_CLOEXEC);
    if (kill_fd < 0) { return -1; }
    *failed = "cgroup kill write";
    int killed = write(kill_fd, "1", 1) == 1;
    int closed = close(kill_fd) == 0;
    if (!killed || !closed) { return -1; }
    uint64_t deadline_ms = started_ms + TASK_CGROUP_SETTLE_MS;
    for (;;) {
        *failed = "cgroup events open";
        FILE *events = fopen(events_path, "r");
        if (events == NULL) { return -1; }
        char key[32];
        unsigned int value;
        int populated = -1;
        while (fscanf(events, "%31s %u", key, &value) == 2) {
            if (strcmp(key, "populated") == 0) {
                if (value > 1) { populated = -1; break; }
                populated = (int)value;
            }
        }
        int read_failed = ferror(events);
        int events_closed = fclose(events) == 0;
        *failed = "cgroup events read";
        if (read_failed || !events_closed) { return -1; }
        if (populated < 0) { errno = EPROTO; return -1; }
        *failed = NULL;
        if (populated == 0) { return 0; }
        uint64_t now_ms;
        *failed = "cgroup settle";
        if (monotonic_ms(&now_ms) != 0) { return -1; }
        if (now_ms >= deadline_ms) { errno = ETIMEDOUT; return -1; }
        int wait_ms = (int)(deadline_ms - now_ms < POLL_INTERVAL_MS
            ? deadline_ms - now_ms : POLL_INTERVAL_MS);
        int waited = poll(NULL, 0, wait_ms);
        if (waited < 0 && errno != EINTR) { return -1; }
    }
}

static int merge_agent_overlay(const char *cgroup, pid_t child)
{
    const char *cgroup_step = NULL;
    int merged = stop_task_cgroup(cgroup, &cgroup_step) == 0 ? sync_agent_overlay(child) : -1;
    if (cgroup_step != NULL) {
        memset(&overlay_failure, 0, sizeof(overlay_failure));
        overlay_refused(cgroup_step, NULL, errno);
    }
    if (merged != 0) {
        dprintf(STDERR_FILENO, "gitvane-service: task agent overlay merge %s step=%s"
            " entry=%s errno=%d\n", merged > 0 ? "residue" : "failure",
            overlay_failure.step != NULL ? overlay_failure.step : OVERLAY_FAILURE_UNRECORDED,
            overlay_failure.entry[0] != '\0' ? overlay_failure.entry : OVERLAY_FAILURE_NO_ENTRY,
            overlay_failure.error);
    }
    return merged;
}

static int task_memory_ceiling(uint64_t totalram, uint64_t unit, uint64_t *ceiling)
{
    if (unit == 0 || totalram > UINT64_MAX / unit) { return -1; }
    uint64_t total = totalram * unit;
    uint64_t reserve = total / TASK_MEMORY_RESERVE_DIVISOR;
    if (reserve < TASK_MEMORY_MIN_RESERVE_BYTES) {
        reserve = TASK_MEMORY_MIN_RESERVE_BYTES;
    }
    if (total <= reserve) { return -1; }
    *ceiling = total - reserve;
    return 0;
}

static uint64_t ack_timeout_ms(const struct task *task)
{
    uint64_t timeout = ACK_TIMEOUT_MS;
    if (task->bundle_present) {
        uint64_t seconds = task->bundle_expected_bytes / BUNDLE_SNAPSHOT_BYTES_PER_SECOND
            + (task->bundle_expected_bytes % BUNDLE_SNAPSHOT_BYTES_PER_SECOND != 0);
        if (timeout >= task->runtime_ms
            || seconds > (task->runtime_ms - timeout) / MILLISECONDS_PER_SECOND) {
            return task->runtime_ms;
        }
        timeout += seconds * MILLISECONDS_PER_SECOND;
    }
    return task->runtime_ms < timeout ? task->runtime_ms : timeout;
}

static int execute(int channel, const struct task *task, int input_channel)
{
    report_step("execute");
    char cgroup[TASK_CGROUP_PATH_BYTES];
    int cgroup_length = snprintf(cgroup, sizeof(cgroup),
        TASK_CGROUP_PREFIX "%ld", (long)getpid());
    if (cgroup_length < 0 || (size_t)cgroup_length >= sizeof(cgroup)
        || mkdir(cgroup, 0700) != 0) { return -1; }
    char pids_max[TASK_CGROUP_PATH_BYTES];
    int pids_length = snprintf(pids_max, sizeof(pids_max), "%s/pids.max", cgroup);
    if (pids_length < 0 || (size_t)pids_length >= sizeof(pids_max)) { return -1; }
    int cap = open(pids_max, O_WRONLY | O_CLOEXEC);
    if (cap < 0) { return -1; }
    char cap_value[16];
    int cap_length = snprintf(cap_value, sizeof(cap_value), "%u", task->max_processes);
    int capped = cap_length > 0 && (size_t)cap_length < sizeof(cap_value)
        && write(cap, cap_value, (size_t)cap_length) == cap_length;
    close(cap);
    if (!capped) { return -1; }
    struct sysinfo memory;
    uint64_t ceiling;
    if (sysinfo(&memory) != 0
        || task_memory_ceiling(memory.totalram, memory.mem_unit, &ceiling) != 0) { return -1; }
    char memory_max[TASK_CGROUP_PATH_BYTES];
    int memory_length = snprintf(memory_max, sizeof(memory_max), "%s/memory.max", cgroup);
    if (memory_length < 0 || (size_t)memory_length >= sizeof(memory_max)) { return -1; }
    int memory_cap = open(memory_max, O_WRONLY | O_CLOEXEC);
    if (memory_cap < 0) { return -1; }
    char memory_value[32];
    int value_length = snprintf(memory_value, sizeof(memory_value), "%llu",
        (unsigned long long)ceiling);
    int memory_capped = value_length > 0 && (size_t)value_length < sizeof(memory_value)
        && write(memory_cap, memory_value, (size_t)value_length) == value_length;
    close(memory_cap);
    if (!memory_capped) { return -1; }
    int input[2], standard[2], error[2];
    if (pipe(input) != 0) {
        return -1;
    }
    if (pipe(standard) != 0) {
        close(input[0]); close(input[1]);
        return -1;
    }
    if (pipe(error) != 0) {
        close(input[0]); close(input[1]);
        close(standard[0]); close(standard[1]);
        return -1;
    }
    uint64_t ack_started_ms;
    if (configure_input_nonblocking(channel) != 0
        || monotonic_ms(&ack_started_ms) != 0
        || (!task->agent_overlay && send_frame(channel, ACK_FRAME, ACK_FRAME_BYTES,
            ack_started_ms + ack_timeout_ms(task)) != 0)) {
        close(input[0]); close(input[1]);
        close(standard[0]); close(standard[1]);
        close(error[0]); close(error[1]);
        return -1;
    }
    if (!task->agent_overlay) { report_step("ack sent"); }
    uint64_t started_ms;
    if (monotonic_ms(&started_ms) != 0) {
        close(input[0]); close(input[1]);
        close(standard[0]); close(standard[1]);
        close(error[0]); close(error[1]);
        return -1;
    }
    pid_t child = fork();
    if (child == 0) {
        int diagnostic = fcntl(STDERR_FILENO, F_DUPFD_CLOEXEC, STDERR_FILENO + 1);
        if (diagnostic < 0) { _exit(126); }
        if (!task->agent_overlay) { close(channel); }
        close(input_channel);
        close(input[1]); close(standard[0]); close(error[0]);
        struct rlimit process_limit = {
            .rlim_cur = task->max_processes, .rlim_max = task->max_processes
        };
        char membership[TASK_CGROUP_PATH_BYTES];
        int membership_length = snprintf(membership, sizeof(membership),
            "%s/cgroup.procs", cgroup);
        int member = membership_length > 0
            && (size_t)membership_length < sizeof(membership)
            ? open(membership, O_WRONLY | O_CLOEXEC) : -1;
        char pid_text[32];
        int pid_length = snprintf(pid_text, sizeof(pid_text), "%ld", (long)getpid());
        int joined = member >= 0 && pid_length > 0
            && (size_t)pid_length < sizeof(pid_text)
            && write(member, pid_text, (size_t)pid_length) == pid_length;
        if (member >= 0) { close(member); }
        if (!joined || setsid() < 0 || setrlimit(RLIMIT_NPROC, &process_limit) != 0) {
            dprintf(diagnostic, "gitvane-service: task process setup errno %d\n", errno);
            _exit(126);
        }
        const char *bundle_path = NULL;
        int bundle_file = !task->agent_overlay ? STAGED_BUNDLE_MISSING
            : conflict_bundle_path(task, &bundle_path) != 0 ? STAGED_BUNDLE_OPEN_FAILED
            : staged_conflict_bundle_file(bundle_path);
        if (task->agent_overlay
            && prepare_agent_workspace(task) != 0) {
            report_step_to(diagnostic, "agent workspace failed");
            send_frame(channel, OVERLAY_FAILED_FRAME, OVERLAY_FAILED_FRAME_BYTES,
                ack_started_ms + ack_timeout_ms(task));
            close(channel);
            _exit(126);
        }
        uint64_t actual_bundle_bytes = 0;
        uint8_t actual_bundle_sha256[MOUNT_SHA256_BYTES] = {0};
        int protected_bundle = task->agent_overlay
            ? protect_staged_conflict_bundle(task, bundle_file, bundle_path,
                &actual_bundle_bytes, actual_bundle_sha256, diagnostic) : 0;
        if (protected_bundle == STAGED_BUNDLE_MISMATCH) {
            uint8_t refusal[BUNDLE_REFUSAL_BYTES];
            memcpy(refusal, BUNDLE_REFUSAL_FRAME,
                sizeof(BUNDLE_REFUSAL_FRAME) - 1);
            put64(refusal + sizeof(BUNDLE_REFUSAL_FRAME) - 1,
                actual_bundle_bytes);
            memcpy(refusal + sizeof(BUNDLE_REFUSAL_FRAME) - 1 + BUNDLE_LENGTH_BYTES,
                actual_bundle_sha256, MOUNT_SHA256_BYTES);
            send_frame(channel, refusal, sizeof(refusal),
                ack_started_ms + ack_timeout_ms(task));
            close(channel);
            _exit(126);
        }
        const char *account = account_home(task);
        if (protected_bundle < 0
            || mount_account(task, account) != 0
            || (task->agent_overlay && drop_agent_capabilities(diagnostic) != 0)) {
            report_step_to(diagnostic, "agent mount isolation failed");
            if (task->agent_overlay) {
                send_frame(channel, OVERLAY_FAILED_FRAME, OVERLAY_FAILED_FRAME_BYTES,
                    ack_started_ms + ack_timeout_ms(task));
                close(channel);
            }
            _exit(126);
        }
        if (task->preview && prepare_preview_workspace() != 0) { _exit(126); }
        if (task->setup && prepare_setup_workspace(task) != 0) { _exit(126); }
        if (task->preview || task->setup) {
            if (setgroups(0, NULL) != 0) {
                dprintf(diagnostic, "gitvane-service: task setgroups errno %d\n", errno);
                _exit(126);
            }
            if (setresgid(PREVIEW_GID, PREVIEW_GID, PREVIEW_GID) != 0) {
                dprintf(diagnostic, "gitvane-service: task setresgid errno %d\n", errno);
                _exit(126);
            }
            if (setresuid(PREVIEW_UID, PREVIEW_UID, PREVIEW_UID) != 0) {
                dprintf(diagnostic, "gitvane-service: task setresuid errno %d\n", errno);
                _exit(126);
            }
            if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0) {
                dprintf(diagnostic, "gitvane-service: task no new privileges errno %d\n", errno);
                _exit(126);
            }
        }
        if (chdir(task->preview ? PREVIEW_ROOT : TASK_ROOT) != 0) {
            dprintf(diagnostic, "gitvane-service: task working directory errno %d\n", errno);
            _exit(126);
        }
        report_step("exec");
        if (dup2(input[0], STDIN_FILENO) < 0
            || dup2(standard[1], STDOUT_FILENO) < 0
            || dup2(error[1], STDERR_FILENO) < 0) {
            _exit(126);
        }
        close(input[0]); close(standard[1]); close(error[1]);
        if (clearenv() != 0 || setenv("HOME", task->setup ? SETUP_OUTPUT_DIRECTORY : task->preview ? PREVIEW_ROOT : "/run/gitvane", 1) != 0) {
            _exit(126);
        }
        for (size_t index = 0; task->environment[index] != NULL; index++) {
            char *entry = task->environment[index];
            if (task->setup && strncmp(entry, SETUP_STAGE_NAME "=", sizeof(SETUP_STAGE_NAME)) == 0) {
                continue;
            }
            char *separator = strchr(entry, '=');
            *separator = '\0';
            int installed = setenv(entry, separator + 1, 1);
            *separator = '=';
            if (installed != 0) {
                _exit(126);
            }
        }
        if (task->agent_overlay) {
            const char *git_redirects[] = {
                "GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE",
                "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES"
            };
            for (size_t index = 0;
                index < sizeof(git_redirects) / sizeof(git_redirects[0]); index++) {
                if (unsetenv(git_redirects[index]) != 0) { _exit(126); }
            }
            if (setenv("GIT_CONFIG_COUNT", GUEST_GIT_CONFIG_COUNT, 1) != 0
                || setenv("GIT_CONFIG_KEY_0", GUEST_GIT_SAFE_KEY, 1) != 0
                || setenv("GIT_CONFIG_VALUE_0", GUEST_GIT_SAFE_VALUE, 1) != 0) {
                _exit(126);
            }
        }
        if (task->agent_overlay
            && setenv("GITVANE_SETUP_OUTPUT", TASK_ROOT, 1) != 0) {
            _exit(126);
        }
        if (setenv("PATH", GUEST_COMMAND_PATH, 1) != 0) { _exit(126); }
        if (signal(SIGPIPE, SIG_DFL) == SIG_ERR) { _exit(126); }
        if (task->agent_overlay) {
            int acknowledged = send_frame(channel, ACK_FRAME, ACK_FRAME_BYTES,
                ack_started_ms + ack_timeout_ms(task));
            close(channel);
            if (acknowledged != 0) { _exit(126); }
            report_step_to(diagnostic, "ack sent");
        }
        start_program(task, account);
        if (report_step_to(diagnostic, "exec failed") < 0) { _exit(126); }
        _exit(127);
    }
    close(input[0]); close(standard[1]); close(error[1]);
    if (child < 0) {
        close(input[1]); close(standard[0]); close(error[0]);
        return -1;
    }
    if (configure_input_nonblocking(input[1]) != 0) {
        close(input[1]); close(standard[0]); close(error[0]);
        if (kill(child, SIGKILL) != 0 && errno != ESRCH) { return -1; }
        if (waitpid(child, NULL, 0) < 0) { return -1; }
        return -1;
    }
    uint32_t input_offset = 0;
    uint8_t live_input[PROFILE_FRAME_MAX_PAYLOAD_BYTES + 1];
    uint32_t live_offset = 0, live_length = 0;
    struct output_budget budget = {
        .frame_limit = task->output_updates - RESERVED_OUTPUT_UPDATES,
        .pending_streams = OUTPUT_STREAM_COUNT
    };
    struct output_buffer standard_output = { .frame = { STDOUT_FRAME_KIND } };
    struct output_buffer error_output = { .frame = { STDERR_FRAME_KIND } };
    int input_open = 1, live_closed = 0;
    int standard_open = 1, error_open = 1, status = 0, exited = 0;
    int timed_out = 0, cancelled = 0;
    uint64_t deadline_ms = started_ms + task->runtime_ms;
    uint64_t output_deadline_ms = deadline_ms + OUTPUT_FRAME_DRAIN_MS;
    uint64_t truncation_deadline_ms = output_deadline_ms + TRUNCATION_FRAME_DRAIN_MS;
    uint64_t terminal_deadline_ms = truncation_deadline_ms + TERMINAL_FRAME_DRAIN_MS;
    while (!exited || standard_open || error_open) {
        if (!exited) {
            pid_t result = waitpid(child, &status, WNOHANG);
            if (result == child) {
                exited = 1;
            } else if (result < 0 && errno != EINTR) {
                return -1;
            }
        }
        int wait_ms = POLL_INTERVAL_MS;
        {
            uint64_t now_ms;
            if (monotonic_ms(&now_ms) != 0) { return -1; }
            uint64_t active_deadline_ms = exited ? output_deadline_ms : deadline_ms;
            if (now_ms >= active_deadline_ms) {
                timed_out = 1;
                break;
            } else if (active_deadline_ms - now_ms < (uint64_t)wait_ms) {
                wait_ms = (int)(active_deadline_ms - now_ms);
            }
        }
        if (exited && input_open) {
            close(input[1]); input_open = 0;
        }
        if (exited && residue(cgroup)) {
            int finished = standard_open ? output_finish(channel,
                &standard_output, &budget, output_deadline_ms) : 1;
            if (finished == 1 && error_open) {
                finished = output_finish(channel, &error_output, &budget,
                    output_deadline_ms);
            }
            if (finished == OUTPUT_TIMEOUT) { timed_out = 1; break; }
            if (finished < 0) { return -1; }
            if (standard_open) { close(standard[0]); standard_open = 0; }
            if (error_open) { close(error[0]); error_open = 0; }
            break;
        }
        struct pollfd streams[TASK_STREAM_COUNT] = {
            { .fd = input_open && (input_offset < task->input_length
                || live_offset < live_length) ? input[1] : -1, .events = POLLOUT },
            { .fd = standard_open ? standard[0] : -1, .events = POLLIN },
            { .fd = error_open ? error[0] : -1, .events = POLLIN },
            { .fd = channel, .events = POLLIN },
            { .fd = input_open && !live_closed && input_offset == task->input_length
                && live_offset == live_length ? input_channel : -1, .events = POLLIN }
        };
        int ready = poll(streams, TASK_STREAM_COUNT, wait_ms);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0) { return -1; }
        if (streams[CONTROL_STREAM_INDEX].revents & POLLIN) {
            uint8_t cancel[CANCEL_FRAME_BYTES];
            uint64_t cancel_started_ms;
            if (monotonic_ms(&cancel_started_ms) != 0
                || read_all_until(channel, cancel, sizeof(cancel),
                    cancel_started_ms + REQUEST_READ_DEADLINE_MS) != 0
                || memcmp(cancel, CANCEL_FRAME, sizeof(cancel)) != 0) { return -1; }
            timed_out = 1;
            cancelled = 1;
            break;
        }
        if (streams[CONTROL_STREAM_INDEX].revents & (POLLERR | POLLHUP | POLLNVAL)) { return -1; }
        if (streams[INPUT_STREAM_INDEX].revents & POLLIN) {
            ssize_t received = recv(input_channel, live_input, sizeof(live_input), 0);
            if (received < 1) { return -1; }
            if (live_input[0] == INPUT_PACKET_CLOSE && received == 1) {
                live_closed = 1;
            } else if (live_input[0] == INPUT_PACKET_DATA) {
                live_length = (uint32_t)received - 1;
                live_offset = 0;
            } else { return -1; }
        }
        if (streams[INPUT_STREAM_INDEX].revents & (POLLERR | POLLHUP | POLLNVAL)) {
            return -1;
        }
        if (input_open && input_offset < task->input_length
            && streams[0].revents & POLLOUT) {
            int result = write_input_chunk(input[1], task->input,
                task->input_length, &input_offset);
            if (result == 1) {
                close(input[1]); input_open = 0;
            } else if (result < 0) { return -1; }
        }
        if (input_open && input_offset == task->input_length
            && live_offset < live_length && streams[0].revents & POLLOUT) {
            int result = write_input_chunk(input[1], live_input + 1,
                live_length, &live_offset);
            if (result == 1) { close(input[1]); input_open = 0; }
            else if (result < 0) { return -1; }
        }
        if (input_open && live_closed && input_offset == task->input_length
            && live_offset == live_length) {
            close(input[1]); input_open = 0;
        }
        if (standard_open && streams[1].revents & (POLLIN | POLLHUP)) {
            int result = output(channel, &standard_output, &budget,
                standard[0], output_deadline_ms);
            if (result == OUTPUT_TIMEOUT) { timed_out = 1; break; }
            if (result < 0) { return -1; }
            if (result == 0) { close(standard[0]); standard_open = 0; }
        }
        if (error_open && streams[2].revents & (POLLIN | POLLHUP)) {
            int result = output(channel, &error_output, &budget, error[0],
                output_deadline_ms);
            if (result == OUTPUT_TIMEOUT) { timed_out = 1; break; }
            if (result < 0) { return -1; }
            if (result == 0) { close(error[0]); error_open = 0; }
        }
        if ((standard_open && streams[1].revents & (POLLERR | POLLNVAL))
            || (error_open && streams[2].revents & (POLLERR | POLLNVAL))) {
            return -1;
        }
    }
    if (timed_out) {
        if (input_open) { close(input[1]); }
        if (standard_open) { close(standard[0]); }
        if (error_open) { close(error[0]); }
        if (kill(-child, SIGKILL) != 0 && errno != ESRCH) { return -1; }
        if (!exited && kill(child, SIGKILL) != 0 && errno != ESRCH) { return -1; }
        if (!exited && waitpid(child, NULL, 0) < 0) { return -1; }
        int shell_stopped = close_run_shell() == 0;
        if (!shell_stopped) { report_step("run shell did not stop"); }
        if (task->agent_overlay
            && (!shell_stopped || merge_agent_overlay(cgroup, child) < 0)) { return -1; }
        if (cancelled) {
            if (monotonic_ms(&terminal_deadline_ms) != 0) { return -1; }
            terminal_deadline_ms += TERMINAL_EXPIRY_SIGNAL_MS;
        }
        return send_timeout_frame(channel, terminal_deadline_ms);
    }
    if (budget.dropped > 0) {
        uint8_t truncated[9] = { 4 };
        for (size_t index = 0; index < 8; index++) {
            truncated[index + 1] = (uint8_t)(budget.dropped >> (56 - index * 8));
        }
        int result = send_frame(channel, truncated, sizeof(truncated), truncation_deadline_ms);
        if (result == FRAME_TIMEOUT) {
            return send_timeout_frame(channel, terminal_deadline_ms);
        }
        if (result != 0) {
            return -1;
        }
    }
    int code = WIFEXITED(status) ? WEXITSTATUS(status)
        : WIFSIGNALED(status) ? -WTERMSIG(status) : -1;
    if (process_cap_exceeded(cgroup) != 0) { code = PROCESS_CAP_EXIT_CODE; }
    int merge_result = 0;
    int shell_stopped = close_run_shell() == 0;
    if (!shell_stopped) { report_step("run shell did not stop"); }
    if (task->agent_overlay) {
        report_step("agent overlay merge started");
        merge_result = shell_stopped ? merge_agent_overlay(cgroup, child) : -1;
        report_step(merge_result == 0 ? "agent overlay merge settled"
            : merge_result > 0 ? "agent overlay merge left residue"
            : "agent overlay merge failed");
    }
    uint8_t terminal[EXIT_FRAME_BYTES] = { EXIT_FRAME_KIND, 0, 0, 0, 0,
        (uint8_t)(residue(cgroup) || merge_result != 0) };
    if (task->setup && code == 0) {
        int marker = open(SETUP_COMPLETE_MARKER,
            O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
        char value = SETUP_COMPLETE_VALUE;
        int recorded = marker >= 0
            && write(marker, &value, sizeof(value)) == (ssize_t)sizeof(value)
            && fsync(marker) == 0;
        int closed = marker >= 0 && close(marker) == 0;
        if (!recorded || !closed) {
            code = 126;
        } else {
            sync();
        }
    }
    report_exit(code);
    put32(terminal + 1, (uint32_t)code);
    int result = send_frame(channel, terminal, sizeof(terminal), terminal_deadline_ms);
    if (result == FRAME_TIMEOUT) {
        return send_timeout_frame(channel,
            terminal_deadline_ms + TERMINAL_EXPIRY_SIGNAL_MS);
    }
    return result;
}

static int send_inbox_doorbell(const char *value)
{
    if (strncmp(value, INBOX_DOORBELL_COMMAND,
        sizeof(INBOX_DOORBELL_COMMAND) - 1) != 0) { return 2; }
    value += sizeof(INBOX_DOORBELL_COMMAND) - 1;
    if (*value == '\0') { return 2; }
    for (const char *digit = value; *digit != '\0'; digit++) {
        if (*digit < '0' || *digit > '9') { return 2; }
    }
    char *end;
    errno = 0;
    unsigned long long parsed = strtoull(value, &end, 10);
    if (errno != 0 || *end != '\0' || parsed == 0) {
        return 2;
    }
    uint8_t revision[INBOX_REVISION_BYTES];
    for (size_t index = 0; index < sizeof(revision); index++) {
        revision[index] = (uint8_t)(parsed >>
            ((INBOX_REVISION_BYTES - index - 1) * INBOX_BITS_PER_BYTE));
    }
    int channel = socket(AF_UNIX, SOCK_DGRAM, 0);
    if (channel < 0) { return 1; }
    struct sockaddr_un address = { .sun_family = AF_UNIX };
    address.sun_path[0] = '\0';
    memcpy(address.sun_path + 1, INBOX_SOCKET_NAME, sizeof(INBOX_SOCKET_NAME) - 1);
    socklen_t address_length = (socklen_t)(offsetof(struct sockaddr_un, sun_path)
        + sizeof(INBOX_SOCKET_NAME));
    int result = connect(channel, (struct sockaddr *)&address, address_length);
    if (result == 0) {
        ssize_t sent = send(channel, revision, sizeof(revision), 0);
        result = sent == (ssize_t)sizeof(revision) ? 0 : -1;
    }
    close(channel);
    return result == 0 ? 0 : 1;
}

static int prepare_runtime_mount(void)
{
    if (access(RUNTIME_MOUNT_MARKER, F_OK) == 0) { return 0; }
    pid_t child = fork();
    if (child == 0) {
        execl(RUNTIME_MOUNT_PROGRAM, RUNTIME_MOUNT_PROGRAM, (char *)NULL);
        _exit(126);
    }
    if (child < 0) { return -1; }
    int status;
    if (waitpid(child, &status, 0) != child || !WIFEXITED(status)
        || WEXITSTATUS(status) != 0
        || access(RUNTIME_MOUNT_MARKER, F_OK) != 0) { return -1; }
    return 0;
}

static int serve_inbox_doorbell(int channel, const struct task *task)
{
    uint64_t started_ms;
    if (monotonic_ms(&started_ms) != 0) { return -1; }
    uint64_t deadline_ms = started_ms + task->runtime_ms;
    if (send_frame(channel, ACK_FRAME, ACK_FRAME_BYTES, deadline_ms) != 0) { return -1; }
    int code = task->arguments[1] != NULL && task->arguments[2] == NULL
        && task->environment[0] == NULL && task->input_length == 0
        ? send_inbox_doorbell(task->arguments[1]) : 2;
    uint8_t terminal[EXIT_FRAME_BYTES] = { EXIT_FRAME_KIND, 0, 0, 0, 0, 0 };
    put32(terminal + 1, (uint32_t)code);
    return send_frame(channel, terminal, sizeof(terminal), deadline_ms);
}

static int send_dispatch_failure(int channel)
{
    uint64_t now_ms;
    if (monotonic_ms(&now_ms) != 0) { return -1; }
    return send_frame(channel, DISPATCH_FAILED_FRAME,
        DISPATCH_FAILED_FRAME_BYTES, now_ms + ACK_TIMEOUT_MS);
}

static int send_busy(int channel)
{
    uint64_t now_ms;
    if (monotonic_ms(&now_ms) != 0) { return -1; }
    return send_frame(channel, BUSY_FRAME, BUSY_FRAME_BYTES,
        now_ms + REQUEST_READ_DEADLINE_MS);
}

static int cleanup_task_cgroup(const char *cgroup)
{
    struct stat metadata;
    if (lstat(cgroup, &metadata) != 0) { return errno == ENOENT ? 0 : -1; }
    const char *cgroup_step = NULL;
    if (!S_ISDIR(metadata.st_mode) || stop_task_cgroup(cgroup, &cgroup_step) != 0) { return -1; }
    uint64_t started_ms;
    if (monotonic_ms(&started_ms) != 0) { return -1; }
    uint64_t deadline_ms = started_ms + TASK_CGROUP_SETTLE_MS;
    for (;;) {
        if (rmdir(cgroup) == 0) { return 0; }
        if (errno != EBUSY) { return -1; }
        uint64_t now_ms;
        if (monotonic_ms(&now_ms) != 0 || now_ms >= deadline_ms) { return -1; }
        int wait_ms = (int)(deadline_ms - now_ms < POLL_INTERVAL_MS
            ? deadline_ms - now_ms : POLL_INTERVAL_MS);
        int waited = poll(NULL, 0, wait_ms);
        if (waited < 0 && errno != EINTR) { return -1; }
    }
}

static int serve_task(int listener, int channel, int input_channel,
    uint8_t *bytes, struct task *task)
{
    close(listener);
    report_step("serving request");
    int result;
    int mounted = prepare_runtime_mount();
    int recovered = mounted == 0 ? recover_agent_overlays() : -1;
    if (mounted == 0 && recovered == 0) {
        report_step("runtime mount and overlay recovery ready");
    }
    if (mounted != 0 || recovered != 0) {
        report_step(mounted != 0 ? "runtime mount failed" : "overlay recovery failed");
        uint64_t started_ms;
        result = monotonic_ms(&started_ms) == 0
            ? send_frame(channel, OVERLAY_FAILED_FRAME, OVERLAY_FAILED_FRAME_BYTES,
                started_ms + ACK_TIMEOUT_MS) : -1;
    } else if (access(task->program, X_OK) != 0 && errno == ENOENT) {
        report_step("program unavailable");
        uint64_t started_ms;
        result = monotonic_ms(&started_ms) == 0
            ? send_frame(channel, UNAVAILABLE_FRAME, UNAVAILABLE_FRAME_BYTES,
                started_ms + task->runtime_ms) : -1;
    } else {
        result = execute(channel, task, input_channel);
    }
    if (result != 0) { report_step("exchange failed"); }
    close(input_channel);
    char cgroup[TASK_CGROUP_PATH_BYTES];
    int length = snprintf(cgroup, sizeof(cgroup),
        TASK_CGROUP_PREFIX "%ld", (long)getpid());
    if (length <= 0 || (size_t)length >= sizeof(cgroup)
        || cleanup_task_cgroup(cgroup) != 0) { result = -1; }
    free_task(task);
    free(bytes);
    close(channel);
    return result == 0 ? 0 : 1;
}

static int send_input_packet(int channel, uint8_t kind, const uint8_t *bytes, size_t length)
{
    if (length > PROFILE_FRAME_MAX_PAYLOAD_BYTES) { return -1; }
    uint64_t started_ms;
    if (monotonic_ms(&started_ms) != 0) { return -1; }
    uint64_t deadline_ms = started_ms + REQUEST_READ_DEADLINE_MS;
    uint8_t packet[INPUT_PACKET_BYTES + 1];
    packet[0] = kind;
    size_t offset = 0;
    do {
        size_t chunk = length - offset;
        if (chunk > INPUT_PACKET_BYTES) { chunk = INPUT_PACKET_BYTES; }
        if (chunk > 0) { memcpy(packet + 1, bytes + offset, chunk); }
        for (;;) {
            ssize_t sent = send(channel, packet, chunk + 1, MSG_DONTWAIT | MSG_NOSIGNAL);
            if (sent == (ssize_t)(chunk + 1)) { break; }
            if (sent < 0 && errno == EINTR) { continue; }
            if (sent < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
                uint64_t now_ms;
                if (monotonic_ms(&now_ms) != 0 || now_ms >= deadline_ms) { return -1; }
                int wait_ms = (int)(deadline_ms - now_ms < POLL_INTERVAL_MS
                    ? deadline_ms - now_ms : POLL_INTERVAL_MS);
                struct pollfd stream = { .fd = channel, .events = POLLOUT };
                int ready = poll(&stream, 1, wait_ms);
                if (ready < 0 && errno == EINTR) { continue; }
                if (ready < 0 || stream.revents & (POLLERR | POLLHUP | POLLNVAL)) {
                    return -1;
                }
                continue;
            }
            return -1;
        }
        offset += chunk;
    } while (offset < length);
    return 0;
}

static int session_stdio(const uint8_t *frame, uint32_t length,
    const struct profile_state *profile, int input_channel,
    uint8_t *pending, size_t *pending_length, int closed)
{
    if (!profile->handshaken || closed || length < PROFILE_FRAME_METADATA_BYTES
        || length > PROFILE_FRAME_METADATA_BYTES + PROFILE_FRAME_MAX_PAYLOAD_BYTES
        || frame[0] != PROFILE_FRAME_VERSION || frame[1] != PROFILE_STDIN_CHANNEL
        || number64(frame + PROFILE_SEQUENCE_OFFSET) == 0
        || number64(frame + PROFILE_SEQUENCE_OFFSET) == UINT64_MAX
        || memcmp(frame + 2, profile->identity, PROFILE_IDENTITY_BYTES) != 0) {
        return -1;
    }
    size_t payload_length = length - PROFILE_PAYLOAD_OFFSET;
    if (input_channel >= 0) {
        return send_input_packet(input_channel, INPUT_PACKET_DATA,
            frame + PROFILE_PAYLOAD_OFFSET, payload_length);
    }
    if (payload_length > MAX_INPUT_BYTES - *pending_length) { return -1; }
    memcpy(pending + *pending_length, frame + PROFILE_PAYLOAD_OFFSET, payload_length);
    *pending_length += payload_length;
    return 0;
}

static int send_output_ready(int channel, const uint8_t *registration,
    uint64_t deadline_ms)
{
    uint8_t frame[PROFILE_FRAME_METADATA_BYTES + sizeof(SESSION_READY_MESSAGE) - 1];
    memcpy(frame, registration, PROFILE_FRAME_METADATA_BYTES);
    frame[1] = PROFILE_OUTPUT_CHANNEL;
    put64(frame + PROFILE_SEQUENCE_OFFSET, PROFILE_HELLO_SEQUENCE);
    memcpy(frame + PROFILE_PAYLOAD_OFFSET, SESSION_READY_MESSAGE,
        sizeof(SESSION_READY_MESSAGE) - 1);
    return send_frame(channel, frame, sizeof(frame), deadline_ms);
}

static int signal_task_failure(int channel)
{
    uint8_t failure = TASK_CLEANUP_FAILURE_MARKER;
    ssize_t sent;
    do { sent = send(channel, &failure, sizeof(failure), MSG_NOSIGNAL); }
    while (sent < 0 && errno == EINTR);
    return sent == (ssize_t)sizeof(failure) ? 0 : -1;
}

static int valid_mcp_frame(const uint8_t *frame, uint32_t length,
    const struct profile_state *profile)
{
    if (!profile->handshaken
        || length <= PROFILE_FRAME_METADATA_BYTES
        || length > PROFILE_FRAME_METADATA_BYTES + MCP_HELLO_MAX_BYTES
        || frame[0] != PROFILE_FRAME_VERSION
        || frame[1] != MCP_FRAME_CHANNEL
        || number64(frame + PROFILE_SEQUENCE_OFFSET) == 0
        || number64(frame + PROFILE_SEQUENCE_OFFSET) == UINT64_MAX
        || memcmp(frame + 2, profile->identity, PROFILE_IDENTITY_BYTES) != 0) {
        return 0;
    }
    const uint8_t *hello = frame + PROFILE_PAYLOAD_OFFSET;
    size_t hello_length = length - PROFILE_PAYLOAD_OFFSET;
    return hello[0] == '{' && hello[hello_length - 1] == '}'
        && memchr(hello, '\n', hello_length) == NULL
        && memchr(hello, '\0', hello_length) == NULL;
}

static int send_mcp_hello(int channel, const uint8_t *hello, size_t length)
{
    uint8_t prefix[FRAME_PREFIX_BYTES];
    put32(prefix, (uint32_t)length);
    const uint8_t *parts[] = { prefix, hello };
    const size_t lengths[] = { sizeof(prefix), length };
    for (size_t part = 0; part < 2; part++) {
        for (size_t offset = 0; offset < lengths[part];) {
            ssize_t sent = send(channel, parts[part] + offset,
                lengths[part] - offset, MSG_NOSIGNAL);
            if (sent < 0 && errno == EINTR) { continue; }
            if (sent <= 0) { return -1; }
            offset += (size_t)sent;
        }
    }
    return 0;
}

static int copy_mcp_bytes(int source, int destination)
{
    uint8_t bytes[MCP_COPY_BYTES];
    ssize_t received;
    do { received = read(source, bytes, sizeof(bytes)); }
    while (received < 0 && errno == EINTR);
    if (received <= 0) { return (int)received; }
    for (size_t offset = 0; offset < (size_t)received;) {
        ssize_t sent = send(destination, bytes + offset,
            (size_t)received - offset, MSG_NOSIGNAL);
        if (sent < 0 && errno == EINTR) { continue; }
        if (sent <= 0) { return -1; }
        offset += (size_t)sent;
    }
    return 1;
}

static int relay_descends_from(pid_t peer, pid_t task)
{
    for (size_t depth = 0; depth < MCP_MAX_ANCESTORS; depth++) {
        if (peer == task) { return 1; }
        if (peer <= 1) { return 0; }
        char path[64];
        int length = snprintf(path, sizeof(path), "/proc/%ld/status", (long)peer);
        if (length < 0 || (size_t)length >= sizeof(path)) { return 0; }
        FILE *status = fopen(path, "r");
        if (status == NULL) { return 0; }
        char line[256];
        long parent = -1;
        while (fgets(line, sizeof(line), status) != NULL) {
            if (strncmp(line, "PPid:", sizeof("PPid:") - 1) == 0) {
                if (sscanf(line + sizeof("PPid:") - 1, "%ld", &parent) != 1) {
                    parent = -1;
                }
                break;
            }
        }
        int closed = fclose(status);
        if (closed != 0 || parent <= 1 || parent == peer
            || parent > INT32_MAX) { return 0; }
        peer = (pid_t)parent;
    }
    return 0;
}

static int authenticated_mcp_relay(int channel, pid_t task)
{
    struct ucred peer;
    socklen_t peer_length = sizeof(peer);
    if (getsockopt(channel, SOL_SOCKET, SO_PEERCRED, &peer, &peer_length) != 0
        || peer_length != sizeof(peer) || peer.pid <= 0
        || peer.uid != geteuid() || peer.gid != getegid()
        || !relay_descends_from(peer.pid, task)) { return 0; }
    char executable[64];
    int length = snprintf(executable, sizeof(executable),
        "/proc/%ld/exe", (long)peer.pid);
    if (length < 0 || (size_t)length >= sizeof(executable)) { return 0; }
    struct stat expected;
    struct stat connected;
    return stat(MCP_RELAY_PROGRAM, &expected) == 0
        && stat(executable, &connected) == 0
        && S_ISREG(expected.st_mode)
        && expected.st_dev == connected.st_dev
        && expected.st_ino == connected.st_ino;
}

enum { MCP_BRIDGE_HOST_STREAM, MCP_BRIDGE_RELAY_STREAM, MCP_BRIDGE_STREAMS };

static int bridge_mcp(int host, int listener, pid_t task,
    const uint8_t *hello, size_t length)
{
    uint64_t started_ms;
    if (monotonic_ms(&started_ms) != 0) {
        report_step("mcp bridge clock failed"); return -1;
    }
    uint64_t deadline_ms = started_ms + MCP_ATTACH_TIMEOUT_MS;
    int relay = -1;
    while (relay < 0) {
        uint64_t now_ms;
        if (monotonic_ms(&now_ms) != 0 || now_ms >= deadline_ms) {
            report_step("mcp bridge timeout"); return -1;
        }
        int wait_ms = (int)(deadline_ms - now_ms);
        struct pollfd pending[2] = {
            { .fd = host, .events = POLLIN },
            { .fd = listener, .events = POLLIN }
        };
        int ready = poll(pending, 2, wait_ms);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0 || pending[0].revents
                & (POLLIN | POLLERR | POLLHUP | POLLNVAL)
            || pending[1].revents & (POLLERR | POLLHUP | POLLNVAL)) {
            report_step("mcp bridge refused"); return -1;
        }
        if (pending[1].revents & POLLIN) {
            relay = accept(listener, NULL, NULL);
            if (relay < 0 && errno != EINTR) {
                report_step("mcp relay refused"); return -1;
            }
            if (relay >= 0 && !authenticated_mcp_relay(relay, task)) {
                report_step("mcp relay authentication failed");
                close(relay);
                relay = -1;
            }
        }
    }
    close(listener);
    if (send_mcp_hello(relay, hello, length) != 0) {
        report_step("mcp hello send failed");
        close(relay); return -1;
    }
    int open_host = 1;
    for (;;) {
        struct pollfd streams[MCP_BRIDGE_STREAMS] = {
            [MCP_BRIDGE_HOST_STREAM] = { .fd = open_host ? host : -1, .events = POLLIN },
            [MCP_BRIDGE_RELAY_STREAM] = { .fd = relay, .events = POLLIN }
        };
        int ready = poll(streams, MCP_BRIDGE_STREAMS, -1);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0) {
            report_step("mcp bridge poll failed");
            close(relay); return -1;
        }
        for (size_t index = 0; index < MCP_BRIDGE_STREAMS; index++) {
            if (streams[index].fd < 0) { continue; }
            if (streams[index].revents & (POLLERR | POLLNVAL)) {
                report_step("mcp bridge stream failed");
                close(relay); return -1;
            }
            if (streams[index].revents & (POLLIN | POLLHUP)) {
                int destination = index == MCP_BRIDGE_HOST_STREAM ? relay : host;
                int result = copy_mcp_bytes(streams[index].fd, destination);
                if (result < 0) {
                    report_step("mcp bridge copy failed");
                    close(relay); return -1;
                }
                if (result == 0) {
                    if (shutdown(destination, SHUT_WR) != 0) {
                        report_step("mcp bridge shutdown failed");
                        close(relay); return -1;
                    }
                    if (index == MCP_BRIDGE_RELAY_STREAM) {
                        close(relay); return 0;
                    }
                    open_host = 0;
                }
            }
        }
    }
}

static int create_mcp_listener(void)
{
    int listener = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (listener < 0) { return -1; }
    struct sockaddr_un address = { .sun_family = AF_UNIX };
    address.sun_path[0] = '\0';
    memcpy(address.sun_path + 1, MCP_SOCKET_NAME, sizeof(MCP_SOCKET_NAME) - 1);
    socklen_t length = (socklen_t)(offsetof(struct sockaddr_un, sun_path)
        + sizeof(MCP_SOCKET_NAME));
    if (bind(listener, (struct sockaddr *)&address, length) != 0
        || listen(listener, MCP_LISTEN_BACKLOG) != 0) {
        close(listener); return -1;
    }
    return listener;
}

static int serve_listener(int listener, int mcp_listener)
{
    report_step("listening");
    pid_t active = 0;
    pid_t mcp_bridge = 0;
    int active_mcp = 0;
    int active_channel = -1;
    int control_channel = -1;
    int output_channel = -1;
    int input_channel = -1;
    uint8_t pending_input[MAX_INPUT_BYTES];
    size_t pending_length = 0;
    int pending_closed = 0;
    struct profile_state profile = { .directory = -1 };
    pid_t shell_bridge_process = 0;
    for (;;) {
        if (shell_bridge_process != 0) {
            pid_t reaped = waitpid(shell_bridge_process, NULL, WNOHANG);
            if (reaped == shell_bridge_process) { shell_bridge_process = 0; }
            else if (reaped < 0 && errno != EINTR) { close(listener); return 1; }
        }
        if (mcp_bridge != 0) {
            pid_t reaped = waitpid(mcp_bridge, NULL, WNOHANG);
            if (reaped == mcp_bridge) { mcp_bridge = 0; }
            else if (reaped < 0 && errno != EINTR) { close(listener); return 1; }
        }
        if (active != 0) {
            int status;
            pid_t reaped = waitpid(active, &status, WNOHANG);
            if (reaped == active) {
                active = 0; active_mcp = 0; expire_profile(&profile);
                if (close_run_shell() != 0) {
                    report_step("run shell did not stop"); close(listener); return 1;
                }
                if (input_channel >= 0) { close(input_channel); input_channel = -1; }
                pending_length = 0; pending_closed = 0;
                int recovered = recover_agent_overlays();
                int completed = WIFEXITED(status) && WEXITSTATUS(status) == 0
                    && recovered == 0;
                if (active_channel >= 0) {
                    if (!completed && signal_task_failure(active_channel) != 0) {
                        close(active_channel); close(listener); return 1;
                    }
                    close(active_channel); active_channel = -1;
                }
                if (recovered != 0) { close(listener); return 1; }
            }
            else if (reaped < 0 && errno != EINTR) {
                if (active_channel >= 0) {
                    signal_task_failure(active_channel);
                    close(active_channel);
                }
                close(listener); return 1;
            }
        }
        struct pollfd incoming[2] = {
            { .fd = listener, .events = POLLIN },
            { .fd = control_channel, .events = POLLIN }
        };
        int ready = poll(incoming, 2, POLL_INTERVAL_MS);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0 || incoming[0].revents & (POLLERR | POLLHUP | POLLNVAL)) {
            close(listener); return 1;
        }
        if (control_channel >= 0 && incoming[1].revents) {
            if (incoming[1].revents & (POLLERR | POLLHUP | POLLNVAL)) {
                close(control_channel); control_channel = -1;
                if (output_channel >= 0) { close(output_channel); output_channel = -1; }
                if (input_channel >= 0) { close(input_channel); input_channel = -1; }
                pending_length = 0; pending_closed = 0;
                clear_profile(&profile);
            } else if (incoming[1].revents & POLLIN) {
                uint64_t received_ms;
                uint8_t prefix[FRAME_PREFIX_BYTES];
                if (monotonic_ms(&received_ms) != 0
                    || read_all_until(control_channel, prefix, sizeof(prefix),
                        received_ms + REQUEST_READ_DEADLINE_MS) != 0) {
                    close(control_channel); control_channel = -1;
                    if (output_channel >= 0) { close(output_channel); output_channel = -1; }
                    if (input_channel >= 0) { close(input_channel); input_channel = -1; }
                    pending_length = 0; pending_closed = 0;
                    clear_profile(&profile);
                } else {
                    uint32_t length = number32(prefix);
                    uint8_t *bytes = length >= PROFILE_FRAME_METADATA_BYTES
                        && length <= PROFILE_FRAME_METADATA_BYTES
                            + PROFILE_FRAME_MAX_PAYLOAD_BYTES ? malloc(length) : NULL;
                    int valid = bytes != NULL
                        && read_all_until(control_channel, bytes, length,
                            received_ms + REQUEST_READ_DEADLINE_MS) == 0;
                    if (valid && bytes[1] == PROFILE_STDIN_CHANNEL) {
                        valid = session_stdio(bytes, length, &profile, input_channel,
                            pending_input, &pending_length, pending_closed) == 0;
                    } else if (valid) {
                        valid = session_control(control_channel, bytes, length, &profile,
                            received_ms + REQUEST_READ_DEADLINE_MS) == 0;
                        if (valid && length == PROFILE_FRAME_METADATA_BYTES
                                + sizeof(PROFILE_STDIN_CLOSED) - 1
                            && memcmp(bytes + PROFILE_PAYLOAD_OFFSET, PROFILE_STDIN_CLOSED,
                                sizeof(PROFILE_STDIN_CLOSED) - 1) == 0) {
                            pending_closed = 1;
                            if (input_channel >= 0) {
                                valid = send_input_packet(input_channel, INPUT_PACKET_CLOSE,
                                    NULL, 0) == 0;
                            }
                        }
                    }
                    if (bytes != NULL) { wipe_bytes(bytes, length); free(bytes); }
                    if (!valid) {
                        close(control_channel); control_channel = -1;
                        if (output_channel >= 0) { close(output_channel); output_channel = -1; }
                        if (input_channel >= 0) { close(input_channel); input_channel = -1; }
                        pending_length = 0; pending_closed = 0;
                        clear_profile(&profile);
                    }
                }
            }
        }
        if (!(incoming[0].revents & POLLIN)) { continue; }
        struct sockaddr_vm peer = {0};
        socklen_t peer_length = sizeof(peer);
        int channel = accept(listener, (struct sockaddr *)&peer, &peer_length);
        if (channel < 0 && errno == EINTR) { continue; }
        if (channel < 0) { close(listener); return 1; }
        if (peer_length != sizeof(peer) || peer.svm_family != AF_VSOCK
            || peer.svm_cid != VMADDR_CID_HOST) { close(channel); continue; }
        report_step("accepted");
        uint64_t accepted_ms;
        if (monotonic_ms(&accepted_ms) != 0) { close(channel); continue; }
        uint64_t read_deadline_ms = accepted_ms + REQUEST_READ_DEADLINE_MS;
        uint8_t prefix[FRAME_PREFIX_BYTES];
        if (read_all_until(channel, prefix, sizeof(prefix), read_deadline_ms) != 0) {
            close(channel); continue;
        }
        uint32_t length = number32(prefix);
        if (length < HEADER_BYTES || length > MAX_REQUEST_BYTES) {
            close(channel); continue;
        }
        uint8_t *bytes = malloc(length);
        if (bytes == NULL) { close(channel); continue; }
        struct task task = { 0 };
        int result = read_all_until(channel, bytes, length, read_deadline_ms);
        if (result == 0) { report_step("request received"); }
        int is_control = result == 0 && length >= PROFILE_FRAME_METADATA_BYTES
            && bytes[0] == PROFILE_FRAME_VERSION
            && bytes[1] == PROFILE_FRAME_CHANNEL;
        int is_output = result == 0 && control_channel >= 0 && output_channel < 0
            && output_registration(bytes, length, &profile) == 0;
        int is_mcp = result == 0 && length >= PROFILE_FRAME_METADATA_BYTES
            && bytes[0] == PROFILE_FRAME_VERSION
            && bytes[1] == MCP_FRAME_CHANNEL;
        int is_shell = result == 0 && length >= PROFILE_FRAME_METADATA_BYTES
            && bytes[0] == PROFILE_FRAME_VERSION
            && bytes[1] == SHELL_FRAME_CHANNEL;
        if (is_control && !is_output) {
            result = control_channel < 0
                ? session_control(channel, bytes, length, &profile, read_deadline_ms) : -1;
            if (result == 0) { control_channel = channel; channel = -1; }
            else if (control_channel < 0) { clear_profile(&profile); }
        } else if (is_output) {
            result = send_output_ready(channel, bytes, read_deadline_ms);
            if (result == 0) {
                output_channel = channel; channel = -1;
                report_step("session output registered");
            }
        } else if (is_mcp) {
            result = mcp_bridge == 0 && active > 0 && active_mcp
                && valid_mcp_frame(bytes, length, &profile) ? 0 : -1;
            if (result == 0) {
                pid_t child = fork();
                if (child == 0) {
                    close(listener);
                    if (control_channel >= 0) { close(control_channel); }
                    if (output_channel >= 0) { close(output_channel); }
                    if (active_channel >= 0) { close(active_channel); }
                    if (input_channel >= 0) { close(input_channel); }
                    _exit(bridge_mcp(channel, mcp_listener, active,
                        bytes + PROFILE_PAYLOAD_OFFSET,
                        length - PROFILE_PAYLOAD_OFFSET) == 0 ? 0 : 1);
                }
                result = child > 0 ? 0 : -1;
                if (child > 0) { mcp_bridge = child; }
            }
            if (result != 0) { report_step("mcp frame refused"); }
        } else if (is_shell) {
            const int inherited[] = { listener, mcp_listener, control_channel,
                output_channel, active_channel, input_channel };
            pid_t started = start_run_shell(channel, bytes, length,
                profile.handshaken ? profile.identity : NULL,
                active_mcp ? active : 0, shell_bridge_process != 0,
                inherited, sizeof(inherited) / sizeof(inherited[0]));
            if (started > 0) { shell_bridge_process = started; }
            result = started >= 0 ? 0 : -1;
            if (result != 0) { report_step("shell frame refused"); }
        } else if (result == 0) {
            result = parse_task(bytes, length, &task);
            report_step(result == 0 ? "request decoded" : "request rejected");
        }
        if (!is_control && !is_output && !is_mcp && !is_shell && result == 0
            && strcmp(task.program, INBOX_DOORBELL_PROGRAM) == 0) {
            result = serve_inbox_doorbell(channel, &task);
        } else if (!is_control && !is_output && !is_mcp && !is_shell && result == 0 && active == 0) {
            if (open_run_shell_gate() != 0) { report_step("run shell gate not opened"); }
            uint64_t launch_started_ms;
            if (monotonic_ms(&launch_started_ms) != 0) {
                result = send_dispatch_failure(channel);
            } else {
                uint64_t launch_deadline_ms = launch_started_ms + LAUNCH_RETRY_WINDOW_MS;
                for (;;) {
                    int input_pair[2] = { -1, -1 };
                    if (socketpair(AF_UNIX, SOCK_DGRAM, 0, input_pair) != 0) {
                        int failure = errno;
                        uint64_t now_ms;
                        if ((failure == EINTR || failure == EAGAIN || failure == ENOMEM)
                            && monotonic_ms(&now_ms) == 0
                            && now_ms < launch_deadline_ms) {
                            poll(NULL, 0, POLL_INTERVAL_MS);
                            continue;
                        }
                        report_step("socketpair failed");
                        result = send_dispatch_failure(channel);
                        break;
                    }
                    pid_t child = fork();
                    int fork_failure = errno;
                    if (child == 0) {
                        close(input_pair[0]);
                        close(mcp_listener);
                        if (control_channel >= 0) { close(control_channel); }
                        if (output_channel >= 0) { close(output_channel); }
                        _exit(serve_task(listener, channel, input_pair[1], bytes, &task));
                    }
                    close(input_pair[1]);
                    if (child > 0) {
                        active = child;
                        active_mcp = !task.preview && !task.setup
                            && cli_program(task.program);
                        active_channel = channel;
                        channel = -1;
                        input_channel = input_pair[0];
                        for (size_t offset = 0; offset < pending_length
                            && result == 0; offset += PROFILE_FRAME_MAX_PAYLOAD_BYTES) {
                            size_t chunk = pending_length - offset;
                            if (chunk > PROFILE_FRAME_MAX_PAYLOAD_BYTES) {
                                chunk = PROFILE_FRAME_MAX_PAYLOAD_BYTES;
                            }
                            result = send_input_packet(input_channel, INPUT_PACKET_DATA,
                                pending_input + offset, chunk);
                        }
                        if (result == 0 && pending_closed) {
                            result = send_input_packet(input_channel, INPUT_PACKET_CLOSE, NULL, 0);
                        }
                        pending_length = 0;
                        break;
                    } else {
                        close(input_pair[0]);
                        uint64_t now_ms;
                        if ((fork_failure == EINTR || fork_failure == EAGAIN
                                || fork_failure == ENOMEM)
                            && monotonic_ms(&now_ms) == 0
                            && now_ms < launch_deadline_ms) {
                            poll(NULL, 0, POLL_INTERVAL_MS);
                            continue;
                        }
                        report_step("fork failed");
                        result = send_dispatch_failure(channel);
                        break;
                    }
                }
            }
        } else if (!is_control && !is_output && !is_mcp && !is_shell && result == 0) {
            report_step("busy request refused");
            result = send_busy(channel);
        }
        free_task(&task);
        wipe_bytes(bytes, length);
        free(bytes);
        if (channel >= 0) { close(channel); }
        if (result < 0) { continue; }
    }
}

int main(int argc, char **argv)
{
    if (strcmp(argv[0], INBOX_DOORBELL_PROGRAM) == 0) {
        return argc == 2 ? send_inbox_doorbell(argv[1]) : 2;
    }
    if (argc != 1) { return 2; }
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR) { return 1; }
    if (prctl(PR_SET_DUMPABLE, 0) != 0) { return 1; }
    int listener = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (listener < 0) { return 1; }
    struct sockaddr_vm address = {
        .svm_family = AF_VSOCK,
        .svm_cid = VMADDR_CID_ANY,
        .svm_port = TASK_PORT
    };
    if (bind(listener, (struct sockaddr *)&address, sizeof(address)) != 0
        || listen(listener, 1) != 0) {
        close(listener); return 1;
    }
    int mcp_listener = create_mcp_listener();
    if (mcp_listener < 0) { close(listener); return 1; }
    return serve_listener(listener, mcp_listener);
}
