import re
import unittest
from pathlib import Path
from tools.ci.tests.guest_cli_resume import check_guest_cli_resume

INPUTS = (
    'crates/agents/src/microvm/session/**',
    'crates/workspace-runtime/src/local_checks.rs',
    'nix/guest-task-service.c',
    'tools/benchmarks/microvm/harness.rs',
)


ROOT = Path(__file__).resolve().parents[3]


class GuestOutputTests(unittest.TestCase):
    def test_session_readiness_is_consumed_before_output_budget_and_benchmark_samples_real_output(self):
        host = ''.join(path.read_text() for path in sorted((ROOT / 'crates/agents/src/microvm/session').glob('*.rs')))
        guest = (ROOT / 'nix/guest-task-service.c').read_text()
        harness = (ROOT / 'tools/benchmarks/microvm/harness.rs').read_text()
        handshake = host.split('impl GuestTransport for NativeGuestTransport', 1)[1]
        ready = host.split('pub fn read_output_ready_bounded(', 1)[1].split('\n}\n', 1)[0]
        self.assertLess(
            handshake.index('read_output_ready_bounded(output.as_mut(), &description.session_id, nonce)?;'),
            handshake.index('let output_tx = self.output_tx.clone();'),
        )
        self.assertIn('frame.payload() != OUTPUT_READY_MESSAGE', ready)
        self.assertIn('send_output_ready(channel, bytes, read_deadline_ms)', guest)
        self.assertIn('session.run_guest_task(&guest_task(', harness)
        self.assertIn('first.stdout.as_slice() != GUEST_FIRST_OUTPUT_BYTES', harness)
        self.assertIn('events.try_recv()', harness)
        self.assertNotIn('events.recv()', harness)

    def test_guest_cancel_frame_terminates_task_and_sends_timeout_ack(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        self.assertIn('#define CANCEL_FRAME "\\0\\0\\0\\004CAN1"', service)
        self.assertIn('memcmp(cancel, CANCEL_FRAME, sizeof(cancel))', service)
        self.assertIn('if (cancelled) {', service)
        self.assertIn('terminal_deadline_ms += TERMINAL_EXPIRY_SIGNAL_MS;', service)
        self.assertIn('timed_out = 1;', service)
        self.assertIn('if (kill(-child, SIGKILL) != 0', service)
        self.assertIn('return send_timeout_frame(channel, terminal_deadline_ms);', service)

    def test_exec_failure_uses_service_diagnostic_fd(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        child = service.split('if (child == 0) {', 1)[1].split('close(input[0]); close(standard[1]); close(error[1]);', 1)[0]
        self.assertIn('fcntl(STDERR_FILENO, F_DUPFD_CLOEXEC, STDERR_FILENO + 1)', child)
        self.assertLess(child.index('F_DUPFD_CLOEXEC'), child.index('dup2(error[1], STDERR_FILENO)'))
        self.assertIn('if (report_step_to(diagnostic, "exec failed") < 0) { _exit(126); }', service)
        redirected = service.split('dup2(error[1], STDERR_FILENO)', 1)[1].split('if (child < 0)', 1)[0]
        self.assertNotIn('report_step(', redirected)

    def test_setup_stage_validates_suffix_after_reserved_prefix(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        setup = service.split('static int prepare_setup_workspace(', 1)[1].split(
            'static int valid_setup_overlay_directory(', 1)[0]
        self.assertIn('const char *suffix = stage + sizeof(SETUP_STAGE_PREFIX) - 1;', setup)
        self.assertIn("if (*suffix == '\\0') {", setup)
        self.assertIn('return setup_mount_failure("stage suffix");', setup)
        self.assertIn('for (const char *cursor = suffix;', setup)
        self.assertNotIn('for (const char *cursor = stage;', setup)

    def test_setup_stage_bind_opens_source_inside_mount_namespace(self):
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        signature = 'static int prepare_setup_workspace(const struct task *task)\n{'
        self.assertEqual(service.count(signature), 1)
        setup = service.split(signature, 1)[1].split('\n}\n', 1)[0]
        self.assertEqual(setup.count('unshare(CLONE_NEWNS)'), 1)
        self.assertEqual(setup.count('mount(source, TASK_ROOT, NULL, MS_BIND | MS_REC, NULL)'), 1)
        stage_open = re.search(r'int (\w+) = open\(path, ([^;]+)\);', setup)
        descriptor = re.search(
            r'snprintf\(source, sizeof\(source\), "/proc/self/fd/%d", (\w+)\);', setup
        )
        self.assertIsNotNone(stage_open)
        self.assertIsNotNone(descriptor)
        self.assertIn('O_NOFOLLOW', stage_open.group(2))
        self.assertIn('O_DIRECTORY', stage_open.group(2))
        self.assertEqual(stage_open.group(1), descriptor.group(1))
        namespace = setup.index('unshare(CLONE_NEWNS)')
        private = setup.index('mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL)')
        bind = setup.index('mount(source, TASK_ROOT, NULL, MS_BIND | MS_REC, NULL)')
        self.assertLess(namespace, private)
        self.assertLess(private, stage_open.start())
        self.assertLess(stage_open.end(), descriptor.start())
        self.assertLess(descriptor.end(), bind)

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
