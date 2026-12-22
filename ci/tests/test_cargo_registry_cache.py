import ast
import fcntl
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'ci/src/index.ts'
LOCK_FILES = ('.package-cache', '.package-cache-mutate')
LOCK_PROBE = '''
import fcntl
import sys

with open(sys.argv[1], 'a+') as lock:
    mode = fcntl.LOCK_SH if sys.argv[2] == 'shared' else fcntl.LOCK_EX
    try:
        fcntl.flock(lock, mode | fcntl.LOCK_NB)
    except BlockingIOError:
        print('blocked')
    else:
        print('acquired')
'''


class CargoRegistryCache(unittest.TestCase):
    def test_shared_cargo_locks_preserve_inodes_and_coordinate_processes(self):
        declaration = re.search(r'^const CARGO_CACHE_LOCK_LINKS = (\[.*\])$', SOURCE.read_text(), re.M)
        self.assertIsNotNone(declaration)
        setup = ast.literal_eval(declaration.group(1))
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            registry = root / 'registry'
            registry.mkdir()
            homes = (root / 'cargo home one', root / 'cargo home two')
            for home in homes:
                home.mkdir()
                (home / 'registry').symlink_to(registry, target_is_directory=True)
                for name in LOCK_FILES:
                    (home / name).write_text('container-local lock')
                subprocess.run(setup, env=dict(os.environ, CARGO_HOME=str(home)), check=True)
            for name in LOCK_FILES:
                (registry / name).write_text('shared lock')
            locks = list(registry.iterdir())
            self.assertEqual(len(locks), len(LOCK_FILES))
            for lock in locks:
                inode = lock.stat().st_ino
                for home in homes:
                    subprocess.run(setup, env=dict(os.environ, CARGO_HOME=str(home)), check=True)
                    self.assertTrue((home / lock.name).is_symlink())
                    self.assertTrue((home / lock.name).samefile(lock))
                self.assertEqual(lock.stat().st_ino, inode)
                self.assertEqual(lock.read_text(), 'shared lock')
                with (homes[0] / lock.name).open('a+') as held:
                    fcntl.flock(held, fcntl.LOCK_EX)
                    self.assert_lock_probe(homes[1] / lock.name, 'exclusive', 'blocked')
                    self.assert_lock_probe(homes[1] / lock.name, 'shared', 'blocked')
                self.assert_lock_probe(homes[1] / lock.name, 'exclusive', 'acquired')
            with (homes[0] / '.package-cache-mutate').open('a+') as held:
                fcntl.flock(held, fcntl.LOCK_SH)
                self.assert_lock_probe(homes[1] / '.package-cache-mutate', 'shared', 'acquired')
                self.assert_lock_probe(homes[1] / '.package-cache-mutate', 'exclusive', 'blocked')
                self.assert_lock_probe(homes[1] / '.package-cache', 'exclusive', 'acquired')

    def assert_lock_probe(self, path, mode, expected):
        result = subprocess.run([sys.executable, '-c', LOCK_PROBE, str(path), mode],
                                check=True, capture_output=True, text=True, timeout=10)
        self.assertEqual(result.stdout.strip(), expected)


if __name__ == '__main__':
    unittest.main()
