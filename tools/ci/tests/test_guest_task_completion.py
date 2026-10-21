import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'


def listener_holds_task_channel_until_reap(source):
    start = source.index('static int serve_listener(int listener)\n{')
    end = source.index('\n}\n', start)
    listener = source[start:end]
    reaped = listener.index('if (reaped == active) {')
    launched = listener.index('if (child > 0) {')
    final_close = listener.index('if (channel >= 0) { close(channel); }')
    held = listener.find('active_channel = channel;', launched)
    released = listener.find('channel = -1;', held)
    return (
        'int active_channel = -1;' in listener
        and reaped < listener.index('close(active_channel);', reaped) < launched
        and launched < held < released < final_close
    )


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


if __name__ == '__main__':
    unittest.main()
