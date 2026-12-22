import json
import os
from pathlib import Path
import platform
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest

from make_fixture import fixture_gate_lock, initialize_fixture_repository, install_dagger_fixture
from tools.ci import install_cli

ROOT = Path(__file__).resolve().parents[2]


REVISION = '38cdc59638cdc59638cdc59638cdc59638cdc596'
DARWIN_TARGET = 'aarch64-apple-darwin'
LINUX_TARGET = 'x86_64-unknown-linux-gnu'
MUSL_TARGET = 'x86_64-unknown-linux-musl'
HOST_MACHINE = {'x86_64': 'x86_64', 'amd64': 'x86_64', 'aarch64': 'aarch64', 'arm64': 'aarch64'}.get(
    platform.machine().lower())
HOST_TARGET = (DARWIN_TARGET if platform.system() == 'Darwin'
               else (f'{HOST_MACHINE}-unknown-linux-gnu'
                     if HOST_MACHINE and platform.system() == 'Linux' else None))


class CliBuildMakeTests(unittest.TestCase):
    def invoke(self, status=0, complete_sdk=True, target=DARWIN_TARGET, expected=None, pins=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        git_binary = initialize_fixture_repository(root)
        shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
        gate = root / 'tools/ci/gate.py'
        gate.parent.mkdir(parents=True)
        shutil.copyfile(ROOT / 'tools/ci/gate.py', gate)
        shutil.copyfile(ROOT / 'tools/ci/install_cli.py', gate.with_name('install_cli.py'))
        shutil.copyfile(ROOT / 'tools/ci/read_dagger_var.py', gate.with_name('read_dagger_var.py'))
        shutil.copyfile(ROOT / 'tools/ci/read_guest_registry.py', gate.with_name('read_guest_registry.py'))
        sdk = root / 'SDK with spaces'
        for name in ['usr/include/stdio.h', 'usr/lib/libSystem.tbd']:
            path = sdk / name
            path.parent.mkdir(parents=True, exist_ok=True)
            if complete_sdk:
                path.touch()
        binary = root / 'bin'
        binary.mkdir()
        nix = binary / 'nix'
        nix.write_text('#!/bin/sh\ntest "$1" = develop && test "$2" = --command || exit 99\nshift 2\nexec "$@"\n')
        nix.chmod(0o700)
        xcrun = binary / 'xcrun'
        xcrun.write_text('#!/bin/sh\nexit 99\n')
        xcrun.chmod(0o700)
        git = binary / 'git'
        git.write_text('#!/bin/sh\n'
                       'if [ "$1" = rev-parse ] && [ "$2" = --git-path ]; then '
                       'printf "%s/%s\\n" "$PWD" "$3"; exit 0; fi\n'
                       'if [ "$#" -eq 2 ] && [ "$1" = status ] && '
                       '[ "$2" = --porcelain ]; then exit 0; fi\n'
                       'if [ "$#" -eq 2 ] && [ "$1" = rev-parse ] && '
                       f'[ "$2" = HEAD ]; then echo {REVISION}; exit 0; fi\n'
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
                       'if [ "$1" = submodule ] && [ "$2" = update ] && [ "$3" = --init ]; then exit 0; fi\n'
                       'exit 99\n')
        git.chmod(0o700)
        unexpected = subprocess.run([str(git), 'branch', '--list'], cwd=root,
                                    capture_output=True, text=True)
        self.assertEqual(unexpected.returncode, 99, unexpected.stderr)
        capture = root / 'arguments.json'
        exporter = root / 'dagger-fixture'
        exporter.write_text(f'#!{sys.executable}\n' +
                            'import json, os, pathlib, sys\n' +
                            'assert sys.argv[1:3] == ["-m", "ci"]\n' +
                            'del sys.argv[1:3]\n' +
                            'assert pathlib.Path(os.environ["LOCK"]).is_file()\n' +
                            'pathlib.Path(os.environ["CAPTURE"]).write_text(json.dumps(sys.argv[1:]))\n' +
                            'target = next(arg.removeprefix("--path=") for arg in sys.argv if arg.startswith("--path="))\n' +
                            'pathlib.Path(target).mkdir(exist_ok=True)\n' +
                            '(pathlib.Path(target) / "gv").write_bytes(b"new fixture binary")\n' +
                            '(pathlib.Path(target) / "gitvane-structural-helper").write_bytes(b"new fixture helper")\n' +
                            '(pathlib.Path(target) / "schema").write_text("1\\n")\n' +
                            '(pathlib.Path(target) / "gv").chmod(0o700)\n' +
                            '(pathlib.Path(target) / "gitvane-structural-helper").chmod(0o700)\n' +
                            'sys.exit(int(os.environ["RESULT"]))\n')
        exporter.chmod(0o700)
        install_dagger_fixture(binary, exporter)
        lock = fixture_gate_lock(root, 'tcp://fixture.invalid:1234')
        artifact = root / f'dist/cli/{expected or target}/gv'
        artifact.parent.mkdir(parents=True)
        artifact.write_bytes(b'previous')
        artifact.chmod(0o700)
        helper = artifact.with_name('gitvane-structural-helper')
        helper.write_bytes(b'previous helper')
        helper.chmod(0o700)
        command = ['make', 'build-cli',
                   'DAGGER_ENGINE=tcp://fixture.invalid:1234', f'MACOS_SDK={sdk}']
        if target is not None:
            command.append(f'CLI_TARGET={target}')
        if pins is not None:
            command.append(f'CLI_DEV_GUEST_PINS={pins}')
        result = subprocess.run(command,
                                cwd=root, env={**os.environ, 'DAGGER_ENGINE_SLOTS': '1', 'CAPTURE': str(capture),
                                               'RESULT': str(status), 'LOCK': str(lock),
                                               'PATH': str(binary) + os.pathsep + os.environ['PATH']},
                                capture_output=True, text=True)
        self.assertTrue(lock.is_file(), result.stderr)
        if result.returncode == 0:
            releases = artifact.parent / install_cli.RELEASES
            self.assertEqual(set(artifact.parent.iterdir()), {artifact, helper, releases})
            for name in install_cli.BINARIES:
                alias = artifact.parent / name
                self.assertTrue(alias.is_symlink())
                expected = (f'{install_cli.RELEASES}/{install_cli.LAUNCHER}' if name == 'gv'
                            else f'{install_cli.RELEASES}/{install_cli.CURRENT}/{name}')
                self.assertEqual(os.readlink(alias), expected)
            current = releases / install_cli.CURRENT
            previous = releases / install_cli.PREVIOUS
            self.assertTrue(current.is_symlink())
            self.assertTrue(previous.is_symlink())
            self.assertTrue(artifact.samefile(releases / install_cli.LAUNCHER))
            self.assertEqual((releases / install_cli.LAUNCHER).read_bytes(), b'new fixture binary')
            self.assertEqual((current / 'gv').read_bytes(), b'new fixture binary')
            self.assertTrue(os.access(current / 'gv', os.X_OK))
            self.assertEqual((current / 'gitvane-structural-helper').read_bytes(),
                             b'new fixture helper')
            self.assertEqual((previous / 'gv').read_bytes(), b'previous')
            self.assertEqual((previous / 'gitvane-structural-helper').read_bytes(),
                             b'previous helper')
        else:
            self.assertEqual(set(artifact.parent.iterdir()), {artifact, helper}, result.stderr)
        return result, capture, artifact, sdk

    def test_export_uses_sdk_and_publishes_executable(self):
        result, capture, artifact, sdk = self.invoke()
        self.assertEqual(result.returncode, 0, result.stderr)
        arguments = json.loads(capture.read_text())
        self.assertTrue(arguments)
        self.assertEqual(arguments[0], 'cli-build')
        self.assertIn(f'--build-commit={REVISION}', arguments)
        self.assertIn(f'--macos-sdk={sdk}', arguments)
        self.assertEqual((artifact.parent / install_cli.RELEASES / install_cli.CURRENT / 'gv').read_bytes(),
                         b'new fixture binary')
        self.assertTrue(os.access(artifact, os.X_OK))
        helper = artifact.with_name('gitvane-structural-helper')
        self.assertEqual(helper.read_bytes(), b'new fixture helper')
        self.assertTrue(os.access(helper, os.X_OK))

    def test_failed_export_preserves_previous_binary(self):
        result, capture, artifact, _ = self.invoke(status=21)
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(capture.exists())
        self.assertEqual(artifact.read_bytes(), b'previous')
        self.assertEqual(artifact.with_name('gitvane-structural-helper').read_bytes(), b'previous helper')

    def test_incomplete_sdk_never_dispatches(self):
        result, capture, artifact, _ = self.invoke(complete_sdk=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(capture.exists())
        self.assertEqual(artifact.read_bytes(), b'previous')
        self.assertEqual(artifact.with_name('gitvane-structural-helper').read_bytes(), b'previous helper')

    def test_linux_target_builds_natively_without_an_sdk(self):
        result, capture, artifact, _ = self.invoke(target=LINUX_TARGET)
        self.assertEqual(result.returncode, 0, result.stderr)
        arguments = json.loads(capture.read_text())
        self.assertEqual(arguments[0], 'cli-build-linux')
        self.assertIn(f'--target={LINUX_TARGET}', arguments)
        self.assertIn(f'--build-commit={REVISION}', arguments)
        self.assertFalse([argument for argument in arguments if argument.startswith('--macos-sdk')])
        self.assertEqual((artifact.parent / install_cli.RELEASES / install_cli.CURRENT / 'gv').read_bytes(),
                         b'new fixture binary')
        self.assertTrue(os.access(artifact, os.X_OK))
        helper = artifact.with_name('gitvane-structural-helper')
        self.assertEqual(helper.read_bytes(), b'new fixture helper')
        self.assertTrue(os.access(helper, os.X_OK))

    def test_linux_target_never_consults_an_incomplete_sdk(self):
        result, capture, artifact, _ = self.invoke(complete_sdk=False, target=LINUX_TARGET)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(capture.read_text())[0], 'cli-build-linux')
        self.assertEqual((artifact.parent / install_cli.RELEASES / install_cli.CURRENT / 'gv').read_bytes(),
                         b'new fixture binary')
        self.assertEqual(artifact.with_name('gitvane-structural-helper').read_bytes(), b'new fixture helper')

    def test_cross_target_exports_both_binaries_without_an_sdk(self):
        result, capture, artifact, _ = self.invoke(complete_sdk=False, target=MUSL_TARGET)
        self.assertEqual(result.returncode, 0, result.stderr)
        arguments = json.loads(capture.read_text())
        self.assertEqual(arguments[0], 'cli-build-linux')
        self.assertIn(f'--target={MUSL_TARGET}', arguments)
        self.assertEqual((artifact.parent / install_cli.RELEASES / install_cli.CURRENT / 'gv').read_bytes(),
                         b'new fixture binary')
        self.assertEqual(artifact.with_name('gitvane-structural-helper').read_bytes(), b'new fixture helper')

    def test_linux_target_forwards_dev_guest_pins(self):
        result, capture, _, _ = self.invoke(target=MUSL_TARGET, pins='pins file.txt')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('--dev-guest-pins=pins file.txt', json.loads(capture.read_text()))

    def test_macos_target_refuses_dev_guest_pins(self):
        result, capture, artifact, _ = self.invoke(pins='pins.txt')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('supports Linux targets only', result.stderr)
        self.assertFalse(capture.exists())
        self.assertEqual(artifact.read_bytes(), b'previous')

    def test_unsupported_target_never_dispatches(self):
        result, capture, artifact, _ = self.invoke(target='riscv64-unknown-linux-musl')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('unsupported CLI_TARGET', result.stderr)
        self.assertFalse(capture.exists())
        self.assertEqual(artifact.read_bytes(), b'previous')

    @unittest.skipIf(HOST_TARGET is None, 'no build-cli target is defined for this host')
    def test_host_default_dispatches_without_an_explicit_target(self):
        expected = HOST_TARGET
        result, capture, artifact, _ = self.invoke(target=None, expected=expected)
        self.assertEqual(result.returncode, 0, result.stderr)
        arguments = json.loads(capture.read_text())
        self.assertEqual(arguments[0], 'cli-build' if expected == DARWIN_TARGET else 'cli-build-linux')
        self.assertEqual((artifact.parent / install_cli.RELEASES / install_cli.CURRENT / 'gv').read_bytes(),
                         b'new fixture binary')

    def test_injected_target_never_reaches_the_recipe_shell(self):
        marker = Path(tempfile.mkdtemp()) / 'injected'
        self.addCleanup(lambda: marker.exists() and marker.unlink())
        result, capture, artifact, _ = self.invoke(
            target=f"{LINUX_TARGET}'; touch {marker} #", expected=LINUX_TARGET)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(marker.exists())
        self.assertFalse(capture.exists())
        self.assertEqual(artifact.read_bytes(), b'previous')


class DaemonCommitTests(unittest.TestCase):
    def test_daemon_refuses_dirty_and_invalid_provenance(self):
        source = (ROOT / 'Makefile').read_text()
        recipe = source.split('\nbuild-daemon:\n', 1)[1].split('\n\n', 1)[0]
        guard = recipe.split('case "$${DAEMON_TARGET:-}"', 1)[0]
        guard = guard.replace('$(GATE_PRECOMMAND)', '').replace('$$', '$').replace('@set', 'set')
        for status, revision in [(' M file', REVISION), ('', ''), ('', 'a' * 39), ('', 'A' * 40), ('', 'g' * 40), ('', REVISION)]:
            with self.subTest(status=status, revision=revision):
                script = 'git() { if [ "$1" = status ]; then printf "%s" "$BUILD_STATUS"; else printf "%s" "$BUILD_REVISION"; fi; };\n' + guard + 'true'
                result = subprocess.run(['sh', '-c', script], env={**os.environ, 'BUILD_STATUS': status, 'BUILD_REVISION': revision}, capture_output=True, text=True)
                self.assertEqual(result.returncode == 0, not status and revision == REVISION, result.stderr)

    def test_e2e_build_receives_the_exported_revision(self):
        module = (ROOT / 'ci/src/index.ts').read_text()
        from ts_source import method_body
        body = method_body(module, 'verifyBody')
        self.assertIn('.with(withBuildCommit(buildCommit))', body)
        gate = (ROOT / 'tools/ci/gate.py').read_text()
        self.assertIn("gated.command.append(f'--build-commit={revision}')", gate)
