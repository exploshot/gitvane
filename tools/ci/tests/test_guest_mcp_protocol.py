import json
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import unittest

import test_guest_profile_control as profile


ROOT = Path(__file__).resolve().parents[3]
RELAY = ROOT / 'nix/guest-mcp-relay.c'
INBOX_HEADER = ROOT / 'nix/guest-inbox.h'
MCP_CHANNEL = 5
STDIN_CHANNEL = 3
TASK_REQUEST_BYTES = 20
SOCKET_TIMEOUT_SECONDS = 5
DISABLED_POLL_FD = -1
POLL_FD_BYTES = struct.calcsize('=i')
POLL_OBSERVER_SOURCE = '''#include <poll.h>
#include <unistd.h>
static int observed_stdin_hangup;
static int observing_poll(struct pollfd *streams, nfds_t count, int timeout)
{
    if (observed_stdin_hangup) {
        int stdin_fd = streams[0].fd;
        if (write(POLL_STATUS_FD, &stdin_fd, sizeof(stdin_fd))
            != (ssize_t)sizeof(stdin_fd)) { _exit(70); }
        observed_stdin_hangup = 0;
    }
    int ready = poll(streams, count, timeout);
    if (ready > 0 && (streams[0].revents & POLLHUP)) {
        observed_stdin_hangup = 1;
    }
    return ready;
}
#define poll observing_poll
'''


def read_socket_line(stream):
    line = bytearray()
    while not line.endswith(b'\n'):
        chunk = stream.recv(1)
        if not chunk:
            raise AssertionError('MCP socket closed before line terminator')
        line.extend(chunk)
    return bytes(line)


def read_socket_exact(stream, length):
    data = bytearray()
    while len(data) < length:
        chunk = stream.recv(length - len(data))
        if not chunk:
            raise AssertionError('MCP socket closed before frame completed')
        data.extend(chunk)
    return bytes(data)


def read_pipe_line(stream):
    line = bytearray()
    while not line.endswith(b'\n'):
        ready, _, _ = select.select([stream], [], [], SOCKET_TIMEOUT_SECONDS)
        if not ready:
            raise AssertionError('MCP relay did not reply before deadline')
        chunk = os.read(stream.fileno(), 1)
        if not chunk:
            raise AssertionError('MCP relay closed before line terminator')
        line.extend(chunk)
    return bytes(line)


def build_relay(case, compiler, root, relay_program, extra_arguments=()):
    mcp_header = profile.MCP_HEADER.read_text().replace(
        'gitvane-mcp-channel', f'gitvane-mcp-{root.name}')
    inbox_header = INBOX_HEADER.read_text()
    case.assertEqual(inbox_header.count('gitvane-inbox-doorbell'), 1)
    mcp_include = root / 'mcp.h'
    inbox_include = root / 'inbox.h'
    mcp_include.write_text(mcp_header)
    inbox_include.write_text(
        inbox_header.replace('gitvane-inbox-doorbell', f'gitvane-inbox-{root.name}'))
    built = subprocess.run(
        [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
         '-include', str(mcp_include), '-include', str(inbox_include),
         *extra_arguments, str(RELAY), '-o', str(relay_program)],
        capture_output=True, text=True, check=False,
    )
    case.assertEqual(built.returncode, 0, built.stderr)


