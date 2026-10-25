import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'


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


if __name__ == '__main__':
    unittest.main()
