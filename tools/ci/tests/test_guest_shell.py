from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
SHELL_HEADER = ROOT / 'nix/guest-shell.h'
PROFILE_HEADER = ROOT / 'nix/guest-profile-control.h'
SERVICE = ROOT / 'nix/guest-task-service.c'
ACCEPTANCE_CASES = 6
HARNESS_SECONDS = 20


def section(source, start, end):
    return source[source.index(start):source.index(end, source.index(start))]


def harness_source():
    shell = SHELL_HEADER.read_text()
    defines = '\n'.join(line for line in shell.splitlines()
                        if line.startswith(('#define SHELL_FRAME_CHANNEL ',
                                            '#define SHELL_HELLO_BYTES ')))
    return '\n'.join([
        '#include <stddef.h>',
        '#include <stdint.h>',
        '#include <stdio.h>',
        '#include <string.h>',
        PROFILE_HEADER.read_text(),
        defines,
        section(shell, 'static int shell_frame_accepted(', 'static pid_t start_run_shell('),
        r'''
int main(void)
{
    uint8_t identity[PROFILE_SESSION_BYTES + PROFILE_NONCE_BYTES];
    memset(identity, 'i', sizeof(identity));
    uint8_t frame[PROFILE_FRAME_METADATA_BYTES + SHELL_HELLO_BYTES] = {
        PROFILE_FRAME_VERSION, SHELL_FRAME_CHANNEL
    };
    memcpy(frame + 2, identity, sizeof(identity));
    frame[PROFILE_SEQUENCE_OFFSET + PROFILE_SEQUENCE_BYTES - 1] = 1;
    printf("%d", shell_frame_accepted(frame, sizeof(frame), identity));
    printf("%d", shell_frame_accepted(frame, sizeof(frame) - 1, identity));
    frame[2] ^= 1;
    printf("%d", shell_frame_accepted(frame, sizeof(frame), identity));
    frame[2] ^= 1;
    frame[2 + PROFILE_SESSION_BYTES] ^= 1;
    printf("%d", shell_frame_accepted(frame, sizeof(frame), identity));
    frame[2 + PROFILE_SESSION_BYTES] ^= 1;
    frame[PROFILE_SEQUENCE_OFFSET + PROFILE_SEQUENCE_BYTES - 1] = 0;
    printf("%d", shell_frame_accepted(frame, sizeof(frame), identity));
    frame[PROFILE_SEQUENCE_OFFSET + PROFILE_SEQUENCE_BYTES - 1] = 1;
    frame[1] = SHELL_FRAME_CHANNEL - 1;
    printf("%d", shell_frame_accepted(frame, sizeof(frame), identity));
    return 0;
}
''',
    ])


def compile_and_run(case, source):
    compiler = shutil.which('cc')
    case.assertIsNotNone(compiler)
    with tempfile.TemporaryDirectory() as directory:
        program = Path(directory) / 'shell-harness'
        built = subprocess.run(
            [compiler, '-std=gnu11', '-D_GNU_SOURCE', '-Wall', '-Wextra', '-Werror',
             '-x', 'c', '-', '-o', str(program)],
            input=source, text=True, capture_output=True, check=False,
        )
        case.assertEqual(built.returncode, 0, built.stderr)
        return subprocess.run([str(program)], text=True, capture_output=True,
                              timeout=HARNESS_SECONDS, check=False)


def gate_source():
    shell = SHELL_HEADER.read_text()
    return '\n'.join([
        '#include <stdatomic.h>',
        '#include <stdio.h>',
        '#include <stdlib.h>',
        '#include <sys/mman.h>',
        '#include <sys/wait.h>',
        '#include <unistd.h>',
        'static int shell_stop(void) { return 0; }',
        'static atomic_int *shell_closed;',
        '#define open(...) (abort(), -1)',
        '#define fopen(...) (abort(), (FILE *)0)',
        '#define access(...) (abort(), -1)',
        section(shell, 'static int run_shell_closed(', 'static int shell_prepare_cgroup('),
        r"""
int main(void)
{
    printf("%d", run_shell_closed());
    if (open_run_shell_gate() != 0) { return 1; }
    printf("%d", run_shell_closed());
    fflush(stdout);
    pid_t child = fork();
    if (child == 0) { _exit(close_run_shell()); }
    int status;
    if (waitpid(child, &status, 0) != child || status != 0) { return 1; }
    printf("%d", run_shell_closed());
    if (open_run_shell_gate() != 0) { return 1; }
    printf("%d", run_shell_closed());
    return 0;
}
""",
    ])


