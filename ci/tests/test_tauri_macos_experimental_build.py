import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest

from make_fixture import fixture_gate_lock, initialize_fixture_repository, install_dagger_fixture

ROOT = Path(__file__).resolve().parents[2]
REVISION = '22cdc59622cdc59622cdc59622cdc59622cdc596'
TARGET = 'aarch64-apple-darwin'


class TauriMacosExperimentalBuildMakeTests(unittest.TestCase):
    def invoke(self, qa, status=0, complete_sdk=True, executable=True,
               publish_failure=False, restoration_failure=False):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        git_binary = initialize_fixture_repository(root)
        shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
        gate = root / 'tools/ci/gate.py'
        gate.parent.mkdir(parents=True)
        shutil.copyfile(ROOT / 'tools/ci/gate.py', gate)
        shutil.copyfile(ROOT / 'tools/ci/read_dagger_var.py', gate.with_name('read_dagger_var.py'))
        shutil.copyfile(ROOT / 'tools/ci/read_guest_registry.py', gate.with_name('read_guest_registry.py'))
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
        mover = binary / 'mv'
        mover.write_text(
            '#!/bin/sh\n'
            'if [ "${FAIL_PUBLISH:-false}" = true ] && [ "$(basename "$1")" = bundle ]; then exit 41; fi\n'
            'if [ "${FAIL_RESTORE:-false}" = true ] && [ "$(basename "$1")" = previous ]; then exit 42; fi\n'
            'exec /bin/mv "$@"\n'
        )
        mover.chmod(0o700)
        capture = root / 'arguments.json'
        exporter = root / 'dagger-fixture'
        exporter.write_text(
            f'#!{sys.executable}\n'
            'import json, os, pathlib, sys\n'
            'assert pathlib.Path(os.environ["LOCK"]).is_file(), "build dispatched without gate ownership"\n'
            'pathlib.Path(os.environ["CAPTURE"]).write_text(json.dumps(sys.argv[1:]))\n'
            'path = pathlib.Path(next(arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--path=")))\n'
            'path.mkdir()\n'
            '(path / "ngg").write_bytes(b"new Mach-O fixture")\n'
            'if os.environ["EXECUTABLE"] == "true": (path / "ngg").chmod(0o700)\n'
            'revision = next(arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--source-revision="))\n'
            '(path / "source-revision.txt").write_text(revision + "\\n")\n'
            'sys.exit(int(os.environ["RESULT"]))\n'
        )
        exporter.chmod(0o700)
        install_dagger_fixture(binary, exporter)
        lock = fixture_gate_lock(root, 'tcp://fixture.invalid:1234')
        destination = root / 'dist/tauri-experimental' / TARGET / ('qa-mcp' if qa == 'true' else 'release')
        destination.mkdir(parents=True)
        (destination / 'ngg').write_bytes(b'previous')
        (destination / 'source-revision.txt').write_text('previous revision\n')
        result = subprocess.run(
            ['make', 'tauri-macos-experimental-build',
             'DAGGER_ENGINE=tcp://fixture.invalid:1234',
             f'MACOS_SDK={sdk}', f'TAURI_QA_MCP={qa}'],
            cwd=root,
            env={**os.environ, 'CAPTURE': str(capture), 'RESULT': str(status),
                 'EXECUTABLE': str(executable).lower(), 'LOCK': str(lock),
                 'FAIL_PUBLISH': str(publish_failure).lower(),
                 'FAIL_RESTORE': str(restoration_failure).lower(),
                 'PATH': str(binary) + os.pathsep + os.environ['PATH']},
            capture_output=True,
            text=True,
        )
        self.assertTrue(lock.is_file(), result.stderr)
        self.assertTrue((root / 'gate.evidence.lock').is_file(), result.stderr)
        return result, json.loads(capture.read_text()) if capture.exists() else None, destination

    def test_exports_variant_and_commit_provenance_after_a_successful_dispatch(self):
        for qa, variant in [('false', 'release'), ('true', 'qa-mcp')]:
            result, args, destination = self.invoke(qa)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f'--qa-mcp={qa}', args)
            self.assertIn(f'--source-revision={REVISION}', args)
            export_path = Path(next(arg.split('=', 1)[1] for arg in args if arg.startswith('--path=')))
            self.assertEqual(export_path.name, 'artifact')
            self.assertTrue(export_path.parent.name.startswith('.export.'))
            self.assertTrue(export_path.parent.parent.name.startswith('.export.'))
            self.assertEqual(export_path.parent.parent.parent.resolve(), destination.parent.resolve())
            self.assertEqual(destination.parts[-1], variant)
            self.assertEqual((destination / 'ngg').read_bytes(), b'new Mach-O fixture')
            self.assertTrue(os.access(destination / 'ngg', os.X_OK))
            self.assertEqual((destination / 'source-revision.txt').read_text(), f'{REVISION}\n')

    def test_failed_dispatch_preserves_the_previous_artifact(self):
        result, args, destination = self.invoke('true', status=21)
        self.assertNotEqual(result.returncode, 0)
        self.assertIsNotNone(args)
        self.assertEqual((destination / 'ngg').read_bytes(), b'previous')
        self.assertEqual((destination / 'source-revision.txt').read_text(), 'previous revision\n')

    def test_non_executable_export_preserves_the_previous_artifact(self):
        result, args, destination = self.invoke('false', executable=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIsNotNone(args)
        self.assertEqual((destination / 'ngg').read_bytes(), b'previous')
        self.assertEqual((destination / 'source-revision.txt').read_text(), 'previous revision\n')

    def test_failed_final_publication_restores_the_previous_artifact(self):
        result, args, destination = self.invoke('false', publish_failure=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIsNotNone(args)
        self.assertEqual((destination / 'ngg').read_bytes(), b'previous')
        self.assertEqual((destination / 'source-revision.txt').read_text(), 'previous revision\n')

    def test_failed_restoration_retains_the_recovery_artifact(self):
        result, args, destination = self.invoke(
            'true', publish_failure=True, restoration_failure=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIsNotNone(args)
        self.assertFalse(destination.exists())
        recoveries = list(destination.parent.glob('.export.*'))
        self.assertEqual(len(recoveries), 1)
        recovery = recoveries[0]
        self.assertEqual((recovery / 'previous/ngg').read_bytes(), b'previous')
        self.assertEqual(
            (recovery / 'previous/source-revision.txt').read_text(), 'previous revision\n')
        self.assertEqual((recovery / 'bundle/ngg').read_bytes(), b'new Mach-O fixture')
        reported = re.findall(
            r'recovery artifact preserved at ([^;]+); restore it before retrying', result.stderr)
        self.assertEqual(len(reported), 1, result.stderr)
        reported_path = Path(reported[0])
        if not reported_path.is_absolute():
            reported_path = destination.parents[3] / reported_path
        self.assertEqual(reported_path, recovery / 'previous')

    def test_incomplete_sdk_or_invalid_mode_never_dispatches(self):
        for qa, complete_sdk in [('false', False), ('invalid', True)]:
            result, args, destination = self.invoke(qa, complete_sdk=complete_sdk)
            self.assertNotEqual(result.returncode, 0)
            self.assertIsNone(args)
            self.assertEqual((destination / 'ngg').read_bytes(), b'previous')
            self.assertEqual((destination / 'source-revision.txt').read_text(), 'previous revision\n')


class TauriMacosReleaseProfileTests(unittest.TestCase):
    def test_release_bundle_links_with_thin_lto_and_parallel_codegen(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        start = source.index('private async tauriMacosExperimentalBuildBody(')
        end = source.index('@func()', start)
        builder = source[start:end]
        self.assertIn("TAURI_MACOS_RELEASE_LTO = 'thin'", source)
        self.assertIn("TAURI_MACOS_RELEASE_CODEGEN_UNITS = '16'", source)
        self.assertIn("['CARGO_PROFILE_RELEASE_LTO', TAURI_MACOS_RELEASE_LTO]", source)
        self.assertIn("['CARGO_PROFILE_RELEASE_CODEGEN_UNITS', TAURI_MACOS_RELEASE_CODEGEN_UNITS]", source)
        applied = builder.index('TAURI_MACOS_RELEASE_PROFILE_OVERRIDES.reduce(')
        self.assertLess(applied, builder.index('--bin', applied))
        self.assertLess(applied, builder.index('.withExec(args)', applied))
        self.assertIn("const profile = qaMcp ? 'debug' : 'release'", builder)

