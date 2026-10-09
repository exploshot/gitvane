import unittest
from pathlib import Path
from guest_cli_resume import check_guest_cli_resume


ROOT = Path(__file__).resolve().parents[3]


class GuestOutputTests(unittest.TestCase):
    def test_guest_cancel_frame_terminates_task_and_sends_timeout_ack(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        self.assertIn('#define CANCEL_FRAME "\\0\\0\\0\\004CAN1"', service)
        self.assertIn('memcmp(cancel, CANCEL_FRAME, sizeof(cancel))', service)
        self.assertIn('if (cancelled) {', service)
        self.assertIn('terminal_deadline_ms += TERMINAL_EXPIRY_SIGNAL_MS;', service)
        self.assertIn('timed_out = 1;', service)
        self.assertIn('if (kill(-child, SIGKILL) != 0', service)
        self.assertIn('return send_timeout_frame(channel, terminal_deadline_ms);', service)

    def test_guest_output_writer_is_nonblocking_framed_and_deadline_bounded(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        checks = (ROOT / 'crates/workspace-runtime/src/local_checks.rs').read_text()
        self.assertIn('configure_input_nonblocking(channel)', service)
        self.assertIn('send_frame(channel, ACK_FRAME, ACK_FRAME_BYTES,', service)
        self.assertIn('uint64_t deadline_ms = started_ms + task->runtime_ms;', service)
        self.assertIn('#define OUTPUT_FRAME_DRAIN_MS 1000', service)
        self.assertIn('#define TRUNCATION_FRAME_DRAIN_MS 1000', service)
        self.assertIn('#define TERMINAL_FRAME_DRAIN_MS 1000', service)
        self.assertIn('uint64_t output_deadline_ms = deadline_ms + OUTPUT_FRAME_DRAIN_MS;', service)
        self.assertIn('uint64_t truncation_deadline_ms = output_deadline_ms + TRUNCATION_FRAME_DRAIN_MS;', service)
        self.assertIn('uint64_t terminal_deadline_ms = truncation_deadline_ms + TERMINAL_FRAME_DRAIN_MS;', service)
        self.assertIn('uint8_t frame[OUTPUT_CHUNK_BYTES + 1 + FRAME_PREFIX_BYTES];', service)
        self.assertIn('memcpy(frame + FRAME_PREFIX_BYTES, payload, length);', service)
        self.assertIn('size_t chunk = remaining < OUTPUT_WRITE_CHUNK_BYTES', service)
        self.assertIn('write(fd, frame + offset, chunk)', service)
        self.assertIn('poll(&stream, 1, wait_ms)', service)
        self.assertIn('return offset == 0 ? FRAME_TIMEOUT : FRAME_PARTIAL_TIMEOUT;', service)
        self.assertIn('return sent_frame == FRAME_TIMEOUT ? OUTPUT_TIMEOUT : -1;', service)
        self.assertIn('if (result == OUTPUT_TIMEOUT) { timed_out = 1; break; }', service)
        self.assertIn('if (timed_out) {', service)
        self.assertIn('#define TIMEOUT_FRAME_KIND 5', service)
        self.assertIn('uint8_t timeout[1] = { TIMEOUT_FRAME_KIND };', service)
        self.assertIn('return send_timeout_frame(channel, terminal_deadline_ms);', service)
        self.assertIn('int result = send_frame(channel, terminal, sizeof(terminal), terminal_deadline_ms);', service)
        self.assertIn('terminal_deadline_ms + TERMINAL_EXPIRY_SIGNAL_MS', service)
        self.assertIn('kill(-child, SIGKILL)', service)
        self.assertIn('waitpid(child, NULL, 0)', service)
        child = service.split('if (child == 0) {', 1)[1].split('execv(task->program, task->arguments);', 1)[0]
        self.assertIn('if (signal(SIGPIPE, SIG_DFL) == SIG_ERR) { _exit(126); }', child)
        self.assertNotIn('write_all(channel,', service)
        self.assertIn('return LocalCheckStatus::TimedOut;', checks)
        check_guest_cli_resume(self)


if __name__ == '__main__':
    unittest.main()
