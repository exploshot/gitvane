import json
import hashlib
import os
from contextlib import contextmanager
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import tempfile
import time
import unittest
from process_bounds import PROCESS_START_SECONDS

INPUTS = (
    'crates/agents/src/microvm/session/**',
    'nix/agent-guest-image.nix',
    'nix/guest-mcp-channel.h',
    'nix/guest-profile-control.h',
    'nix/guest-sha256.h',
    'nix/guest-task-service.c',
)


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
HEADER = ROOT / 'nix/guest-profile-control.h'
SHA_HEADER = ROOT / 'nix/guest-sha256.h'
MCP_HEADER = ROOT / 'nix/guest-mcp-channel.h'
SESSION_DIR = ROOT / 'crates/agents/src/microvm/session'
FRAME_METADATA_BYTES = 74
FRAME_MAX_PAYLOAD_BYTES = 65536
PROFILE_FILE_MODE = 0o600
CONTROL_CHANNEL = 4
OUTPUT_CHANNEL = 1
PROTOCOL_VERSION = 1
HELLO_DIGEST = 'a' * 64
HELLO_SEQUENCE = 1
CAPABILITY_SEQUENCE = 2
SESSION = b'0123456789abcdef0123456789abcdef'
NONCE = bytes(range(32))
INSTALL_SEQUENCE = 2
REVOKE_SEQUENCE = 3
CREDENTIAL = b' {"token":"selected"}\n'
GITLINK = b'gitdir: /host/agent-worktree\n'
MOUNT_CHALLENGE = bytes(reversed(range(32)))
MOUNT_HASH = hashlib.sha256(MOUNT_CHALLENGE).hexdigest()
MOUNT_FILE = '.gitvane-mount-nonce'
SHARE_CHALLENGE_FILE = f'.gitvane-share-{NONCE.hex()}'
MOUNTINFO_LINE = '1 0 0:1 / /worktree rw - virtiofs gitvane-worktree rw\n'
SHORT_TASK_RUNTIME_MS = 1
CONCURRENT_TASK_RUNTIME_MS = 2000
DOORBELL_RESPONSE_SECONDS = 0.5


def section(source, start, end):
    return source[source.index(start):source.index(end, source.index(start))]


def frame(payload, sequence=INSTALL_SEQUENCE, channel=CONTROL_CHANNEL):
    return (bytes((PROTOCOL_VERSION, channel)) + SESSION + NONCE
            + struct.pack('>Q', sequence) + payload)


def record(payload):
    return struct.pack('>I', len(payload)) + payload


def harness_source(directory):
    source = SERVICE.read_text()
    header = HEADER.read_text()
    (directory / 'mountinfo').write_text(MOUNTINFO_LINE)
    return '\n'.join([
        '#define _GNU_SOURCE',
        '#include <errno.h>',
        '#include <fcntl.h>',
        '#include <poll.h>',
        '#include <stdint.h>',
        '#include <stddef.h>',
        '#include <stdio.h>',
        '#include <stdlib.h>',
        '#include <string.h>',
        '#include <sys/socket.h>',
        '#include <sys/stat.h>',
        '#include <time.h>',
        '#include <unistd.h>',
        f'#define PROFILE_ROOT {json.dumps(str(directory))}',
        f'#define PROFILE_WORKTREE_ROOT {json.dumps(str(directory))}',
        f'#define SESSION_MOUNTINFO {json.dumps(str(directory / "mountinfo"))}',
        SHA_HEADER.read_text(),
        header,
        section(source, '#define MAX_REQUEST_BYTES', 'struct profile_state {'),
        section(source, 'struct profile_state {', 'struct task {'),
        section(source, 'static uint32_t number32(', 'static uint64_t number64('),
        section(source, 'static uint64_t number64(', 'static int monotonic_ms('),
        section(source, 'static int monotonic_ms(uint64_t *millis)\n{', 'static int send_timeout_frame('),
        section(source, 'static void clear_profile(', 'static int valid_environment('),
        'int main(int argc, char **argv) {',
        '    if (argc != 2 && argc != 3) { return 2; }',
        '    struct profile_state state = { .directory = -1 };',
        '    uint8_t request[PROFILE_FRAME_METADATA_BYTES + PROFILE_FRAME_MAX_PAYLOAD_BYTES];',
        '    for (int index = 0; index < atoi(argv[1]); index++) {',
        '        uint8_t prefix[4];',
        '        if (fread(prefix, 1, sizeof(prefix), stdin) != sizeof(prefix)) { return 2; }',
        '        uint32_t length = number32(prefix);',
        '        if (length != 0 && length <= sizeof(request)',
        '            && fread(request, 1, length, stdin) != length) { return 2; }',
        '        int channels[2];',
        '        if (socketpair(AF_UNIX, SOCK_STREAM, 0, channels) != 0) { return 2; }',
        '        uint64_t now;',
        '        if (monotonic_ms(&now) != 0) { return 2; }',
        '        int result = length == 0 ? (expire_profile(&state), 0)',
        '            : argc == 2 ? profile_control(channels[0], request, length, &state, now + 2000)',
        '            : request[1] == 1 ? output_registration(request, length, &state)',
        '            : session_control(channels[0], request, length, &state, now + 2000);',
        '        struct stat metadata;',
        '        const char *path = state.cli != NULL && strcmp(state.cli, PROFILE_CLAUDE) == 0',
        '            ? PROFILE_ROOT "/claude/.credentials.json"',
        '            : PROFILE_ROOT "/codex/auth.json";',
        '        int found = stat(path, &metadata) == 0;',
        '        printf("%d %o %lld ", result, found ? metadata.st_mode & 0777 : 0,',
        '            found ? (long long)metadata.st_size : -1LL);',
        '        if (result == 0 && length != 0 && request[1] == PROFILE_FRAME_CHANNEL',
        '            && (argc == 2 || request[PROFILE_PAYLOAD_OFFSET] == \'h\'',
        '                || request[PROFILE_PAYLOAD_OFFSET] == \'o\')) {',
        '            uint8_t reply[PROFILE_HANDSHAKE_REPLY_BYTES + PROFILE_FRAME_METADATA_BYTES',
        '                + FRAME_PREFIX_BYTES];',
        '            ssize_t size = read(channels[1], reply, sizeof(reply));',
        '            if (size <= 0) { return 2; }',
        '            for (ssize_t byte = 0; byte < size; byte++) { printf("%02x", reply[byte]); }',
        '        }',
        '        putchar(10);',
        '        close(channels[0]); close(channels[1]);',
        '    }',
        '    clear_profile(&state);',
        '    return 0;',
        '}',
    ])


