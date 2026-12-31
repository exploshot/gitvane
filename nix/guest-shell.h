#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <sched.h>
#include <signal.h>
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/sysinfo.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <termios.h>
#include <unistd.h>

#define SHELL_FRAME_CHANNEL 7
#define SHELL_HELLO_BYTES 4
#define SHELL_PACKET_HEADER_BYTES 5
#define SHELL_PACKET_BYTES 16384
#define SHELL_HOST_DATA 1
#define SHELL_HOST_RESIZE 2
#define SHELL_GUEST_READY 1
#define SHELL_GUEST_OUTPUT 2
#define SHELL_GUEST_EXIT 3
#define SHELL_GUEST_REFUSED 4
#define SHELL_GUEST_ENDED 5
#define SHELL_EXIT_BYTES 4
#define SHELL_REFUSED_BUSY 1
#define SHELL_REFUSED_NO_RUN 2
#define SHELL_REFUSED_FAILED 3
#define SHELL_MIN_COLUMNS 2
#define SHELL_MAX_COLUMNS 500
#define SHELL_MIN_ROWS 1
#define SHELL_MAX_ROWS 300
#define SHELL_SIGNAL_EXIT_BASE 128
#define SHELL_POLL_MS 100
#define SHELL_SETTLE_POLLS 50
#define SHELL_DRAIN_READS 64
#define SHELL_PATH_BYTES 128
#define SHELL_STAT_BYTES 512
#define SHELL_DESCRIPTOR_LIMIT 1024
#define SHELL_CGROUP "/sys/fs/cgroup/gitvane-shell"
#define SHELL_TASK_CGROUP_PREFIX "/sys/fs/cgroup/gitvane-task-"
#define SHELL_RESERVE_SHARE_DIVISOR 2
#define SHELL_PIDS_MAX "512"
#define SHELL_WORKTREE "/worktree"
#define SHELL_PROGRAM "/bin/sh"
#define ACCOUNT_CLAUDE_HOME "/run/gitvane/claude"
#define ACCOUNT_CODEX_HOME "/run/gitvane/codex"
#define ACCOUNT_ANTIGRAVITY_HOME "/run/gitvane/antigravity-home"

static int drop_agent_capabilities(int diagnostic);
static int drop_shell_capabilities(int diagnostic);
static int task_memory_ceiling(uint64_t totalram, uint64_t unit, uint64_t *ceiling);
static int stop_task_cgroup(const char *cgroup, const char **failed);

static atomic_int *shell_closed;

static int shell_write_all(int fd, const void *buffer, size_t length)
{
    const uint8_t *bytes = buffer;
    while (length > 0) {
        ssize_t written = write(fd, bytes, length);
        if (written < 0 && errno == EINTR) { continue; }
        if (written <= 0) { return -1; }
        bytes += written;
        length -= (size_t)written;
    }
    return 0;
}

static int shell_read_all(int fd, void *buffer, size_t length)
{
    uint8_t *bytes = buffer;
    while (length > 0) {
        ssize_t received = read(fd, bytes, length);
        if (received < 0 && errno == EINTR) { continue; }
        if (received <= 0) { return -1; }
        bytes += received;
        length -= (size_t)received;
    }
    return 0;
}

static void shell_store32(uint8_t *bytes, uint32_t value)
{
    bytes[0] = (uint8_t)(value >> 24);
    bytes[1] = (uint8_t)(value >> 16);
    bytes[2] = (uint8_t)(value >> 8);
    bytes[3] = (uint8_t)value;
}

static int shell_send(int channel, uint8_t kind, const void *payload, uint32_t length)
{
    uint8_t header[SHELL_PACKET_HEADER_BYTES] = { kind };
    shell_store32(header + 1, length);
    if (shell_write_all(channel, header, sizeof(header)) != 0) { return -1; }
    return shell_write_all(channel, payload, length);
}

static int shell_refuse(int channel, uint8_t reason)
{
    return shell_send(channel, SHELL_GUEST_REFUSED, &reason, 1);
}

static int shell_write_text(const char *path, const char *text)
{
    int file = open(path, O_WRONLY | O_CLOEXEC);
    if (file < 0) { return -1; }
    int written = shell_write_all(file, text, strlen(text));
    int closed = close(file);
    return written == 0 && closed == 0 ? 0 : -1;
}

