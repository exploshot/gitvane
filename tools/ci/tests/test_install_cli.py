import errno
from pathlib import Path
import fcntl
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

INPUTS = (
    'tools/ci/install_cli.py',
)


sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import install_cli


GV_SCHEMA = 16


def binary_text(version: str, name: str) -> str:
    if name != 'gv':
        return f'{version}:{name}'
    return f'#!/bin/sh\nprintf "%s\\n" "{version}:gv schema {GV_SCHEMA}"\n'


class InstallCliTests(unittest.TestCase):
    def pair(self, directory: Path, version: str) -> None:
        directory.mkdir(parents=True, exist_ok=True)
        for name in install_cli.BINARIES:
            binary = directory / name
            binary.write_text(binary_text(version, name))
            binary.chmod(0o700)

    def cross_volume_replace(self, release_root: Path):
        real_replace = os.replace
        rejected = []

        def replace(origin, target):
            source_on_release = Path(origin).parent.resolve().is_relative_to(release_root)
            target_on_release = Path(target).parent.resolve().is_relative_to(release_root)
            if source_on_release != target_on_release:
                rejected.append((Path(origin), Path(target)))
                raise OSError(errno.EXDEV, os.strerror(errno.EXDEV))
            return real_replace(origin, target)

        return replace, rejected

    def test_bundle_schema_file_replaces_executing_the_binary(self):
        with tempfile.TemporaryDirectory() as temporary:
            build = Path(temporary) / 'build'
            self.pair(build, 'foreign')
            (build / 'gv').write_text('not executable on this host')
            (build / 'gv').chmod(0o700)
            (build / install_cli.SCHEMA_FILE).write_text(f'{GV_SCHEMA}\n')

            install_cli.install(build, Path(temporary) / 'dist')

            releases = Path(temporary) / 'dist' / install_cli.RELEASES
            recorded = (releases / install_cli.CURRENT / install_cli.SCHEMA_FILE).read_text()
            self.assertEqual(recorded, f'{GV_SCHEMA}\n')

    def test_invalid_bundle_schema_file_is_refused(self):
        with tempfile.TemporaryDirectory() as temporary:
            build = Path(temporary) / 'build'
            self.pair(build, 'foreign')
            (build / install_cli.SCHEMA_FILE).write_text('\n')

            with self.assertRaises(ValueError):
                install_cli.install(build, Path(temporary) / 'dist')

    def test_release_layout_source_installs_its_current_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'dist'
            destination = root / 'bin'
            self.pair(root / 'build', 'built')
            install_cli.install(root / 'build', source)
            self.assertTrue((source / 'gv').is_symlink())

            install_cli.install(source, destination)

            self.assertEqual(os.readlink(destination / 'gv'),
                             f'{install_cli.RELEASES}/{install_cli.LAUNCHER}')
            self.assertEqual((destination / install_cli.RELEASES / install_cli.CURRENT / 'gv').read_text(),
                             binary_text('built', 'gv'))
            self.assertEqual((destination / 'gitvane-structural-helper').read_text(),
                             binary_text('built', 'gitvane-structural-helper'))

    def test_release_layout_source_without_current_release_is_refused(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'dist'
            self.pair(root / 'build', 'built')
            install_cli.install(root / 'build', source)
            (source / install_cli.RELEASES / install_cli.CURRENT).unlink()

            with self.assertRaises(ValueError):
                install_cli.install(source, root / 'bin')

    def test_existing_launcher_is_upgraded(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(source, 'first')
            install_cli.install(source, destination)
            launcher = destination / install_cli.RELEASES / install_cli.LAUNCHER
            launcher.write_text('#!/usr/bin/env python3\nimport fcntl\n')
            self.pair(source, 'second')

            install_cli.install(source, destination)

            self.assertEqual(launcher.read_text(), binary_text('second', 'gv'))
            self.assertEqual((destination / install_cli.RELEASES / install_cli.CURRENT / 'gv').read_text(),
                             binary_text('second', 'gv'))

    def test_legacy_executable_and_helper_move_together(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(source, 'new')
            self.pair(destination, 'legacy')
            old_inode = (destination / 'gv').stat().st_ino

            install_cli.install(source, destination)

            releases = destination / install_cli.RELEASES
            previous = (releases / install_cli.PREVIOUS).resolve()
            self.assertEqual((previous / 'gv').stat().st_ino, old_inode)
            self.assertEqual((previous / 'gv').read_text(), binary_text('legacy', 'gv'))
            self.assertEqual(
                (previous / 'gitvane-structural-helper').read_text(),
                binary_text('legacy', 'gitvane-structural-helper'),
            )
            self.assertEqual(os.readlink(destination / 'gv'),
                             f'{install_cli.RELEASES}/{install_cli.LAUNCHER}')
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('new', 'gv'))

    def test_legacy_release_is_previous_until_the_next_install_replaces_it(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(destination, 'legacy')
            old_inode = (destination / 'gv').stat().st_ino
            releases = destination / install_cli.RELEASES

            self.pair(source, 'first')
            install_cli.install(source, destination)
            legacy = (releases / install_cli.PREVIOUS).resolve()
            self.assertTrue(legacy.name.startswith('.legacy-'))
            self.assertEqual((legacy / 'gv').stat().st_ino, old_inode)
            self.assertEqual((legacy / 'gitvane-structural-helper').read_text(),
                             binary_text('legacy', 'gitvane-structural-helper'))

            self.pair(source, 'second')
            install_cli.install(source, destination)
            self.assertFalse(legacy.exists())
            first = (releases / install_cli.PREVIOUS).resolve()
            self.assertEqual((first / 'gv').read_text(), binary_text('first', 'gv'))
            self.assertEqual((first / 'gitvane-structural-helper').read_text(),
                             binary_text('first', 'gitvane-structural-helper'))
            self.assertEqual(os.readlink(destination / 'gv'),
                             f'{install_cli.RELEASES}/{install_cli.LAUNCHER}')
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('second', 'gv'))

    def test_symlinked_releases_migrates_legacy_binaries_across_volumes(self):
        with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory() as release_temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(source, 'new')
            self.pair(destination, 'legacy')
            releases = destination / install_cli.RELEASES
            releases.symlink_to(release_temporary, target_is_directory=True)
            replace, rejected = self.cross_volume_replace(releases.resolve())

            with mock.patch.object(install_cli.os, 'replace', side_effect=replace):
                install_cli.install(source, destination)

            self.assertGreater(len(install_cli.BINARIES), 0)
            self.assertEqual(len(rejected), len(install_cli.BINARIES))
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), binary_text('legacy', 'gv'))
            self.assertEqual((releases / install_cli.PREVIOUS / install_cli.HELPER_BINARY).read_text(),
                             binary_text('legacy', install_cli.HELPER_BINARY))
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('new', 'gv'))
            self.assertTrue(all((destination / name).is_symlink() for name in install_cli.BINARIES))

    def test_symlinked_releases_restores_legacy_binaries_across_volumes(self):
        with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory() as release_temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(source, 'new')
            self.pair(destination, 'legacy')
            releases = destination / install_cli.RELEASES
            releases.symlink_to(release_temporary, target_is_directory=True)
            replace, rejected = self.cross_volume_replace(releases.resolve())

            with mock.patch.object(install_cli.os, 'replace', side_effect=replace):
                with mock.patch.object(install_cli, 'swap_launcher', side_effect=RuntimeError('injected failure')):
                    with self.assertRaisesRegex(RuntimeError, 'injected failure'):
                        install_cli.install(source, destination)

            self.assertGreater(len(install_cli.BINARIES), 0)
            self.assertEqual(len(rejected), 2 * len(install_cli.BINARIES))
            self.assertTrue(all(not (destination / name).is_symlink() for name in install_cli.BINARIES))
            self.assertTrue(all((destination / name).read_text() == binary_text('legacy', name)
                                for name in install_cli.BINARIES))
            self.assertEqual(self.store_builds(destination), set())

    def store_builds(self, destination: Path) -> set:
        releases = destination / install_cli.RELEASES
        return {entry.name for entry in releases.iterdir() if entry.is_dir() and not entry.is_symlink()}

    def test_store_holds_only_linked_builds_after_three_installs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            builds = []

            for version in ('first', 'second', 'third'):
                self.pair(source, version)
                install_cli.install(source, destination)
                builds.append((releases / install_cli.CURRENT).resolve().name)

            self.assertEqual(len(set(builds)), 3)
            linked = {os.readlink(releases / install_cli.CURRENT), os.readlink(releases / install_cli.PREVIOUS)}
            self.assertEqual(linked, {builds[2], builds[1]})
            self.assertEqual(self.store_builds(destination), linked)
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('third', 'gv'))
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), binary_text('second', 'gv'))

    def test_relative_releases_path_prunes_idle_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            original = Path.cwd()
            os.chdir(temporary)
            try:
                releases = Path(install_cli.RELEASES)
                current = releases / 'current-build'
                previous = releases / 'previous-build'
                idle = releases / 'idle-build'
                self.pair(current, 'current')
                self.pair(previous, 'previous')
                self.pair(idle, 'idle')
                (releases / install_cli.CURRENT).symlink_to(current.name, target_is_directory=True)
                (releases / install_cli.PREVIOUS).symlink_to(previous.name, target_is_directory=True)

                self.assertEqual(sum(entry.is_dir() and not entry.is_symlink()
                                     for entry in releases.iterdir()), 3)
                with install_cli.prune_releases(releases, releases / install_cli.CURRENT,
                                                releases / install_cli.PREVIOUS):
                    pass

                self.assertFalse(idle.exists())
                self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('current', 'gv'))
                self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), binary_text('previous', 'gv'))
                self.assertEqual(sum(entry.is_dir() and not entry.is_symlink()
                                     for entry in releases.iterdir()), 2)
            finally:
                os.chdir(original)

    def test_symlinked_releases_stage_and_retire_on_release_volume(self):
        with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory() as release_temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            destination.mkdir()
            releases = destination / install_cli.RELEASES
            releases.symlink_to(release_temporary, target_is_directory=True)
            release_root = releases.resolve()
            replacements = []
            backup_directories = []
            real_replace = os.replace
            real_temporary_directory = tempfile.TemporaryDirectory

            def replace(origin, target):
                replacements.append((Path(origin), Path(target)))
                real_replace(origin, target)

            def temporary_directory(*args, **kwargs):
                if kwargs.get('prefix') == install_cli.RETIREMENT_BACKUP_PREFIX:
                    backup_directories.append(Path(kwargs['dir']))
                return real_temporary_directory(*args, **kwargs)

            with mock.patch.object(install_cli.os, 'replace', side_effect=replace):
                with mock.patch.object(install_cli.tempfile, 'TemporaryDirectory', side_effect=temporary_directory):
                    for version in ('first', 'second', 'third'):
                        self.pair(source, version)
                        install_cli.install(source, destination)

            launcher_replacements = [(origin, target) for origin, target in replacements
                                     if target == releases / install_cli.LAUNCHER]
            release_replacements = [(origin, target) for origin, target in replacements
                                    if target.parent.resolve().is_relative_to(release_root)]
            self.assertEqual(len(launcher_replacements), 3)
            self.assertGreaterEqual(len(release_replacements), len(launcher_replacements))
            self.assertTrue(all(origin.parent.resolve().is_relative_to(release_root)
                                for origin, target in release_replacements))
            self.assertEqual(len(backup_directories), 1)
            self.assertTrue(backup_directories[0].resolve().is_relative_to(release_root))
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('third', 'gv'))
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), binary_text('second', 'gv'))
            self.assertEqual(len(self.store_builds(destination)), 2)

    def test_linux_unrelated_unreadable_process_does_not_block_pruning(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.pair(root / 'release', 'current')
            process = root / 'proc' / '123'
            process.mkdir(parents=True)
            (process / 'comm').write_bytes(b'\xffunrelated\n')
            original_stat = Path.stat

            def stat(path, *args, **kwargs):
                if path == process / 'exe':
                    raise PermissionError('unreadable exe')
                return original_stat(path, *args, **kwargs)

            with mock.patch.object(install_cli.sys, 'platform', 'linux'):
                with mock.patch.object(Path, 'stat', stat):
                    self.assertFalse(install_cli.unleased_process_uses_release(
                        root / 'release', root / 'proc'))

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

    def test_relative_link_targets_preserve_linked_builds(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            self.pair(source, 'first')
            install_cli.install(source, destination)
            self.pair(source, 'second')
            install_cli.install(source, destination)
            second = (releases / install_cli.CURRENT).resolve().name
            install_cli.replace_link(releases / install_cli.CURRENT, f'./{second}')
            self.pair(source, 'third')

            install_cli.install(source, destination)

            self.assertTrue((releases / second).is_dir())
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), binary_text('second', 'gv'))
            self.assertEqual((destination / 'gv').read_text(), binary_text('third', 'gv'))
            self.assertEqual(len(self.store_builds(destination)), 2)

    def test_nested_link_target_preserves_its_parent(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            self.pair(source, 'first')
            install_cli.install(source, destination)
            first = (releases / install_cli.CURRENT).resolve()
            self.pair(source, 'second')
            install_cli.install(source, destination)
            second = (releases / install_cli.CURRENT).resolve()
            retained = releases / '.staged-retained'
            retained.mkdir()
            os.replace(second, retained / second.name)
            unlinked = retained / 'unlinked'
            self.pair(unlinked, 'stale')
            install_cli.replace_link(releases / install_cli.CURRENT,
                                     f'{retained.name}/{second.name}')
            self.pair(source, 'third')

            install_cli.install(source, destination)

            self.assertFalse(first.exists())
            self.assertTrue((retained / second.name).is_dir())
            self.assertFalse(unlinked.exists())
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), binary_text('second', 'gv'))
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('third', 'gv'))
            self.assertEqual(len(self.store_builds(destination)), 2)

    def test_direct_nested_release_lease_preserves_its_parent(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            for version in ('first', 'second'):
                self.pair(source, version)
                install_cli.install(source, destination)
            nested = releases / '.staged-direct' / 'build'
            self.pair(nested, 'active')
            descriptor = os.open(nested, os.O_RDONLY | os.O_DIRECTORY)
            try:
                fcntl.flock(descriptor, fcntl.LOCK_SH)
                self.pair(source, 'third')
                install_cli.install(source, destination)
                self.assertTrue((nested / 'gitvane-structural-helper').is_file())
                self.assertEqual(len(self.store_builds(destination)), 3)
            finally:
                os.close(descriptor)
            self.pair(source, 'fourth')
            install_cli.install(source, destination)
            self.assertFalse(nested.exists())
            self.assertEqual(len(self.store_builds(destination)), 2)

    def test_indirect_link_target_preserves_its_parent_and_build(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            for version in ('first', 'second'):
                self.pair(source, version)
                install_cli.install(source, destination)
            first = (releases / install_cli.PREVIOUS).resolve()
            second = (releases / install_cli.CURRENT).resolve()
            parent = releases / '.staged-linked'
            parent.mkdir()
            (parent / 'build').symlink_to(f'../{second.name}', target_is_directory=True)
            self.pair(parent / 'stale', 'stale')
            install_cli.replace_link(releases / install_cli.CURRENT, f'{parent.name}/build')
            self.pair(source, 'third')

            install_cli.install(source, destination)

            self.assertFalse(first.exists())
            self.assertTrue((parent / 'build').is_symlink())
            self.assertFalse((parent / 'stale').exists())
            self.assertEqual((second / 'gv').read_text(), binary_text('second', 'gv'))
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), binary_text('second', 'gv'))
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), binary_text('third', 'gv'))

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

    def test_leftover_temp_directories_and_read_only_trees_are_pruned(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            self.pair(source, 'first')
            install_cli.install(source, destination)
            leftovers = [releases / '.staged-abandoned', releases / '.retired-abandoned',
                         releases / '.legacy-abandoned', releases / ('f' * 64)]
            for leftover in leftovers:
                self.pair(leftover / 'nested', 'stale')
                self.pair(leftover, 'stale')
                (leftover / 'nested').chmod(0)
                leftover.chmod(0)
            present_before = {leftover for leftover in leftovers if leftover.is_dir()}
            self.assertEqual(len(present_before), 4)
            self.assertEqual(present_before, set(leftovers))
            self.pair(source, 'second')

            try:
                install_cli.install(source, destination)
                remaining = self.store_builds(destination)
            finally:
                for leftover in leftovers:
                    if leftover.exists():
                        for path in [leftover, leftover / 'nested']:
                            path.chmod(stat.S_IRWXU)

            self.assertEqual(len(remaining), 2)
            self.assertFalse(any(leftover.exists() for leftover in leftovers))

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

    def test_failed_launcher_swap_keeps_the_previous_launcher(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(source, 'first')
            install_cli.install(source, destination)
            launcher = destination / install_cli.RELEASES / install_cli.LAUNCHER
            launcher_inode = launcher.stat().st_ino
            self.pair(source, 'second')

            replaced = self.install_with_failing_replace(source, destination, install_cli.LAUNCHER)

            self.assertEqual(replaced.count(install_cli.LAUNCHER), 1)
            self.assertIn(install_cli.CURRENT, replaced)
            self.assert_first_install_intact(destination, launcher_inode)

    def test_failed_alias_migration_restores_the_replaced_launcher(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(source, 'first')
            install_cli.install(source, destination)
            old_alias = f'{install_cli.RELEASES}/{install_cli.CURRENT}/gv'
            install_cli.replace_link(destination / 'gv', old_alias)
            launcher = destination / install_cli.RELEASES / install_cli.LAUNCHER
            launcher_inode = launcher.stat().st_ino
            helper = 'gitvane-structural-helper'
            self.pair(source, 'second')

            replaced = self.install_with_failing_replace(source, destination, helper)

            self.assertEqual(replaced.count(helper), 1)
            self.assertLess(replaced.index(install_cli.LAUNCHER), replaced.index(helper))
            self.assertEqual(os.readlink(destination / 'gv'), old_alias)
            self.assertEqual(os.readlink(destination / helper),
                             f'{install_cli.RELEASES}/{install_cli.CURRENT}/{helper}')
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

    def test_partial_post_switch_delete_restores_prior_links(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            for version in ('first', 'second'):
                self.pair(source, version)
                install_cli.install(source, destination)
            current = os.readlink(releases / install_cli.CURRENT)
            previous = os.readlink(releases / install_cli.PREVIOUS)
            self.pair(source, 'third')
            remove = install_cli.remove_tree

            def fail_partway(path):
                if path.name.startswith(install_cli.RETIRED_PREFIX):
                    retired = list(path.iterdir())
                    self.assertEqual(len(retired), 1)
                    install_cli.shutil.rmtree(retired[0])
                    raise OSError('partial cleanup failed')
                remove(path)

            with mock.patch.object(install_cli, 'remove_tree', side_effect=fail_partway):
                with self.assertRaisesRegex(install_cli.RetirementCleanupError,
                                            'partial cleanup failed'):
                    install_cli.install(source, destination)

            self.assertEqual(os.readlink(releases / install_cli.CURRENT), current)
            self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), previous)
            self.assertEqual((destination / 'gv').read_text(), binary_text('second', 'gv'))
            self.assertEqual(self.store_builds(destination), {current, previous})

    def test_partial_retirement_restores_indirect_previous(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            releases = destination / install_cli.RELEASES
            for version in ('first', 'second'):
                self.pair(source, version)
                install_cli.install(source, destination)
            previous_release = (releases / install_cli.PREVIOUS).resolve()
            nested = releases / '.staged-previous'
            nested.mkdir()
            (nested / 'build').symlink_to(f'../{previous_release.name}', target_is_directory=True)
            install_cli.replace_link(releases / install_cli.PREVIOUS,
                                     f'{nested.name}/build')
            prior_current = os.readlink(releases / install_cli.CURRENT)
            prior_previous = os.readlink(releases / install_cli.PREVIOUS)
            self.pair(source, 'third')
            original_replace = os.replace
            retired = []

            def refuse_previous(origin, target):
                if Path(target).parent.name.startswith(install_cli.RETIRED_PREFIX):
                    retired.append(Path(origin).name)
                    if Path(origin).name == previous_release.name:
                        raise PermissionError(f'refused {origin}')
                original_replace(origin, target)

            with mock.patch.object(install_cli.os, 'replace', side_effect=refuse_previous):
                with self.assertRaisesRegex(ValueError, 'cannot prune gv release'):
                    install_cli.install(source, destination)

            self.assertEqual(retired, [nested.name, previous_release.name])
            self.assertTrue((nested / 'build').is_symlink())
            self.assertEqual(os.readlink(releases / install_cli.CURRENT), prior_current)
            self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), prior_previous)
            for name in install_cli.BINARIES:
                self.assertEqual((releases / install_cli.CURRENT / name).read_text(), binary_text('second', name))
                self.assertEqual((releases / install_cli.PREVIOUS / name).read_text(), binary_text('first', name))
            self.assertEqual((destination / 'gv').read_text(), binary_text('second', 'gv'))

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
