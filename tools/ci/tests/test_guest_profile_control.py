import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
HEADER = ROOT / 'nix/guest-profile-control.h'
HOST = ROOT / 'crates/agents/src/microvm/session.rs'
FRAME_METADATA_BYTES = 74
FRAME_MAX_PAYLOAD_BYTES = 65536
PROFILE_FILE_MODE = 0o600
CONTROL_CHANNEL = 4
PROTOCOL_VERSION = 1
SESSION = b'0123456789abcdef0123456789abcdef'
NONCE = bytes(range(32))
INSTALL_SEQUENCE = 2
REVOKE_SEQUENCE = 3
CREDENTIAL = b' {"token":"selected"}\n'


def section(source, start, end):
    return source[source.index(start):source.index(end, source.index(start))]


def frame(payload, sequence=INSTALL_SEQUENCE):
    return (bytes((PROTOCOL_VERSION, CONTROL_CHANNEL)) + SESSION + NONCE
            + struct.pack('>Q', sequence) + payload)


def record(payload):
    return struct.pack('>I', len(payload)) + payload


def harness_source(directory):
    source = SERVICE.read_text()
    header = HEADER.read_text()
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
        header,
        section(source, '#define MAX_REQUEST_BYTES', 'struct profile_state {'),
        section(source, 'struct profile_state {', 'struct task {'),
        section(source, 'static uint32_t number32(', 'static uint64_t number64('),
        section(source, 'static uint64_t number64(', 'static int monotonic_ms('),
        section(source, 'static int monotonic_ms(uint64_t *millis)\n{', 'static int send_timeout_frame('),
        section(source, 'static void clear_profile(', 'static int valid_environment('),
        'int main(int argc, char **argv) {',
        '    if (argc != 2) { return 2; }',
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
        '            : profile_control(channels[0], request, length, &state, now + 2000);',
        '        struct stat metadata;',
        '        const char *path = state.cli != NULL && strcmp(state.cli, PROFILE_CLAUDE) == 0',
        '            ? PROFILE_ROOT "/claude/.credentials.json"',
        '            : PROFILE_ROOT "/codex/auth.json";',
        '        int found = stat(path, &metadata) == 0;',
        '        printf("%d %o %lld ", result, found ? metadata.st_mode & 0777 : 0,',
        '            found ? (long long)metadata.st_size : -1LL);',
        '        if (result == 0 && length != 0) {',
        '            uint8_t reply[256];',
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


class GuestProfileControlTests(unittest.TestCase):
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
        host = HOST.read_text()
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
        self.assertIn('PROFILE_FRAME_METADATA_BYTES 74', header)
        self.assertIn('PROFILE_FRAME_MAX_PAYLOAD_BYTES 65536', header)
        self.assertIn('PROFILE_ROOT "/run/gitvane"', header)
        image = (ROOT / 'nix/agent-guest-image.nix').read_text()
        self.assertIn('mount -t tmpfs tmpfs /run', image)
        self.assertIn('-include ${./guest-profile-control.h}', image)

    def test_listener_keeps_the_control_channel_for_revoke(self):
        service = SERVICE.read_text()
        listener = section(service, 'int main(int argc, char **argv)', '\n}')
        self.assertIn('int control_channel = -1;', listener)
        self.assertIn('{ .fd = control_channel, .events = POLLIN }', listener)
        self.assertIn('profile_control(channel, bytes, length, &profile, read_deadline_ms)', listener)
        self.assertIn('profile_control(control_channel, bytes, length, &profile,', listener)
        self.assertIn('else if (control_channel < 0) { clear_profile(&profile); }', listener)
        self.assertIn('if (reaped == active) { active = 0; expire_profile(&profile); }', listener)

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