static int guest_memory(uint64_t *ceiling, uint64_t *reserve)
{
    struct sysinfo memory;
    if (sysinfo(&memory) != 0
        || task_memory_ceiling(memory.totalram, memory.mem_unit, ceiling) != 0) { return -1; }
    *reserve = (uint64_t)memory.totalram * memory.mem_unit - *ceiling;
    return 0;
}

static int limit_cgroup(const char *cgroup, const char *pids, uint64_t memory)
{
    char path[SHELL_PATH_BYTES];
    int length = snprintf(path, sizeof(path), "%s/pids.max", cgroup);
    if (length <= 0 || (size_t)length >= sizeof(path)
        || shell_write_text(path, pids) != 0) { return -1; }
    length = snprintf(path, sizeof(path), "%s/memory.max", cgroup);
    if (length <= 0 || (size_t)length >= sizeof(path)) { return -1; }
    char value[32];
    length = snprintf(value, sizeof(value), "%llu", (unsigned long long)memory);
    return length > 0 && (size_t)length < sizeof(value) ? shell_write_text(path, value) : -1;
}

static void shell_window(const uint8_t *bytes, struct winsize *size)
{
    unsigned int rows = ((unsigned int)bytes[0] << 8) | bytes[1];
    unsigned int columns = ((unsigned int)bytes[2] << 8) | bytes[3];
    if (rows < SHELL_MIN_ROWS) { rows = SHELL_MIN_ROWS; }
    if (rows > SHELL_MAX_ROWS) { rows = SHELL_MAX_ROWS; }
    if (columns < SHELL_MIN_COLUMNS) { columns = SHELL_MIN_COLUMNS; }
    if (columns > SHELL_MAX_COLUMNS) { columns = SHELL_MAX_COLUMNS; }
    memset(size, 0, sizeof(*size));
    size->ws_row = (unsigned short)rows;
    size->ws_col = (unsigned short)columns;
}

static int shell_stop(void)
{
    if (access(SHELL_CGROUP, F_OK) != 0) { return errno == ENOENT ? 0 : -1; }
    const char *failed = NULL;
    return stop_task_cgroup(SHELL_CGROUP, &failed);
}

static int run_shell_closed(void)
{
    return shell_closed == NULL || atomic_load(shell_closed) != 0;
}

static int close_run_shell(void)
{
    if (shell_closed != NULL) { atomic_store(shell_closed, 1); }
    return shell_stop();
}

static int open_run_shell_gate(void)
{
    if (shell_closed == NULL) {
        void *shared = mmap(NULL, sizeof(*shell_closed), PROT_READ | PROT_WRITE,
            MAP_SHARED | MAP_ANONYMOUS, -1, 0);
        if (shared == MAP_FAILED) { return -1; }
        shell_closed = shared;
    }
    atomic_store(shell_closed, 0);
    return 0;
}

static int shell_prepare_cgroup(void)
{
    uint64_t ceiling, reserve;
    if (mkdir(SHELL_CGROUP, 0700) != 0 && errno != EEXIST) { return -1; }
    return guest_memory(&ceiling, &reserve) == 0
        ? limit_cgroup(SHELL_CGROUP, SHELL_PIDS_MAX, reserve / SHELL_RESERVE_SHARE_DIVISOR) : -1;
}

static pid_t shell_parent_of(long process)
{
    char path[SHELL_PATH_BYTES];
    int length = snprintf(path, sizeof(path), "/proc/%ld/stat", process);
    if (length <= 0 || (size_t)length >= sizeof(path)) { return -1; }
    FILE *file = fopen(path, "r");
    if (file == NULL) { return -1; }
    char text[SHELL_STAT_BYTES];
    size_t count = fread(text, 1, sizeof(text) - 1, file);
    if (fclose(file) != 0) { return -1; }
    text[count] = '\0';
    char *after = strrchr(text, ')');
    char state;
    long parent;
    if (after == NULL || sscanf(after + 1, " %c %ld", &state, &parent) != 2
        || state == 'Z') { return -1; }
    return (pid_t)parent;
}

