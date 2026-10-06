import json
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
DOORBELL_NOTICE = 'GitVane inbox changed. Call inbox_list to inspect.'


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
        self.assertIn('memcmp(bytes, "GVT1", 4)', service)
        self.assertIn('task->program = commands[bytes[4]]', service)
        self.assertIn('strcmp(task.program, INBOX_DOORBELL_PROGRAM) == 0', service)
        self.assertIn('strncmp(value, INBOX_DOORBELL_COMMAND,', service)
        self.assertNotIn(f'#define INBOX_DOORBELL_PROGRAM "{doorbell["path"]}"', service)
        self.assertNotIn(f'#define INBOX_DOORBELL_COMMAND "{doorbell["doorbell_prefix"]}"', service)
        self.assertIn('argc == 2 ? send_inbox_doorbell(argv[1]) : 2', service)
        self.assertIn('send(channel, revision, sizeof(revision), 0)', service)
        self.assertIn('active = child', service)
        self.assertIn('waitpid(active, NULL, WNOHANG)', service)
        self.assertIn('value != (long)getppid()', service)
        self.assertIn('serve_inbox_doorbell(channel, &task)', service)
        self.assertIn('send_inbox_doorbell(task->arguments[1])', service)
        self.assertIn('send_frame(channel, "ACK1", 4, deadline_ms)', service)
        self.assertIn('recv(doorbell, bytes, sizeof(bytes), 0)', relay)
        self.assertIn('send_inbox_notice(doorbell)', relay)
        self.assertIn(f'#define INBOX_DOORBELL_NOTICE "{DOORBELL_NOTICE}"', header)
        notice = relay.split('static int send_inbox_notice(', 1)[1].split('int main(', 1)[0]
        self.assertIn('"\\"_meta\\":{\\"revision\\":%" PRIu64', notice)
        self.assertNotIn('body', notice)
        self.assertNotIn('STDIN_FILENO', notice)


if __name__ == '__main__':
    unittest.main()
