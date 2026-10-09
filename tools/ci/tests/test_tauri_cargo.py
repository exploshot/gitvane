import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parents[1] / 'tauri-cargo.sh'


class TauriCargoRunnerTests(unittest.TestCase):
    def test_runner_resolves_symlinked_workspace_and_preserves_arguments_and_status(self):
        with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory() as aliases:
            root = Path(temporary)
            scripts = root / 'tools' / 'ci'
            scripts.mkdir(parents=True)
            runner = scripts / RUNNER.name
            shutil.copyfile(RUNNER, runner)
            alias = Path(aliases) / 'workspace'
            alias.symlink_to(root, target_is_directory=True)
            self.assertTrue(alias.is_symlink())
            binary = root / 'bin'
            binary.mkdir()
            python = binary / 'python3'
            python.write_text(f'#!{sys.executable}\n' +
                              'import json, os, pathlib, sys\n' +
                              'pathlib.Path(os.environ["CAPTURE"]).write_text(json.dumps([os.getcwd(), sys.argv[1:]]))\n' +
                              'sys.exit(int(os.environ["RESULT"]))\n')
            python.chmod(0o700)
            capture = root / 'capture.json'
            arguments = ['build', '--manifest-path', 'src-tauri/Cargo.toml',
                         '--features', 'tauri/custom-protocol,mcp-bridge', '--target',
                         'aarch64-unknown-linux-gnu', '--config', 'value with spaces']
            for code in [0, 17]:
                result = subprocess.run(['/bin/sh', str(alias / 'tools' / 'ci' / RUNNER.name), *arguments],
                                        cwd=alias.parent,
                                        env={**os.environ, 'PATH': str(binary) + os.pathsep + os.environ['PATH'],
                                             'CAPTURE': str(capture), 'RESULT': str(code)},
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, code, result.stderr)
                cwd, forwarded = json.loads(capture.read_text())
                self.assertEqual(Path(cwd), root.resolve())
                self.assertEqual(forwarded, [str(root.resolve() / 'tools/ci/cargo_snapshot.py'), *arguments])