def listener_harness_source(directory, guest_worktree, launch_failure=None, concurrent=False,
                            relay_program=None, host_peer=True):
    source = SERVICE.read_text()
    header = HEADER.read_text()
    mcp_header = MCP_HEADER.read_text()
    mcp_header = mcp_header.replace('gitvane-mcp-channel',
                                    f'gitvane-mcp-{directory.name}')
    if relay_program is not None:
        expected_program = '"/bin/gitvane-mcp-relay"'
        if mcp_header.count(expected_program) != 1:
            raise AssertionError('guest relay program must occur exactly once')
        mcp_header = mcp_header.replace(expected_program, json.dumps(str(relay_program)))
    (directory / 'mountinfo').write_text(MOUNTINFO_LINE)
    parser = [
        'static int parse_task(uint8_t *bytes, uint32_t length, struct task *task) {',
        '    if (length != HEADER_BYTES || bytes[0] != \'T\') { return -1; }',
        '    task->program = CLI_CODEX_PROGRAM;' if relay_program is not None
        else '    task->program = "/bin/fake";',
        f'    task->runtime_ms = {SHORT_TASK_RUNTIME_MS}; return 0;',
        '}',
    ]
    doorbell = [
        'static int serve_inbox_doorbell(int channel, const struct task *task) {',
        '    (void)channel; (void)task; return -1;',
        '}',
    ]
    task_service = [
        'static int serve_task(int listener, int channel, int input_channel,',
        '    uint8_t *bytes, struct task *task) {',
        '    (void)listener; (void)bytes; (void)task;',
        '    if (write(channel, "R", 1) != 1) { return 1; }',
        '    int output = open(PROFILE_ROOT "/received-input",',
        '        O_WRONLY | O_CREAT | O_TRUNC, 0600);',
        '    if (output < 0) { return 1; }',
        '    for (int index = 0; index < 2; index++) {',
        '        uint8_t packet[PROFILE_FRAME_MAX_PAYLOAD_BYTES + 1];',
        '        ssize_t received = recv(input_channel, packet, sizeof(packet), 0);',
        '        if (received < 1 || packet[0] != INPUT_PACKET_DATA',
        '            || write(output, packet + 1, (size_t)received - 1)',
        '                != received - 1) { close(output); return 1; }',
        '    }',
        '    close(output); return 0;',
        '}',
    ]
    if relay_program is not None:
        task_service = [
            'static int mcp_listener_descriptor = -1;',
            'static int serve_task(int listener, int channel, int input_channel,',
            '    uint8_t *bytes, struct task *task) {',
            '    (void)bytes; (void)task;',
            '    if (fcntl(mcp_listener_descriptor, F_GETFD) >= 0',
            '        || errno != EBADF) { return 1; }',
            '    close(listener);',
            '    if (write(channel, "R", 1) != 1) { return 1; }',
            '    close(channel);',
            '    uint8_t packet[2];',
            '    if (recv(input_channel, packet, sizeof(packet), 0) != 2',
            '        || packet[0] != INPUT_PACKET_DATA || packet[1] != 1) { return 1; }',
            '    close(input_channel);',
            '    int rogue = socket(AF_UNIX, SOCK_STREAM, 0);',
            '    struct sockaddr_un address = { .sun_family = AF_UNIX };',
            '    address.sun_path[0] = 0;',
            '    memcpy(address.sun_path + 1, MCP_SOCKET_NAME,',
            '        sizeof(MCP_SOCKET_NAME) - 1);',
            '    socklen_t address_length = (socklen_t)(offsetof(',
            '        struct sockaddr_un, sun_path) + sizeof(MCP_SOCKET_NAME));',
            '    if (rogue < 0 || connect(rogue, (struct sockaddr *)&address,',
            '            address_length) != 0) { return 1; }',
            '    struct pollfd rogue_stream = { .fd = rogue, .events = POLLIN };',
            '    if (poll(&rogue_stream, 1, REQUEST_READ_DEADLINE_MS) <= 0',
            '        || recv(rogue, packet, 1, 0) != 0) { return 1; }',
            '    close(rogue);',
            '    pid_t relay = fork();',
            '    if (relay < 0) { return 1; }',
            '    if (relay > 0) {',
            '        int status;',
            '        return waitpid(relay, &status, 0) == relay',
            '            && WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 0 : 1;',
            '    }',
            '    char *const arguments[] = { MCP_RELAY_PROGRAM, NULL };',
            '    execv(MCP_RELAY_PROGRAM, arguments);',
            '    return 1;',
            '}',
        ]
    if concurrent:
        parser = [
            'static int parse_task(uint8_t *bytes, uint32_t length, struct task *task) {',
            '    if (length != HEADER_BYTES || (bytes[0] != \'T\' && bytes[0] != \'D\')) {',
            '        return -1;',
            '    }',
            '    task->program = bytes[0] == \'D\' ? INBOX_DOORBELL_PROGRAM : "/bin/fake";',
            '    task->arguments[1] = bytes[0] == \'D\' ? INBOX_DOORBELL_COMMAND "7" : NULL;',
            f'    task->runtime_ms = {CONCURRENT_TASK_RUNTIME_MS}; return 0;',
            '}',
        ]
        doorbell = [
            'static int send_inbox_doorbell(const char *value) {',
            '    int output = open(PROFILE_ROOT "/doorbell-revision",',
            '        O_WRONLY | O_CREAT | O_TRUNC, 0600);',
            '    if (output < 0) { return 1; }',
            '    size_t length = strlen(value);',
            '    int result = write(output, value, length) == (ssize_t)length ? 0 : 1;',
            '    close(output); return result;',
            '}',
            section(source, 'static int serve_inbox_doorbell(', 'static int send_dispatch_failure('),
        ]
        task_service = [
            'static int serve_task(int listener, int channel, int input_channel,',
            '    uint8_t *bytes, struct task *task) {',
            '    close(listener); close(input_channel);',
            '    free_task(task); free(bytes);',
            '    uint64_t now_ms;',
            '    if (monotonic_ms(&now_ms) != 0) { close(channel); return 1; }',
            '    uint64_t deadline_ms = now_ms + CONCURRENT_TASK_RUNTIME_MS;',
            '    if (send_frame(channel, ACK_FRAME, ACK_FRAME_BYTES, deadline_ms) != 0',
            '        || send_frame(channel, "\\001task output", 12, deadline_ms) != 0) {',
            '        close(channel); return 1;',
            '    }',
            '    while (access(PROFILE_ROOT "/release-task", F_OK) != 0) {',
            '        if (monotonic_ms(&now_ms) != 0 || now_ms >= deadline_ms) {',
            '            close(channel); return 1;',
            '        }',
            '        poll(NULL, 0, POLL_INTERVAL_MS);',
            '    }',
            '    uint8_t terminal[EXIT_FRAME_BYTES] = { EXIT_FRAME_KIND };',
            '    int result = send_frame(channel, terminal, sizeof(terminal), deadline_ms);',
            '    close(channel); return result == 0 ? 0 : 1;',
            '}',
        ]
    return '\n'.join([
        '#define _GNU_SOURCE',
        '#include <errno.h>',
        '#include <fcntl.h>',
        '#include <poll.h>',
        '#include <stdint.h>',
        '#include <stddef.h>',
        '#include <stdio.h>',
        '#include <stdlib.h>',
        '#include <string.h>',
        '#include <sys/socket.h>',
        '#include <sys/stat.h>',
        '#include <sys/types.h>',
        '#include <sys/un.h>',
        '#include <sys/wait.h>',
        '#include <time.h>',
        '#include <unistd.h>',
        '#ifdef __linux__',
        '#include <linux/vm_sockets.h>',
        '#else',
        '#define AF_VSOCK 40',
        '#define VMADDR_CID_HOST 2',
        'struct sockaddr_vm {',
        '    sa_family_t svm_family; unsigned short svm_reserved1;',
        '    unsigned int svm_port; unsigned int svm_cid;',
        '    unsigned char svm_zero[4];',
        '};',
        '#endif',
        '#ifndef __linux__',
        'struct ucred { pid_t pid; uid_t uid; gid_t gid; };',
        '#define SO_PEERCRED SO_TYPE',
        '#endif',
        '#define GUEST_DEVICE_DELTA 1',
        'static int guest_fstat(int fd, struct stat *metadata) {',
        '    int result = fstat(fd, metadata);',
        '    if (result == 0) { metadata->st_dev += GUEST_DEVICE_DELTA; }',
        '    return result;',
        '}',
        '#define fstat guest_fstat',
        f'#define PROFILE_ROOT {json.dumps(str(directory))}',
        f'#define PROFILE_WORKTREE_ROOT {json.dumps(str(guest_worktree))}',
        f'#define SESSION_MOUNTINFO {json.dumps(str(directory / "mountinfo"))}',
        '#define INBOX_DOORBELL_PROGRAM "/bin/doorbell"',
        '#define INBOX_DOORBELL_COMMAND "notify:"',
        f'#define CONCURRENT_TASK_RUNTIME_MS {CONCURRENT_TASK_RUNTIME_MS}' if concurrent else '',
        SHA_HEADER.read_text(),
        mcp_header,
        header,
        section(source, '#define MAX_REQUEST_BYTES', 'struct profile_state {'),
        section(source, 'struct profile_state {', 'static uint16_t number16('),
        section(source, 'static uint32_t number32(', 'static uint64_t number64('),
        section(source, 'static uint64_t number64(', 'static int monotonic_ms('),
        section(source, 'static int monotonic_ms(uint64_t *millis);',
                'static int monotonic_ms(uint64_t *millis)\n{'),
        section(source, 'static int monotonic_ms(uint64_t *millis)\n{', 'static int send_timeout_frame('),
        section(source, 'static void clear_profile(', 'static int valid_environment('),
        *parser,
        'static void free_task(struct task *task) { (void)task; }',
        *doorbell,
        *task_service,
        section(source, 'static int send_dispatch_failure(', 'static int cleanup_task_cgroup('),
        section(source, 'static int send_input_packet(',
                'static int create_mcp_listener('),
        section(source, 'static int create_mcp_listener(',
                'static int serve_listener(int listener, int mcp_listener)')
        if relay_program is not None else
        'static int create_mcp_listener(void) { '
        'return socket(AF_UNIX, SOCK_STREAM, 0); }',
        'static int recover_agent_overlays(void) { return 0; }',
        'static int guest_accept(int listener, struct sockaddr *address, socklen_t *length) {',
        '    int channel = accept(listener, NULL, NULL);',
        '    if (channel >= 0 && address != NULL && length != NULL',
        '        && *length >= sizeof(struct sockaddr_vm)) {',
        '        struct sockaddr_vm peer = { .svm_family = AF_VSOCK,',
        f'            .svm_cid = {"VMADDR_CID_HOST" if host_peer else "VMADDR_CID_HOST + 1"} }};',
        '        memcpy(address, &peer, sizeof(peer));',
        '        *length = sizeof(peer);',
        '    }',
        '    return channel;',
        '}',
        '#define accept guest_accept',
        'static pid_t failed_task_fork(void) { errno = EAGAIN; return -1; }'
        if launch_failure == 'fork' else '',
        '#define fork() failed_task_fork()' if launch_failure == 'fork' else '',
        'static int failed_task_socketpair(void) { errno = EAGAIN; return -1; }'
        if launch_failure == 'socketpair' else '',
        '#define socketpair(domain, type, protocol, pair) failed_task_socketpair()'
        if launch_failure == 'socketpair' else '',
        section(source, 'static int serve_listener(int listener, int mcp_listener)',
                '\n}\n\nint main(') + '\n}',
        '#undef accept',
        'int main(int argc, char **argv) {',
        '    if (argc != 2) { return 2; }',
        '    int mcp_listener = create_mcp_listener();',
        '    if (mcp_listener < 0) { return 2; }',
        '    mcp_listener_descriptor = mcp_listener;' if relay_program is not None else '',
        '    return serve_listener(atoi(argv[1]), mcp_listener);',
        '}',
    ])


