import ast
import contextlib
import io
import shutil
import tempfile
import types
import unittest
from pathlib import Path
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[3]
SOURCE = ROOT / 'tools/benchmarks/microvm/guest_filesystem.py'
INPUTS = ('tools/benchmarks/microvm/guest_filesystem.py',)


def fixture():
    tree = ast.parse(SOURCE.read_text())
    tree.body = tree.body[:-2]
    namespace = {}
    exec(compile(tree, str(SOURCE), 'exec'), namespace)
    return types.SimpleNamespace(**namespace), namespace


class GuestFilesystemTests(unittest.TestCase):
    def test_escape_opens_symlink_even_when_direct_traversal_is_refused(self):
        probe, namespace = fixture()
        read_bytes = Path.read_bytes
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            checkout = root / 'checkout'
            checkout.mkdir()
            (checkout / 'README.md').write_bytes(b'host-private')
            worktree = root / 'worktree'
            worktree.mkdir()
            namespace['ROOT'] = worktree

            def read(path):
                if path == worktree / '../checkout/README.md':
                    raise PermissionError(path)
                return read_bytes(path)

            with patch.object(Path, 'read_bytes', read):
                with self.assertRaises(AssertionError):
                    probe.escape()
            self.assertTrue((worktree / 'escape').is_symlink())
            (worktree / 'escape').unlink()
            with patch.object(Path, 'read_bytes', side_effect=PermissionError):
                probe.escape()

    def test_package_install_requires_store_upper_and_leaves_lower_unchanged(self):
        probe, namespace = fixture()
        self.assertEqual(probe.PACKAGE_DIRECTORY.parent, Path('/nix/store'))
        mkdir = Path.mkdir
        for overlay in (False, True):
            with self.subTest(overlay=overlay), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                store = root / 'store'
                store.mkdir()
                upper = root / 'upper' / probe.PACKAGE
                lower = root / 'lower' / probe.PACKAGE
                lower.parent.mkdir()
                sentinel = lower.parent / 'immutable'
                sentinel.write_bytes(b'lower-image')
                source = root / f'{probe.PACKAGE}.py'
                source.write_text(f'NAME = "{probe.PACKAGE}"\nVALUE = "installed"\n')
                package = store / probe.PACKAGE
                namespace.update(PACKAGE_SOURCE=source, PACKAGE_DIRECTORY=package,
                                 PACKAGE_TARGET=package / source.name,
                                 PACKAGE_UPPER=upper, PACKAGE_LOWER=lower)

                def create(path, *args, **kwargs):
                    if path == package and overlay:
                        mkdir(upper, parents=True)
                        package.symlink_to(upper, target_is_directory=True)
                    else:
                        mkdir(path, *args, **kwargs)

                module = types.SimpleNamespace(NAME=probe.PACKAGE, VALUE='installed')
                with patch.object(Path, 'mkdir', create), patch.dict(
                        probe.sys.modules, {probe.PACKAGE: module}):
                    with patch.object(probe.os, 'sync'), patch.object(probe.sys, 'path', []):
                        with contextlib.redirect_stdout(io.StringIO()):
                            if overlay:
                                probe.install()
                                self.assertEqual((upper / source.name).read_bytes(), source.read_bytes())
                            else:
                                with self.assertRaises((AssertionError, FileNotFoundError)):
                                    probe.install()
                self.assertEqual(sentinel.read_bytes(), b'lower-image')
                self.assertFalse(lower.exists())
                if overlay:
                    shutil.rmtree(upper)
                    with contextlib.redirect_stdout(io.StringIO()):
                        probe.check_absent()
