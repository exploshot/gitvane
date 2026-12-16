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
GUEST_MEMORY_BYTES = 512 * 1024 * 1024
SMALL_GUEST_MEMORY_BYTES = 256 * 1024 * 1024
LARGE_GUEST_MEMORY_BYTES = 8 * 1024 * 1024 * 1024
RESERVE_BYTES = 128 * 1024 * 1024
RESERVE_DIVISOR = 4


class GuestMemoryTests(unittest.TestCase):
    def assert_cgroup_join_before_bundle(self, execute):
        markers = (
            'write(member, pid_text, (size_t)pid_length) == pid_length',
            'if (!joined || setsid() < 0 || setrlimit(RLIMIT_NPROC, &process_limit) != 0)',
            'staged_conflict_bundle_file(bundle_path)',
            'prepare_agent_workspace(task)',
            'protect_staged_conflict_bundle(task, bundle_file,',
        )
        for marker in markers:
            self.assertEqual(execute.count(marker), 1, marker)
        positions = [execute.index(marker) for marker in markers]
        self.assertLess(positions[0], positions[1])
        self.assertLess(positions[1], positions[2])
        self.assertLess(positions[1], positions[3])
        self.assertLess(positions[1], positions[4])

    def test_task_joins_memory_cgroup_before_staged_bundle_verification(self):
        source = SERVICE.read_text()
        start_marker = 'static int execute('
        end_marker = 'static int cleanup_task_cgroup('
        self.assertEqual(source.count(start_marker), 1)
        self.assertEqual(source.count(end_marker), 1)
        execute = source[source.index(start_marker):source.index(end_marker)]
        self.assert_cgroup_join_before_bundle(execute)
        join_start_marker = '        struct rlimit process_limit = {'
        bundle_start_marker = '        const char *bundle_path = NULL;'
        late_join_marker = '        if (task->preview && prepare_preview_workspace() != 0)'
        for marker in (join_start_marker, bundle_start_marker, late_join_marker):
            self.assertEqual(execute.count(marker), 1, marker)
        join_start = execute.index(join_start_marker)
        bundle_start = execute.index(bundle_start_marker)
        late_join = execute.index(late_join_marker)
        self.assertLess(join_start, bundle_start)
        self.assertLess(bundle_start, late_join)
        join_block = execute[join_start:bundle_start]
        prejoin_order = (
            execute[:join_start] + execute[bundle_start:late_join]
            + join_block + execute[late_join:]
        )
        with self.assertRaises(AssertionError):
            self.assert_cgroup_join_before_bundle(prejoin_order)

    def test_task_memory_ceiling_reserves_guest_memory(self):
        compiler = shutil.which('cc')
        self.assertIsNotNone(compiler)
        source = SERVICE.read_text()
        start = source.index('static int task_memory_ceiling(')
        end = source.index('static int execute(', start)
        helper_end = source.index('static uint64_t ack_timeout_ms(', start, end)
        helper = source[start:helper_end]
        definitions = '\n'.join(
            line for line in source.splitlines()
            if line.startswith('#define TASK_MEMORY_')
        )
        self.assertGreater(len(definitions), 0)
        execute = source[end:source.index('int main(', end)]
        self.assertIn('task_memory_ceiling(memory.totalram, memory.mem_unit, &ceiling)', execute)
        self.assertIn('(unsigned long long)ceiling', execute)
        harness = '\n'.join([
            '#include <stdint.h>',
            '#include <stdio.h>',
            '#include <stdlib.h>',
            definitions,
            helper,
            'int main(void) {',
            '    uint64_t ceiling;',
            f'    if (task_memory_ceiling({SMALL_GUEST_MEMORY_BYTES}ULL, 1, &ceiling) != 0) return EXIT_FAILURE;',
            '    printf("%llu\\n", (unsigned long long)ceiling);',
            f'    if (task_memory_ceiling({GUEST_MEMORY_BYTES}ULL, 1, &ceiling) != 0) return EXIT_FAILURE;',
            '    printf("%llu\\n", (unsigned long long)ceiling);',
            f'    if (task_memory_ceiling({LARGE_GUEST_MEMORY_BYTES}ULL, 1, &ceiling) != 0) return EXIT_FAILURE;',
            '    printf("%llu\\n", (unsigned long long)ceiling);',
            f'    if (task_memory_ceiling({RESERVE_BYTES}ULL, 1, &ceiling) == 0) return EXIT_FAILURE;',
            '    if (task_memory_ceiling(1, 0, &ceiling) == 0) return EXIT_FAILURE;',
            '    if (task_memory_ceiling(UINT64_MAX, 2, &ceiling) == 0) return EXIT_FAILURE;',
            '    return EXIT_SUCCESS;',
            '}',
        ])
        with tempfile.TemporaryDirectory() as directory:
            program = Path(directory) / 'task-memory-ceiling'
            built = subprocess.run(
                [compiler, '-std=c11', '-Wall', '-Wextra', '-Werror', '-x', 'c', '-', '-o', str(program)],
                input=harness, text=True, capture_output=True, check=False,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            result = subprocess.run([str(program)], text=True, capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        limits = result.stdout.splitlines()
        self.assertGreater(len(limits), 0)
        self.assertEqual(
            limits,
            [
                str(SMALL_GUEST_MEMORY_BYTES - RESERVE_BYTES),
                str(GUEST_MEMORY_BYTES - GUEST_MEMORY_BYTES // RESERVE_DIVISOR),
                str(LARGE_GUEST_MEMORY_BYTES - LARGE_GUEST_MEMORY_BYTES // RESERVE_DIVISOR),
            ],
        )


if __name__ == '__main__':
    unittest.main()
