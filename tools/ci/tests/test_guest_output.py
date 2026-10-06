import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]


class GuestOutputTests(unittest.TestCase):
    def test_guest_output_writer_is_nonblocking_framed_and_deadline_bounded(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        checks = (ROOT / 'crates/workspace-runtime/src/local_checks.rs').read_text()
        self.assertIn('configure_input_nonblocking(channel)', service)
        self.assertIn('send_frame(channel, "ACK1", 4,', service)
        self.assertIn('uint64_t deadline_ms = started_ms + task->runtime_ms;', service)
        self.assertIn('uint8_t frame[OUTPUT_CHUNK_BYTES + 1 + FRAME_PREFIX_BYTES];', service)
        self.assertIn('memcpy(frame + FRAME_PREFIX_BYTES, payload, length);', service)
        self.assertIn('size_t chunk = remaining < OUTPUT_WRITE_CHUNK_BYTES', service)
        self.assertIn('write(fd, frame + offset, chunk)', service)
        self.assertIn('poll(&stream, 1, wait_ms)', service)
        self.assertIn('if (now_ms >= deadline_ms) { return FRAME_TIMEOUT; }', service)
        self.assertIn('return sent_frame == FRAME_TIMEOUT ? OUTPUT_TIMEOUT : -1;', service)
        self.assertIn('if (result == OUTPUT_TIMEOUT) { timed_out = 1; break; }', service)
        self.assertIn('if (timed_out) {', service)
        self.assertIn('kill(-child, SIGKILL)', service)
        self.assertIn('waitpid(child, NULL, 0)', service)
        self.assertNotIn('write_all(channel,', service)
        self.assertIn('return LocalCheckStatus::TimedOut;', checks)


if __name__ == '__main__':
    unittest.main()
