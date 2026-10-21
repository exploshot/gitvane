import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'


def function_body(source, signature):
    start = source.index(signature) + len(signature)
    end = source.index('\n}\n', start)
    return source[start:end]


def listener_precedes_recovery(source):
    main = function_body(source, 'int main(int argc, char **argv)\n{')
    task = function_body(
        source,
        'static int serve_task(int listener, int channel, int input_channel, uint8_t *bytes,\n'
        '    struct task *task)\n{',
    )
    return (
        'recover_agent_overlays()' not in main
        and main.index('listen(listener, 1)') < main.index('serve_listener(listener)')
        and task.index('prepare_runtime_mount()')
        < task.index('recover_agent_overlays()')
        < task.index('access(task->program, X_OK)')
    )


class GuestBootOrderTests(unittest.TestCase):
    def test_listener_boot_does_not_wait_for_worktree_recovery(self):
        self.assertTrue(listener_precedes_recovery(SERVICE.read_text()))

    def test_pre_listener_recovery_is_rejected(self):
        source = SERVICE.read_text()
        old_order = source.replace(
            '    int listener = socket(AF_VSOCK, SOCK_STREAM, 0);',
            '    if (recover_agent_overlays() != 0) { return 1; }\n'
            '    int listener = socket(AF_VSOCK, SOCK_STREAM, 0);',
            1,
        )
        self.assertNotEqual(source, old_order)
        self.assertFalse(listener_precedes_recovery(old_order))


if __name__ == '__main__':
    unittest.main()
