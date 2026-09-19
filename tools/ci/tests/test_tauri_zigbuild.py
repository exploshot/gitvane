import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parents[1] / 'tauri-zigbuild.sh'


class TauriZigbuildRunnerTests(unittest.TestCase):
    def runner_fixture(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            scripts = root / 'tools' / 'ci'
            scripts.mkdir(parents=True)
            runner = scripts / RUNNER.name
            shutil.copyfile(RUNNER, runner)
            binary = root / 'bin'
            binary.mkdir()
            cargo = binary / 'cargo'
            cargo.write_text(f'#!{sys.executable}\n' +
                             'import json, os, pathlib, sys\n' +
                             'pathlib.Path(os.environ["CAPTURE"]).write_text(json.dumps([os.getcwd(), sys.argv[1:]]))\n' +
                             'sys.exit(int(os.environ["RESULT"]))\n')
            cargo.chmod(0o700)
            capture = root / 'capture.json'
            yield root, runner, capture, binary

    def test_runner_replaces_tauri_build_with_zigbuild_and_preserves_cargo_arguments(self):
        for root, runner, capture, binary in self.runner_fixture():
            arguments = ['build', '--target', 'aarch64-apple-darwin', '--locked',
                         '--manifest-path', '/src/src-tauri/Cargo.toml', '--features',
                         'mcp-bridge', '--config', 'resource configuration']
            for code in [0, 17]:
                result = subprocess.run(['/bin/sh', str(runner), *arguments], cwd=root.parent,
                                        env={**os.environ, 'PATH': str(binary) + os.pathsep + os.environ['PATH'],
                                             'CAPTURE': str(capture), 'RESULT': str(code)},
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, code, result.stderr)
                cwd, forwarded = json.loads(capture.read_text())
                self.assertEqual(Path(cwd), root.resolve())
                self.assertEqual(forwarded, ['zigbuild', *arguments[1:]])

    def test_runner_rejects_non_build_commands_without_starting_cargo(self):
        for root, runner, capture, binary in self.runner_fixture():
            for arguments in [[], ['check', '--locked']]:
                result = subprocess.run(['/bin/sh', str(runner), *arguments], cwd=root.parent,
                                        env={**os.environ, 'PATH': str(binary) + os.pathsep + os.environ['PATH'],
                                             'CAPTURE': str(capture), 'RESULT': '0'},
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn('requires the build command', result.stderr)
                self.assertFalse(capture.exists())
