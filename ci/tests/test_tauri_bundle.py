import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest

from make_fixture import fixture_gate_lock, initialize_fixture_repository, install_dagger_fixture

ROOT = Path(__file__).resolve().parents[2]
REVISION = '38cdc59638cdc59638cdc59638cdc59638cdc596'


class TauriBundleMakeTests(unittest.TestCase):
    def prepare_fixture(self, root, target, complete_sdk):
        git_binary = initialize_fixture_repository(root)
        shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
        gate = root / 'tools/ci/gate.py'
        gate.parent.mkdir(parents=True)
        shutil.copyfile(ROOT / 'tools/ci/gate.py', gate)
        shutil.copyfile(ROOT / 'tools/ci/read_dagger_var.py', gate.with_name('read_dagger_var.py'))
        sdk = root / 'sdk'
        (sdk / 'usr/include').mkdir(parents=True)
        (sdk / 'usr/lib').mkdir()
        if complete_sdk:
            (sdk / 'usr/include/stdio.h').write_text('sdk')
            (sdk / 'usr/lib/libSystem.tbd').write_text('sdk')
        binary = root / 'bin'
        binary.mkdir()
        nix = binary / 'nix'
        nix.write_text('#!/bin/sh\ntest "$1" = develop && test "$2" = --command || exit 99\nshift 2\nexec "$@"\n')
        nix.chmod(0o700)
        git = binary / 'git'
        git.write_text(
            '#!/bin/sh\n'
            'if [ "$1" = status ]; then exit 0; fi\n'
            'if [ "$1" = rev-parse ] && [ "$2" = --git-path ]; then echo "$PWD/$3"; exit 0; fi\n'
            f'if [ "$1" = rev-parse ] && [ "$2" = HEAD ]; then echo {REVISION}; exit 0; fi\n'
            'if [ "$#" -eq 2 ] && [ "$1" = rev-parse ] && '
            '[ "$2" = --git-common-dir ]; then '
            f'exec {shlex.quote(git_binary)} "$@"; fi\n'
            'if [ "$#" -eq 3 ] && [ "$1" = rev-parse ] && '
            '[ "$2" = --path-format=absolute ] && '
            '[ "$3" = --git-common-dir ]; then '
            f'exec {shlex.quote(git_binary)} "$@"; fi\n'
            'if [ "$#" -eq 6 ] && [ "$1" = -C ] && '
            '[ "$3" = worktree ] && [ "$4" = list ] && '
            '[ "$5" = --porcelain ] && [ "$6" = -z ]; then '
            f'exec {shlex.quote(git_binary)} "$@"; fi\n'
            'exit 99\n'
        )
        git.chmod(0o700)
        unexpected = subprocess.run([str(git), 'branch', '--list'], cwd=root,
                                    capture_output=True, text=True)
        self.assertEqual(unexpected.returncode, 99, unexpected.stderr)
        capture = root / 'arguments.json'
        exporter = root / 'dagger-fixture'
        exporter.write_text(
            f'#!{sys.executable}\n'
            'import json, os, pathlib, sys\n'
            'assert sys.argv[1:3] == ["-m", "ci"]\n'
            'del sys.argv[1:3]\n'
            'assert pathlib.Path(os.environ["LOCK"]).is_file(), "build dispatched without gate ownership"\n'
            'pathlib.Path(os.environ["CAPTURE"]).write_text(json.dumps(sys.argv[1:]))\n'
            'path = pathlib.Path(next(arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--path=")))\n'
            'path.mkdir()\n'
            'if sys.argv[1] == "tauri-linux-bundle":\n'
            '    (path / "GitVane_0.1.0_arm64.deb").write_bytes(b"deb")\n'
            '    (path / "GitVane_0.1.0_aarch64.AppImage").write_bytes(b"appimage")\n'
            'else:\n'
            '    executable = path / "GitVane.app/Contents/MacOS/ngg"\n'
            '    executable.parent.mkdir(parents=True)\n'
            '    executable.write_bytes(b"mach-o")\n'
            '    executable.chmod(0o700)\n'
            '    helper = executable.parent / "gitvane-structural-helper"\n'
            '    helper.write_bytes(b"helper")\n'
            '    helper.chmod(0o700)\n'
            'revision = next(arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--source-revision="))\n'
            '(path / "source-revision.txt").write_text(revision + "\\n")\n'
            'sys.exit(int(os.environ["RESULT"]))\n'
        )
        exporter.chmod(0o700)
        install_dagger_fixture(binary, exporter)
        lock = fixture_gate_lock(root, 'tcp://fixture.invalid:1234')
        destination = root / 'dist/tauri-bundles' / target
        destination.mkdir(parents=True)
        (destination / 'source-revision.txt').write_text('previous revision\n')
        return binary, capture, exporter, lock, destination, sdk

    def invoke(self, target, status=0, complete_sdk=True):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        binary, capture, exporter, lock, destination, sdk = self.prepare_fixture(
            root, target, complete_sdk)
        result = subprocess.run(
            ['make', 'tauri-bundle',
             'DAGGER_ENGINE=tcp://fixture.invalid:1234',
             f'MACOS_SDK={sdk}', f'TAURI_BUNDLE_TARGET={target}'],
            cwd=root,
            env={**os.environ, 'CAPTURE': str(capture), 'RESULT': str(status),
                 'LOCK': str(lock), 'PATH': str(binary) + os.pathsep + os.environ['PATH']},
            capture_output=True,
            text=True,
        )
        self.assertTrue(lock.is_file(), result.stderr)
        self.assertTrue((root / 'gate.evidence.lock').is_file(), result.stderr)
        return result, json.loads(capture.read_text()) if capture.exists() else None, destination, sdk

    def test_each_target_dispatches_its_bundle_function_with_provenance(self):
        cases = [('aarch64-unknown-linux-gnu', 'tauri-linux-bundle'),
                 ('x86_64-unknown-linux-gnu', 'tauri-linux-bundle'),
                 ('aarch64-apple-darwin', 'tauri-macos-bundle'),
                 ('x86_64-apple-darwin', 'tauri-macos-bundle')]
        self.assertEqual(len(cases), 4)
        for target, function in cases:
            with self.subTest(target=target):
                result, args, destination, sdk = self.invoke(target)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(args[0], function)
                self.assertIn(f'--target={target}', args)
                self.assertIn(f'--source-revision={REVISION}', args)
                self.assertEqual(f'--macos-sdk={sdk}' in args, function == 'tauri-macos-bundle')
                self.assertEqual((destination / 'source-revision.txt').read_text(), f'{REVISION}\n')

    def test_failed_dispatch_preserves_the_previous_bundle(self):
        result, args, destination, _ = self.invoke('x86_64-unknown-linux-gnu', status=21)
        self.assertNotEqual(result.returncode, 0)
        self.assertIsNotNone(args)
        self.assertEqual((destination / 'source-revision.txt').read_text(), 'previous revision\n')

    def test_invalid_target_or_incomplete_sdk_never_dispatches(self):
        cases = [('', True, 'set TAURI_BUNDLE_TARGET'),
                 ('x86_64-pc-windows-msvc', True, 'set TAURI_BUNDLE_TARGET'),
                 ('aarch64-apple-darwin', False, 'set MACOS_SDK')]
        self.assertEqual(len(cases), 3)
        for target, complete_sdk, reason in cases:
            with self.subTest(target=target):
                result, args, _, _ = self.invoke(target, complete_sdk=complete_sdk)
                self.assertNotEqual(result.returncode, 0)
                self.assertIsNone(args)
                self.assertIn(reason, result.stderr)


if __name__ == '__main__':
    unittest.main()
