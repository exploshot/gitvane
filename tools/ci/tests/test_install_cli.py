from pathlib import Path
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock


sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import install_cli


GV_SCHEMA = 16


def binary_text(version: str, name: str) -> str:
    return f'{version}:{name}'


class InstallCliTests(unittest.TestCase):
    def pair(self, directory: Path, version: str) -> None:
        directory.mkdir(parents=True, exist_ok=True)
        for name in install_cli.BINARIES:
            binary = directory / name
            binary.write_text(binary_text(version, name))
            binary.chmod(0o700)
        (directory / install_cli.SCHEMA_FILE).write_text(f'{GV_SCHEMA}\n')

    def test_bundle_without_valid_schema_file_is_refused_and_kept(self):
        with tempfile.TemporaryDirectory() as temporary:
            build = Path(temporary) / 'build'
            self.pair(build, 'foreign')
            schema = build / install_cli.SCHEMA_FILE

            for text in ('\n', None):
                schema.unlink() if text is None else schema.write_text(text)
                with self.assertRaisesRegex(ValueError, 'database schema'):
                    install_cli.install(build, Path(temporary) / 'dist')
            for name in install_cli.BINARIES:
                self.assertTrue((build / name).is_file())

    def test_lore_helper_is_installed_beside_gv_when_the_build_has_one(self):
        with tempfile.TemporaryDirectory() as temporary:
            build, destination = Path(temporary) / 'build', Path(temporary) / 'bin'
            self.pair(build, 'first')
            install_cli.install(build, destination)
            current = destination / install_cli.RELEASES / install_cli.CURRENT
            self.assertFalse((current / install_cli.LORE_BINARY).exists())
            (build / install_cli.LORE_BINARY).write_text('lore')
            install_cli.install(build, destination)
            self.assertEqual((current / install_cli.LORE_BINARY).read_text(), 'lore')

    def store_builds(self, destination: Path) -> set:
        releases = destination / install_cli.RELEASES
        return {entry.name for entry in releases.iterdir() if entry.is_dir() and not entry.is_symlink()}

    def test_linux_unreadable_gv_process_blocks_pruning(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.pair(root / 'release', 'current')
            process = root / 'proc' / '123'
            process.mkdir(parents=True)
            (process / 'comm').write_text('gv\n')
            original_stat = Path.stat

            def stat(path, *args, **kwargs):
                if path == process / 'exe':
                    raise PermissionError('unreadable exe')
                return original_stat(path, *args, **kwargs)

            with mock.patch.object(install_cli.sys, 'platform', 'linux'):
                with mock.patch.object(Path, 'stat', stat):
                    with self.assertRaisesRegex(ValueError, 'cannot inspect active gv processes'):
                        install_cli.unleased_process_uses_release(root / 'release', root / 'proc')

    def test_install_holds_lock_through_prune(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(source, 'first')
            original_prune = install_cli.prune_releases

            def check_lock(releases, *retained):
                probe = (
                    'import fcntl, sys\n'
                    'with open(sys.argv[1], "a+b") as lock:\n'
                    '    try:\n'
                    '        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)\n'
                    '    except BlockingIOError:\n'
                    '        print("locked")\n'
                    '    else:\n'
                    '        print("unlocked")\n'
                )
                completed = subprocess.run(
                    [sys.executable, '-c', probe, str(releases / install_cli.INSTALL_LOCK)],
                    capture_output=True, text=True, check=True,
                )
                self.assertEqual(completed.stdout.strip(), 'locked')
                return original_prune(releases, *retained)

            with mock.patch.object(install_cli, 'prune_releases', side_effect=check_lock):
                install_cli.install(source, destination)

    def test_a_gv_that_does_not_start_keeps_the_installed_one(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            self.pair(source, 'first')
            install_cli.install(source, destination)
            launcher = releases / install_cli.LAUNCHER
            launcher.unlink()
            launcher.write_text(binary_text('first', 'gv'))
            launcher.chmod(0o700)
            current = os.readlink(releases / install_cli.CURRENT)

            (source / 'gv').write_text('#!/bin/sh\necho refused >&2\nexit 3\n')
            with self.assertRaisesRegex(ValueError, 'did not start.*exit code 3: refused'):
                install_cli.install(source, destination, start=True)
            self.assertEqual(os.readlink(releases / install_cli.CURRENT), current)
            self.assertEqual((destination / 'gv').read_text(), binary_text('first', 'gv'))
            self.assertEqual(self.store_builds(destination), {current})

            (source / 'gv').write_text('#!/bin/sh\nexit 0\n')
            install_cli.install(source, destination, start=True)
            self.assertEqual(os.readlink(launcher), install_cli.LAUNCHER_LINK)
            self.assertNotEqual(os.readlink(releases / install_cli.CURRENT), current)

    def install_with_failing_replace(self, source: Path, destination: Path,
                                     failing: str) -> list:
        replaced = []
        refused = []
        real_replace = os.replace

        def replace(origin, target):
            replaced.append(Path(target).name)
            if Path(target).name == failing and not refused:
                refused.append(target)
                raise OSError(f'refused {target}')
            real_replace(origin, target)

        with mock.patch.object(install_cli.os, 'replace', replace):
            with self.assertRaises(OSError):
                install_cli.install(source, destination)
        self.assertEqual(len(refused), 1)
        return replaced[:replaced.index(failing) + 1]

    def assert_first_install_intact(self, destination: Path, launcher_inode: int) -> None:
        releases = destination / install_cli.RELEASES
        launcher = releases / install_cli.LAUNCHER
        self.assertEqual(launcher.read_text(), binary_text('first', 'gv'))
        self.assertEqual(launcher.stat().st_ino, launcher_inode)
        self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('first', 'gv'))
        self.assertFalse(os.path.lexists(releases / install_cli.PREVIOUS))
        self.assertEqual(len(self.store_builds(destination)), 1)
        self.assertEqual({entry.name for entry in destination.iterdir()},
                         {*install_cli.BINARIES, install_cli.RELEASES})

    def test_failed_release_switch_keeps_the_previous_launcher(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(source, 'first')
            install_cli.install(source, destination)
            launcher = destination / install_cli.RELEASES / install_cli.LAUNCHER
            launcher_inode = launcher.stat().st_ino
            self.pair(source, 'second')

            replaced = self.install_with_failing_replace(source, destination, install_cli.PREVIOUS)

            self.assertEqual(replaced.count(install_cli.PREVIOUS), 1)
            self.assertNotIn(install_cli.LAUNCHER, replaced)
            self.assert_first_install_intact(destination, launcher_inode)

    def test_failed_post_switch_delete_restores_prior_links(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            self.pair(source, 'first')
            install_cli.install(source, destination)
            self.pair(source, 'second')
            install_cli.install(source, destination)
            prior_current = os.readlink(releases / install_cli.CURRENT)
            prior_previous = os.readlink(releases / install_cli.PREVIOUS)
            self.pair(source, 'third')
            driver = (
                'import sys\n'
                'import install_cli\n'
                'remove = install_cli.remove_tree\n'
                'def refuse(path):\n'
                '    if path.name.startswith(install_cli.RETIRED_PREFIX):\n'
                '        raise PermissionError("refused " + str(path))\n'
                '    remove(path)\n'
                'install_cli.remove_tree = refuse\n'
                'sys.argv = ["install_cli", sys.argv[1], sys.argv[2]]\n'
                'install_cli.main()\n'
            )

            completed = subprocess.run(
                [sys.executable, '-c', driver, str(source), str(destination)],
                capture_output=True, text=True, check=False,
                cwd=Path(install_cli.__file__).parent,
            )

            self.assertEqual(completed.returncode, 1, completed.stderr)
            self.assertIn('cannot clean retired gv releases', completed.stderr)
            self.assertTrue((releases / install_cli.CURRENT).is_symlink())
            self.assertEqual(os.readlink(releases / install_cli.CURRENT), prior_current)
            self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), prior_previous)
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('second', 'gv'))
            self.assertEqual((releases / install_cli.CURRENT / 'gitvane-structural-helper').read_text(),
                             binary_text('second', 'gitvane-structural-helper'))
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), binary_text('first', 'gv'))
            self.assertEqual(os.readlink(destination / 'gv'),
                             f'{install_cli.RELEASES}/{install_cli.LAUNCHER}')
            self.assertEqual(len(self.store_builds(destination)), 2)
            install_cli.install(source, destination)
            self.assertEqual(len(self.store_builds(destination)), 2)

    def run_refusing(self, source: Path, destination: Path, refused: str):
        driver = (
            'import os\n'
            'import sys\n'
            'from pathlib import Path\n'
            'import install_cli\n'
            'replace = os.replace\n'
            'refused = sys.argv[3]\n'
            'def refuse(origin, target):\n'
            '    if Path(target).parent.name.startswith(install_cli.RETIRED_PREFIX):\n'
            '        print("retire " + Path(origin).name)\n'
            '        if Path(origin).name == refused:\n'
            '            raise PermissionError("refused " + str(origin))\n'
            '    replace(origin, target)\n'
            'install_cli.os.replace = refuse\n'
            'sys.argv = ["install_cli", sys.argv[1], sys.argv[2]]\n'
            'install_cli.main()\n'
        )
        return subprocess.run(
            [sys.executable, '-c', driver, str(source), str(destination), refused],
            capture_output=True, text=True, check=False,
            cwd=Path(install_cli.__file__).parent,
        )

    def test_failed_retirement_on_third_install_keeps_prior_links_and_builds(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            for version in ('first', 'second'):
                self.pair(source, version)
                install_cli.install(source, destination)
            prior_current = os.readlink(releases / install_cli.CURRENT)
            prior_previous = os.readlink(releases / install_cli.PREVIOUS)
            stale = 'zz-stale'
            self.assertLess(prior_previous, stale)
            (releases / stale).mkdir()
            self.pair(source, 'third')

            completed = self.run_refusing(source, destination, stale)

            retired = completed.stdout.splitlines()
            self.assertNotEqual(completed.returncode, 0)
            self.assertIn('cannot prune gv release', completed.stderr)
            self.assertLess(retired.index(f'retire {prior_previous}'), retired.index(f'retire {stale}'))
            self.assertTrue((releases / stale).is_dir())
            self.assertEqual(os.readlink(releases / install_cli.CURRENT), prior_current)
            self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), prior_previous)
            for name in install_cli.BINARIES:
                self.assertEqual((releases / prior_current / name).read_text(), binary_text('second', name))
                self.assertEqual((releases / prior_previous / name).read_text(), binary_text('first', name))
            self.assertEqual((destination / 'gv').read_text(), binary_text('second', 'gv'))


if __name__ == '__main__':
    unittest.main()
