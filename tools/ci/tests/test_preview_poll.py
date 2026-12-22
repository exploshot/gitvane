import importlib.util
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location('preview_repin', ROOT / 'tools/ci/repin.py')
if SPEC is None or SPEC.loader is None:
    raise RuntimeError('Rust parser is required')
REPIN = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(REPIN)
MICROVM = ROOT / 'crates/agents/src/microvm'


def function_tokens(path, name):
    tokens = REPIN.tokens(path.read_text())
    positions = [index for index in range(len(tokens) - 1)
                 if tokens[index:index + 2] == ['fn', name]]
    if len(positions) != 1:
        raise ValueError(f'Expected one function {name}, got {len(positions)}')
    start = tokens.index('{', positions[0])
    body, _ = REPIN.balanced(tokens, start, '{', '}')
    if not body:
        raise ValueError(f'Empty function {name}')
    return body


class PreviewPollTests(unittest.TestCase):
    def test_accept_admission_and_response_have_no_fixed_sleep(self):
        path = MICROVM / 'preview_forward.rs'
        for name in ('start', 'admit_authenticated_connection', 'forward'):
            with self.subTest(function=name):
                self.assertNotIn('sleep', function_tokens(path, name))

    def test_install_waits_for_bounded_reap_before_start(self):
        body = function_tokens(MICROVM / 'preview.rs', 'launch_tasks')
        self.assertNotIn('sleep', body)
        self.assertIn('await_guest_task_close_bounded', body)
        self.assertLess(body.index('await_guest_task_close_bounded'), body.index('start_task'))

    def test_guest_sends_fixed_ready_frame_after_successful_reap_and_cleanup(self):
        source = (ROOT / 'nix/guest-task-service.c').read_text()
        reaped = source.index('if (reaped == active) {')
        recovered = source.index('int recovered = recover_agent_overlays();', reaped)
        completed = source.index('int completed = WIFEXITED(status)', recovered)
        ready = source.index('if (completed && send(active_channel, REAPED_READY_FRAME,', completed)
        closed = source.index('close(active_channel); active_channel = -1;', ready)
        self.assertLess(reaped, recovered)
        self.assertLess(recovered, completed)
        self.assertLess(completed, ready)
        self.assertLess(ready, closed)
        self.assertIn('MSG_NOSIGNAL | MSG_DONTWAIT', source[ready:closed])
        self.assertIn('#define REAPED_READY_FRAME "RDY1"', source)
        self.assertIn('#define REAPED_READY_FRAME_BYTES 4', source)


if __name__ == '__main__':
    unittest.main()
