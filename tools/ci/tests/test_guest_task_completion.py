import errno
import importlib.util
import re
import select
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import unittest
from enum import IntEnum
from pathlib import Path
from process_bounds import PROCESS_START_SECONDS

INPUTS = (
    'crates/agents/src/microvm/session/worker.rs',
    'nix/guest-task-service.c',
    'tools/ci/repin.py',
)


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
SESSION = ROOT / 'crates/agents/src/microvm/session/worker.rs'
REPIN_SPEC = importlib.util.spec_from_file_location('completion_repin', ROOT / 'tools/ci/repin.py')
if REPIN_SPEC is None or REPIN_SPEC.loader is None:
    raise RuntimeError('Rust parser is required')
REPIN = importlib.util.module_from_spec(REPIN_SPEC)
REPIN_SPEC.loader.exec_module(REPIN)
MIN_READER_TOKENS = 20
SOCKET_TIMEOUT_SECONDS = 1
SOCKET_POLL_TIMEOUT_MS = 1000
EOF_PROBE_BYTES = 1
RECV_ARGUMENT_COUNT = 4


def native_reader_tokens(source):
    tokens = REPIN.tokens(source)
    prefix = ['impl', 'Read', 'for', 'DeadlineVmReader']
    positions = [index for index in range(len(tokens))
                 if tokens[index:index + len(prefix)] == prefix]
    if len(positions) != 1:
        raise ValueError('Expected one native deadline reader')
    start = tokens.index('{', positions[0])
    body, _ = REPIN.balanced(tokens, start, '{', '}')
    if len(body) < MIN_READER_TOKENS:
        raise ValueError('Empty native deadline reader')
    return body


def receives_without_socket_mutation(body):
    prefix = ['libc', ':', ':', 'recv', '(']
    calls = [index for index in range(len(body))
             if body[index:index + len(prefix)] == prefix]
    if len(calls) != 1:
        return False
    arguments, _ = REPIN.balanced(body, calls[0] + len(prefix) - 1, '(', ')')
    arguments = REPIN.attribute_arguments(arguments)
    return (len(arguments) == RECV_ARGUMENT_COUNT
            and arguments[-1] == ['libc', ':', ':', 'MSG_DONTWAIT']
            and 'setsockopt' not in body and 'SO_RCVTIMEO' not in body)


class NativeTaskCloseTests(unittest.TestCase):
    def test_bounded_reader_does_not_mutate_closing_socket(self):
        body = native_reader_tokens(SESSION.read_text())
        self.assertGreaterEqual(len(body), MIN_READER_TOKENS)
        self.assertTrue(receives_without_socket_mutation(body))

    def test_restored_socket_timeout_mutation_is_rejected(self):
        body = native_reader_tokens(SESSION.read_text())
        self.assertGreaterEqual(len(body), MIN_READER_TOKENS)
        self.assertTrue(receives_without_socket_mutation(body))
        mutated = body + REPIN.tokens('libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVTIMEO);')
        self.assertFalse(receives_without_socket_mutation(mutated))

    def test_blocking_receive_mutation_is_rejected(self):
        body = native_reader_tokens(SESSION.read_text())
        self.assertGreaterEqual(len(body), MIN_READER_TOKENS)
        self.assertTrue(receives_without_socket_mutation(body))
        position = body.index('MSG_DONTWAIT')
        mutated = body[:position - 3] + ['0'] + body[position + 1:]
        self.assertFalse(receives_without_socket_mutation(mutated))

    @unittest.skipUnless(sys.platform == 'darwin', 'Darwin socket shutdown semantics')
    def test_darwin_shutdown_rejects_timeout_change_but_receives_eof(self):
        host, guest = socket.socketpair()
        with host, guest:
            host.shutdown(socket.SHUT_RDWR)
            poller = select.poll()
            poller.register(host, select.POLLIN)
            ready = poller.poll(SOCKET_POLL_TIMEOUT_MS)
            self.assertEqual(len(ready), 1)
            self.assertEqual(ready[0][0], host.fileno())
            self.assertEqual(ready[0][1] & (select.POLLERR | select.POLLNVAL), 0)
            self.assertNotEqual(ready[0][1] & (select.POLLIN | select.POLLHUP), 0)
            with self.assertRaises(OSError) as failed:
                host.setsockopt(socket.SOL_SOCKET, socket.SO_RCVTIMEO,
                                struct.pack('@ll', SOCKET_TIMEOUT_SECONDS, 0))
            self.assertEqual(failed.exception.errno, errno.EINVAL)
            self.assertEqual(host.recv(EOF_PROBE_BYTES, socket.MSG_DONTWAIT), b'')
        body = native_reader_tokens(SESSION.read_text())
        self.assertGreaterEqual(len(body), MIN_READER_TOKENS)
        self.assertTrue(receives_without_socket_mutation(body))


