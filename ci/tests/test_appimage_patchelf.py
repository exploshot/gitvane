import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch

from test_daemon_bundle import elf, identity


ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / 'tools/ci'
SCRIPT = TOOLS / 'appimage_patchelf.py'
SPEC = importlib.util.spec_from_file_location('appimage_patchelf', SCRIPT)
patchelf = importlib.util.module_from_spec(SPEC)
with patch.object(sys, 'path', [str(TOOLS), *sys.path]):
    SPEC.loader.exec_module(patchelf)
    from daemon_bundle import DT_NEEDED, PT_DYNAMIC, PT_INTERP, produce

RPATH = '$ORIGIN'
PATCHED_BYTES = b'patched-rpath'
EXPECTED_TARGET_COUNT = 2
ELF_TYPE_OFFSET = 16
ELF_STATIC_PIE_TYPE = 3


class AppImagePatchelfTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.appdir = self.root / 'GitVane.AppDir'
        self.appdir.mkdir()
        self.source = self.root / 'source'
        self.targets = patchelf.TARGETS
        self.assertEqual(len(self.targets), EXPECTED_TARGET_COUNT)
        for target, (machine, arch) in self.targets.items():
            source = self.source / target
            source.mkdir(parents=True)
            binary = source / patchelf.BINARY_NAME
            data = elf(machine, extra_type=PT_DYNAMIC)
            struct.pack_into('<H', data, ELF_TYPE_OFFSET, ELF_STATIC_PIE_TYPE)
            binary.write_bytes(data)
            binary.chmod(0o755)
            probe = identity() | {'arch': arch}
            produce(source, target, probe['binaryVersion'], json.dumps(probe).encode())
            shutil.copytree(source, self.appdir / patchelf.RESOURCE_BUNDLES / target)

    def invoke(self, arguments):
        def mutate(path, argv):
            self.assertEqual(path, patchelf.SYSTEM_PATCHELF)
            if argv[1] == patchelf.SET_RPATH:
                binary = Path(argv[-1])
                binary.write_bytes(binary.read_bytes() + PATCHED_BYTES)

        with patch.dict(os.environ, {patchelf.APPDIR_VARIABLE: str(self.appdir)}), \
                patch.object(patchelf, 'SOURCE_BUNDLES', self.source), \
                patch.object(sys, 'argv', [str(SCRIPT), *arguments]), \
                patch.object(patchelf.os, 'execv', side_effect=mutate) as delegate:
            patchelf.main()
        return delegate

    def test_prevalidated_static_pie_daemons_keep_original_bytes_and_manifests(self):
        binaries = list((self.appdir / patchelf.RESOURCE_BUNDLES).glob('*/gitvane-daemon'))
        self.assertEqual(len(binaries), EXPECTED_TARGET_COUNT)
        for binary in binaries:
            with self.subTest(target=binary.parent.name):
                before = binary.read_bytes()
                manifest_path = binary.parent / patchelf.MANIFEST_NAME
                manifest_before = manifest_path.read_bytes()
                delegate = self.invoke([patchelf.SET_RPATH, RPATH, str(binary)])
                self.assertEqual(binary.read_bytes(), before)
                self.assertEqual(manifest_path.read_bytes(), manifest_before)
                manifest = json.loads(manifest_before)
                self.assertEqual(manifest['byteLength'], binary.stat().st_size)
                self.assertEqual(manifest['sha256'], hashlib.sha256(binary.read_bytes()).hexdigest())
                delegate.assert_not_called()

    def test_same_basename_outside_daemon_resources_is_patched(self):
        binary = self.appdir / 'usr/bin/gitvane-daemon'
        binary.parent.mkdir(parents=True)
        before = bytes(elf(extra_type=PT_INTERP))
        binary.write_bytes(before)
        arguments = [patchelf.SET_RPATH, RPATH, str(binary)]
        delegate = self.invoke(arguments)
        delegate.assert_called_once_with(patchelf.SYSTEM_PATCHELF,
                                         [patchelf.SYSTEM_PATCHELF, *arguments])
        self.assertEqual(binary.read_bytes(), before + PATCHED_BYTES)

    def test_read_only_patchelf_arguments_are_forwarded_unchanged(self):
        target = next(iter(self.targets))
        binary = self.appdir / patchelf.RESOURCE_BUNDLES / target / patchelf.BINARY_NAME
        arguments = ['--print-rpath', str(binary)]
        delegate = self.invoke(arguments)
        delegate.assert_called_once_with(patchelf.SYSTEM_PATCHELF,
                                         [patchelf.SYSTEM_PATCHELF, *arguments])

    def test_changed_binary_is_rejected_even_if_shipped_manifest_is_refreshed(self):
        target = next(iter(self.targets))
        binary = self.appdir / patchelf.RESOURCE_BUNDLES / target / patchelf.BINARY_NAME
        binary.write_bytes(binary.read_bytes() + PATCHED_BYTES)
        arguments = [patchelf.SET_RPATH, RPATH, str(binary)]
        with self.assertRaisesRegex(ValueError, 'daemon binary changed'):
            self.invoke(arguments)
        manifest_path = binary.parent / patchelf.MANIFEST_NAME
        manifest = json.loads(manifest_path.read_bytes())
        manifest['byteLength'] = binary.stat().st_size
        manifest['sha256'] = hashlib.sha256(binary.read_bytes()).hexdigest()
        manifest_path.write_text(json.dumps(manifest))
        with self.assertRaisesRegex(ValueError, 'daemon manifest changed'):
            self.invoke(arguments)

    def test_missing_manifest_and_symlinked_binary_are_rejected(self):
        target = next(iter(self.targets))
        binary = self.appdir / patchelf.RESOURCE_BUNDLES / target / patchelf.BINARY_NAME
        manifest_path = binary.parent / patchelf.MANIFEST_NAME
        original_manifest = manifest_path.read_bytes()
        manifest_path.unlink()
        arguments = [patchelf.SET_RPATH, RPATH, str(binary)]
        with self.assertRaises(FileNotFoundError):
            self.invoke(arguments)
        manifest_path.write_bytes(original_manifest)
        binary.unlink()
        binary.symlink_to(self.source / target / patchelf.BINARY_NAME)
        with self.assertRaisesRegex(ValueError, 'invalid daemon resource'):
            self.invoke(arguments)

    def test_same_length_binary_changes_are_rejected(self):
        target = next(iter(self.targets))
        binary = self.appdir / patchelf.RESOURCE_BUNDLES / target / patchelf.BINARY_NAME
        before = binary.read_bytes()
        binary.write_bytes(before[:-1] + b'x')
        self.assertEqual(binary.stat().st_size, len(before))
        with self.assertRaisesRegex(ValueError, 'daemon binary changed'):
            self.invoke([patchelf.SET_RPATH, RPATH, str(binary)])

    def test_shared_library_dependencies_are_not_exempted(self):
        target = next(iter(self.targets))
        binary = self.appdir / patchelf.RESOURCE_BUNDLES / target / patchelf.BINARY_NAME
        data = elf(self.targets[target][0], extra_type=PT_DYNAMIC, dynamic_tag=DT_NEEDED)
        binary.write_bytes(data)
        manifest_path = binary.parent / patchelf.MANIFEST_NAME
        manifest = json.loads(manifest_path.read_bytes())
        manifest['byteLength'] = len(data)
        manifest['sha256'] = hashlib.sha256(data).hexdigest()
        manifest_path.write_text(json.dumps(manifest))
        (self.source / target / patchelf.MANIFEST_NAME).write_bytes(manifest_path.read_bytes())
        with self.assertRaisesRegex(ValueError, 'ELF requires a shared library'):
            self.invoke([patchelf.SET_RPATH, RPATH, str(binary)])

    def test_linux_builder_scopes_wrapper_to_its_appdir_and_installs_delegate(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        start = source.index('private linuxTauriBuilder(')
        end = source.index('\n  @func()', start)
        builder = source[start:end]
        self.assertIn(".withEnvVariable('PATCHELF', TAURI_APPIMAGE_PATCHELF)", builder)
        self.assertIn('.withEnvVariable(TAURI_APPIMAGE_APPDIR_VARIABLE, '
                      '`${CARGO_TARGET_PATH}/${target}/${profile}/bundle/appimage/${TAURI_APPIMAGE_APPDIR}`)',
                      builder)
        self.assertIn(".withExec(['chmod', '+x', TAURI_APPIMAGE_PATCHELF])", builder)
        self.assertIn("'file', 'xdg-utils', 'patchelf'", builder)
        self.assertIn(".withEnvVariable('NO_STRIP', 'true')", builder)
        config = json.loads((ROOT / 'src-tauri/tauri.conf.json').read_text())
        self.assertIn(f"const TAURI_APPIMAGE_APPDIR = '{config['productName']}.AppDir'", source)
        self.assertIn(f"const TAURI_APPIMAGE_APPDIR_VARIABLE = '{patchelf.APPDIR_VARIABLE}'", source)
        self.assertIn(f"const TAURI_APPIMAGE_PATCHELF = '/src/{SCRIPT.relative_to(ROOT)}'", source)


if __name__ == '__main__':
    unittest.main()
