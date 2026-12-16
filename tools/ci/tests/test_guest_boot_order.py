import unittest
from pathlib import Path

INPUTS = (
    'nix/guest-task-service.c',
)


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'


def function_body(source, signature):
    start = source.index(signature) + len(signature)
    end = source.index('\n}\n', start)
    return source[start:end]


def listener_precedes_recovery(source):
    main = function_body(source, 'int main(int argc, char **argv)\n{')
    listener = function_body(source,
                             'static int serve_listener(int listener, int mcp_listener)\n{')
    task = function_body(
        source,
        'static int serve_task(int listener, int channel, int input_channel,\n'
        '    uint8_t *bytes, struct task *task)\n{',
    )
    boot = main[:main.index('return serve_listener(listener, mcp_listener);')]
    return (
        'recover_agent_overlays()' not in boot
        and 'poll(' not in boot
        and 'sleep(' not in boot
        and 'usleep(' not in boot
        and 'nanosleep(' not in boot
        and 'waitpid(' not in boot
        and 'recover_agent_overlays()' in task
        and boot.index('socket(AF_VSOCK, SOCK_STREAM, 0)')
        < boot.index('listen(listener, 1)')
        and listener.lstrip().startswith('report_step("listening");')
        and task.index('prepare_runtime_mount()')
        < task.index('recover_agent_overlays()')
        < task.index('access(task->program, X_OK)')
    )


class GuestBootOrderTests(unittest.TestCase):
    def test_listener_is_ready_before_worktree_recovery(self):
        self.assertTrue(listener_precedes_recovery(SERVICE.read_text()))

    def test_pre_listener_recovery_is_rejected(self):
        source = SERVICE.read_text()
        blocking = source.replace(
            '    int listener = socket(AF_VSOCK, SOCK_STREAM, 0);',
            '    if (recover_agent_overlays() != 0) { return 1; }\n'
            '    int listener = socket(AF_VSOCK, SOCK_STREAM, 0);',
            1,
        )
        self.assertNotEqual(source, blocking)
        self.assertFalse(listener_precedes_recovery(blocking))

    def test_fixed_boot_wait_is_rejected(self):
        source = SERVICE.read_text()
        delayed = source.replace(
            '    int listener = socket(AF_VSOCK, SOCK_STREAM, 0);',
            '    poll(NULL, 0, 60000);\n'
            '    int listener = socket(AF_VSOCK, SOCK_STREAM, 0);',
            1,
        )
        self.assertNotEqual(source, delayed)
        self.assertFalse(listener_precedes_recovery(delayed))

    def test_restored_snapshot_rechecks_actual_worktree(self):
        source = SERVICE.read_text()
        task = function_body(
            source,
            'static int serve_task(int listener, int channel, int input_channel,\n'
            '    uint8_t *bytes, struct task *task)\n{',
        )
        recovery_call = 'recover_agent_overlays()'
        self.assertEqual(task.count(recovery_call), 1)
        without_task_recovery = source.replace(
            task, task.replace(recovery_call, '0', 1), 1,
        )
        self.assertFalse(listener_precedes_recovery(without_task_recovery))


if __name__ == '__main__':
    unittest.main()
