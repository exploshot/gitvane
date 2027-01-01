import json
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
BUDGETED = ('gitvane-gpui', 'gitvane-cli', 'gitvane-daemon')
TOKENS = ('import os; flags=os.environ.get("CARGO_MAKEFLAGS", ""); '
          'print(len(os.read(int(flags.split("auth=")[1].split(",")[0]), 64)) if "auth=" in flags else "shared")')


class ReleaseRustcTests(unittest.TestCase):
    def run_wrapper(self, package, threads, crate='sample', crate_type='lib'):
        with tempfile.TemporaryDirectory() as directory:
            environment = {**os.environ, 'CARGO_PKG_NAME': package, 'CARGO_MAKEFLAGS': '',
                           release_rustc.THREADS_VARIABLE: json.dumps(threads),
                           release_rustc.LOCK_VARIABLE: str(Path(directory) / 'lock')}
            return subprocess.run([WRAPPER, sys.executable, '-c', TOKENS, '--crate-name', crate, '--crate-type', crate_type],
                                  env=environment, text=True, capture_output=True, timeout=60)

    def test_each_heavy_crate_gets_its_own_jobserver_with_the_threads_of_its_package(self):
        threads = dict(zip(BUDGETED, (2, 4, 5), strict=True))
        for package, count in threads.items():
            with self.subTest(package=package):
                self.assertEqual(self.run_wrapper(package, threads).stdout.strip(), str(count - 1))

    def test_a_program_takes_its_own_budget_and_the_library_keeps_the_package_one(self):
        threads = {'gitvane-gpui': 2, 'gitvane-gpui/bin': 4}
        for crate_type, count in (('lib', 2), ('bin', 4)):
            with self.subTest(crate_type=crate_type):
                ran = self.run_wrapper('gitvane-gpui', threads, crate_type=crate_type)
                self.assertEqual(ran.stdout.strip(), str(count - 1))

    def test_other_crates_and_cargo_probes_keep_the_cargo_jobserver(self):
        threads = {'gitvane-gpui': 2}
        self.assertEqual(self.run_wrapper('serde', threads).stdout.strip(), 'shared')
        self.assertEqual(self.run_wrapper('gitvane-gpui', threads, '___').stdout.strip(), 'shared')

    def test_no_thread_is_refused(self):
        self.assertNotEqual(self.run_wrapper('gitvane-gpui', {'gitvane-gpui': 0}).returncode, 0)


if __name__ == '__main__':
    unittest.main()
