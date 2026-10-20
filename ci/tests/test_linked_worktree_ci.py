import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from make_fixture import initialize_fixture_repository
import test_tauri_bundle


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
            shutil.copyfile(ROOT / 'Makefile', mounted / 'Makefile')
            (mounted / 'tools/ci').mkdir(parents=True)
            shutil.copyfile(ROOT / 'tools/ci/gate.py', mounted / 'tools/ci/gate.py')
            shutil.copyfile(ROOT / 'tools/ci/read_dagger_var.py',
                            mounted / 'tools/ci/read_dagger_var.py')
            environment = os.environ.copy()
            real_git = environment.get('NGG_GIT_REAL_BIN')
            if real_git is not None:
                environment['PATH'] = str(Path(real_git).parent) + os.pathsep + environment['PATH']
            bundle_root = mounted / 'bundle-fixture'
            bundle_root.mkdir()
            target = 'x86_64-unknown-linux-gnu'
            with (
                patch.dict(os.environ, environment),
                patch.object(test_tauri_bundle, 'ROOT', mounted),
            ):
                binary, capture, _, lock, destination, _ = (
                    test_tauri_bundle.TauriBundleMakeTests().prepare_fixture(
                        bundle_root, target, True))
            command = ['make', 'tauri-bundle', f'DAGGER_ENGINE={ENGINE}',
                       f'TAURI_BUNDLE_TARGET={target}']
            environment['PATH'] = str(bundle_root / 'bin') + os.pathsep + environment['PATH']
            environment['LOCK'] = str(lock)
            environment['CAPTURE'] = str(capture)
            environment['RESULT'] = '0'
            passed = subprocess.run(command, cwd=bundle_root, env=environment,
                                    capture_output=True, text=True)
            self.assertEqual(passed.returncode, 0, passed.stderr)
            self.assertTrue(lock.is_file())
            self.assertIn('tauri-linux-bundle', capture.read_text())
            self.assertNotEqual((destination / 'source-revision.txt').read_text(),
                                'previous revision\n')
            shutil.rmtree(bundle_root / '.git')
            failed = subprocess.run(command, cwd=bundle_root, env=environment,
                                    capture_output=True, text=True)
            self.assertNotEqual(failed.returncode, 0)
            self.assertIn('GitRepositoryUnavailable', failed.stderr)


if __name__ == '__main__':
    unittest.main()