@unittest.skipUnless(sys.platform.startswith('linux'), 'guest sockets require Linux')
class GuestMcpProtocolTests(unittest.TestCase):
    def test_guest_service_and_relay_forward_hello_and_tool_messages(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            worktree = root / 'worktree'
            worktree.mkdir()
            (worktree / '.git').write_bytes(profile.GITLINK)
            (worktree / profile.MOUNT_FILE).write_bytes(profile.MOUNT_CHALLENGE)
            (worktree / profile.MOUNT_FILE).chmod(profile.PROFILE_FILE_MODE)
            (worktree / profile.SHARE_CHALLENGE_FILE).write_bytes(profile.MOUNT_CHALLENGE)
            service = root / 'guest-task-service'
            relay_program = root / 'guest-mcp-relay'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(service)],
                input=profile.listener_harness_source(
                    root, worktree, relay_program=relay_program), text=True,
                capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            build_relay(self, compiler, root, relay_program)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(str(root / 'task.sock'))
                listener.listen(4)
                with subprocess.Popen(
                    [str(service), str(listener.fileno())],
                    pass_fds=(listener.fileno(),),
                    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE, start_new_session=True,
                ) as guest:
                    try:
                        self.exercise_protocol(root, relay_program, guest)
                    finally:
                        if guest.poll() is None:
                            os.killpg(guest.pid, signal.SIGTERM)
                        guest.communicate(timeout=SOCKET_TIMEOUT_SECONDS)

    def exercise_protocol(self, root, relay_program, guest):
        hello = {
            'runId': '11223344-5566-7788-9900-aabbccddeeff',
            'fence': 9,
            'vmId': 'vm-test',
            'nonce': list(range(32)),
        }
        hello_bytes = json.dumps(hello, separators=(',', ':')).encode()
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as control:
            control.settimeout(SOCKET_TIMEOUT_SECONDS)
            control.connect(str(root / 'task.sock'))
            control.sendall(profile.record(profile.frame(
                b'hello:' + profile.HELLO_DIGEST.encode() + profile.MOUNT_HASH.encode(),
                profile.HELLO_SEQUENCE,
            )))
            prefix = read_socket_exact(control, 4)
            handshake = read_socket_exact(control, struct.unpack('>I', prefix)[0])
            self.assertEqual(json.loads(handshake[profile.FRAME_METADATA_BYTES:])
                             ['session_id'], profile.SESSION.decode())
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as invalid:
                invalid.settimeout(SOCKET_TIMEOUT_SECONDS)
                invalid.connect(str(root / 'task.sock'))
                stale = bytearray(profile.frame(hello_bytes, 3, MCP_CHANNEL))
                stale[2] ^= 1
                invalid.sendall(profile.record(stale))
                self.assertEqual(invalid.recv(1), b'')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as task, \
                    socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as host:
                task.settimeout(SOCKET_TIMEOUT_SECONDS)
                task.connect(str(root / 'task.sock'))
                task.sendall(profile.record(b'T' + bytes(TASK_REQUEST_BYTES - 1)))
                self.assertEqual(task.recv(1), b'R')
                host.settimeout(SOCKET_TIMEOUT_SECONDS)
                host.connect(str(root / 'task.sock'))
                host.sendall(profile.record(profile.frame(hello_bytes, 4, MCP_CHANNEL)))
                with subprocess.Popen(
                    [str(relay_program)], stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                ) as rogue:
                    rogue_output, _ = rogue.communicate(timeout=SOCKET_TIMEOUT_SECONDS)
                    self.assertEqual(rogue.returncode, 1)
                    self.assertEqual(rogue_output, b'')
                control.sendall(profile.record(profile.frame(b'\x01', 5, STDIN_CHANNEL)))
                received = read_socket_line(host)
                self.assertEqual(json.loads(received), hello)
                self.assertEqual(received, hello_bytes + b'\n')
                request = b'{"jsonrpc":"2.0","id":1,"method":"tools/list"}\n'
                guest.stdin.write(request)
                guest.stdin.flush()
                self.assertEqual(read_socket_line(host), request)
                response = (b'{"jsonrpc":"2.0","id":1,"result":{"tools":'
                            b'[{"name":"gitvane_repo_status"}]}}\n')
                host.sendall(response)
                self.assertEqual(read_pipe_line(guest.stdout), response)
                self.assertIsNone(guest.poll())

    def test_relay_does_not_spin_after_stdin_hangup(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            relay_program = root / 'guest-mcp-relay'
            observer_include = root / 'poll-observer.h'
            observer_include.write_text(POLL_OBSERVER_SOURCE)
            hello = b'{"runId":"hangup"}'
            channel_name = b'\0' + f'gitvane-mcp-{root.name}'.encode()
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.settimeout(SOCKET_TIMEOUT_SECONDS)
                listener.bind(channel_name)
                listener.listen(1)
                report_read, report_write = os.pipe()
                try:
                    build_relay(
                        self, compiler, root, relay_program,
                        ('-include', str(observer_include),
                         f'-DPOLL_STATUS_FD={report_write}'),
                    )
                    with subprocess.Popen(
                        [str(relay_program)], stdin=subprocess.PIPE,
                        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                        pass_fds=(report_write,),
                    ) as relay:
                        os.close(report_write)
                        report_write = -1
                        try:
                            self.exercise_hangup(listener, relay, hello, report_read)
                        finally:
                            if relay.poll() is None:
                                relay.kill()
                finally:
                    os.close(report_read)
                    if report_write >= 0:
                        os.close(report_write)

    def exercise_hangup(self, listener, relay, hello, report_read):
        peer, _ = listener.accept()
        with peer:
            peer.settimeout(SOCKET_TIMEOUT_SECONDS)
            peer.sendall(struct.pack('>I', len(hello)) + hello)
            self.assertEqual(read_socket_line(peer), hello + b'\n')
            relay.stdin.close()
            self.assertEqual(peer.recv(1), b'')
            ready, _, _ = select.select([report_read], [], [], SOCKET_TIMEOUT_SECONDS)
            self.assertTrue(ready, 'relay did not poll after stdin hangup')
            reported_fd = os.read(report_read, POLL_FD_BYTES)
            self.assertEqual(len(reported_fd), POLL_FD_BYTES)
            self.assertEqual(struct.unpack('=i', reported_fd)[0], DISABLED_POLL_FD)
            reply = b'{"jsonrpc":"2.0","id":2,"result":{}}\n'
            peer.sendall(reply)
            self.assertEqual(read_pipe_line(relay.stdout), reply)
        self.assertEqual(relay.wait(timeout=SOCKET_TIMEOUT_SECONDS), 0)


if __name__ == '__main__':
    unittest.main()