def listener_holds_task_channel_until_reap(source):
    start = source.index('static int serve_listener(int listener, int mcp_listener)\n{')
    end = source.index('\n}\n', start)
    listener = source[start:end]
    reaped = listener.index('if (reaped == active) {')
    launched = listener.index('if (child > 0) {', listener.index('int input_pair[2]'))
    final_close = listener.index('if (channel >= 0) { close(channel); }')
    held = listener.find('active_channel = channel;', launched)
    released = listener.find('channel = -1;', held)
    return (
        'int active_channel = -1;' in listener
        and reaped < listener.index('close(active_channel);', reaped) < launched
        and launched < held < released < final_close
    )


def listener_proves_cleanup_before_close(source):
    start = source.index('static int serve_listener(int listener, int mcp_listener)\n{')
    end = source.index('\n}\n', start)
    listener = source[start:end]
    reaped = listener.index('if (reaped == active) {')
    recovered = listener.index('int recovered = recover_agent_overlays();', reaped)
    verified = listener.index('int completed = WIFEXITED(status)', recovered)
    signaled = listener.index('signal_task_failure(active_channel)', verified)
    closed = listener.index('close(active_channel); active_channel = -1;', signaled)
    return (
        'waitpid(active, &status, WNOHANG)' in listener
        and reaped < recovered < verified < signaled < closed
        and 'close(active_channel)' not in listener[reaped:recovered]
        and 'WEXITSTATUS(status) == 0' in listener[verified:signaled]
        and 'recovered == 0' in listener[verified:signaled]
        and 'if (!completed && signal_task_failure(active_channel) != 0)' in listener
        and 'TASK_CLEANUP_FAILURE_MARKER' in source
        and 'send(channel, &failure, sizeof(failure), MSG_NOSIGNAL)' in source
    )


HARNESS_RESULT_FIELDS = 8
CLEANUP_PHASES = 2
DELAYED_POLLS = 2
DELAYED_REMOVALS = 2
PRODUCTION_DEFINE_COUNT = 9


class Scenario(IntEnum):
    CLEAN = 0
    MISSING = 1
    DELAYED = 2
    BUSY = 3
    DENIED = 4
    EXEC_FAILED = 5
    KILL_FAILED = 6
    POPULATED = 7


def completion_defines(source):
    names = ('TASK_CGROUP_PATH_BYTES', 'TASK_CGROUP_PREFIX', 'TASK_CGROUP_SETTLE_MS',
             'POLL_INTERVAL_MS', 'ACK_TIMEOUT_MS', 'OVERLAY_FAILED_FRAME',
             'OVERLAY_FAILED_FRAME_BYTES', 'UNAVAILABLE_FRAME', 'UNAVAILABLE_FRAME_BYTES')
    found = {}
    for name in names:
        matches = re.findall(r'^#define ' + re.escape(name) + r' (.+)$', source, re.MULTILINE)
        if len(matches) != 1:
            raise ValueError(f'Expected exactly one definition of {name}, got {len(matches)}')
        found[name] = matches[0]
    if len(found) != PRODUCTION_DEFINE_COUNT:
        raise ValueError('Missing production harness definitions')
    return found


