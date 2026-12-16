import tempfile
import unittest
from pathlib import Path

from guest_bundle_memory import memory_snapshot, task_group

INPUTS = ()


PAGE_BYTES = 4096
CURRENT_BYTES = 3 * PAGE_BYTES
PEAK_BYTES = 17 * PAGE_BYTES
GROUP_NAME = 'gitvane-task-2138'


class GuestBundleMemoryTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.group = self.root / GROUP_NAME
        self.group.mkdir()
        self.membership = self.root / 'self.cgroup'
        self.membership.write_text(f'0::/{GROUP_NAME}\n')
        (self.group / 'memory.current').write_text(str(CURRENT_BYTES))
        (self.group / 'memory.peak').write_text(str(PEAK_BYTES))
        (self.group / 'memory.stat').write_text(
            f'anon {PAGE_BYTES}\nfile {PAGE_BYTES}\nshmem {PAGE_BYTES}\n'
        )

    def test_probe_uses_the_current_task_cgroup(self):
        self.assertEqual(task_group(self.membership, self.root), self.group)

    def test_probe_rejects_missing_or_ambiguous_task_membership(self):
        rejected = 0
        for content in ('', '0::/\n', '0::/unrelated\n', '0::/../gitvane-task-1\n',
                        '0::/gitvane-task-1\n0::/gitvane-task-2\n'):
            with self.subTest(content=content):
                self.membership.write_text(content)
                with self.assertRaises(ValueError):
                    task_group(self.membership, self.root)
                rejected += 1
        self.assertGreaterEqual(rejected, 5)

    def test_kernel_peak_is_preserved_after_memory_has_been_reclaimed(self):
        measured = memory_snapshot(self.group)
        self.assertEqual(measured['peak_bytes'], PEAK_BYTES)
        self.assertEqual(measured['current_bytes'], CURRENT_BYTES)
        self.assertGreater(measured['peak_bytes'], measured['current_bytes'])
        self.assertEqual(measured['file'], PAGE_BYTES)
        self.assertEqual(measured['shmem'], PAGE_BYTES)

    def test_missing_peak_is_an_error(self):
        (self.group / 'memory.peak').unlink()
        with self.assertRaises(FileNotFoundError):
            memory_snapshot(self.group)

    def test_missing_file_accounting_is_an_error(self):
        (self.group / 'memory.stat').write_text(f'anon {PAGE_BYTES}\nshmem 0\n')
        with self.assertRaises(KeyError):
            memory_snapshot(self.group)

    def test_duplicate_memory_fields_are_rejected(self):
        with (self.group / 'memory.stat').open('a') as output:
            output.write('file 0\n')
        with self.assertRaises(ValueError):
            memory_snapshot(self.group)

    def test_empty_memory_population_is_rejected(self):
        (self.group / 'memory.stat').write_text('anon 0\nfile 0\nshmem 0\n')
        with self.assertRaises(ValueError):
            memory_snapshot(self.group)

    def test_peak_below_current_is_rejected(self):
        (self.group / 'memory.peak').write_text(str(PAGE_BYTES))
        with self.assertRaises(ValueError):
            memory_snapshot(self.group)


if __name__ == '__main__':
    unittest.main()
