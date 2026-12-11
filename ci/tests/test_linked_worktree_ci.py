from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from make_fixture import initialize_fixture_repository


ROOT = Path(__file__).resolve().parents[2]
ENGINE = 'tcp://fixture.invalid:1234'


class LinkedWorktreeCiTests(unittest.TestCase):
    def test_gate_fixture_uses_local_repository_when_mounted_link_has_no_common_dir(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            main = root / 'main'
            linked = root / 'linked'
            mounted = root / 'mounted'
            git = initialize_fixture_repository(main)
            committed = subprocess.run(
                [git, '-C', str(main), '-c', 'user.name=Fixture',
                 '-c', 'user.email=fixture@example.test', 'commit', '--allow-empty',
                 '-m', 'fixture'], capture_output=True, text=True)
            self.assertEqual(committed.returncode, 0, committed.stderr)
            added = subprocess.run([git, '-C', str(main), 'worktree', 'add', '--detach',
                                    str(linked)], capture_output=True, text=True)
            self.assertEqual(added.returncode, 0, added.stderr)
            self.assertTrue((linked / '.git').is_file())
            shutil.copytree(linked, mounted)
            main.rename(root / 'unmounted-main')
            broken = subprocess.run([git, '-C', str(mounted), 'rev-parse', '--git-common-dir'],
                                    capture_output=True, text=True)
            self.assertNotEqual(broken.returncode, 0)
            fixture = mounted / 'make-fixture'
            fixture.mkdir()
            gate = fixture / 'tools/ci/gate.py'
            gate.parent.mkdir(parents=True)
            shutil.copyfile(ROOT / 'tools/ci/gate.py', gate)
            reader = gate.with_name('read_dagger_var.py')
            shutil.copyfile(ROOT / 'tools/ci/read_dagger_var.py', reader)
            command = [sys.executable, str(gate), 'lock-path', '--engine', ENGINE]
            failed = subprocess.run(command, cwd=fixture, capture_output=True, text=True)
            self.assertNotEqual(failed.returncode, 0)
            self.assertIn('GitRepositoryUnavailable', failed.stderr)
            initialize_fixture_repository(fixture)
            passed = subprocess.run(command, cwd=fixture, capture_output=True, text=True)
            self.assertEqual(passed.returncode, 0, passed.stderr)
            lock = Path(passed.stdout.strip())
            self.assertEqual(lock.parent, (fixture / '.git').resolve())
            self.assertEqual(lock.suffix, '.lock')
            (fixture / '.env.dagger').write_text('GATE_CARGO_JOBS=2\n')
            settings = subprocess.run(
                [sys.executable, str(reader), 'GATE_CARGO_JOBS', '.env.dagger'],
                cwd=fixture, capture_output=True, text=True)
            self.assertEqual(settings.returncode, 0, settings.stderr)
            self.assertEqual(settings.stdout.strip(), '2')


if __name__ == '__main__':
    unittest.main()
