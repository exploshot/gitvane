import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class CliBuildMakeTests(unittest.TestCase):
    def invoke(self, status=0, complete_sdk=True):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
        sdk = root / 'SDK with spaces'
        for name in ['usr/include/stdio.h', 'usr/lib/libSystem.tbd']:
            path = sdk / name
            path.parent.mkdir(parents=True, exist_ok=True)
            if complete_sdk:
                path.touch()
        binary = root / 'bin'
        binary.mkdir()
        nix = binary / 'nix'
        nix.write_text('#!/bin/sh\nexit 99\n')
        nix.chmod(0o700)
        capture = root / 'arguments.json'
        lock = root / 'gate.lock'
        exporter = root / 'dagger-fixture'
        exporter.write_text(f'#!{sys.executable}\n' +
                            'import json, os, pathlib, sys\n' +
                            'assert pathlib.Path(os.environ["LOCK"]).is_dir()\n' +
                            'pathlib.Path(os.environ["CAPTURE"]).write_text(json.dumps(sys.argv[1:]))\n' +
                            'target = next(arg.removeprefix("--path=") for arg in sys.argv if arg.startswith("--path="))\n' +
                            'pathlib.Path(target).write_bytes(b"new fixture binary")\n' +
                            'sys.exit(int(os.environ["RESULT"]))\n')
        exporter.chmod(0o700)
        artifact = root / 'dist/cli/aarch64-apple-darwin/gv'
        artifact.parent.mkdir(parents=True)
        artifact.write_bytes(b'previous')
        result = subprocess.run(['make', 'build-cli', f'DAGGER_RUN={exporter}',
                                 'DAGGER_ENGINE=tcp://fixture.invalid:1234',
                                 f'GATE_LOCK={lock}', f'MACOS_SDK={sdk}'],
                                cwd=root, env={**os.environ, 'CAPTURE': str(capture),
                                               'RESULT': str(status), 'LOCK': str(lock),
                                               'PATH': str(binary) + os.pathsep + os.environ['PATH']},
                                capture_output=True, text=True)
        self.assertFalse(lock.exists(), result.stderr)
        self.assertEqual(list(artifact.parent.iterdir()), [artifact])
        return result, capture, artifact, sdk

    def test_export_uses_sdk_and_publishes_executable(self):
        result, capture, artifact, sdk = self.invoke()
        self.assertEqual(result.returncode, 0, result.stderr)
        arguments = json.loads(capture.read_text())
        self.assertTrue(arguments)
        self.assertEqual(arguments[0], 'cli-build')
        self.assertIn(f'--macos-sdk={sdk}', arguments)
        self.assertEqual(artifact.read_bytes(), b'new fixture binary')
        self.assertTrue(os.access(artifact, os.X_OK))

    def test_failed_export_preserves_previous_binary(self):
        result, capture, artifact, _ = self.invoke(status=21)
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(capture.exists())
        self.assertEqual(artifact.read_bytes(), b'previous')

    def test_incomplete_sdk_never_dispatches(self):
        result, capture, artifact, _ = self.invoke(complete_sdk=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(capture.exists())
        self.assertEqual(artifact.read_bytes(), b'previous')
