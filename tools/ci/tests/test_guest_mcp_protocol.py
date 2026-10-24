import json
import os
from pathlib import Path
import select
import shutil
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
SOCKET_TIMEOUT_SECONDS = 5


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
            mcp_name = f'gitvane-mcp-{root.name}'
            inbox_name = f'gitvane-inbox-{root.name}'
            mcp_header = profile.MCP_HEADER.read_text()
            inbox_header = INBOX_HEADER.read_text()
            self.assertEqual(mcp_header.count('gitvane-mcp-channel'), 1)
            self.assertEqual(inbox_header.count('gitvane-inbox-doorbell'), 1)
            mcp_include = root / 'mcp.h'
            inbox_include = root / 'inbox.h'
            mcp_include.write_text(mcp_header.replace('gitvane-mcp-channel', mcp_name))
            inbox_include.write_text(inbox_header.replace('gitvane-inbox-doorbell', inbox_name))
            built = subprocess.run(
                [compiler, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                 '-include', str(mcp_include), '-include', str(inbox_include),
                 str(RELAY), '-o', str(relay_program)],
                capture_output=True, text=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as mcp_listener:
                listener.bind(str(root / 'task.sock'))
                listener.listen(4)
                mcp_listener.bind('\0' + mcp_name)
                mcp_listener.listen(1)
                with subprocess.Popen(
                    [str(service), str(listener.fileno()), str(mcp_listener.fileno())],
                    pass_fds=(listener.fileno(), mcp_listener.fileno()),
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                ) as guest:
                    try:
                        self.exercise_protocol(root, relay_program)
                    finally:
                        if guest.poll() is None:
                            guest.terminate()
                        guest.communicate(timeout=SOCKET_TIMEOUT_SECONDS)

    def exercise_protocol(self, root, relay_program):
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
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as host:
                host.settimeout(SOCKET_TIMEOUT_SECONDS)
                host.connect(str(root / 'task.sock'))
                host.sendall(profile.record(profile.frame(hello_bytes, 4, MCP_CHANNEL)))
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as rogue:
                    rogue.settimeout(SOCKET_TIMEOUT_SECONDS)
                    rogue.connect('\0' + f'gitvane-mcp-{root.name}')
                    self.assertEqual(rogue.recv(1), b'')
                with subprocess.Popen(
                    [str(relay_program)], stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                ) as relay:
                    try:
                        received = read_socket_line(host)
                        self.assertEqual(json.loads(received), hello)
                        self.assertEqual(received, hello_bytes + b'\n')
                        request = b'{"jsonrpc":"2.0","id":1,"method":"tools/list"}\n'
                        relay.stdin.write(request)
                        relay.stdin.flush()
                        self.assertEqual(read_socket_line(host), request)
                        response = (b'{"jsonrpc":"2.0","id":1,"result":{"tools":'
                                    b'[{"name":"gitvane_repo_status"}]}}\n')
                        host.sendall(response)
                        self.assertEqual(read_pipe_line(relay.stdout), response)
                        self.assertIsNone(relay.poll())
                    finally:
                        if relay.poll() is None:
                            relay.terminate()
                        relay.communicate(timeout=SOCKET_TIMEOUT_SECONDS)


if __name__ == '__main__':
    unittest.main()