static int shell_runs_another_program(long process)
{
    char path[SHELL_PATH_BYTES];
    int length = snprintf(path, sizeof(path), "/proc/%ld/exe", process);
    if (length <= 0 || (size_t)length >= sizeof(path)) { return 0; }
    struct stat program;
    struct stat service;
    if (stat(path, &program) != 0 || stat("/proc/self/exe", &service) != 0) { return 0; }
    return program.st_dev != service.st_dev || program.st_ino != service.st_ino;
}

static long shell_agent_process(pid_t service)
{
    char path[SHELL_PATH_BYTES];
    int length = snprintf(path, sizeof(path),
        SHELL_TASK_CGROUP_PREFIX "%ld/cgroup.procs", (long)service);
    if (length <= 0 || (size_t)length >= sizeof(path)) { return -1; }
    FILE *procs = fopen(path, "r");
    if (procs == NULL) { return -1; }
    long process;
    long agent = -1;
    while (agent < 0 && fscanf(procs, "%ld", &process) == 1) {
        if (shell_parent_of(process) == service && shell_runs_another_program(process)) {
            agent = process;
        }
    }
    if (fclose(procs) != 0) { return -1; }
    return agent;
}

static int shell_join_agent_mounts(long agent)
{
    char path[SHELL_PATH_BYTES];
    int length = snprintf(path, sizeof(path), "/proc/%ld/ns/mnt", agent);
    if (length <= 0 || (size_t)length >= sizeof(path)) { return -1; }
    int space = open(path, O_RDONLY | O_CLOEXEC);
    if (space < 0) { return -1; }
    int joined = setns(space, CLONE_NEWNS);
    int closed = close(space);
    return joined == 0 && closed == 0 ? 0 : -1;
}

static int shell_hide_directory(const char *directory)
{
    struct stat metadata;
    if (lstat(directory, &metadata) != 0) { return errno == ENOENT ? 0 : -1; }
    return mount("tmpfs", directory, "tmpfs", MS_NOSUID | MS_NODEV | MS_RDONLY, "mode=0700");
}

static int shell_isolate(pid_t service)
{
    static const char *const hidden[] = {
        ACCOUNT_CLAUDE_HOME, ACCOUNT_CODEX_HOME, ACCOUNT_ANTIGRAVITY_HOME, "/sys/fs/cgroup"
    };
    long agent = shell_agent_process(service);
    if (agent < 0 || shell_join_agent_mounts(agent) != 0) { return SHELL_REFUSED_NO_RUN; }
    if (unshare(CLONE_NEWNS) != 0
        || mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL) != 0) {
        return SHELL_REFUSED_FAILED;
    }
    for (size_t index = 0; index < sizeof(hidden) / sizeof(hidden[0]); index++) {
        if (shell_hide_directory(hidden[index]) != 0) { return SHELL_REFUSED_FAILED; }
    }
    return chdir(SHELL_WORKTREE) == 0 ? 0 : SHELL_REFUSED_FAILED;
}

static int shell_environment(void)
{
    return clearenv() == 0 && setenv("HOME", "/tmp", 1) == 0
        && setenv("PATH", GUEST_COMMAND_PATH, 1) == 0
        && setenv("TERM", "xterm-256color", 1) == 0
        && setenv("SHELL", SHELL_PROGRAM, 1) == 0
        && setenv("GIT_CONFIG_COUNT", "1", 1) == 0
        && setenv("GIT_CONFIG_KEY_0", "safe.directory", 1) == 0
        && setenv("GIT_CONFIG_VALUE_0", SHELL_WORKTREE, 1) == 0 ? 0 : -1;
}

static void shell_fail(int status, uint8_t reason)
{
    if (shell_write_all(status, &reason, 1) != 0) { _exit(125); }
    _exit(126);
}