def completion_harness_source():
    source = SERVICE.read_text()
    start = source.index('static int stop_task_cgroup(')
    end = source.index('static int merge_agent_overlay(', start)
    cleanup = source[start:end]
    start = source.index('static int cleanup_task_cgroup(')
    end = source.index('static int serve_task(', start)
    cleanup += source[start:end]
    start = end
    end = source.index('static int send_input_packet(', start)
    serve = source[start:end]
    cleanup_call = ('    if (length <= 0 || (size_t)length >= sizeof(cgroup)\n'
                    '        || cleanup_task_cgroup(cgroup) != 0) { result = -1; }\n')
    if serve.count(cleanup_call) != 1:
        raise ValueError('Expected one serve_task cleanup call')
    old_cleanup = r'''    if (length > 0 && (size_t)length < sizeof(cgroup)) {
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
'''
    legacy_serve = serve.replace('static int serve_task(', 'static int legacy_serve_task(', 1)
    legacy_serve = legacy_serve.replace(cleanup_call, old_cleanup, 1)
    defines = completion_defines(source)
    declarations = '\n'.join(f'#define {name} {value}' for name, value in defines.items())
    declarations += f'\n#define DELAYED_POLLS {DELAYED_POLLS}\n'
    declarations += f'#define DELAYED_REMOVALS {DELAYED_REMOVALS}\n'
    declarations += 'enum scenario { ' + ', '.join(
        f'{case.name} = {case.value}' for case in Scenario) + ' };\n'
    return declarations + r'''
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#define KILL_DESCRIPTOR 90
#define FIXTURE_LISTENER 91
#define FIXTURE_CHANNEL 92
#define FIXTURE_INPUT 93
static enum scenario scenario;
static uint64_t now_ms;
static int polls, removals, kills, executions, channel_closes, event_reads;
struct task { const char *program; uint64_t runtime_ms; };
static void report_step(const char *step) { (void)step; }
static int prepare_runtime_mount(void) { return 0; }
static int recover_agent_overlays(void) { return 0; }
static int monotonic_ms(uint64_t *value) { *value = now_ms; return 0; }
static int fixture_access(const char *path, int mode)
{ (void)path; (void)mode; return 0; }
static int execute(int channel, const struct task *task, int input)
{
    (void)channel; (void)task; (void)input;
    executions++;
    return scenario == EXEC_FAILED ? -1 : 0;
}
static int send_frame(int channel, const void *frame, size_t length, uint64_t deadline)
{ (void)channel; (void)frame; (void)length; (void)deadline; return 0; }
static void free_task(struct task *task) { (void)task; }
static int fixture_lstat(const char *path, struct stat *metadata)
{
    (void)path;
    if (scenario == MISSING) { errno = ENOENT; return -1; }
    metadata->st_mode = S_IFDIR;
    return 0;
}
static int fixture_open(const char *path, int flags)
{
    (void)path; (void)flags;
    if (scenario == MISSING) { errno = ENOENT; return -1; }
    return KILL_DESCRIPTOR;
}
static ssize_t fixture_write(int descriptor, const void *bytes, size_t length)
{
    (void)descriptor; (void)bytes;
    kills++;
    if (scenario == KILL_FAILED) { errno = EIO; return -1; }
    return (ssize_t)length;
}
static int fixture_close(int descriptor)
{
    if (descriptor == FIXTURE_CHANNEL) { channel_closes++; }
    return 0;
}
static FILE *fixture_fopen(const char *path, const char *mode)
{
    (void)path; (void)mode;
    event_reads++;
    FILE *stream = tmpfile();
    if (stream == NULL) { return NULL; }
    int populated = scenario == POPULATED || (scenario == DELAYED && polls < DELAYED_POLLS);
    if (fprintf(stream, "populated %d\n", populated) < 0) {
        fclose(stream); return NULL;
    }
    rewind(stream);
    return stream;
}
static int fixture_poll(struct pollfd *descriptors, nfds_t count, int timeout)
{
    (void)descriptors; (void)count;
    polls++;
    now_ms += (uint64_t)timeout;
    return 0;
}
static int fixture_rmdir(const char *path)
{
    (void)path;
    removals++;
    if (scenario == MISSING) { errno = ENOENT; return -1; }
    if (scenario == DENIED) { errno = EACCES; return -1; }
    if (scenario == BUSY || scenario == POPULATED
        || (scenario == DELAYED
            && (polls < DELAYED_POLLS || removals <= DELAYED_REMOVALS))) {
        errno = EBUSY; return -1;
    }
    return 0;
}
#define access fixture_access
#define lstat fixture_lstat
#define open fixture_open
#define write fixture_write
#define close fixture_close
#define fopen fixture_fopen
#define poll fixture_poll
#define rmdir fixture_rmdir
''' + cleanup + serve + legacy_serve + r'''
int main(int argc, char **argv)
{
    enum { ARGUMENT_COUNT = 2, HARNESS_FAILURE = 2, MUTATION_SURVIVED = 3 };
    if (argc != ARGUMENT_COUNT) { return HARNESS_FAILURE; }
    scenario = (enum scenario)atoi(argv[1]);
    struct task task = { .program = "/bin/sh", .runtime_ms = ACK_TIMEOUT_MS };
    uint8_t *bytes = malloc(1);
    if (bytes == NULL) { return HARNESS_FAILURE; }
    int result = serve_task(FIXTURE_LISTENER, FIXTURE_CHANNEL, FIXTURE_INPUT, bytes, &task);
    printf("%d %d %d %d %d %d %d %llu\n", result, executions, channel_closes,
        kills, polls, removals, event_reads, (unsigned long long)now_ms);
    if (scenario == DELAYED) {
        now_ms = 0; polls = 0; removals = 0;
        uint8_t *legacy_bytes = malloc(1);
        if (legacy_bytes == NULL) { return HARNESS_FAILURE; }
        if (legacy_serve_task(FIXTURE_LISTENER, FIXTURE_CHANNEL, FIXTURE_INPUT,
                legacy_bytes, &task) == 0) { return MUTATION_SURVIVED; }
    }
    return 0;
}
'''


