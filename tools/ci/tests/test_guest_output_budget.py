import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

INPUTS = (
    'nix/guest-task-service.c',
)


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
SLICE_START = 'struct output_buffer {'
SLICE_END = 'static int process_cap_exceeded('
DEFINITIONS = (
    'MAX_OUTPUT_BYTES',
    'OUTPUT_CHUNK_BYTES',
    'OUTPUT_STREAM_COUNT',
    'MIN_OUTPUT_UPDATES',
    'STDOUT_FRAME_KIND',
    'STDERR_FRAME_KIND',
    'OUTPUT_KEEP',
    'OUTPUT_SEND',
    'OUTPUT_DROP',
    'FRAME_TIMEOUT',
    'OUTPUT_TIMEOUT',
    'MAX_OUTPUT_UPDATES',
    'RESERVED_OUTPUT_UPDATES',
)
PATTERN_MODULUS = 251
SMALL_WRITE_COUNT = 1000
SMALL_WRITE_BYTES = 100
SMALL_ERROR_WRITE_COUNT = 300
SMALL_ERROR_WRITE_BYTES = 10
CAP_WRITE_BYTES = 256
REPORT_FIELDS = (
    'frames', 'sent', 'dropped', 'stdout', 'stderr',
    'mismatches', 'oversized', 'partials',
)

HARNESS_MAIN = r'''
static uint64_t observed_frames, observed_bytes[3], mismatches, oversized, partials;

static int send_frame(int fd, const void *payload, uint32_t length,
    uint64_t deadline_ms)
{
    (void)fd; (void)deadline_ms;
    const uint8_t *bytes = payload;
    if (length < 1 || length > OUTPUT_CHUNK_BYTES + 1) { oversized++; return -1; }
    uint8_t kind = bytes[0];
    if (kind != STDOUT_FRAME_KIND && kind != STDERR_FRAME_KIND) { return -1; }
    if (length - 1 < OUTPUT_CHUNK_BYTES) { partials++; }
    for (uint32_t index = 1; index < length; index++) {
        uint8_t expected = (uint8_t)(observed_bytes[kind] % PATTERN_MODULUS);
        if (bytes[index] != expected) { mismatches++; }
        observed_bytes[kind]++;
    }
    observed_frames++;
    return 0;
}
'''

HARNESS_DRIVER = r'''
static int drain(int fd, struct output_buffer *buffer, struct output_budget *budget)
{
    for (;;) {
        struct pollfd ready = { .fd = fd, .events = POLLIN };
        int polled = poll(&ready, 1, 0);
        if (polled < 0) { return -1; }
        if (polled == 0) { return 1; }
        int result = output(0, buffer, budget, fd, UINT64_MAX);
        if (result != 1) { return result; }
    }
}

static int emit(int fd, uint64_t *position, long size)
{
    uint8_t bytes[OUTPUT_CHUNK_BYTES];
    if (size < 0 || size > OUTPUT_CHUNK_BYTES) { return -1; }
    for (long index = 0; index < size; index++) {
        bytes[index] = (uint8_t)(*position % PATTERN_MODULUS);
        (*position)++;
    }
    return write(fd, bytes, (size_t)size) == size ? 0 : -1;
}

int main(int argc, char **argv)
{
    if (argc != 6) { return EXIT_FAILURE; }
    long limit = strtol(argv[1], NULL, 10);
    long writes[3] = { 0, strtol(argv[2], NULL, 10), strtol(argv[4], NULL, 10) };
    long sizes[3] = { 0, strtol(argv[3], NULL, 10), strtol(argv[5], NULL, 10) };
    int pipes[3][2];
    if (pipe(pipes[1]) != 0 || pipe(pipes[2]) != 0) { return EXIT_FAILURE; }
    struct output_budget budget = {
        .frame_limit = (uint16_t)limit,
        .pending_streams = OUTPUT_STREAM_COUNT
    };
    struct output_buffer buffers[3] = {
        { .frame = { 0 } },
        { .frame = { STDOUT_FRAME_KIND } },
        { .frame = { STDERR_FRAME_KIND } }
    };
    uint64_t positions[3] = { 0 };
    long rounds = writes[1] > writes[2] ? writes[1] : writes[2];
    for (long round = 0; round < rounds; round++) {
        for (int kind = 1; kind <= 2; kind++) {
            if (round >= writes[kind]) { continue; }
            if (emit(pipes[kind][1], &positions[kind], sizes[kind]) != 0) { return EXIT_FAILURE; }
            if (drain(pipes[kind][0], &buffers[kind], &budget) != 1) { return EXIT_FAILURE; }
        }
    }
    for (int kind = 1; kind <= 2; kind++) {
        if (close(pipes[kind][1]) != 0) { return EXIT_FAILURE; }
        int result = 1;
        while (result == 1) { result = output(0, &buffers[kind], &budget, pipes[kind][0], UINT64_MAX); }
        if (result != 0) { return EXIT_FAILURE; }
    }
    if (budget.frames != observed_frames || budget.pending_streams != 0
        || budget.buffered != 0) { return EXIT_FAILURE; }
    printf("%llu %llu %llu %llu %llu %llu %llu %llu\n",
        (unsigned long long)observed_frames, (unsigned long long)budget.sent,
        (unsigned long long)budget.dropped,
        (unsigned long long)observed_bytes[STDOUT_FRAME_KIND],
        (unsigned long long)observed_bytes[STDERR_FRAME_KIND],
        (unsigned long long)mismatches, (unsigned long long)oversized,
        (unsigned long long)partials);
    return EXIT_SUCCESS;
}
'''


