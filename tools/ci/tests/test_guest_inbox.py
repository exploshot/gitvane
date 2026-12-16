import json
import unittest
from pathlib import Path

INPUTS = (
    'crates/agent-mcp/src/inbox.rs',
    'crates/agents/src/microvm/protocol.rs',
    'crates/agents/src/microvm/session/**',
    'nix/agent-guest-image.nix',
    'nix/guest-commands.json',
    'nix/guest-inbox.h',
    'nix/guest-mcp-channel.h',
    'nix/guest-mcp-relay.c',
    'nix/guest-task-service.c',
)


ROOT = Path(__file__).resolve().parents[3]
DOORBELL_METHOD = 'notifications/tools/list_changed'


class GuestInboxTests(unittest.TestCase):
    def test_guest_doorbell_command_is_wired_to_mcp_notice_without_body(self):
        commands = json.loads((ROOT / 'nix/guest-commands.json').read_text())
        self.assertGreater(len(commands), 0)
        doorbells = [command for command in commands if 'doorbell_prefix' in command]
        self.assertEqual(len(doorbells), 1)
        doorbell = doorbells[0]
        self.assertEqual(doorbell['package'], 'gitvane-task-service')
        self.assertEqual(doorbell['target'], 'bin/gitvane-task-service')
        self.assertTrue(doorbell['doorbell_prefix'])
        self.assertEqual(sum(command['path'] == doorbell['path'] for command in commands), 1)
        image = (ROOT / 'nix/agent-guest-image.nix').read_text()
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        relay = (ROOT / 'nix/guest-mcp-relay.c').read_text()
        header = (ROOT / 'nix/guest-inbox.h').read_text()
        self.assertIn('gitvane-task-service = taskService;', image)
        self.assertIn('-include ${./guest-inbox.h}', image)
        self.assertIn('builtins.toJSON doorbellCommand.path', image)
        self.assertIn('builtins.toJSON doorbellCommand.doorbell_prefix', image)
        self.assertIn('command ? doorbell_prefix', image)
        self.assertIn('#define REQUEST_MAGIC "GVT1"', service)
        self.assertIn('memcmp(bytes, REQUEST_MAGIC, sizeof(REQUEST_MAGIC) - 1) != 0', service)
        self.assertIn('task->program = commands[bytes[4]]', service)
        self.assertIn('strcmp(task.program, INBOX_DOORBELL_PROGRAM) == 0', service)
        self.assertIn('strncmp(value, INBOX_DOORBELL_COMMAND,', service)
        self.assertNotIn(f'#define INBOX_DOORBELL_PROGRAM "{doorbell["path"]}"', service)
        self.assertNotIn(f'#define INBOX_DOORBELL_COMMAND "{doorbell["doorbell_prefix"]}"', service)
        self.assertIn('argc == 2 ? send_inbox_doorbell(argv[1]) : 2', service)
        self.assertIn('send(channel, revision, sizeof(revision), 0)', service)
        self.assertIn('active = child', service)
        self.assertIn('waitpid(active, &status, WNOHANG)', service)
        self.assertIn('WIFEXITED(status) && WEXITSTATUS(status) == 0', service)
        self.assertIn('signal_task_failure(active_channel)', service)
        self.assertIn('"%s/cgroup.procs", cgroup', service)
        self.assertIn('serve_inbox_doorbell(channel, &task)', service)
        self.assertIn('send_inbox_doorbell(task->arguments[1])', service)
        self.assertIn('send_frame(channel, ACK_FRAME, ACK_FRAME_BYTES, deadline_ms)', service)
        self.assertIn('recv(doorbell, bytes, sizeof(bytes), 0)', relay)
        self.assertIn('send_inbox_notice(doorbell)', relay)
        self.assertIn(f'#define INBOX_DOORBELL_METHOD "{DOORBELL_METHOD}"', header)
        host_inbox = (ROOT / 'crates/agent-mcp/src/inbox.rs').read_text()
        self.assertIn(f'pub const DOORBELL_METHOD: &str = "{DOORBELL_METHOD}";', host_inbox)
        notice = relay.split('static int send_inbox_notice(', 1)[1].split('int main(', 1)[0]
        self.assertIn('INBOX_DOORBELL_METHOD', notice)
        self.assertNotIn('params', notice)
        self.assertNotIn('body', notice)
        self.assertNotIn('STDIN_FILENO', notice)

    def test_incomplete_guest_request_expires_without_blocking_the_listener_forever(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        reader = service.split('static int read_all_until(', 1)[1].split('static int monotonic_ms(', 1)[0]
        listener = service.split('static int serve_listener(', 1)[1].split('int main(', 1)[0]
        self.assertIn('#define REQUEST_READ_DEADLINE_MS 2000', service)
        self.assertIn('now_ms >= deadline_ms', reader)
        self.assertIn('poll(&stream, 1, wait_ms)', reader)
        self.assertIn('recv(fd, bytes + offset, length - offset, MSG_DONTWAIT)', reader)
        self.assertIn('now_ms < deadline_ms ? 0 : -1', reader)
        self.assertIn('read_deadline_ms = accepted_ms + REQUEST_READ_DEADLINE_MS', listener)
        self.assertIn('read_all_until(channel, prefix, sizeof(prefix), read_deadline_ms)', listener)
        self.assertIn('read_all_until(channel, bytes, length, read_deadline_ms)', listener)
        self.assertIn('close(channel); continue;', listener)

    def test_guest_mcp_channel_validates_frame_and_sends_relay_hello(self):
        image = (ROOT / 'nix/agent-guest-image.nix').read_text()
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        relay = (ROOT / 'nix/guest-mcp-relay.c').read_text()
        header = (ROOT / 'nix/guest-mcp-channel.h').read_text()
        host = ''.join(path.read_text() for path in sorted((ROOT / 'crates/agents/src/microvm/session').glob('*.rs')))
        protocol = (ROOT / 'crates/agents/src/microvm/protocol.rs').read_text()
        self.assertIn('const MCP_CHANNEL_ID: u8 = 5;', protocol)
        self.assertIn('#define MCP_FRAME_CHANNEL 5', header)
        self.assertIn('#define MCP_SOCKET_NAME "gitvane-mcp-channel"', header)
        self.assertEqual(image.count('-include ${./guest-mcp-channel.h}'), 2)
        self.assertIn('inner.services.transport.open_mcp(&inner.backend, &hello)', host)
        self.assertIn('hello.to_vec()', host)
        self.assertIn('bytes[1] == MCP_FRAME_CHANNEL', service)
        self.assertIn('memcmp(frame + 2, profile->identity, PROFILE_IDENTITY_BYTES)', service)
        self.assertIn('socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0)', service)
        self.assertNotIn('MCP_RELAY_FD_ENV', service)
        self.assertIn('authenticated_mcp_relay(relay, task)', service)
        self.assertIn('bridge_mcp(channel, mcp_listener, active,', service)
        self.assertIn('send_mcp_hello(relay, hello, length)', service)
        self.assertIn('connect(channel, (struct sockaddr *)&address, address_length)', relay)
        self.assertIn('send_hello(channel) != 0', relay)
        self.assertLess(relay.index('send_hello(channel) != 0'),
                        relay.index('copy_bytes(STDIN_FILENO, channel)'))
        self.assertNotIn('VMADDR_CID_HOST', relay)

    def test_every_guest_mcp_bridge_failure_writes_a_serial_line(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        start = service.index('static int bridge_mcp(')
        end = service.index('\n}\n', start)
        bridge = service[start:end]
        exits = [index for index in range(len(bridge))
                 if bridge.startswith('return -1;', index)]
        self.assertGreater(len(exits), 0)
        for exit_index in exits:
            block = bridge[bridge.rindex('{', 0, exit_index):exit_index]
            self.assertIn('report_step(', block, bridge[:exit_index].splitlines()[-1])
        rejected = bridge.index('!authenticated_mcp_relay(relay, task)')
        self.assertIn('report_step("mcp relay authentication failed")',
                      bridge[rejected:bridge.index('relay = -1;', rejected)])
        self.assertIn('if (result != 0) { report_step("mcp frame refused"); }', service)


if __name__ == '__main__':
    unittest.main()