def pump_source():
    shell = SHELL_HEADER.read_text()
    defines = '\n'.join(line for line in shell.splitlines()
                        if line.startswith('#define SHELL_'))
    return '\n'.join([
        '#include <errno.h>',
        '#include <fcntl.h>',
        '#include <poll.h>',
        '#include <signal.h>',
        '#include <stdint.h>',
        '#include <string.h>',
        '#include <sys/ioctl.h>',
        '#include <sys/socket.h>',
        '#include <sys/wait.h>',
        '#include <termios.h>',
        '#include <unistd.h>',
        '#ifndef POLLRDHUP',
        '#define POLLRDHUP 0',
        '#endif',
        defines,
        section(shell, 'static int shell_write_all(', 'static int shell_refuse('),
        section(shell, 'static void shell_window(', 'static int shell_stop('),
        section(shell, 'static int shell_host_packet(', 'static int shell_finish('),
        r"""
int main(void)
{
    int channel[2];
    int master[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, channel) != 0
        || socketpair(AF_UNIX, SOCK_STREAM, 0, master) != 0
        || fcntl(master[0], F_SETFL, O_NONBLOCK) != 0) { return 1; }
    uint8_t filler[512] = { 0 };
    while (write(master[0], filler, sizeof(filler)) > 0) {}
    uint8_t packet[SHELL_PACKET_HEADER_BYTES + 1] = { SHELL_HOST_DATA, 0, 0, 0, 1, 'x' };
    pid_t shell = fork();
    if (shell == 0) { pause(); _exit(0); }
    pid_t host = fork();
    if (host == 0) {
        if (write(channel[1], packet, sizeof(packet)) != sizeof(packet)) { _exit(1); }
        poll(NULL, 0, 300);
        _exit(shutdown(channel[1], SHUT_WR));
    }
    int status = 0;
    int reaped = 0;
    int result = shell_pump(channel[0], master[0], shell, &status, &reaped);
    kill(shell, SIGKILL);
    waitpid(shell, NULL, 0);
    waitpid(host, NULL, 0);
    return result == -1 ? 0 : 1;
}
""",
    ])


def ancestry_source():
    service = SERVICE.read_text()
    return '\n'.join([
        '#include <signal.h>',
        '#include <stdint.h>',
        '#include <stdio.h>',
        '#include <stdlib.h>',
        '#include <string.h>',
        '#include <sys/types.h>',
        '#include <sys/wait.h>',
        '#include <unistd.h>',
        '#define MCP_MAX_ANCESTORS 32',
        section(service, 'static int relay_descends_from(', 'static int authenticated_mcp_relay('),
        r"""
static pid_t idle(void)
{
    pid_t child = fork();
    if (child == 0) { pause(); _exit(0); }
    return child;
}

int main(void)
{
    pid_t task = idle();
    int report[2];
    if (pipe(report) != 0) { return 1; }
    pid_t bridge = fork();
    if (bridge == 0) {
        pid_t shell = idle();
        if (write(report[1], &shell, sizeof(shell)) != sizeof(shell)) { _exit(1); }
        waitpid(shell, NULL, 0);
        _exit(0);
    }
    pid_t shell;
    if (read(report[0], &shell, sizeof(shell)) != sizeof(shell)) { return 1; }
    printf("%d%d", relay_descends_from(shell, task), relay_descends_from(shell, bridge));
    kill(shell, SIGKILL);
    kill(task, SIGKILL);
    waitpid(bridge, NULL, 0);
    waitpid(task, NULL, 0);
    return 0;
}
""",
    ])


class GuestShellTests(unittest.TestCase):
    def test_the_closed_gate_is_shared_memory_and_no_path(self):
        result = compile_and_run(self, gate_source())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, '1010')
        self.assertNotIn('shell-closed', SHELL_HEADER.read_text())

    @unittest.skipUnless(sys.platform.startswith('linux'), 'POLLRDHUP requires Linux')
    def test_a_tab_closed_while_input_waits_ends_the_shell(self):
        result = compile_and_run(self, pump_source())
        self.assertEqual(result.returncode, 0, result.stderr)

    @unittest.skipUnless(sys.platform.startswith('linux'), 'process ancestry requires /proc')
    def test_the_shell_is_no_descendant_of_the_task_that_may_use_mcp(self):
        result = compile_and_run(self, ancestry_source())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, '01')

    def test_only_a_hello_of_this_session_opens_a_shell(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        with tempfile.TemporaryDirectory() as directory:
            program = Path(directory) / 'shell-harness'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror',
                 '-x', 'c', '-', '-o', str(program)],
                input=harness_source(), text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program)], text=True, capture_output=True, check=False)
        self.assertEqual(len(result.stdout), ACCEPTANCE_CASES)
        self.assertEqual(result.stdout, '100000')


if __name__ == '__main__':
    unittest.main()
