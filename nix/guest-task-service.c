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
#include <sys/prctl.h>
#include <sys/stat.h>
#include <fcntl.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <grp.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include <linux/vm_sockets.h>

#define TASK_PORT 1024
#define MAX_REQUEST_BYTES 524288
#define MAX_INPUT_BYTES 262144
#define MAX_OUTPUT_BYTES 1048576
#define OUTPUT_CHUNK_BYTES 16384
#define OUTPUT_WRITE_CHUNK_BYTES 4096
#define FRAME_PREFIX_BYTES 4
#define MAX_ARGUMENTS 64
#define MAX_ENVIRONMENT 64
#define MAX_VALUE_BYTES 4096
#define HEADER_BYTES 20
#define CLI_HEADER_BYTES 22
#define MAX_PROCESS_CAP 4096
#define PROCESS_CAP_OFFSET 17
#define PREVIEW_FLAG_OFFSET 19
#define CLI_CLAUDE_PROGRAM "/bin/claude"
#define CLI_CODEX_PROGRAM "/bin/codex"
#define MAX_RESUME_SESSION_BYTES 256
#define RESUME_ARGUMENTS 2
#define MAX_OUTPUT_UPDATES 256
#define RESERVED_OUTPUT_UPDATES 2
#define MAX_RUNTIME_MS (24U * 60U * 60U * 1000U)
#define POLL_INTERVAL_MS 100
#define ACK_TIMEOUT_MS 10000
#define REQUEST_READ_DEADLINE_MS 2000
#define OUTPUT_FRAME_DRAIN_MS 1000
#define TRUNCATION_FRAME_DRAIN_MS 1000
#define TERMINAL_FRAME_DRAIN_MS 1000
#define TERMINAL_EXPIRY_SIGNAL_MS 1000
#define TIMEOUT_FRAME_KIND 5
#define EXIT_FRAME_KIND 3
#define EXIT_FRAME_BYTES 6
#define ACK_FRAME "ACK1"
#define ACK_FRAME_BYTES (sizeof(ACK_FRAME) - 1)
#define CANCEL_FRAME "\0\0\0\004CAN1"
#define CANCEL_FRAME_BYTES (sizeof(CANCEL_FRAME) - 1)
#define TASK_STREAM_COUNT 4
#define CONTROL_STREAM_INDEX 3
#define MILLISECONDS_PER_SECOND 1000
#define NANOSECONDS_PER_MILLISECOND 1000000
#define FRAME_TIMEOUT 1
#define OUTPUT_TIMEOUT 2
#define FRAME_PARTIAL_TIMEOUT 3
#define TASK_ROOT "/worktree"
#define PREVIEW_ROOT "/scratch"
#define PREVIEW_MARKER "/run/gitvane/preview-initialized"
#define PREVIEW_COPY_PROGRAM "/bin/cp"
#define PREVIEW_CHOWN_PROGRAM "/bin/chown"
#define TASK_CGROUP_PREFIX "/sys/fs/cgroup/gitvane-task-"
#define TASK_CGROUP_PATH_BYTES 128
#define PROCESS_CAP_EXIT_CODE 125
#define SESSION_ID_BYTES 32
#define SESSION_NONCE_BYTES 32
#define SESSION_IDENTITY_BYTES (SESSION_ID_BYTES + SESSION_NONCE_BYTES)
#define SESSION_SEQUENCE_BYTES 8
#define SESSION_SEQUENCE_OFFSET (2 + SESSION_IDENTITY_BYTES)
#define SESSION_FRAME_HEADER_BYTES (SESSION_SEQUENCE_OFFSET + SESSION_SEQUENCE_BYTES)
#define SESSION_MAX_PAYLOAD_BYTES 65536
#define SESSION_CONTROL_CHANNEL 4
#define SESSION_STDOUT_CHANNEL 1
#define SESSION_VERSION 1
#define SESSION_DIGEST_BYTES 64
#define SESSION_HELLO "hello:"
#define SESSION_HELLO_BYTES (sizeof(SESSION_HELLO) - 1 + SESSION_DIGEST_BYTES)
#define SESSION_OUTPUT_REGISTRATION "output"
#define SESSION_READY_MESSAGE "gitvane-service: session ready\n"
#define SESSION_RESPONSE_BYTES 512
#define SESSION_REQUEST_TIMEOUT_MS 2000
#define SESSION_ROOT "/worktree"
#define SESSION_MOUNTINFO "/proc/self/mountinfo"
#define SESSION_FILESYSTEM "virtiofs"
#define SESSION_SHARE_TAG "gitvane-worktree"
#define SESSION_MOUNTINFO_LINE_BYTES 4096
#define SESSION_CHALLENGE_PREFIX ".gitvane-share-"
#define SESSION_CHALLENGE_HEX_BYTES (SESSION_NONCE_BYTES * 2)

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
};

