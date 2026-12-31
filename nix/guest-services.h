#define SERVICES_REQUEST_MAGIC "GVS1"
#define SERVICES_REQUEST_MAGIC_BYTES (sizeof(SERVICES_REQUEST_MAGIC) - 1)
#define SERVICES_CGROUP "/sys/fs/cgroup/gitvane-services"
#define SERVICES_SUPERVISOR_CGROUP SERVICES_CGROUP "/supervisor"
#define SERVICES_CONTROLLERS "+pids +memory"
#define SERVICES_PIDS_MAX "2048"
#define SERVICES_PYTHON "/bin/python3"
#define SERVICES_PROGRAM "/etc/gitvane/services.py"
#define SERVICES_CHANNEL_DESCRIPTOR 3
#define SERVICES_PLAN_DESCRIPTOR 4
#define SERVICES_FIRST_FREE_DESCRIPTOR 5

static int prepare_runtime_mount(void);
static int send_busy(int channel);
static int send_dispatch_failure(int channel);

static int services_request(const uint8_t *bytes, uint32_t length)
{
    return length > SERVICES_REQUEST_MAGIC_BYTES
        && memcmp(bytes, SERVICES_REQUEST_MAGIC, SERVICES_REQUEST_MAGIC_BYTES) == 0;
}

static int services_prepare_cgroup(void)
{
    uint64_t ceiling, reserve;
    return guest_memory(&ceiling, &reserve) == 0
        && mkdir(SERVICES_CGROUP, 0700) == 0
        && limit_cgroup(SERVICES_CGROUP, SERVICES_PIDS_MAX, ceiling) == 0
        && shell_write_text(SERVICES_CGROUP "/cgroup.subtree_control", SERVICES_CONTROLLERS) == 0
        && mkdir(SERVICES_SUPERVISOR_CGROUP, 0700) == 0 ? 0 : -1;
}

static void services_exec(int channel, int plan)
{
    char pid[32];
    int length = snprintf(pid, sizeof(pid), "%ld", (long)getpid());
    if (length <= 0 || (size_t)length >= sizeof(pid) || setsid() < 0
        || shell_write_text(SERVICES_SUPERVISOR_CGROUP "/cgroup.procs", pid) != 0
        || signal(SIGPIPE, SIG_DFL) == SIG_ERR
        || clearenv() != 0 || setenv("PATH", GUEST_COMMAND_PATH, 1) != 0) { return; }
    int kept_channel = fcntl(channel, F_DUPFD, SERVICES_FIRST_FREE_DESCRIPTOR);
    int kept_plan = fcntl(plan, F_DUPFD, SERVICES_FIRST_FREE_DESCRIPTOR);
    if (kept_channel < 0 || kept_plan < 0
        || dup2(kept_channel, SERVICES_CHANNEL_DESCRIPTOR) < 0
        || dup2(kept_plan, SERVICES_PLAN_DESCRIPTOR) < 0
        || close(kept_channel) != 0 || close(kept_plan) != 0) { return; }
    execl(SERVICES_PYTHON, SERVICES_PYTHON, SERVICES_PROGRAM, (char *)NULL);
}

static int serve_services(int channel, const uint8_t *plan, size_t length)
{
    int file = memfd_create("gitvane-services-plan", MFD_CLOEXEC);
    if (file < 0 || shell_write_all(file, plan, length) != 0 || lseek(file, 0, SEEK_SET) != 0
        || prepare_runtime_mount() != 0 || services_prepare_cgroup() != 0) {
        return send_dispatch_failure(channel);
    }
    pid_t supervisor = fork();
    if (supervisor == 0) {
        services_exec(channel, file);
        _exit(126);
    }
    if (supervisor < 0) { return send_dispatch_failure(channel); }
    int status;
    pid_t reaped;
    do { reaped = waitpid(supervisor, &status, 0); } while (reaped < 0 && errno == EINTR);
    const char *failed = NULL;
    int stopped = stop_task_cgroup(SERVICES_CGROUP, &failed);
    return reaped == supervisor && WIFEXITED(status) && WEXITSTATUS(status) == 0
        ? stopped : -1;
}

static pid_t start_services(int channel, const uint8_t *bytes, uint32_t length, int busy,
    const int *inherited, size_t inherited_count)
{
    if (busy) { return send_busy(channel) == 0 ? 0 : -1; }
    pid_t bridge = fork();
    if (bridge == 0) {
        for (size_t index = 0; index < inherited_count; index++) {
            if (inherited[index] >= 0 && close(inherited[index]) != 0) { _exit(1); }
        }
        _exit(serve_services(channel, bytes + SERVICES_REQUEST_MAGIC_BYTES,
            length - SERVICES_REQUEST_MAGIC_BYTES) == 0 ? 0 : 1);
    }
    if (bridge < 0) { return send_dispatch_failure(channel) == 0 ? 0 : -1; }
    return bridge;
}