class GuestTaskCompletionTests(unittest.TestCase):
    def test_task_stream_closes_only_after_guest_child_is_reaped(self):
        self.assertTrue(listener_holds_task_channel_until_reap(SERVICE.read_text()))

    def test_early_parent_close_is_rejected(self):
        source = SERVICE.read_text()
        early_close = source.replace(
            '                        active_channel = channel;\n'
            '                        channel = -1;\n',
            '',
            1,
        )
        self.assertNotEqual(source, early_close)
        self.assertFalse(listener_holds_task_channel_until_reap(early_close))

    def test_cleanup_failure_is_visible_before_task_channel_close(self):
        self.assertTrue(listener_proves_cleanup_before_close(SERVICE.read_text()))

    def test_discarded_reap_status_is_rejected(self):
        source = SERVICE.read_text()
        discarded = source.replace('waitpid(active, &status, WNOHANG)',
                                   'waitpid(active, NULL, WNOHANG)', 1)
        self.assertNotEqual(source, discarded)
        self.assertFalse(listener_proves_cleanup_before_close(discarded))

    def test_early_channel_close_before_recovery_is_rejected(self):
        source = SERVICE.read_text()
        early_close = source.replace(
            '                int recovered = recover_agent_overlays();',
            '                close(active_channel); active_channel = -1;\n'
            '                int recovered = recover_agent_overlays();', 1)
        self.assertNotEqual(source, early_close)
        self.assertFalse(listener_proves_cleanup_before_close(early_close))


class GuestTaskCleanupRuntimeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        compiler = shutil.which('cc')
        if compiler is None:
            raise RuntimeError('C compiler is required')
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        cls.defines = completion_defines(SERVICE.read_text())
        cls.program = Path(cls.directory.name) / 'completion-harness'
        built = subprocess.run(
            [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror',
             '-x', 'c', '-', '-o', str(cls.program)],
            input=completion_harness_source(), text=True, capture_output=True,
            timeout=PROCESS_START_SECONDS, check=False,
        )
        if built.returncode != 0:
            raise RuntimeError(built.stderr)

    def run_case(self, scenario, expected):
        result = subprocess.run([str(self.program), str(scenario.value)],
                                text=True, capture_output=True, check=False,
                                timeout=PROCESS_START_SECONDS)
        self.assertEqual(result.returncode, 0, result.stderr)
        fields = [int(value) for value in result.stdout.split()]
        self.assertEqual(len(fields), HARNESS_RESULT_FIELDS)
        status, executions, closes, kills, polls, removals, reads, elapsed = fields
        self.assertEqual(status, expected)
        self.assertEqual(executions, 1)
        self.assertEqual(closes, 1)
        self.assertLessEqual(elapsed, CLEANUP_PHASES * int(self.defines['TASK_CGROUP_SETTLE_MS']))
        return kills, polls, removals, reads, elapsed

    def test_clean_cgroup_completes_without_wait(self):
        self.assertEqual(self.run_case(Scenario.CLEAN, 0), (1, 0, 1, 1, 0))

    def test_never_created_cgroup_completes_without_cleanup_calls(self):
        self.assertEqual(self.run_case(Scenario.MISSING, 0), (0, 0, 0, 0, 0))

    def test_delayed_depopulation_and_removal_settle_but_legacy_cleanup_fails(self):
        kills, polls, removals, reads, elapsed = self.run_case(Scenario.DELAYED, 0)
        self.assertEqual(kills, 1)
        self.assertEqual(polls, DELAYED_POLLS + DELAYED_REMOVALS)
        self.assertEqual(removals, DELAYED_REMOVALS + 1)
        self.assertEqual(reads, DELAYED_POLLS + 1)
        self.assertEqual(elapsed, (DELAYED_POLLS + DELAYED_REMOVALS)
                         * int(self.defines['POLL_INTERVAL_MS']))

    def test_permanently_busy_removal_fails_at_deadline(self):
        kills, polls, removals, reads, elapsed = self.run_case(Scenario.BUSY, 1)
        self.assertEqual((kills, reads), (1, 1))
        self.assertGreater(polls, 0)
        self.assertGreater(removals, 1)
        self.assertEqual(elapsed, int(self.defines['TASK_CGROUP_SETTLE_MS']))

    def test_permission_failure_does_not_retry(self):
        self.assertEqual(self.run_case(Scenario.DENIED, 1), (1, 0, 1, 1, 0))

    def test_execution_failure_survives_successful_cleanup(self):
        self.assertEqual(self.run_case(Scenario.EXEC_FAILED, 1), (1, 0, 1, 1, 0))

    def test_kill_failure_prevents_removal(self):
        self.assertEqual(self.run_case(Scenario.KILL_FAILED, 1), (1, 0, 0, 0, 0))

    def test_permanently_populated_cgroup_fails_without_removal(self):
        kills, polls, removals, reads, elapsed = self.run_case(Scenario.POPULATED, 1)
        self.assertEqual((kills, removals), (1, 0))
        self.assertGreater(polls, 0)
        self.assertGreater(reads, 1)
        self.assertEqual(elapsed, int(self.defines['TASK_CGROUP_SETTLE_MS']))


if __name__ == '__main__':
    unittest.main()
