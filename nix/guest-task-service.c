#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <linux/vm_sockets.h>

#define TASK_PORT 1024
#define MAX_REQUEST_BYTES 524288
#define MAX_INPUT_BYTES 262144
#define MAX_OUTPUT_BYTES 1048576
#define OUTPUT_CHUNK_BYTES 16384
#define MAX_ARGUMENTS 64
#define MAX_ENVIRONMENT 64
#define MAX_VALUE_BYTES 4096
#define HEADER_BYTES 17
#define MAX_OUTPUT_UPDATES 256
#define RESERVED_OUTPUT_UPDATES 2
#define MAX_RUNTIME_MS (24U * 60U * 60U * 1000U)
#define POLL_INTERVAL_MS 100
#define TASK_ROOT "/worktree"

struct task {
    const char *program;
    char *arguments[MAX_ARGUMENTS + 2];
    char *environment[MAX_ENVIRONMENT + 1];
    uint8_t *input;
    uint32_t input_length;
    uint32_t runtime_ms;
    uint16_t output_updates;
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

static int read_all(int fd, void *buffer, size_t length)
{
    uint8_t *bytes = buffer;
    for (size_t offset = 0; offset < length;) {
        ssize_t count = read(fd, bytes + offset, length - offset);
        if (count < 0 && errno == EINTR) {
            continue;
        }
        if (count <= 0) {
            return -1;
        }
        offset += (size_t)count;
    }
    return 0;
}

static int write_all(int fd, const void *buffer, size_t length)
{
    const uint8_t *bytes = buffer;
    for (size_t offset = 0; offset < length;) {
        ssize_t count = write(fd, bytes + offset, length - offset);
        if (count < 0 && errno == EINTR) {
            continue;
        }
        if (count <= 0) {
            return -1;
        }
        offset += (size_t)count;
    }
    return 0;
}

static int send_frame(int fd, const void *payload, uint32_t length)
{
    uint8_t prefix[4];
    put32(prefix, length);
    return write_all(fd, prefix, sizeof(prefix)) == 0
        && write_all(fd, payload, length) == 0 ? 0 : -1;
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

static int parse_task(uint8_t *bytes, uint32_t length, struct task *task)
{
    if (length < HEADER_BYTES || memcmp(bytes, "GVT1", 4) != 0
        || bytes[4] == 0 || bytes[4] >= sizeof(commands) / sizeof(commands[0])
        || bytes[5] > MAX_ARGUMENTS || bytes[6] > MAX_ENVIRONMENT) {
        return -1;
    }
    task->program = commands[bytes[4]];
    task->arguments[0] = (char *)task->program;
    task->input_length = number32(bytes + 7);
    task->runtime_ms = number32(bytes + 11);
    task->output_updates = number16(bytes + 15);
    if (task->input_length > MAX_INPUT_BYTES
        || task->runtime_ms == 0 || task->runtime_ms > MAX_RUNTIME_MS
        || task->output_updates <= RESERVED_OUTPUT_UPDATES
        || task->output_updates > MAX_OUTPUT_UPDATES) {
        return -1;
    }
    uint8_t *cursor = bytes + HEADER_BYTES;
    const uint8_t *end = bytes + length;
    for (uint8_t index = 0; index < bytes[5]; index++) {
        task->arguments[index + 1] = field(&cursor, end);
        if (task->arguments[index + 1] == NULL) {
            return -1;
        }
    }
    for (uint8_t index = 0; index < bytes[6]; index++) {
        task->environment[index] = field(&cursor, end);
        if (task->environment[index] == NULL
            || !valid_environment(task->environment[index])) {
            return -1;
        }
    }
    if ((size_t)(end - cursor) != task->input_length) {
        return -1;
    }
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

static int residue(pid_t leader)
{
    DIR *directory = opendir("/proc");
    if (directory == NULL) {
        return 1;
    }
    int found = 0;
    struct dirent *entry;
    errno = 0;
    while ((entry = readdir(directory)) != NULL) {
        char *end;
        errno = 0;
        long value = strtol(entry->d_name, &end, 10);
        if (errno == 0 && *end == '\0' && value > 1
            && value != (long)getpid() && value != (long)leader) {
            found = 1;
            break;
        }
    }
    if (errno != 0) {
        found = 1;
    }
    closedir(directory);
    return found;
}

static int output(int channel, uint8_t kind, int fd, uint32_t *sent,
    uint16_t *frames, uint16_t frame_limit, uint64_t *dropped)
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
        if (send_frame(channel, frame, (uint32_t)allowed + 1) != 0) {
            return -1;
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

static int execute(int channel, const struct task *task)
{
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
    if (send_frame(channel, "ACK1", 4) != 0) {
        close(input[0]); close(input[1]);
        close(standard[0]); close(standard[1]);
        close(error[0]); close(error[1]);
        return -1;
    }
    struct timespec started;
    if (clock_gettime(CLOCK_MONOTONIC, &started) != 0) {
        close(input[0]); close(input[1]);
        close(standard[0]); close(standard[1]);
        close(error[0]); close(error[1]);
        return -1;
    }
    pid_t child = fork();
    if (child == 0) {
        close(channel);
        close(input[1]); close(standard[0]); close(error[0]);
        if (setsid() < 0 || chdir(TASK_ROOT) != 0
            || dup2(input[0], STDIN_FILENO) < 0
            || dup2(standard[1], STDOUT_FILENO) < 0
            || dup2(error[1], STDERR_FILENO) < 0) {
            _exit(126);
        }
        close(input[0]); close(standard[1]); close(error[1]);
        if (clearenv() != 0 || setenv("HOME", "/run/gitvane", 1) != 0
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
        execv(task->program, task->arguments);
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
    int timed_out = 0;
    uint64_t started_ms = (uint64_t)started.tv_sec * 1000 + started.tv_nsec / 1000000;
    while (!exited || standard_open || error_open) {
        int wait_ms = POLL_INTERVAL_MS;
        if (!exited && !timed_out) {
            struct timespec now;
            if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) { return -1; }
            uint64_t now_ms = (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
            uint64_t elapsed_ms = now_ms - started_ms;
            if (elapsed_ms >= task->runtime_ms) {
                if (getpgid(child) == child
                    && kill(-child, SIGKILL) != 0 && errno != ESRCH) { return -1; }
                if (kill(child, SIGKILL) != 0 && errno != ESRCH) { return -1; }
                timed_out = 1;
            } else if (task->runtime_ms - elapsed_ms < (uint64_t)wait_ms) {
                wait_ms = (int)(task->runtime_ms - elapsed_ms);
            }
        }
        if (!exited) {
            pid_t result = waitpid(child, &status, WNOHANG);
            if (result == child) {
                exited = 1;
            } else if (result < 0 && errno != EINTR) {
                return -1;
            }
        }
        if (exited && input_open) {
            close(input[1]); input_open = 0;
        }
        if (exited && residue(child)) {
            if (standard_open) { close(standard[0]); standard_open = 0; }
            if (error_open) { close(error[0]); error_open = 0; }
            break;
        }
        struct pollfd streams[3] = {
            { .fd = input_open ? input[1] : -1, .events = POLLOUT },
            { .fd = standard_open ? standard[0] : -1, .events = POLLIN },
            { .fd = error_open ? error[0] : -1, .events = POLLIN }
        };
        int ready = poll(streams, 3, wait_ms);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0) { return -1; }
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
            int result = output(channel, 1, standard[0], &sent, &frames, frame_limit, &dropped);
            if (result < 0) { return -1; }
            if (result == 0) { close(standard[0]); standard_open = 0; }
        }
        if (error_open && streams[2].revents & (POLLIN | POLLHUP)) {
            int result = output(channel, 2, error[0], &sent, &frames, frame_limit, &dropped);
            if (result < 0) { return -1; }
            if (result == 0) { close(error[0]); error_open = 0; }
        }
        if ((standard_open && streams[1].revents & (POLLERR | POLLNVAL))
            || (error_open && streams[2].revents & (POLLERR | POLLNVAL))) {
            return -1;
        }
    }
    if (dropped > 0) {
        uint8_t truncated[9] = { 4 };
        for (size_t index = 0; index < 8; index++) {
            truncated[index + 1] = (uint8_t)(dropped >> (56 - index * 8));
        }
        if (send_frame(channel, truncated, sizeof(truncated)) != 0) {
            return -1;
        }
    }
    uint8_t terminal[6] = { 3, 0, 0, 0, 0, (uint8_t)residue(child) };
    int code = WIFEXITED(status) ? WEXITSTATUS(status)
        : WIFSIGNALED(status) ? -WTERMSIG(status) : -1;
    put32(terminal + 1, (uint32_t)code);
    return send_frame(channel, terminal, sizeof(terminal));
}

int main(void)
{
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
    int channel = accept(listener, NULL, NULL);
    close(listener);
    if (channel < 0) { return 1; }
    uint8_t prefix[4];
    if (read_all(channel, prefix, sizeof(prefix)) != 0) {
        close(channel); return 1;
    }
    uint32_t length = number32(prefix);
    if (length < HEADER_BYTES || length > MAX_REQUEST_BYTES) {
        close(channel); return 2;
    }
    uint8_t *bytes = malloc(length);
    if (bytes == NULL) { close(channel); return 1; }
    struct task task = { 0 };
    int result = read_all(channel, bytes, length);
    if (result == 0) { result = parse_task(bytes, length, &task); }
    if (result == 0) { result = execute(channel, &task); }
    free_task(&task);
    free(bytes);
    close(channel);
    return result == 0 ? 0 : 1;
}
