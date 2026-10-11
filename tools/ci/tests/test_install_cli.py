from pathlib import Path
import sys
import tempfile
import unittest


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

    def test_older_releases_keep_their_helper_after_multiple_installs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'
            destination = root / 'bin'
            self.pair(destination, 'legacy')
            old_inode = (destination / 'gv').stat().st_ino
            releases = destination / install_cli.RELEASES
            retained = []

            for version in ('first', 'second', 'third'):
                self.pair(source, version)
                install_cli.install(source, destination)
                retained.append((releases / install_cli.CURRENT).resolve())

            legacy = next(path for path in releases.iterdir() if path.name.startswith('.legacy-'))
            self.assertEqual((legacy / 'gv').stat().st_ino, old_inode)
            self.assertEqual((legacy / 'gitvane-structural-helper').read_text(),
                             'legacy:gitvane-structural-helper')
            self.assertEqual(len(retained), 3)
            for version, release in zip(('first', 'second', 'third'), retained):
                with self.subTest(version=version):
                    self.assertEqual((release / 'gv').read_text(), f'{version}:gv')
                    self.assertEqual((release / 'gitvane-structural-helper').read_text(),
                                     f'{version}:gitvane-structural-helper')
            running_binary = retained[0] / 'gv'
            self.assertEqual(running_binary.resolve().parent, retained[0])
            self.assertEqual((running_binary.resolve().parent / 'gitvane-structural-helper').read_text(),
                             'first:gitvane-structural-helper')
            self.assertEqual((destination / 'gv').resolve().parent, retained[-1])


if __name__ == '__main__':
    unittest.main()