static void shell_child(int terminal, int status, pid_t service)
{
    if (prctl(PR_SET_PDEATHSIG, SIGKILL) != 0
        || shell_write_text(SHELL_CGROUP "/cgroup.procs", "0") != 0) {
        shell_fail(status, SHELL_REFUSED_FAILED);
    }
    if (run_shell_closed()) { shell_fail(status, SHELL_REFUSED_NO_RUN); }
    int isolated = shell_isolate(service);
    if (isolated != 0) { shell_fail(status, (uint8_t)isolated); }
    if (setsid() < 0 || ioctl(terminal, TIOCSCTTY, 0) != 0
        || dup2(terminal, STDIN_FILENO) < 0 || dup2(terminal, STDOUT_FILENO) < 0
        || dup2(terminal, STDERR_FILENO) < 0) {
        shell_fail(status, SHELL_REFUSED_FAILED);
    }
    for (int descriptor = STDERR_FILENO + 1; descriptor < SHELL_DESCRIPTOR_LIMIT; descriptor++) {
        if (descriptor != status && close(descriptor) != 0 && errno != EBADF) {
            shell_fail(status, SHELL_REFUSED_FAILED);
        }
    }
    if (drop_shell_capabilities(STDERR_FILENO) != 0 || shell_environment() != 0
        || signal(SIGPIPE, SIG_DFL) == SIG_ERR) {
        shell_fail(status, SHELL_REFUSED_FAILED);
    }
    execl(SHELL_PROGRAM, "sh", "-i", (char *)NULL);
    shell_fail(status, SHELL_REFUSED_FAILED);
}

