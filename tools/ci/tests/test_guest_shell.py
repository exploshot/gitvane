from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
SHELL_HEADER = ROOT / 'nix/guest-shell.h'
PROFILE_HEADER = ROOT / 'nix/guest-profile-control.h'
ACCEPTANCE_CASES = 6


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


class GuestShellTests(unittest.TestCase):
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
