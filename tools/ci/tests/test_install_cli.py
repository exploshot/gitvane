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


class InstallCliTests(unittest.TestCase):
    def pair(self, directory: Path, version: str) -> None:
        directory.mkdir(parents=True, exist_ok=True)
        for name in install_cli.BINARIES:
            binary = directory / name
            binary.write_text(f'{version}:{name}')
            binary.chmod(0o700)

    def test_release_layout_source_installs_its_current_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'dist'
            destination = root / 'bin'
            self.pair(root / 'build', 'built')
            install_cli.install(root / 'build', source)
            self.assertTrue((source / 'gv').is_symlink())

            install_cli.install(source, destination)

            self.assertEqual((destination / 'gv').read_text(), 'built:gv')
            self.assertEqual((destination / 'gitvane-structural-helper').read_text(),
                             'built:gitvane-structural-helper')

    def test_release_layout_source_without_current_release_is_refused(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'dist'
            self.pair(root / 'build', 'built')
            install_cli.install(root / 'build', source)
            (source / install_cli.RELEASES / install_cli.CURRENT).unlink()

            with self.assertRaises(ValueError):
                install_cli.install(source, root / 'bin')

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
            self.assertEqual((previous / 'gv').read_text(), 'legacy:gv')
            self.assertEqual(
                (previous / 'gitvane-structural-helper').read_text(),
                'legacy:gitvane-structural-helper',
            )
            self.assertEqual((destination / 'gv').read_text(), 'new:gv')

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
                             'legacy:gitvane-structural-helper')

            self.pair(source, 'second')
            install_cli.install(source, destination)
            self.assertFalse(legacy.exists())
            first = (releases / install_cli.PREVIOUS).resolve()
            self.assertEqual((first / 'gv').read_text(), 'first:gv')
            self.assertEqual((first / 'gitvane-structural-helper').read_text(),
                             'first:gitvane-structural-helper')
            self.assertEqual((destination / 'gv').resolve().parent,
                             (releases / install_cli.CURRENT).resolve())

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
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), 'third:gv')
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), 'second:gv')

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
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), 'second:gv')
            self.assertEqual((destination / 'gv').read_text(), 'third:gv')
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
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), 'second:gv')
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), 'third:gv')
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
            self.assertEqual((second / 'gv').read_text(), 'second:gv')
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), 'second:gv')
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), 'third:gv')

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
                original_prune(releases, *retained)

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
            leftovers = [releases / '.staged-abandoned', releases / '.legacy-abandoned', releases / ('f' * 64)]
            for leftover in leftovers:
                self.pair(leftover / 'nested', 'stale')
                self.pair(leftover, 'stale')
                (leftover / 'nested').chmod(0)
                leftover.chmod(0)
            present_before = {leftover for leftover in leftovers if leftover.is_dir()}
            self.assertEqual(len(present_before), 3)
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

    def test_failed_final_delete_exits_nonzero_and_restores_prior_links(self):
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
                'def refuse(path):\n'
                '    raise PermissionError("refused " + str(path))\n'
                'install_cli.remove_tree = refuse\n'
                'sys.argv = ["install_cli", sys.argv[1], sys.argv[2]]\n'
                'install_cli.main()\n'
            )

            completed = subprocess.run(
                [sys.executable, '-c', driver, str(source), str(destination)],
                capture_output=True, text=True, check=False,
                cwd=Path(install_cli.__file__).parent,
            )

            self.assertNotEqual(completed.returncode, 0)
            self.assertIn('cannot prune gv release', completed.stderr)
            self.assertEqual(os.readlink(releases / install_cli.CURRENT), prior_current)
            self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), prior_previous)
            self.assertEqual((releases / install_cli.CURRENT / 'gv').read_text(), 'second:gv')
            self.assertEqual((releases / install_cli.PREVIOUS / 'gv').read_text(), 'first:gv')
            self.assertEqual((releases / prior_previous / 'gv').read_text(), 'first:gv')
            self.assertEqual((destination / 'gv').read_text(), 'second:gv')

    def test_partial_final_delete_restores_indirect_previous(self):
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
            original_remove = install_cli.remove_tree

            def partially_delete(path):
                if path == nested:
                    (previous_release / install_cli.BINARIES[0]).unlink()
                    raise PermissionError(f'refused {path}')
                original_remove(path)

            with mock.patch.object(install_cli, 'remove_tree', side_effect=partially_delete):
                with self.assertRaisesRegex(ValueError, 'cannot prune gv release'):
                    install_cli.install(source, destination)

            self.assertEqual(os.readlink(releases / install_cli.CURRENT), prior_current)
            self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), prior_previous)
            for name in install_cli.BINARIES:
                self.assertEqual((releases / install_cli.CURRENT / name).read_text(), f'second:{name}')
                self.assertEqual((releases / install_cli.PREVIOUS / name).read_text(), f'first:{name}')
            self.assertEqual((destination / 'gv').read_text(), 'second:gv')

    def run_refusing(self, source: Path, destination: Path, refused: str):
        driver = (
            'import sys\n'
            'import install_cli\n'
            'remove_tree = install_cli.remove_tree\n'
            'refused = sys.argv[3]\n'
            'def refuse(path):\n'
            '    print("remove " + path.name)\n'
            '    if path.name == refused:\n'
            '        raise PermissionError("refused " + str(path))\n'
            '    remove_tree(path)\n'
            'install_cli.remove_tree = refuse\n'
            'sys.argv = ["install_cli", sys.argv[1], sys.argv[2]]\n'
            'install_cli.main()\n'
        )
        return subprocess.run(
            [sys.executable, '-c', driver, str(source), str(destination), refused],
            capture_output=True, text=True, check=False,
            cwd=Path(install_cli.__file__).parent,
        )

    def test_failed_delete_on_third_install_keeps_prior_links_and_builds(self):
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

            self.assertNotEqual(completed.returncode, 0)
            self.assertIn('cannot prune gv release', completed.stderr)
            self.assertIn(f'remove {stale}', completed.stdout.splitlines())
            self.assertNotIn(f'remove {prior_previous}', completed.stdout.splitlines())
            self.assertEqual(os.readlink(releases / install_cli.CURRENT), prior_current)
            self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), prior_previous)
            for name in install_cli.BINARIES:
                self.assertEqual((releases / prior_current / name).read_text(), f'second:{name}')
                self.assertEqual((releases / prior_previous / name).read_text(), f'first:{name}')
            self.assertEqual((destination / 'gv').read_text(), 'second:gv')

if __name__ == '__main__':
    unittest.main()
