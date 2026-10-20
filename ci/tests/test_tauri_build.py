import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from make_fixture import fixture_gate_lock, initialize_fixture_repository, install_dagger_fixture

ROOT = Path(__file__).resolve().parents[2]


class TauriBuildMakeTests(unittest.TestCase):
    def invoke(self, target, qa, status=0):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        initialize_fixture_repository(root)
        shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
        gate = root / 'tools/ci/gate.py'
        gate.parent.mkdir(parents=True)
        shutil.copyfile(ROOT / 'tools/ci/gate.py', gate)
        shutil.copyfile(ROOT / 'tools/ci/read_dagger_var.py', gate.with_name('read_dagger_var.py'))
        binary = root / 'bin'
        binary.mkdir()
        nix = binary / 'nix'
        nix.write_text('#!/bin/sh\ntest "$1" = develop && test "$2" = --command || exit 99\nshift 2\nexec "$@"\n')
        nix.chmod(0o700)
        capture = root / 'arguments.json'
        exporter = root / 'dagger-fixture'
        exporter.write_text(f'#!{sys.executable}\n' +
                            'import json, os, pathlib, sys\n' +
                            'assert pathlib.Path(os.environ["LOCK"]).is_file(), "build dispatched without gate ownership"\n' +
                            'pathlib.Path(os.environ["CAPTURE"]).write_text(json.dumps(sys.argv[1:]))\n' +
                            'sys.exit(int(os.environ["RESULT"]))\n')
        exporter.chmod(0o700)
        install_dagger_fixture(binary, exporter)
        lock = fixture_gate_lock(root, 'tcp://fixture.invalid:1234')
        evidence = root / '.git/gate.evidence.lock'
        result = subprocess.run(['make', 'tauri-build',
                                 'DAGGER_ENGINE=tcp://fixture.invalid:1234',
                                 f'TAURI_TARGET={target}', f'TAURI_QA_MCP={qa}'],
                                cwd=root, env={**os.environ, 'CAPTURE': str(capture), 'RESULT': str(status),
                                               'LOCK': str(lock),
                                               'PATH': str(binary) + os.pathsep + os.environ['PATH']},
                                capture_output=True, text=True)
        self.assertTrue(lock.is_file(), result.stderr)
        self.assertTrue(evidence.is_file(), result.stderr)
        return result, json.loads(capture.read_text()) if capture.exists() else None

    def test_release_and_explicit_qa_export_separately_and_propagate_failure(self):
        for qa, variant in [('false', 'release'), ('true', 'qa-mcp')]:
            result, args = self.invoke('aarch64-unknown-linux-gnu', qa)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f'--qa-mcp={qa}', args)
            self.assertIn(f'--path=dist/tauri/aarch64-unknown-linux-gnu/{variant}', args)
        failed, args = self.invoke('aarch64-unknown-linux-gnu', 'true', 21)
        self.assertNotEqual(failed.returncode, 0)
        self.assertIsNotNone(args)

    def test_invalid_target_or_mode_never_dispatches_a_build(self):
        for target, qa, reason in [('aarch64-apple-darwin', 'false', 'Unsupported native Tauri target'),
                                   ('aarch64-unknown-linux-gnu', 'yes', 'TAURI_QA_MCP must be true or false')]:
            result, args = self.invoke(target, qa)
            self.assertNotEqual(result.returncode, 0)
            self.assertIsNone(args)
            self.assertIn(reason, result.stderr)
