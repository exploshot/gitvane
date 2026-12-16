import unittest
from pathlib import Path

INPUTS = (
    'nix/agent-guest-image.nix',
    'nix/guest-input.h',
    'nix/guest-task-service.c',
)


ROOT = Path(__file__).resolve().parents[3]


class GuestInputTests(unittest.TestCase):
    def test_guest_input_writer_is_nonblocking_and_bounded(self):
        header = (ROOT / 'nix/guest-input.h').read_text()
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        image = (ROOT / 'nix/agent-guest-image.nix').read_text()
        self.assertRegex(header, r'fcntl\(fd, F_SETFL, flags \| O_NONBLOCK\)')
        self.assertRegex(header, r'#define INPUT_WRITE_CHUNK_BYTES [1-9]\d*')
        self.assertRegex(
            header,
            r'size_t chunk = remaining < INPUT_WRITE_CHUNK_BYTES\s*'
            r'\? remaining : INPUT_WRITE_CHUNK_BYTES;',
        )
        self.assertRegex(header, r'write\(fd, bytes \+ \*offset, chunk\)')
        self.assertRegex(header, r'errno == EAGAIN \|\| errno == EWOULDBLOCK')
        self.assertIn('configure_input_nonblocking(input[1])', service)
        self.assertIn('write_input_chunk(input[1], task->input,', service)
        self.assertNotIn('write(input[1], task->input + input_offset,', service)
        self.assertIn('-include ${./guest-input.h}', image)


if __name__ == '__main__':
    unittest.main()
