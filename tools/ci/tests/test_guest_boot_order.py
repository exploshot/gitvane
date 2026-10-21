import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'


def function_body(source, signature):
    start = source.index(signature) + len(signature)
    end = source.index('\n}\n', start)
    return source[start:end]


def recovery_precedes_listener(source):
    main = function_body(source, 'int main(int argc, char **argv)\n{')
    task = function_body(
        source,
        'static int serve_task(int listener, int channel, int input_channel, uint8_t *bytes,\n'
        '    struct task *task)\n{',
    )
    return (
        'recover_agent_overlays()' in main
        and 'recover_agent_overlays()' in task
        and main.index('recover_agent_overlays()') < main.index('listen(listener, 1)')
        and main.index('listen(listener, 1)') < main.index('serve_listener(listener)')
        and task.index('prepare_runtime_mount()')
        < task.index('recover_agent_overlays()')
        < task.index('access(task->program, X_OK)')
    )


class GuestBootOrderTests(unittest.TestCase):
    def test_ready_listener_follows_worktree_recovery(self):
        self.assertTrue(recovery_precedes_listener(SERVICE.read_text()))

    def test_listener_before_recovery_is_rejected(self):
        source = SERVICE.read_text()
        old_order = source.replace(
            '    if (recover_agent_overlays() != 0) { return 1; }\n',
            '',
            1,
        )
        self.assertNotEqual(source, old_order)
        self.assertFalse(recovery_precedes_listener(old_order))

    def test_restored_snapshot_rechecks_actual_worktree(self):
        source = SERVICE.read_text()
        without_task_recovery = source.replace(
            'prepare_runtime_mount() != 0 || recover_agent_overlays() != 0',
            'prepare_runtime_mount() != 0',
            1,
        )
        self.assertNotEqual(source, without_task_recovery)
        self.assertFalse(recovery_precedes_listener(without_task_recovery))


if __name__ == '__main__':
    unittest.main()