class GuestProfileControlTests(unittest.TestCase):
    @contextmanager
    def running_listener(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            program = root / 'listener'
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=listener_harness_source(root, root, concurrent=True), text=True,
                capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(str(root / 'listener.sock'))
                listener.listen(4)
                with subprocess.Popen([str(program), str(listener.fileno())],
                                      pass_fds=(listener.fileno(),),
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as guest:
                    try:
                        yield root
                    finally:
                        (root / 'release-task').touch()
                        guest.terminate()
                        guest.communicate(timeout=PROCESS_START_SECONDS)

    def build_parser(self, compiler, root):
        program = root / 'profile-parser'
        built = subprocess.run(
            [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c', '-', '-o', str(program)],
            input=harness_source(root), text=True, capture_output=True, check=False,
        )
        self.assertEqual(built.returncode, 0, built.stderr)
        return program

    def test_host_and_guest_share_the_profile_frame_contract(self):
        header = HEADER.read_text()
        host = ''.join(path.read_text() for path in sorted(SESSION_DIR.glob('*.rs')))
        names = {
            'PROFILE_INSTALL': 'CONTROL_PROFILE_INSTALL',
            'PROFILE_INSTALLED': 'CONTROL_PROFILE_INSTALLED',
            'PROFILE_REVOKE': 'CONTROL_PROFILE_REVOKE',
            'PROFILE_REVOKED': 'CONTROL_PROFILE_REVOKED',
        }
        guest_definitions = re.findall(
            r'^#define PROFILE_(?:INSTALL|INSTALLED|REVOKE|REVOKED) ', header, re.M)
        self.assertEqual(len(guest_definitions), len(names))
        for guest_name, host_name in names.items():
            guest = re.search(rf'#define {guest_name} "([^"]+)"', header)
            host_value = re.search(rf'const {host_name}: &\[u8\] = b"([^"]+)";', host)
            self.assertIsNotNone(guest)
            self.assertIsNotNone(host_value)
            self.assertEqual(guest.group(1), host_value.group(1))
        for guest_name, host_name in (('PROFILE_STDIN_CLOSED', 'CONTROL_STDIN_CLOSED'),
                                      ('PROFILE_EXIT', 'CONTROL_EXIT')):
            guest = re.search(rf'#define {guest_name} "([^"]+)"', header)
            host_value = re.search(rf'const {host_name}: &\[u8\] = b"([^"]+)";', host)
            self.assertIsNotNone(guest)
            self.assertIsNotNone(host_value)
            self.assertEqual(guest.group(1), host_value.group(1))
        self.assertIn('PROFILE_FRAME_METADATA_BYTES 74', header)
        self.assertIn('PROFILE_FRAME_MAX_PAYLOAD_BYTES 65536', header)
        self.assertIn('PROFILE_ROOT "/run/gitvane"', header)
        image = (ROOT / 'nix/agent-guest-image.nix').read_text()
        self.assertIn('mount -t tmpfs tmpfs /run', image)
        self.assertIn('-include ${./guest-profile-control.h}', image)
        self.assertIn('-include ${./guest-sha256.h}', image)

    def test_listener_keeps_the_control_channel_for_revoke(self):
        service = SERVICE.read_text()
        listener = section(service, 'static int serve_listener(int listener, int mcp_listener)',
                           '\n}\n\nint main(')
        self.assertIn('int control_channel = -1;', listener)
        self.assertIn('{ .fd = control_channel, .events = POLLIN }', listener)
        self.assertIn('session_control(channel, bytes, length, &profile, read_deadline_ms)', listener)
        self.assertIn('session_control(control_channel, bytes, length, &profile,', listener)
        self.assertIn('output_registration(bytes, length, &profile)', listener)
        self.assertIn('else if (control_channel < 0) { clear_profile(&profile); }', listener)
        self.assertIn('if (reaped == active) {', listener)

    def test_native_session_hello_output_capability_and_profile_install(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        host = ''.join(path.read_text() for path in sorted(SESSION_DIR.glob('*.rs')))
        handshake = section(host, 'impl GuestTransport for NativeGuestTransport', '    fn send(&self, frame: GuestFrame)')
        self.assertIn('greeting.extend_from_slice(CONTROL_HELLO)', handshake)
        self.assertIn('greeting.extend_from_slice(description.guest_manifest_sha256().as_bytes())', handshake)
        self.assertIn('greeting.extend_from_slice(mount_identity.sha256.as_bytes())', handshake)
        self.assertIn('CONTROL_OUTPUT_REGISTRATION.to_vec()', handshake)
        self.assertIn('write_all(&output_registration.encode(FrameLimits::default())?)', handshake)
        self.assertIn('read_output_ready_bounded(output.as_mut(), &description.session_id, nonce)?;', handshake)
        self.assertIn('const CONTROL_HELLO: &[u8] = b"hello:";', host)
        self.assertIn('#define PROFILE_HELLO "hello:"', HEADER.read_text())
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / '.git').write_bytes(GITLINK)
            (root / MOUNT_FILE).write_bytes(MOUNT_CHALLENGE)
            (root / MOUNT_FILE).chmod(PROFILE_FILE_MODE)
            (root / SHARE_CHALLENGE_FILE).write_bytes(MOUNT_CHALLENGE)
            program = self.build_parser(compiler, root)
            install = frame(b'oauth-install:' + bytes((len(b'codex'),)) + b'codex' + CREDENTIAL)
            cases = [
                frame(b'hello:' + HELLO_DIGEST.encode() + MOUNT_HASH.encode(), HELLO_SEQUENCE),
                frame(b'', HELLO_SEQUENCE, OUTPUT_CHANNEL),
                frame(b'capability:issued', CAPABILITY_SEQUENCE),
                install,
                frame(b'oauth-revoke:codex', REVOKE_SEQUENCE),
                frame(b'stdin-closed', REVOKE_SEQUENCE + 1),
                frame(b'exit', REVOKE_SEQUENCE + 2),
                frame(b'hello:bad', HELLO_SEQUENCE),
            ]
            result = subprocess.run(
                [str(program), str(len(cases)), 'session'],
                input=b''.join(record(request) for request in cases),
                capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            lines = result.stdout.decode().splitlines()
            self.assertGreater(len(lines), 0)
            self.assertEqual(len(lines), len(cases))
            fields = [line.split(' ') for line in lines]
            self.assertGreater(len(fields), 0)
            self.assertEqual([int(row[0]) for row in fields], [0] * (len(cases) - 1) + [-1])
            self.assertEqual([row[3] for row in fields[1:3]], ['', ''])
            self.assertEqual(fields[-1][3], '')
            reply = bytes.fromhex(fields[0][3])
            self.assertEqual(struct.unpack('>I', reply[:4])[0], len(reply) - 4)
            self.assertEqual(reply[4:70], bytes((PROTOCOL_VERSION, CONTROL_CHANNEL)) + SESSION + NONCE)
            self.assertEqual(struct.unpack('>Q', reply[70:78])[0], 2)
            handshake_payload = json.loads(reply[78:])
            self.assertEqual(handshake_payload['version'], PROTOCOL_VERSION)
            self.assertEqual(handshake_payload['session_id'], SESSION.decode())
            self.assertGreater(len(handshake_payload['nonce']), 0)
            self.assertEqual(handshake_payload['nonce'], list(NONCE))
            self.assertEqual(handshake_payload['manifest_digest'], HELLO_DIGEST)
            self.assertEqual(handshake_payload['mount_root']['sha256'], MOUNT_HASH)
            self.assertEqual(handshake_payload['mount_root']['challenge'], MOUNT_CHALLENGE.hex())
            self.assertEqual(int(fields[3][1], 8), PROFILE_FILE_MODE)
            self.assertEqual(int(fields[3][2]), len(CREDENTIAL))
            self.assertEqual(bytes.fromhex(fields[3][3])[78:], b'oauth-installed:codex')
            self.assertEqual(bytes.fromhex(fields[4][3])[78:], b'oauth-revoked:codex')
            self.assertEqual([row[3] for row in fields[5:7]], ['', ''])
            self.assertFalse((root / 'codex/auth.json').exists())

    def test_listener_socket_accepts_same_user_host_substitution_with_copied_nonce(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            host_worktree = root / 'host-worktree'
            guest_worktree = root / 'guest-worktree'
            host_worktree.mkdir()
            guest_worktree.mkdir()
            (host_worktree / '.git').write_bytes(GITLINK)
            (guest_worktree / '.git').write_bytes(GITLINK)
            (host_worktree / MOUNT_FILE).write_bytes(MOUNT_CHALLENGE)
            (guest_worktree / MOUNT_FILE).write_bytes(bytes([7] * len(MOUNT_CHALLENGE)))
            (guest_worktree / MOUNT_FILE).chmod(PROFILE_FILE_MODE)
            self.assertNotEqual(host_worktree.stat().st_ino, guest_worktree.stat().st_ino)
            self.assertNotEqual(host_worktree.stat().st_dev,
                                guest_worktree.stat().st_dev + 1)
            program = root / 'listener'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c', '-', '-o', str(program)],
                input=listener_harness_source(root, guest_worktree), text=True,
                capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(str(root / 'listener.sock'))
                listener.listen(4)
                with subprocess.Popen([str(program), str(listener.fileno())],
                                      pass_fds=(listener.fileno(),),
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as guest:
                    try:
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as substituted:
                            substituted.settimeout(2)
                            substituted.connect(str(root / 'listener.sock'))
                            substituted.sendall(record(frame(b'hello:' + HELLO_DIGEST.encode()
                                                             + MOUNT_HASH.encode(), HELLO_SEQUENCE)))
                            self.assertEqual(substituted.recv(1), b'')
                        self.assertEqual((host_worktree / '.git').read_bytes(),
                                         (guest_worktree / '.git').read_bytes())
                        (guest_worktree / MOUNT_FILE).write_bytes(MOUNT_CHALLENGE)
                        (guest_worktree / MOUNT_FILE).chmod(PROFILE_FILE_MODE)
                        (guest_worktree / SHARE_CHALLENGE_FILE).write_bytes(MOUNT_CHALLENGE)
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as control:
                            control.settimeout(2)
                            control.connect(str(root / 'listener.sock'))
                            control.sendall(record(frame(b'hello:' + HELLO_DIGEST.encode()
                                                         + MOUNT_HASH.encode(), HELLO_SEQUENCE)))
                            reply = self.read_socket_frame(control)
                            handshake = json.loads(reply[74:])
                            self.assertEqual(handshake['manifest_digest'], HELLO_DIGEST)
                            self.assertEqual(handshake['mount_root']['sha256'], MOUNT_HASH)
                            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as output:
                                output.settimeout(1)
                                output.connect(str(root / 'listener.sock'))
                                output.sendall(record(frame(b'', HELLO_SEQUENCE, OUTPUT_CHANNEL)))
                                control.sendall(record(frame(b'capability:issued', CAPABILITY_SEQUENCE)))
                                install = frame(b'oauth-install:' + bytes((len(b'codex'),))
                                                + b'codex' + CREDENTIAL)
                                control.sendall(record(install))
                                reply = self.read_socket_frame(control)
                                self.assertEqual(reply[74:], b'oauth-installed:codex')
                                self.assertEqual((root / 'codex/auth.json').read_bytes(), CREDENTIAL)
                                ready = self.read_socket_frame(output)
                                self.assertEqual(ready[:2], bytes((PROTOCOL_VERSION, OUTPUT_CHANNEL)))
                                self.assertEqual(ready[2:66], SESSION + NONCE)
                                self.assertEqual(struct.unpack('>Q', ready[66:74])[0], HELLO_SEQUENCE)
                                self.assertEqual(ready[74:], b'gitvane-service: session ready\n')
                                self.assertGreater(len(ready[74:]), 1)
                                control.sendall(record(frame(b'oauth-revoke:codex', REVOKE_SEQUENCE)))
                                reply = self.read_socket_frame(control)
                                self.assertEqual(reply[74:], b'oauth-revoked:codex')
                                self.assertFalse((root / 'codex/auth.json').exists())
                                control.sendall(record(frame(b'stdin-closed', REVOKE_SEQUENCE + 1)))
                                control.sendall(record(frame(b'exit', REVOKE_SEQUENCE + 2)))
                                with self.assertRaises(socket.timeout):
                                    control.recv(1)
                                control.sendall(record(frame(b'stdin-closed-extra',
                                                             REVOKE_SEQUENCE + 3)))
                                self.assertEqual(control.recv(1), b'')
                    finally:
                        guest.terminate()
                        guest.communicate(timeout=PROCESS_START_SECONDS)

    def test_short_runtime_task_reports_launch_failure_after_retries(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        for failure in ('fork', 'socketpair'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                program = root / 'listener'
                built = subprocess.run(
                    [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-x', 'c', '-', '-o', str(program)],
                    input=listener_harness_source(root, root, launch_failure=failure), text=True,
                    capture_output=True, check=False,
                )
                self.assertEqual(built.returncode, 0, built.stderr)
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                    listener.bind(str(root / 'listener.sock'))
                    listener.listen(4)
                    with subprocess.Popen([str(program), str(listener.fileno())],
                                          pass_fds=(listener.fileno(),),
                                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as guest:
                        try:
                            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as task:
                                task.settimeout(5)
                                task.connect(str(root / 'listener.sock'))
                                task.sendall(record(b'T' + bytes(19)))
                                self.assertEqual(self.read_socket_frame(task), b'LCH1')
                        finally:
                            guest.terminate()
                            guest.communicate(timeout=PROCESS_START_SECONDS)

    def test_listener_rejects_non_host_vsock_peer(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            program = root / 'listener'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=listener_harness_source(root, root, host_peer=False),
                text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(str(root / 'listener.sock'))
                listener.listen(4)
                with subprocess.Popen([str(program), str(listener.fileno())],
                                      pass_fds=(listener.fileno(),),
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as guest:
                    try:
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                            client.settimeout(2)
                            client.connect(str(root / 'listener.sock'))
                            self.assertEqual(client.recv(1), b'')
                            self.assertIsNone(guest.poll())
                    finally:
                        guest.terminate()
                        guest.communicate(timeout=PROCESS_START_SECONDS)

    def test_doorbell_is_served_while_task_runs_without_changing_its_result(self):
        with self.running_listener() as root:
            endpoint = str(root / 'listener.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as task:
                task.settimeout(2)
                task.connect(endpoint)
                task.sendall(record(b'T' + bytes(19)))
                self.assertEqual(self.read_socket_frame(task), b'ACK1')
                self.assertEqual(self.read_socket_frame(task), b'\x01task output')
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as doorbell:
                    doorbell.settimeout(DOORBELL_RESPONSE_SECONDS)
                    started = time.monotonic()
                    doorbell.connect(endpoint)
                    doorbell.sendall(record(b'D' + bytes(19)))
                    self.assertEqual(self.read_socket_frame(doorbell), b'ACK1')
                    self.assertEqual(self.read_socket_frame(doorbell), b'\x03' + bytes(5))
                    self.assertLess(time.monotonic() - started, DOORBELL_RESPONSE_SECONDS)
                self.assertEqual((root / 'doorbell-revision').read_text(), 'notify:7')
                task.settimeout(0.1)
                with self.assertRaises(socket.timeout):
                    self.read_socket_frame(task)
                (root / 'release-task').touch()
                task.settimeout(2)
                self.assertEqual(self.read_socket_frame(task), b'\x03' + bytes(5))
                self.assertEqual(task.recv(1), b'')

    def test_second_launch_gets_busy_refusal_while_task_runs(self):
        with self.running_listener() as root:
            endpoint = str(root / 'listener.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as task:
                task.settimeout(2)
                task.connect(endpoint)
                task.sendall(record(b'T' + bytes(19)))
                self.assertEqual(self.read_socket_frame(task), b'ACK1')
                self.assertEqual(self.read_socket_frame(task), b'\x01task output')
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as second:
                    second.settimeout(DOORBELL_RESPONSE_SECONDS)
                    started = time.monotonic()
                    second.connect(endpoint)
                    second.sendall(record(b'T' + bytes(19)))
                    self.assertEqual(self.read_socket_frame(second), b'BUS1')
                    self.assertLess(time.monotonic() - started, DOORBELL_RESPONSE_SECONDS)
                (root / 'release-task').touch()
                self.assertEqual(self.read_socket_frame(task), b'\x03' + bytes(5))
                self.assertEqual(task.recv(1), b'')
                deadline = time.monotonic() + 1
                while True:
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as next_task:
                        next_task.settimeout(1)
                        next_task.connect(endpoint)
                        next_task.sendall(record(b'T' + bytes(19)))
                        reply = self.read_socket_frame(next_task)
                        if reply == b'BUS1':
                            self.assertLess(time.monotonic(), deadline)
                            time.sleep(0.02)
                            continue
                        self.assertEqual(reply, b'ACK1')
                        self.assertEqual(self.read_socket_frame(next_task), b'\x01task output')
                        self.assertEqual(self.read_socket_frame(next_task), b'\x03' + bytes(5))
                        self.assertEqual(next_task.recv(1), b'')
                    break

    def test_handshake_rejects_missing_symlinked_and_fifo_mount_nonce(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            program = self.build_parser(compiler, root)
            hello = record(frame(b'hello:' + HELLO_DIGEST.encode()
                                 + MOUNT_HASH.encode(), HELLO_SEQUENCE))
            missing = subprocess.run([str(program), '1', 'session'], input=hello,
                                     capture_output=True, check=False)
            self.assertEqual(missing.returncode, 0, missing.stderr)
            self.assertEqual(missing.stdout.decode().split(), ['-1', '0', '-1'])
            outside = root / 'outside'
            outside.write_bytes(MOUNT_CHALLENGE)
            (root / MOUNT_FILE).symlink_to(outside)
            symlink = subprocess.run([str(program), '1', 'session'], input=hello,
                                     capture_output=True, check=False)
            self.assertEqual(symlink.returncode, 0, symlink.stderr)
            self.assertEqual(symlink.stdout.decode().split(), ['-1', '0', '-1'])
            (root / MOUNT_FILE).unlink()
            os.mkfifo(root / MOUNT_FILE)
            fifo = subprocess.run([str(program), '1', 'session'], input=hello,
                                  capture_output=True, check=False, timeout=PROCESS_START_SECONDS)
            self.assertEqual(fifo.returncode, 0, fifo.stderr)
            self.assertEqual(fifo.stdout.decode().split(), ['-1', '0', '-1'])

    def test_stale_mount_nonce_is_refused_with_matching_gitlink(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            program = self.build_parser(compiler, root)
            (root / '.git').write_bytes(GITLINK)
            (root / MOUNT_FILE).write_bytes(MOUNT_CHALLENGE)
            (root / MOUNT_FILE).chmod(PROFILE_FILE_MODE)
            fresh = hashlib.sha256(bytes([9] * len(MOUNT_CHALLENGE))).hexdigest()
            hello = record(frame(b'hello:' + HELLO_DIGEST.encode()
                                 + fresh.encode(), HELLO_SEQUENCE))
            result = subprocess.run([str(program), '1', 'session'], input=hello,
                                    capture_output=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.decode().split(), ['-1', '0', '-1'])

    def test_listener_forwards_stdin_before_and_after_control_frame(self):
        service = SERVICE.read_text()
        self.assertIn('write_input_chunk(input[1], live_input + 1,', service)
        self.assertIn('recv(input_channel, live_input, sizeof(live_input), 0)', service)
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            worktree = root / 'worktree'
            worktree.mkdir()
            (worktree / MOUNT_FILE).write_bytes(MOUNT_CHALLENGE)
            (worktree / MOUNT_FILE).chmod(PROFILE_FILE_MODE)
            (worktree / SHARE_CHALLENGE_FILE).write_bytes(MOUNT_CHALLENGE)
            program = root / 'listener'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c', '-', '-o', str(program)],
                input=listener_harness_source(root, worktree), text=True,
                capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(str(root / 'listener.sock'))
                listener.listen(4)
                with subprocess.Popen([str(program), str(listener.fileno())],
                                      pass_fds=(listener.fileno(),),
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as guest:
                    try:
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as control:
                            control.settimeout(2)
                            control.connect(str(root / 'listener.sock'))
                            control.sendall(record(frame(b'hello:' + HELLO_DIGEST.encode()
                                                         + MOUNT_HASH.encode(), HELLO_SEQUENCE)))
                            self.assertEqual(json.loads(self.read_socket_frame(control)[74:])
                                             ['mount_root']['sha256'], MOUNT_HASH)
                            control.sendall(record(frame(b'first', 2, 3)))
                            control.sendall(record(frame(b'capability:issued', CAPABILITY_SEQUENCE)))
                            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as task:
                                task.settimeout(2)
                                task.connect(str(root / 'listener.sock'))
                                task.sendall(record(b'T' + bytes(19)))
                                self.assertEqual(task.recv(1), b'R')
                                control.sendall(record(frame(b'second', 3, 3)))
                                received = root / 'received-input'
                                deadline = time.monotonic() + 2
                                while not received.exists() and time.monotonic() < deadline:
                                    time.sleep(0.01)
                                self.assertTrue(received.exists())
                                while received.read_bytes() != b'firstsecond' and time.monotonic() < deadline:
                                    time.sleep(0.01)
                                self.assertEqual(received.read_bytes(), b'firstsecond')
                    finally:
                        guest.terminate()
                        guest.communicate(timeout=PROCESS_START_SECONDS)

    def read_socket_frame(self, stream):
        prefix = self.read_socket_exact(stream, 4)
        return self.read_socket_exact(stream, struct.unpack('>I', prefix)[0])

    def read_socket_exact(self, stream, length):
        chunks = bytearray()
        while len(chunks) < length:
            chunk = stream.recv(length - len(chunks))
            self.assertTrue(chunk)
            chunks.extend(chunk)
        return bytes(chunks)

    def test_real_guest_parser_installs_acknowledges_expires_and_revokes(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            program = self.build_parser(compiler, root)
            install = frame(b'oauth-install:' + bytes((len(b'codex'),)) + b'codex' + CREDENTIAL)
            revoke = frame(b'oauth-revoke:codex', REVOKE_SEQUENCE)
            claude = frame(b'oauth-install:' + bytes((len(b'claude'),))
                           + b'claude' + CREDENTIAL)
            claude_revoke = frame(b'oauth-revoke:claude', REVOKE_SEQUENCE)
            cases = [
                (install, 0, PROFILE_FILE_MODE, len(CREDENTIAL), b'oauth-installed:codex'),
                (b'', 0, 0, -1, None),
                (revoke, 0, 0, -1, b'oauth-revoked:codex'),
                (claude, 0, PROFILE_FILE_MODE, len(CREDENTIAL), b'oauth-installed:claude'),
                (claude_revoke, 0, 0, -1, b'oauth-revoked:claude'),
                (frame(b'oauth-install:' + bytes((6,)) + b'codex'), -1, 0, -1, None),
                (frame(b'oauth-revoke:claude', REVOKE_SEQUENCE), -1, 0, -1, None),
                (b'x' * (FRAME_METADATA_BYTES + FRAME_MAX_PAYLOAD_BYTES + 1), -1, 0, -1, None),
            ]
            result = subprocess.run(
                [str(program), str(len(cases))],
                input=b''.join(record(request) for request, *_ in cases),
                capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            lines = result.stdout.decode().splitlines()
            self.assertEqual(len(lines), len(cases))
            for line, (request, status, mode, size, acknowledgement) in zip(lines, cases):
                with self.subTest(request=request[:32]):
                    fields = line.split(' ')
                    self.assertEqual(len(fields), 4)
                    self.assertEqual(int(fields[0]), status)
                    self.assertEqual(int(fields[1], 8), mode)
                    self.assertEqual(int(fields[2]), size)
                    if acknowledgement is None:
                        self.assertEqual(fields[3], '')
                    else:
                        reply = bytes.fromhex(fields[3])
                        self.assertEqual(struct.unpack('>I', reply[:4])[0], len(reply) - 4)
                        self.assertEqual(reply[4:6], bytes((PROTOCOL_VERSION, CONTROL_CHANNEL)))
                        self.assertEqual(reply[6:70], SESSION + NONCE)
                        self.assertEqual(struct.unpack('>Q', reply[70:78])[0],
                                         (INSTALL_SEQUENCE if request in (install, claude)
                                          else REVOKE_SEQUENCE) + 1)
                        self.assertEqual(reply[78:], acknowledgement)
                        self.assertNotIn(CREDENTIAL, reply)
            self.assertFalse((root / 'codex/auth.json').exists())
            self.assertFalse((root / 'claude/.credentials.json').exists())

    def test_profile_directory_symlink_cannot_redirect_credential(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            outside = root / 'outside'
            outside.mkdir()
            (root / 'codex').symlink_to(outside, target_is_directory=True)
            program = self.build_parser(compiler, root)
            install = frame(b'oauth-install:' + bytes((len(b'codex'),)) + b'codex' + CREDENTIAL)
            result = subprocess.run(
                [str(program), '1'], input=record(install), capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            fields = result.stdout.decode().split()
            self.assertEqual(len(fields), 3)
            self.assertEqual(fields, ['-1', '0', '-1'])
            self.assertFalse((outside / 'auth.json').exists())


if __name__ == '__main__':
    unittest.main()
