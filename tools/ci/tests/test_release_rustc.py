import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/ci'))
import release_rustc

WRAPPER = ROOT / 'tools/ci/release_rustc.py'
TOKENS = ('import os; flags=os.environ.get("CARGO_MAKEFLAGS", ""); '
          'print(len(os.read(int(flags.split("auth=")[1].split(",")[0]), 64)) if "auth=" in flags else "shared")')


class ReleaseRustcTests(unittest.TestCase):
    def run_wrapper(self, package, threads, crate='sample'):
        with tempfile.TemporaryDirectory() as directory:
            environment = {**os.environ, 'CARGO_PKG_NAME': package, 'CARGO_MAKEFLAGS': '',
                           release_rustc.THREADS_VARIABLE: str(threads),
                           release_rustc.LOCK_VARIABLE: str(Path(directory) / 'lock')}
            return subprocess.run([WRAPPER, sys.executable, '-c', TOKENS, '--crate-name', crate],
                                  env=environment, text=True, capture_output=True, timeout=60)

    def test_a_heavy_crate_gets_its_own_jobserver_with_one_token_less_than_its_threads(self):
        self.assertEqual(len(release_rustc.HEAVY_PACKAGES), 3)
        for package in release_rustc.HEAVY_PACKAGES:
            with self.subTest(package=package):
                self.assertEqual(self.run_wrapper(package, 3).stdout.strip(), '2')

    def test_other_crates_and_cargo_probes_keep_the_cargo_jobserver(self):
        self.assertEqual(self.run_wrapper('serde', 2).stdout.strip(), 'shared')
        self.assertEqual(self.run_wrapper('gitvane-gpui', 2, '___').stdout.strip(), 'shared')

    def test_no_thread_is_refused(self):
        self.assertNotEqual(self.run_wrapper('gitvane-gpui', 0).returncode, 0)


if __name__ == '__main__':
    unittest.main()