static int shell_open_terminal(const struct winsize *size, int *master, int *slave)
{
    *master = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (*master < 0 || grantpt(*master) != 0 || unlockpt(*master) != 0) { return -1; }
    const char *name = ptsname(*master);
    if (name == NULL) { return -1; }
    *slave = open(name, O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (*slave < 0 || ioctl(*slave, TIOCSWINSZ, size) != 0) { return -1; }
    return 0;
}

static int shell_host_packet(int channel, int master, uint8_t *pending, size_t *length)
{
    uint8_t header[SHELL_PACKET_HEADER_BYTES];
    if (shell_read_all(channel, header, sizeof(header)) != 0) { return -1; }
    uint32_t size = ((uint32_t)header[1] << 24) | ((uint32_t)header[2] << 16)
        | ((uint32_t)header[3] << 8) | header[4];
    if (size > SHELL_PACKET_BYTES || shell_read_all(channel, pending, size) != 0) { return -1; }
    if (header[0] == SHELL_HOST_DATA) {
        *length = size;
        return 0;
    }
    if (header[0] != SHELL_HOST_RESIZE || size != SHELL_HELLO_BYTES) { return -1; }
    struct winsize window;
    shell_window(pending, &window);
    return ioctl(master, TIOCSWINSZ, &window);
}

static int shell_pump(int channel, int master, pid_t child, int *status, int *reaped)
{
    static uint8_t pending[SHELL_PACKET_BYTES];
    static uint8_t output[SHELL_PACKET_BYTES];
    size_t length = 0;
    size_t offset = 0;
    int drained_after_exit = 0;
    for (;;) {
        struct pollfd streams[2] = {
            { .fd = channel, .events = offset == length ? POLLIN | POLLRDHUP : POLLRDHUP },
            { .fd = master, .events = offset == length ? POLLIN : POLLIN | POLLOUT }
        };
        int ready = poll(streams, 2, SHELL_POLL_MS);
        if (ready < 0 && errno == EINTR) { continue; }
        if (ready < 0) { return -1; }
        if (streams[0].revents & (POLLERR | POLLNVAL | POLLHUP | POLLRDHUP)) { return -1; }
        if (streams[0].revents & POLLIN) {
            offset = 0;
            length = 0;
            if (shell_host_packet(channel, master, pending, &length) != 0) { return -1; }
        }
        if (offset < length) {
            ssize_t written = write(master, pending + offset, length - offset);
            if (written > 0) {
                offset += (size_t)written;
            } else if (written < 0 && errno != EAGAIN && errno != EINTR && errno != EIO) {
                return -1;
            }
        }
        int quiet = 1;
        if (streams[1].revents & (POLLIN | POLLHUP | POLLERR)) {
            ssize_t received = read(master, output, sizeof(output));
            if (received > 0) {
                if (shell_send(channel, SHELL_GUEST_OUTPUT, output, (uint32_t)received) != 0) {
                    return -1;
                }
                quiet = 0;
            } else if (received == 0 || (errno != EAGAIN && errno != EINTR)) {
                return 0;
            }
        }
        if (*reaped) {
            if (quiet || ++drained_after_exit >= SHELL_DRAIN_READS) { return 0; }
            continue;
        }
        pid_t finished = waitpid(child, status, WNOHANG);
        if (finished == child) {
            *reaped = 1;
        } else if (finished < 0 && errno != EINTR) {
            return -1;
        }
    }
}

static int shell_finish(int channel, int status)
{
    if (run_shell_closed()) {
        return shell_send(channel, SHELL_GUEST_ENDED, NULL, 0);
    }
    int code = WIFEXITED(status) ? WEXITSTATUS(status)
        : SHELL_SIGNAL_EXIT_BASE + WTERMSIG(status);
    uint8_t exit_code[SHELL_EXIT_BYTES];
    shell_store32(exit_code, (uint32_t)code);
    return shell_send(channel, SHELL_GUEST_EXIT, exit_code, sizeof(exit_code));
}

static int shell_bridge(int channel, const uint8_t *hello, pid_t service)
{
    struct winsize size;
    shell_window(hello, &size);
    int master = -1;
    int slave = -1;
    int status_pipe[2];
    if (shell_prepare_cgroup() != 0 || shell_open_terminal(&size, &master, &slave) != 0
        || pipe(status_pipe) != 0 || fcntl(status_pipe[1], F_SETFD, FD_CLOEXEC) != 0) {
        return shell_refuse(channel, SHELL_REFUSED_FAILED);
    }
    pid_t child = fork();
    if (child == 0) {
        if (close(channel) != 0 || close(master) != 0 || close(status_pipe[0]) != 0) {
            _exit(126);
        }
        shell_child(slave, status_pipe[1], service);
        _exit(126);
    }
    if (close(slave) != 0 || close(status_pipe[1]) != 0 || child < 0) {
        return shell_refuse(channel, SHELL_REFUSED_FAILED);
    }
    uint8_t reason = SHELL_REFUSED_FAILED;
    ssize_t failed;
    do {
        failed = read(status_pipe[0], &reason, 1);
    } while (failed < 0 && errno == EINTR);
    int status = 0;
    int reaped = 0;
    int result = -1;
    if (failed != 0) {
        result = shell_refuse(channel, reason);
    } else if (shell_send(channel, SHELL_GUEST_READY, NULL, 0) == 0
        && fcntl(master, F_SETFL, O_NONBLOCK) == 0) {
        result = shell_pump(channel, master, child, &status, &reaped);
    }
    int stopped = shell_stop();
    while (!reaped) {
        pid_t finished = waitpid(child, &status, 0);
        if (finished == child) {
            reaped = 1;
        } else if (errno != EINTR) {
            return -1;
        }
    }
    if (result == 0 && failed == 0) { result = shell_finish(channel, status); }
    return result == 0 && stopped == 0 ? 0 : -1;
}

static int shell_frame_accepted(const uint8_t *frame, uint32_t length,
    const uint8_t *identity)
{
    if (length != PROFILE_FRAME_METADATA_BYTES + SHELL_HELLO_BYTES
        || frame[0] != PROFILE_FRAME_VERSION
        || frame[1] != SHELL_FRAME_CHANNEL
        || memcmp(frame + 2, identity, PROFILE_SESSION_BYTES + PROFILE_NONCE_BYTES) != 0) {
        return 0;
    }
    int sequenced = 0;
    for (size_t index = 0; index < PROFILE_SEQUENCE_BYTES; index++) {
        sequenced |= frame[PROFILE_SEQUENCE_OFFSET + index];
    }
    return sequenced != 0;
}

static pid_t start_run_shell(int channel, const uint8_t *frame, uint32_t length,
    const uint8_t *identity, pid_t active, int busy,
    const int *inherited, size_t inherited_count)
{
    if (identity == NULL) {
        return shell_refuse(channel, SHELL_REFUSED_NO_RUN) == 0 ? 0 : -1;
    }
    if (!shell_frame_accepted(frame, length, identity)) { return -1; }
    if (busy || active <= 0) {
        return shell_refuse(channel, busy ? SHELL_REFUSED_BUSY : SHELL_REFUSED_NO_RUN) == 0
            ? 0 : -1;
    }
    pid_t bridge = fork();
    if (bridge == 0) {
        for (size_t index = 0; index < inherited_count; index++) {
            if (inherited[index] >= 0 && close(inherited[index]) != 0) { _exit(1); }
        }
        _exit(shell_bridge(channel, frame + PROFILE_PAYLOAD_OFFSET, active) == 0 ? 0 : 1);
    }
    if (bridge < 0) { return shell_refuse(channel, SHELL_REFUSED_FAILED) == 0 ? 0 : -1; }
    return bridge;
}