def service_definitions(source):
    found = {}
    for name in DEFINITIONS:
        match = re.search(rf'^#define {name} (.+)$', source, re.MULTILINE)
        if match is None:
            raise AssertionError(f'missing #define {name}')
        found[name] = match.group(0)
    return found


def constant(source, name):
    match = re.search(rf'^#define {name} (\d+)$', source, re.MULTILINE)
    if match is None:
        raise AssertionError(f'missing numeric #define {name}')
    return int(match.group(1))


class GuestOutputBudgetTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        compiler = shutil.which('cc')
        if compiler is None:
            raise AssertionError('cc is required to compile the guest output budget')
        source = SERVICE.read_text()
        start = source.index(SLICE_START)
        end = source.index(SLICE_END, start)
        cls.max_bytes = constant(source, 'MAX_OUTPUT_BYTES')
        cls.chunk_bytes = constant(source, 'OUTPUT_CHUNK_BYTES')
        cls.frame_limit = (
            constant(source, 'MAX_OUTPUT_UPDATES') - constant(source, 'RESERVED_OUTPUT_UPDATES')
        )
        cls.min_frame_limit = (
            constant(source, 'MIN_OUTPUT_UPDATES') - constant(source, 'RESERVED_OUTPUT_UPDATES')
        )
        required_frames = (
            (cls.max_bytes + cls.chunk_bytes - 1) // cls.chunk_bytes
            + constant(source, 'OUTPUT_STREAM_COUNT')
        )
        if cls.min_frame_limit != required_frames:
            raise AssertionError('minimum frame budget cannot carry the byte cap')
        harness = '\n'.join([
            '#define _POSIX_C_SOURCE 200809L',
            '#include <errno.h>',
            '#include <poll.h>',
            '#include <stddef.h>',
            '#include <stdint.h>',
            '#include <stdio.h>',
            '#include <stdlib.h>',
            '#include <unistd.h>',
            *service_definitions(source).values(),
            f'#define PATTERN_MODULUS {PATTERN_MODULUS}',
            HARNESS_MAIN,
            source[start:end],
            HARNESS_DRIVER,
        ])
        cls.directory = tempfile.TemporaryDirectory()
        cls.program = Path(cls.directory.name) / 'guest-output-budget'
        built = subprocess.run(
            [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c', '-', '-o', str(cls.program)],
            input=harness, text=True, capture_output=True, check=False,
        )
        if built.returncode != 0:
            raise AssertionError(built.stderr)

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def run_budget(self, limit, writes, size, error_writes, error_size):
        result = subprocess.run(
            [str(self.program), str(limit), str(writes), str(size), str(error_writes), str(error_size)],
            text=True, capture_output=True, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        values = [int(value) for value in result.stdout.split()]
        self.assertEqual(len(values), len(REPORT_FIELDS), result.stdout)
        return dict(zip(REPORT_FIELDS, values))

    def test_many_small_writes_under_the_byte_cap_are_never_truncated(self):
        writes = SMALL_WRITE_COUNT + SMALL_ERROR_WRITE_COUNT
        self.assertGreater(writes, self.frame_limit)
        report = self.run_budget(
            self.frame_limit, SMALL_WRITE_COUNT, SMALL_WRITE_BYTES,
            SMALL_ERROR_WRITE_COUNT, SMALL_ERROR_WRITE_BYTES,
        )
        self.assertGreater(report['frames'], 0)
        self.assertLessEqual(report['frames'], self.frame_limit)
        self.assertGreater(report['partials'], 0)
        self.assertEqual(report['dropped'], 0)
        self.assertEqual(report['stdout'], SMALL_WRITE_COUNT * SMALL_WRITE_BYTES)
        self.assertEqual(report['stderr'], SMALL_ERROR_WRITE_COUNT * SMALL_ERROR_WRITE_BYTES)
        self.assertEqual(report['mismatches'], 0)
        self.assertEqual(report['oversized'], 0)

    def test_output_of_exactly_the_byte_cap_is_delivered_whole(self):
        writes = self.max_bytes // CAP_WRITE_BYTES
        self.assertGreater(writes, self.frame_limit)
        report = self.run_budget(self.frame_limit, writes, CAP_WRITE_BYTES, 0, 0)
        self.assertLessEqual(report['frames'], self.frame_limit)
        self.assertEqual(report['sent'], self.max_bytes)
        self.assertEqual(report['stdout'], self.max_bytes)
        self.assertEqual(report['dropped'], 0)
        self.assertEqual(report['mismatches'], 0)

    def test_output_over_the_byte_cap_is_truncated(self):
        writes = self.max_bytes // CAP_WRITE_BYTES
        report = self.run_budget(self.frame_limit, writes, CAP_WRITE_BYTES, 1, 1)
        self.assertLessEqual(report['frames'], self.frame_limit)
        self.assertEqual(report['sent'], self.max_bytes)
        self.assertEqual(report['dropped'], 1)
        self.assertEqual(report['mismatches'], 0)

    def test_minimum_valid_frame_budget_delivers_16k_plus_one(self):
        writes = self.chunk_bytes + 1
        self.assertGreater(writes, self.min_frame_limit)
        report = self.run_budget(
            self.min_frame_limit, writes, 1, 0, 0,
        )
        self.assertLessEqual(report['frames'], self.min_frame_limit)
        self.assertEqual(report['stdout'], writes)
        self.assertEqual(report['sent'], writes)
        self.assertEqual(report['dropped'], 0)
        self.assertEqual(report['stderr'], 0)
        self.assertEqual(report['mismatches'], 0)

    def test_minimum_valid_frame_budget_delivers_the_byte_cap(self):
        writes = self.max_bytes // CAP_WRITE_BYTES
        self.assertGreater(writes, self.min_frame_limit)
        report = self.run_budget(self.min_frame_limit, writes, CAP_WRITE_BYTES, 0, 0)
        self.assertLessEqual(report['frames'], self.min_frame_limit)
        self.assertEqual(report['sent'], self.max_bytes)
        self.assertEqual(report['stdout'], self.max_bytes)
        self.assertEqual(report['dropped'], 0)
        self.assertEqual(report['mismatches'], 0)

    def test_minimum_valid_frame_budget_preserves_both_streams(self):
        writes = self.max_bytes // CAP_WRITE_BYTES - 1
        tail = CAP_WRITE_BYTES - 1
        report = self.run_budget(self.min_frame_limit, writes, CAP_WRITE_BYTES, 1, tail)
        self.assertLessEqual(report['frames'], self.min_frame_limit)
        self.assertEqual(report['sent'], self.max_bytes - 1)
        self.assertEqual(report['stdout'], writes * CAP_WRITE_BYTES)
        self.assertEqual(report['stderr'], tail)
        self.assertEqual(report['dropped'], 0)
        self.assertEqual(report['mismatches'], 0)

    def test_minimum_valid_frame_budget_truncates_above_the_byte_cap(self):
        writes = self.max_bytes // CAP_WRITE_BYTES
        report = self.run_budget(self.min_frame_limit, writes, CAP_WRITE_BYTES, 1, 1)
        self.assertLessEqual(report['frames'], self.min_frame_limit)
        self.assertEqual(report['sent'], self.max_bytes)
        self.assertEqual(report['dropped'], 1)
        self.assertEqual(report['mismatches'], 0)


if __name__ == '__main__':
    unittest.main()