static void report_step(const char *step)
{
    int console = open("/dev/console", O_WRONLY | O_CLOEXEC);
    if (console < 0) { return; }
    dprintf(console, "gitvane-service: task %s\n", step);
    close(console);
}

static void report_exit(int code)
{
    int console = open("/dev/console", O_WRONLY | O_CLOEXEC);
    if (console < 0) { return; }
    dprintf(console, "gitvane-service: task exit status %d\n", code);
    close(console);
}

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
    for (size_t index = 0; index < 8; index++) { value = (value << 8) | bytes[index]; }
    return value;
}

static void put64(uint8_t *bytes, uint64_t value)
{
    for (size_t index = 8; index > 0; index--) {
        bytes[index - 1] = (uint8_t)value;
        value >>= 8;
    }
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

static int session_identity_valid(const uint8_t *bytes)
{
    for (size_t index = 0; index < SESSION_ID_BYTES; index++) {
        if (!((bytes[index] >= '0' && bytes[index] <= '9')
            || (bytes[index] >= 'a' && bytes[index] <= 'f'))) { return 0; }
    }
    return 1;
}

static int session_frame_valid(const uint8_t *bytes, uint32_t length,
    const uint8_t *identity, uint64_t previous)
{
    return length >= SESSION_FRAME_HEADER_BYTES
        && length <= SESSION_FRAME_HEADER_BYTES + SESSION_MAX_PAYLOAD_BYTES
        && bytes[0] == SESSION_VERSION && bytes[1] == SESSION_CONTROL_CHANNEL
        && session_identity_valid(bytes + 2)
        && (identity == NULL || memcmp(bytes + 2, identity, SESSION_IDENTITY_BYTES) == 0)
        && number64(bytes + SESSION_SEQUENCE_OFFSET) > previous;
}

static int send_session_frame(int channel, uint8_t kind, const uint8_t *identity,
    uint64_t sequence, const uint8_t *payload, size_t length)
{
    if (length > SESSION_MAX_PAYLOAD_BYTES
        || length + SESSION_FRAME_HEADER_BYTES > OUTPUT_CHUNK_BYTES + 1) { return -1; }
    uint8_t frame[OUTPUT_CHUNK_BYTES + 1];
    frame[0] = SESSION_VERSION;
    frame[1] = kind;
    memcpy(frame + 2, identity, SESSION_IDENTITY_BYTES);
    put64(frame + SESSION_SEQUENCE_OFFSET, sequence);
    memcpy(frame + SESSION_FRAME_HEADER_BYTES, payload, length);
    uint64_t now_ms;
    if (monotonic_ms(&now_ms) != 0) { return -1; }
    return send_frame(channel, frame, (uint32_t)(length + SESSION_FRAME_HEADER_BYTES),
        now_ms + SESSION_REQUEST_TIMEOUT_MS);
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

static int send_session_handshake(int channel, const uint8_t *identity,
    const uint8_t *digest, const char *mountinfo_path, const char *share_root)
{
    if (session_mount_report(mountinfo_path) != 0) { return -1; }
    char challenge[SESSION_CHALLENGE_HEX_BYTES + 1];
    session_challenge(identity, share_root, challenge);
    int console = open("/dev/console", O_WRONLY | O_CLOEXEC);
    if (console >= 0) {
        dprintf(console, "gitvane-service: task mount report tag=%s mount_point=%s filesystem=%s\n",
            SESSION_SHARE_TAG, SESSION_ROOT, SESSION_FILESYSTEM);
        close(console);
    }
    char response[SESSION_RESPONSE_BYTES];
    int length = snprintf(response, sizeof(response),
        "{\"version\":1,\"session_id\":\"%.*s\",\"nonce\":[",
        SESSION_ID_BYTES, (const char *)(identity));
    if (length < 0 || (size_t)length >= sizeof(response)) { return -1; }
    for (size_t index = 0; index < SESSION_NONCE_BYTES; index++) {
        int written = snprintf(response + length, sizeof(response) - (size_t)length,
            index == 0 ? "%u" : ",%u", identity[SESSION_ID_BYTES + index]);
        if (written < 0 || (size_t)written >= sizeof(response) - (size_t)length) { return -1; }
        length += written;
    }
    int written = snprintf(response + length, sizeof(response) - (size_t)length,
        "],\"manifest_digest\":\"%.*s\",\"mount_root\":{\"mount_point\":\"%s\",\"filesystem\":\"%s\",\"tag\":\"%s\",\"challenge\":\"%s\"}}",
        SESSION_DIGEST_BYTES, (const char *)digest,
        SESSION_ROOT, SESSION_FILESYSTEM, SESSION_SHARE_TAG, challenge);
    if (written < 0 || (size_t)written >= sizeof(response) - (size_t)length) { return -1; }
    return send_session_frame(channel, SESSION_CONTROL_CHANNEL, identity, 2,
        (const uint8_t *)response,
        (size_t)length + (size_t)written);
}

static int serve_session(int listener, int channel, const uint8_t *identity,
    const uint8_t *digest, const char *root, const char *share_root)
{
    close(listener);
    report_step("session hello received");
    if (send_session_handshake(channel, identity, digest, root, share_root) != 0) {
        report_step("session handshake failed");
        close(channel);
        return 1;
    }
    report_step("session handshake sent");
    uint64_t previous = 1;
    for (;;) {
        struct pollfd incoming = { .fd = channel, .events = POLLIN };
        int ready = poll(&incoming, 1, -1);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready <= 0 || incoming.revents & (POLLERR | POLLHUP | POLLNVAL)) { break; }
        uint64_t now_ms;
        if (monotonic_ms(&now_ms) != 0) { break; }
        uint64_t deadline_ms = now_ms + SESSION_REQUEST_TIMEOUT_MS;
        uint8_t prefix[FRAME_PREFIX_BYTES];
        if (read_all_until(channel, prefix, sizeof(prefix), deadline_ms) != 0) { break; }
        uint32_t length = number32(prefix);
        if (length < SESSION_FRAME_HEADER_BYTES
            || length > SESSION_FRAME_HEADER_BYTES + SESSION_MAX_PAYLOAD_BYTES) { break; }
        uint8_t *bytes = malloc(length);
        if (bytes == NULL) { break; }
        int valid = read_all_until(channel, bytes, length, deadline_ms) == 0
            && session_frame_valid(bytes, length, identity, previous);
        if (!valid) { free(bytes); break; }
        previous = number64(bytes + SESSION_SEQUENCE_OFFSET);
        const uint8_t *payload = bytes + SESSION_FRAME_HEADER_BYTES;
        size_t payload_length = length - SESSION_FRAME_HEADER_BYTES;
        if (payload_length == sizeof("exit") - 1
            && memcmp(payload, "exit", payload_length) == 0) {
            report_step("session exit");
            free(bytes);
            close(channel);
            return 0;
        }
        if ((payload_length == sizeof("stdin-closed") - 1
                && memcmp(payload, "stdin-closed", payload_length) == 0)
            || (payload_length >= sizeof("capability:") - 1
                && memcmp(payload, "capability:", sizeof("capability:") - 1) == 0)) {
            report_step("session control received");
            free(bytes);
            continue;
        }
        free(bytes);
        report_step("session control rejected");
        break;
    }
    close(channel);
    return 1;
}

static int send_timeout_frame(int channel, uint64_t deadline_ms)
{
    uint8_t timeout[1] = { TIMEOUT_FRAME_KIND };
    return send_frame(channel, timeout, sizeof(timeout), deadline_ms);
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

static int parse_task(uint8_t *bytes, uint32_t length, struct task *task)
{
    int cli = length >= CLI_HEADER_BYTES && memcmp(bytes, "GVT2", 4) == 0;
    if (length < HEADER_BYTES || (!cli && memcmp(bytes, "GVT1", 4) != 0)
        || bytes[4] == 0 || bytes[4] >= sizeof(commands) / sizeof(commands[0])
        || bytes[5] > MAX_ARGUMENTS || bytes[6] > MAX_ENVIRONMENT) {
        return -1;
    }
    task->program = commands[bytes[4]];
    if (cli && strcmp(task->program, CLI_CLAUDE_PROGRAM) != 0
        && strcmp(task->program, CLI_CODEX_PROGRAM) != 0) { return -1; }
    task->arguments[0] = (char *)task->program;
    task->input_length = number32(bytes + 7);
    task->runtime_ms = number32(bytes + 11);
    task->output_updates = number16(bytes + 15);
    task->max_processes = number16(bytes + PROCESS_CAP_OFFSET);
    task->preview = bytes[PREVIEW_FLAG_OFFSET];
    if (task->input_length > MAX_INPUT_BYTES
        || task->runtime_ms == 0 || task->runtime_ms > MAX_RUNTIME_MS
        || task->output_updates <= RESERVED_OUTPUT_UPDATES
        || task->output_updates > MAX_OUTPUT_UPDATES
        || task->max_processes == 0 || task->max_processes > MAX_PROCESS_CAP
        || task->preview > 1 || (cli && task->preview)) {
        return -1;
    }
    uint16_t resume_length = cli ? number16(bytes + HEADER_BYTES) : 0;
    if (resume_length != 0 && bytes[5] > MAX_ARGUMENTS - RESUME_ARGUMENTS) { return -1; }
    uint8_t *cursor = bytes + (cli ? CLI_HEADER_BYTES : HEADER_BYTES);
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
            task->arguments[argument_count + 1] = strdup("--resume");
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

static int output(int channel, uint8_t kind, int fd, uint32_t *sent,
    uint16_t *frames, uint16_t frame_limit, uint64_t *dropped,
    uint64_t deadline_ms)
{
    uint8_t frame[OUTPUT_CHUNK_BYTES + 1];
    ssize_t count = read(fd, frame + 1, OUTPUT_CHUNK_BYTES);
    if (count < 0 && errno == EINTR) {
        return 1;
    }
    if (count <= 0) {
        return count == 0 ? 0 : -1;
    }
    size_t allowed = MAX_OUTPUT_BYTES - *sent;
    if (*frames >= frame_limit) {
        allowed = 0;
    }
    if ((size_t)count < allowed) {
        allowed = (size_t)count;
    }
    if (allowed > 0) {
        frame[0] = kind;
        int sent_frame = send_frame(channel, frame, (uint32_t)allowed + 1,
            deadline_ms);
        if (sent_frame != 0) {
            return sent_frame == FRAME_TIMEOUT ? OUTPUT_TIMEOUT : -1;
        }
        *sent += (uint32_t)allowed;
        (*frames)++;
    }
    uint64_t excess = (uint64_t)count - allowed;
    if (UINT64_MAX - *dropped < excess) {
        *dropped = UINT64_MAX;
    } else {
        *dropped += excess;
    }
    return 1;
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

static int execute(int channel, const struct task *task)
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
        || send_frame(channel, ACK_FRAME, ACK_FRAME_BYTES,
            ack_started_ms + (task->runtime_ms < ACK_TIMEOUT_MS
                ? task->runtime_ms : ACK_TIMEOUT_MS)) != 0) {
        close(input[0]); close(input[1]);
        close(standard[0]); close(standard[1]);
        close(error[0]); close(error[1]);
        return -1;
    }
    report_step("ack sent");
    uint64_t started_ms;
    if (monotonic_ms(&started_ms) != 0) {
        close(input[0]); close(input[1]);
        close(standard[0]); close(standard[1]);
        close(error[0]); close(error[1]);
        return -1;
    }
    pid_t child = fork();
    if (child == 0) {
        close(channel);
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
        if (!joined || setsid() < 0 || setrlimit(RLIMIT_NPROC, &process_limit) != 0
            || (task->preview && prepare_preview_workspace() != 0)
            || (task->preview && (setgroups(0, NULL) != 0
                || setresgid(PREVIEW_GID, PREVIEW_GID, PREVIEW_GID) != 0
                || setresuid(PREVIEW_UID, PREVIEW_UID, PREVIEW_UID) != 0
                || prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0))
            || chdir(task->preview ? PREVIEW_ROOT : TASK_ROOT) != 0
            || dup2(input[0], STDIN_FILENO) < 0
            || dup2(standard[1], STDOUT_FILENO) < 0
            || dup2(error[1], STDERR_FILENO) < 0) {
            _exit(126);
        }
        close(input[0]); close(standard[1]); close(error[1]);
        if (clearenv() != 0 || setenv("HOME", task->preview ? PREVIEW_ROOT : "/run/gitvane", 1) != 0
            || setenv("PATH", "/bin", 1) != 0) {
            _exit(126);
        }
        for (size_t index = 0; task->environment[index] != NULL; index++) {
            char *entry = task->environment[index];
            char *separator = strchr(entry, '=');
            *separator = '\0';
            int installed = setenv(entry, separator + 1, 1);
            *separator = '=';
            if (installed != 0) {
                _exit(126);
            }
        }
        if (signal(SIGPIPE, SIG_DFL) == SIG_ERR) { _exit(126); }
        report_step("exec");
        execv(task->program, task->arguments);
        report_step("exec failed");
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
    uint32_t input_offset = 0, sent = 0;
    uint16_t frames = 0;
    uint16_t frame_limit = task->output_updates - RESERVED_OUTPUT_UPDATES;
    uint64_t dropped = 0;
    int input_open = 1, standard_open = 1, error_open = 1, status = 0, exited = 0;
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
            if (standard_open) { close(standard[0]); standard_open = 0; }
            if (error_open) { close(error[0]); error_open = 0; }
            break;
        }
        struct pollfd streams[TASK_STREAM_COUNT] = {
            { .fd = input_open ? input[1] : -1, .events = POLLOUT },
            { .fd = standard_open ? standard[0] : -1, .events = POLLIN },
            { .fd = error_open ? error[0] : -1, .events = POLLIN },
            { .fd = channel, .events = POLLIN }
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
        if (input_open && input_offset < task->input_length
            && streams[0].revents & POLLOUT) {
            int result = write_input_chunk(input[1], task->input,
                task->input_length, &input_offset);
            if (result == 1) {
                close(input[1]); input_open = 0;
            } else if (result < 0) { return -1; }
        }
        if (input_open && input_offset == task->input_length) {
            close(input[1]); input_open = 0;
        }
        if (standard_open && streams[1].revents & (POLLIN | POLLHUP)) {
            int result = output(channel, 1, standard[0], &sent, &frames,
                frame_limit, &dropped, output_deadline_ms);
            if (result == OUTPUT_TIMEOUT) { timed_out = 1; break; }
            if (result < 0) { return -1; }
            if (result == 0) { close(standard[0]); standard_open = 0; }
        }
        if (error_open && streams[2].revents & (POLLIN | POLLHUP)) {
            int result = output(channel, 2, error[0], &sent, &frames,
                frame_limit, &dropped, output_deadline_ms);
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
        report_step("timeout");
        if (input_open) { close(input[1]); }
        if (standard_open) { close(standard[0]); }
        if (error_open) { close(error[0]); }
        if (kill(-child, SIGKILL) != 0 && errno != ESRCH) { return -1; }
        if (!exited && kill(child, SIGKILL) != 0 && errno != ESRCH) { return -1; }
        if (!exited && waitpid(child, NULL, 0) < 0) { return -1; }
        if (cancelled) {
            if (monotonic_ms(&terminal_deadline_ms) != 0) { return -1; }
            terminal_deadline_ms += TERMINAL_EXPIRY_SIGNAL_MS;
        }
        return send_timeout_frame(channel, terminal_deadline_ms);
    }
    if (dropped > 0) {
        uint8_t truncated[9] = { 4 };
        for (size_t index = 0; index < 8; index++) {
            truncated[index + 1] = (uint8_t)(dropped >> (56 - index * 8));
        }
        int result = send_frame(channel, truncated, sizeof(truncated), truncation_deadline_ms);
        if (result == FRAME_TIMEOUT) {
            return send_timeout_frame(channel, terminal_deadline_ms);
        }
        if (result != 0) {
            return -1;
        }
    }
    uint8_t terminal[EXIT_FRAME_BYTES] = { EXIT_FRAME_KIND, 0, 0, 0, 0,
        (uint8_t)residue(cgroup) };
    int code = WIFEXITED(status) ? WEXITSTATUS(status)
        : WIFSIGNALED(status) ? -WTERMSIG(status) : -1;
    if (process_cap_exceeded(cgroup) != 0) { code = PROCESS_CAP_EXIT_CODE; }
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

static int serve_inbox_doorbell(int channel, const struct task *task)
{
    uint64_t started_ms;
    if (monotonic_ms(&started_ms) != 0) { return -1; }
    uint64_t deadline_ms = started_ms + task->runtime_ms;
    if (send_frame(channel, ACK_FRAME, ACK_FRAME_BYTES, deadline_ms) != 0) { return -1; }
    report_step("ack sent");
    int code = task->arguments[1] != NULL && task->arguments[2] == NULL
        && task->environment[0] == NULL && task->input_length == 0
        ? send_inbox_doorbell(task->arguments[1]) : 2;
    uint8_t terminal[EXIT_FRAME_BYTES] = { EXIT_FRAME_KIND, 0, 0, 0, 0, 0 };
    put32(terminal + 1, (uint32_t)code);
    report_exit(code);
    return send_frame(channel, terminal, sizeof(terminal), deadline_ms);
}

static int serve_task(int listener, int channel, uint8_t *bytes,
    struct task *task)
{
    close(listener);
    int result = execute(channel, task);
    if (result != 0) { report_step("exchange failed"); }
    char cgroup[TASK_CGROUP_PATH_BYTES];
    int length = snprintf(cgroup, sizeof(cgroup),
        TASK_CGROUP_PREFIX "%ld", (long)getpid());
    if (length > 0 && (size_t)length < sizeof(cgroup)) {
        char kill_path[TASK_CGROUP_PATH_BYTES];
        int kill_length = snprintf(kill_path, sizeof(kill_path), "%s/cgroup.kill", cgroup);
        if (kill_length > 0 && (size_t)kill_length < sizeof(kill_path)) {
            int kill_fd = open(kill_path, O_WRONLY | O_CLOEXEC);
            if (kill_fd >= 0) {
                if (write(kill_fd, "1", 1) != 1) { result = -1; }
                close(kill_fd);
            }
        }
        if (rmdir(cgroup) != 0 && errno != ENOENT) { result = -1; }
    }
    free_task(task);
    free(bytes);
    close(channel);
    return result == 0 ? 0 : 1;
}

int main(int argc, char **argv)
{
    if (strcmp(argv[0], INBOX_DOORBELL_PROGRAM) == 0) {
        return argc == 2 ? send_inbox_doorbell(argv[1]) : 2;
    }
    if (argc != 1) { return 2; }
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR) { return 1; }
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
    report_step("listening");
    pid_t active = 0;
    pid_t session = 0;
    int output_channel = -1;
    uint8_t session_identity[SESSION_IDENTITY_BYTES];
    for (;;) {
        if (active != 0) {
            pid_t reaped = waitpid(active, NULL, WNOHANG);
            if (reaped == active) { active = 0; }
            else if (reaped < 0 && errno != EINTR) { close(listener); return 1; }
        }
        if (session != 0) {
            pid_t reaped = waitpid(session, NULL, WNOHANG);
            if (reaped == session) {
                session = 0;
                if (output_channel >= 0) { close(output_channel); output_channel = -1; }
                report_step("session stopped");
            } else if (reaped < 0 && errno != EINTR) { close(listener); return 1; }
        }
        struct pollfd incoming = { .fd = listener, .events = POLLIN };
        int ready = poll(&incoming, 1, POLL_INTERVAL_MS);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0 || incoming.revents & (POLLERR | POLLHUP | POLLNVAL)) {
            close(listener); return 1;
        }
        if (!(incoming.revents & POLLIN)) { continue; }
        int channel = accept(listener, NULL, NULL);
        if (channel < 0 && errno == EINTR) { continue; }
        if (channel < 0) { close(listener); return 1; }
        report_step("accepted");
        uint64_t accepted_ms;
        if (monotonic_ms(&accepted_ms) != 0) { close(channel); continue; }
        uint64_t read_deadline_ms = accepted_ms + REQUEST_READ_DEADLINE_MS;
        uint8_t prefix[FRAME_PREFIX_BYTES];
        if (read_all_until(channel, prefix, sizeof(prefix), read_deadline_ms) != 0) {
            report_step("request prefix failed");
            close(channel); continue;
        }
        uint32_t length = number32(prefix);
        if (length < HEADER_BYTES || length > MAX_REQUEST_BYTES) {
            report_step("request length invalid");
            close(channel); continue;
        }
        uint8_t *bytes = malloc(length);
        if (bytes == NULL) { close(channel); continue; }
        struct task task = { 0 };
        int result = read_all_until(channel, bytes, length, read_deadline_ms);
        int keep_channel = 0;
        if (result == 0) {
            report_step("request received");
            if (session_frame_valid(bytes, length, NULL, 0)) {
                const uint8_t *payload = bytes + SESSION_FRAME_HEADER_BYTES;
                size_t payload_length = length - SESSION_FRAME_HEADER_BYTES;
                if (session == 0 && number64(bytes + SESSION_SEQUENCE_OFFSET) == 1
                    && payload_length == SESSION_HELLO_BYTES
                    && memcmp(payload, SESSION_HELLO, sizeof(SESSION_HELLO) - 1) == 0) {
                    int digest_valid = 1;
                    for (size_t index = sizeof(SESSION_HELLO) - 1;
                        index < payload_length; index++) {
                        if (!((payload[index] >= '0' && payload[index] <= '9')
                            || (payload[index] >= 'a' && payload[index] <= 'f'))) {
                            digest_valid = 0;
                        }
                    }
                    if (digest_valid) {
                        memcpy(session_identity, bytes + 2, sizeof(session_identity));
                        pid_t child = fork();
                        if (child == 0) {
                            _exit(serve_session(listener, channel, bytes + 2,
                                payload + sizeof(SESSION_HELLO) - 1, SESSION_MOUNTINFO,
                                SESSION_ROOT));
                        }
                        if (child > 0) { session = child; result = 1; }
                        else { result = -1; }
                    } else { result = -1; }
                } else if (session != 0 && output_channel < 0
                    && number64(bytes + SESSION_SEQUENCE_OFFSET) == 1
                    && memcmp(bytes + 2, session_identity,
                        sizeof(session_identity)) == 0
                    && payload_length == sizeof(SESSION_OUTPUT_REGISTRATION) - 1
                    && memcmp(payload, SESSION_OUTPUT_REGISTRATION, payload_length) == 0) {
                    result = send_session_frame(channel, SESSION_STDOUT_CHANNEL,
                        session_identity, 1,
                        (const uint8_t *)SESSION_READY_MESSAGE,
                        sizeof(SESSION_READY_MESSAGE) - 1);
                    if (result == 0) {
                        output_channel = channel;
                        keep_channel = 1;
                        result = 1;
                        report_step("session output registered");
                    } else { report_step("session output failed"); }
                } else {
                    report_step("session request rejected");
                    result = -1;
                }
            } else {
                result = parse_task(bytes, length, &task);
                report_step(result == 0 ? "request decoded" : "request rejected");
            }
        } else {
            report_step("request body failed");
        }
        if (result == 0 && strcmp(task.program, INBOX_DOORBELL_PROGRAM) == 0) {
            result = serve_inbox_doorbell(channel, &task);
        } else if (result == 0 && active == 0) {
            pid_t child = fork();
            if (child == 0) {
                if (output_channel >= 0) { close(output_channel); }
                _exit(serve_task(listener, channel, bytes, &task));
            }
            if (child > 0) { active = child; }
            else { result = -1; }
        }
        free_task(&task);
        free(bytes);
        if (!keep_channel) { close(channel); }
        if (result < 0) { continue; }
    }
}
