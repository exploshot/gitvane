import fcntl
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from threading import Event
import unittest
from unittest.mock import patch

import ts_source
from tools.ci import install_cli

INPUTS = (
    'Makefile',
    'ci/src/index.ts',
    'crates/cli/src/main.rs',
    'crates/cli/src/release_lease.rs',
    'tools/ci/install_cli.py',
)


ROOT = Path(__file__).resolve().parents[2]
INSTALLER = ROOT / 'tools/ci/install_cli.py'
HELPER = 'gitvane-structural-helper'
UNLEASED_SCHEMA = '14\n'
UNLEASED_PROCESS_SECONDS = 30


class CliInstallTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.source = self.root / 'bundle'
        self.destination = self.root / 'ngg-tools'
        self.source.mkdir()
        self.destination.mkdir()
        executable = self.source / 'gv'
        executable.write_text('#!/bin/sh\n'
                              'resolved=$(python3 -c "import os,sys;print(os.path.realpath(sys.argv[1]))" "$0")\n'
                              'if [ "${resolved##*/}" = "launcher" ]; then\n'
                              '  exec python3 - "$resolved" "$@" <<\'PY\'\n'
                              'import fcntl, os, sys\n'
                              'from pathlib import Path\n'
                              'releases = Path(sys.argv[1]).parent\n'
                              'with (releases / ".gv-install.lock").open("rb") as guard:\n'
                              '    fcntl.flock(guard, fcntl.LOCK_EX)\n'
                              '    binary = releases / os.readlink(releases / "current") / "gv"\n'
                              '    descriptor = os.open(binary.parent, os.O_RDONLY | os.O_DIRECTORY)\n'
                              '    fcntl.flock(descriptor, fcntl.LOCK_SH)\n'
                              '    os.dup2(descriptor, 63, inheritable=True)\n'
                              'os.execv(binary, [str(binary), *sys.argv[2:]])\n'
                              'PY\n'
                              'fi\n'
                              'if [ "$1" = "--version" ]; then echo "gv test schema 14"; exit 0; fi\n'
                              'if [ -n "$GV_READY_DIR" ]; then touch "$GV_READY_DIR/$$"; fi\n'
                              'if [ -n "$GV_READY_FILE" ]; then\n'
                              '  touch "$GV_READY_FILE"\n'
                              '  while [ ! -e "$GV_RESUME_FILE" ]; do sleep 0.01; done\n'
                              'fi\n'
                              'sleep 0.05\n'
                              'exec "${resolved%/*}/gitvane-structural-helper"\n')
        executable.chmod(0o755)
        helper = self.source / HELPER
        helper.write_text('#!/bin/sh\nprintf helper-ran\n')
        helper.chmod(0o755)

    def install(self):
        return subprocess.run([sys.executable, str(INSTALLER), str(self.source),
                               str(self.destination)], capture_output=True, text=True)

    def stop_process(self, running):
        if running.poll() is None:
            running.kill()
        running.communicate()

    def test_installed_gv_runs_its_sibling_helper(self):
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(os.access(self.destination / HELPER, os.X_OK))
        invocation = subprocess.run([str(self.destination / 'gv')], capture_output=True, text=True)
        self.assertEqual(invocation.returncode, 0, invocation.stderr)
        self.assertEqual(invocation.stdout, 'helper-ran')
        self.assertEqual(os.readlink(self.destination / 'gv'),
                         f'{install_cli.RELEASES}/{install_cli.LAUNCHER}')
        self.assertEqual(os.readlink(self.destination / HELPER),
                         f'{install_cli.RELEASES}/{install_cli.CURRENT}/{HELPER}')

    def test_legacy_regular_pair_migrates_and_switches_together(self):
        for name in install_cli.BINARIES:
            legacy = self.destination / name
            legacy.write_text((self.source / name).read_text().replace('helper-ran', 'old'))
            legacy.chmod(0o755)
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        releases = self.destination / install_cli.RELEASES
        old = os.readlink(releases / install_cli.PREVIOUS)
        new = os.readlink(releases / install_cli.CURRENT)
        self.assertNotEqual(old, new)
        self.assertEqual((releases / old / HELPER).read_text(),
                         '#!/bin/sh\nprintf old\n')
        self.assertEqual(subprocess.check_output([str(self.destination / 'gv')], text=True),
                         'helper-ran')

    def test_single_legacy_gv_migrates_without_a_helper(self):
        legacy = self.destination / 'gv'
        legacy.write_text('previous gv')
        legacy.chmod(0o755)
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(subprocess.check_output([str(legacy)], text=True), 'helper-ran')
        self.assertTrue((self.destination / HELPER).is_symlink())

    def test_failed_single_gv_migration_restores_original(self):
        legacy = self.destination / 'gv'
        legacy.write_text('previous gv')
        legacy.chmod(0o755)
        replace = os.replace

        def fail_helper_link(source, target):
            if Path(target).name == HELPER:
                raise OSError('helper link failed')
            replace(source, target)

        with patch.object(install_cli.os, 'replace', side_effect=fail_helper_link):
            with self.assertRaisesRegex(OSError, 'helper link failed'):
                install_cli.install(self.source, self.destination)
        self.assertEqual(legacy.read_text(), 'previous gv')
        self.assertFalse((self.destination / HELPER).exists())

    def test_current_switch_failure_preserves_previous_pair(self):
        self.assertEqual(self.install().returncode, 0)
        (self.source / HELPER).write_text('#!/bin/sh\nprintf newer\n')
        old = os.readlink(self.destination / install_cli.RELEASES / install_cli.CURRENT)
        replace = os.replace

        def fail_switch(source, target):
            if Path(target).name == install_cli.CURRENT:
                raise OSError('current switch failed')
            replace(source, target)

        with patch.object(install_cli.os, 'replace', side_effect=fail_switch):
            with self.assertRaisesRegex(OSError, 'current switch failed'):
                install_cli.install(self.source, self.destination)
        self.assertEqual(os.readlink(self.destination / install_cli.RELEASES / install_cli.CURRENT), old)
        self.assertEqual(subprocess.check_output([str(self.destination / 'gv')], text=True),
                         'helper-ran')
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(subprocess.check_output([str(self.destination / 'gv')], text=True),
                         'newer')

    def test_concurrent_callers_use_matching_release(self):
        self.assertEqual(self.install().returncode, 0)
        ready = self.root / 'ready'
        ready.mkdir()
        environment = dict(os.environ, GV_READY_DIR=str(ready))
        (self.source / HELPER).write_text('#!/bin/sh\nprintf next-release\n')
        with ThreadPoolExecutor(max_workers=8) as pool:
            calls = [pool.submit(subprocess.check_output, [str(self.destination / 'gv')],
                                 text=True, env=environment) for _ in range(8)]
            deadline = time.monotonic() + 5
            while len(list(ready.iterdir())) < len(calls) and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertEqual(len(list(ready.iterdir())), len(calls))
            self.assertEqual(self.install().returncode, 0)
            calls += [pool.submit(subprocess.check_output, [str(self.destination / 'gv')],
                                  text=True) for _ in range(8)]
            self.assertEqual({call.result() for call in calls}, {'helper-ran', 'next-release'})

    def test_concurrent_installers_cannot_prune_an_unlinked_release(self):
        self.install_versions(range(1))
        (self.source / HELPER).write_text('#!/bin/sh\nprintf version-1\n')
        second = self.root / 'second'
        shutil.copytree(self.source, second)
        (second / HELPER).write_text('#!/bin/sh\nprintf version-2\n')
        added = Event()
        second_started = Event()
        second_added = Event()
        resume = Event()
        original = install_cli.add_release

        def pause_after_add(source, releases):
            digest = original(source, releases)
            if source == self.source:
                added.set()
                if not resume.wait(5):
                    raise TimeoutError('first installer did not resume')
            else:
                second_added.set()
            return digest

        def install_second():
            second_started.set()
            install_cli.install(second, self.destination)

        with patch.object(install_cli, 'add_release', side_effect=pause_after_add):
            with ThreadPoolExecutor(max_workers=2) as pool:
                first = pool.submit(install_cli.install, self.source, self.destination)
                self.assertTrue(added.wait(5))
                second_install = pool.submit(install_second)
                self.assertTrue(second_started.wait(5))
                self.assertFalse(second_added.wait(0.1))
                resume.set()
                first.result()
                second_install.result()
        releases = self.destination / install_cli.RELEASES
        self.assertEqual(os.readlink(releases / install_cli.CURRENT),
                         install_cli.release_digest(second))
        self.assertEqual(self.retained_releases(),
                         {install_cli.release_digest(self.source), install_cli.release_digest(second)})

    def test_previous_managed_links_migrate_to_launcher(self):
        self.install_versions(range(1))
        install_cli.replace_link(self.destination / 'gv',
                                 f'{install_cli.RELEASES}/{install_cli.CURRENT}/gv')
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(os.readlink(self.destination / 'gv'),
                         f'{install_cli.RELEASES}/{install_cli.LAUNCHER}')
        self.assertEqual(subprocess.check_output([str(self.destination / 'gv')], text=True),
                         'version-0')

    def test_only_linked_releases_remain_available_to_gv(self):
        installed = {}
        for version in range(4):
            (self.source / HELPER).write_text(f'#!/bin/sh\nprintf version-{version}\n')
            self.assertEqual(self.install().returncode, 0)
            installed[install_cli.release_digest(self.source)] = f'version-{version}'
        releases = self.destination / install_cli.RELEASES
        retained = {path.name for path in releases.iterdir() if path.is_dir() and not path.is_symlink()}
        self.assertEqual(len(installed), 4)
        digests = list(installed)
        self.assertEqual(os.readlink(releases / install_cli.CURRENT), digests[-1])
        self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), digests[-2])
        self.assertEqual(len(retained), 2)
        self.assertEqual(retained, set(digests[-2:]))
        for digest in digests[:-2]:
            self.assertFalse((releases / digest).exists())
        for digest in digests[-2:]:
            with self.subTest(version=installed[digest]):
                self.assertEqual(subprocess.check_output([str(releases / digest / 'gv')], text=True),
                                 installed[digest])

    def install_versions(self, versions):
        digests = []
        for version in versions:
            (self.source / HELPER).write_text(f'#!/bin/sh\nprintf version-{version}\n')
            self.assertEqual(self.install().returncode, 0)
            digests.append(install_cli.release_digest(self.source))
        return digests

    def retained_releases(self):
        releases = self.destination / install_cli.RELEASES
        return {path.name for path in releases.iterdir() if path.is_dir() and not path.is_symlink()}

    def set_unleased_gv(self, executable):
        (executable.parent / install_cli.SCHEMA_FILE).write_text(UNLEASED_SCHEMA)
        if sys.platform == 'darwin':
            executable.write_text(f'#!{sys.executable}\n'
                                  'import os\n'
                                  'from pathlib import Path\n'
                                  'import time\n'
                                  'descriptor = os.open(__file__, os.O_RDONLY)\n'
                                  'Path(os.environ["GV_PRELEASE_READY"]).touch()\n'
                                  f'time.sleep({UNLEASED_PROCESS_SECONDS})\n')
        else:
            shutil.copyfile('/bin/sleep', executable)
        executable.chmod(0o755)

    def start_unleased_gv(self):
        ready = self.root / 'prelease-ready'
        running = subprocess.Popen([str(self.destination / 'gv'), str(UNLEASED_PROCESS_SECONDS)],
                                   env=dict(os.environ, GV_PRELEASE_READY=str(ready)))
        self.addCleanup(self.stop_process, running)
        if sys.platform == 'darwin':
            deadline = time.monotonic() + 5
            while not ready.exists() and running.poll() is None and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertTrue(ready.exists())
        self.assertIsNone(running.poll())
        return running

    def test_release_held_by_a_running_gv_survives_two_rotations(self):
        held = self.install_versions(range(1))[0]
        ready = self.root / 'running'
        resume = self.root / 'resume'
        environment = dict(os.environ, GV_READY_FILE=str(ready), GV_RESUME_FILE=str(resume))
        running = subprocess.Popen([str(self.destination / 'gv')], env=environment,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.stop_process, running)
        deadline = time.monotonic() + 5
        while not ready.exists() and running.poll() is None and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(ready.exists())
        rotated = self.install_versions(range(1, 4))
        releases = self.destination / install_cli.RELEASES
        self.assertEqual(len(set(rotated + [held])), 4)
        self.assertEqual(os.readlink(releases / install_cli.CURRENT), rotated[-1])
        self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), rotated[-2])
        self.assertEqual(self.retained_releases(), {held, *rotated[-2:]})
        self.assertTrue((releases / held / HELPER).is_file())
        resume.touch()
        stdout, stderr = running.communicate(timeout=5)
        self.assertEqual(running.returncode, 0, stderr)
        self.assertEqual(stdout, 'version-0')
        self.install_versions(range(4, 5))
        self.assertEqual(len(self.retained_releases()), 2)
        self.assertFalse((releases / held).exists())

    def test_prelease_gv_survives_two_rotations(self):
        self.set_unleased_gv(self.source / 'gv')
        held = self.install_versions(range(1))[0]
        install_cli.replace_link(self.destination / 'gv',
                                 f'{install_cli.RELEASES}/{install_cli.CURRENT}/gv')
        running = self.start_unleased_gv()
        rotated = self.install_versions(range(1, 4))
        releases = self.destination / install_cli.RELEASES
        self.assertEqual(len({held, *rotated}), 4)
        self.assertIsNone(running.poll())
        self.assertEqual(self.retained_releases(), {held, *rotated[-2:]})
        self.assertTrue((releases / held / HELPER).is_file())
        self.stop_process(running)
        self.install_versions(range(4, 5))
        self.assertEqual(len(self.retained_releases()), 2)
        self.assertFalse((releases / held).exists())

    def test_direct_gv_starting_after_prune_scan_keeps_its_helper(self):
        self.set_unleased_gv(self.source / 'gv')
        held, _ = self.install_versions(range(2))
        releases = self.destination / install_cli.RELEASES
        executable = releases / held / 'gv'
        ready = self.root / 'late-direct-ready'
        running = None
        scanned = Event()
        original = install_cli.unleased_process_uses_release

        def start_after_scan(directory, process_root=Path('/proc')):
            nonlocal running
            active = original(directory, process_root)
            if directory == executable.parent and not active and running is None:
                running = subprocess.Popen([str(executable), str(UNLEASED_PROCESS_SECONDS)],
                                           env=dict(os.environ, GV_PRELEASE_READY=str(ready)))
                self.addCleanup(self.stop_process, running)
                if sys.platform == 'darwin':
                    deadline = time.monotonic() + 5
                    while not ready.exists() and running.poll() is None and time.monotonic() < deadline:
                        time.sleep(0.01)
                    self.assertTrue(ready.exists())
                self.assertIsNone(running.poll())
                scanned.set()
            return active

        (self.source / HELPER).write_text('#!/bin/sh\nprintf version-2\n')
        with patch.object(install_cli, 'unleased_process_uses_release', side_effect=start_after_scan):
            install_cli.install(self.source, self.destination)
        self.assertTrue(scanned.is_set())
        self.assertIsNotNone(running)
        self.assertIsNone(running.poll())
        self.assertTrue((releases / held / HELPER).is_file())
        self.assertEqual(self.retained_releases(),
                         {held, os.readlink(releases / install_cli.CURRENT),
                          os.readlink(releases / install_cli.PREVIOUS)})
        self.stop_process(running)
        self.install_versions(range(3, 4))
        self.assertFalse((releases / held).exists())
        self.assertEqual(len(self.retained_releases()), 2)

    def test_active_regular_legacy_pair_is_not_migrated(self):
        self.set_unleased_gv(self.destination / 'gv')
        (self.destination / HELPER).write_text('legacy helper')
        (self.destination / HELPER).chmod(0o755)
        running = self.start_unleased_gv()

        result = self.install()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn(install_cli.ACTIVE_LEGACY_EXECUTABLE, result.stderr)
        self.assertFalse((self.destination / 'gv').is_symlink())
        self.assertEqual((self.destination / HELPER).read_text(), 'legacy helper')
        self.stop_process(running)
        self.assertEqual(self.install().returncode, 0)

    def test_launcher_waits_for_install_lock_before_selecting_release(self):
        self.install_versions(range(1))
        ready = self.root / 'ready'
        ready.mkdir()
        environment = dict(os.environ, GV_READY_DIR=str(ready))
        releases = self.destination / install_cli.RELEASES
        with (releases / install_cli.INSTALL_LOCK).open('rb') as guard:
            fcntl.flock(guard, fcntl.LOCK_EX)
            running = subprocess.Popen([str(self.destination / 'gv')], env=environment,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            self.addCleanup(self.stop_process, running)
            time.sleep(0.1)
            self.assertEqual(list(ready.iterdir()), [])
        stdout, stderr = running.communicate(timeout=5)
        self.assertEqual(running.returncode, 0, stderr)
        self.assertEqual(stdout, 'version-0')
        self.assertTrue(any(ready.iterdir()))

    def test_main_holds_the_release_for_direct_binary_invocations(self):
        main = (ROOT / 'crates/cli/src/main.rs').read_text()
        release_lease = (ROOT / 'crates/cli/src/release_lease.rs').read_text()
        self.assertIn('let executable = gitvane_cli::release_lease::running_executable()?;', main)
        self.assertIn('gitvane_cli::release_lease::launch_current(&executable)?', main)
        self.assertIn('gitvane_cli::release_lease::hold_release(&executable)?', main)
        self.assertIn('gitvane_cli::release_lease::close_launcher_lease(&executable, &_release)?', main)
        self.assertIn('pub const LAUNCHER_LEASE_MIN_FD: i32 = 63;', release_lease)

    def test_prune_preparation_failure_preserves_current(self):
        self.install_versions(range(2))
        releases = self.destination / install_cli.RELEASES
        old = os.readlink(releases / install_cli.CURRENT)
        (self.source / HELPER).write_text('#!/bin/sh\nprintf version-2\n')
        replace = os.replace

        def fail_retirement(source, target):
            if Path(target).parent.name.startswith('.retired-'):
                raise OSError('prune preparation failed')
            replace(source, target)

        with patch.object(install_cli.os, 'replace', side_effect=fail_retirement):
            with self.assertRaisesRegex(ValueError, 'prune preparation failed'):
                install_cli.install(self.source, self.destination)
        self.assertEqual(os.readlink(releases / install_cli.CURRENT), old)
        self.assertEqual(subprocess.check_output([str(self.destination / 'gv')], text=True),
                         'version-1')
        self.assertEqual(len(self.retained_releases()), 2)

    def test_cleanup_failure_restores_previous_links(self):
        previous = self.install_versions(range(2))
        releases = self.destination / install_cli.RELEASES
        (self.source / HELPER).write_text('#!/bin/sh\nprintf version-2\n')
        remove = install_cli.remove_tree

        def fail_retirement(path):
            if path.name.startswith(install_cli.RETIRED_PREFIX):
                raise OSError('cleanup failed')
            remove(path)

        with patch.object(install_cli, 'remove_tree', side_effect=fail_retirement):
            with self.assertRaisesRegex(install_cli.RetirementCleanupError, 'cleanup failed'):
                install_cli.install(self.source, self.destination)
        self.assertEqual(os.readlink(releases / install_cli.CURRENT), previous[-1])
        self.assertEqual(os.readlink(releases / install_cli.PREVIOUS), previous[-2])
        self.assertEqual(subprocess.check_output([str(self.destination / 'gv')], text=True),
                         'version-1')
        self.assertEqual(self.retained_releases(), set(previous))
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(len(self.retained_releases()), 2)

    def test_idle_store_keeps_exactly_two_releases(self):
        digests = self.install_versions(range(5))
        self.assertEqual(len(set(digests)), 5)
        self.assertEqual(self.retained_releases(), set(digests[-2:]))

    def test_missing_helper_preserves_previous_install(self):
        (self.destination / 'gv').write_text('previous gv')
        (self.destination / HELPER).write_text('previous helper')
        (self.source / HELPER).unlink()
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual((self.destination / 'gv').read_text(), 'previous gv')
        self.assertEqual((self.destination / HELPER).read_text(), 'previous helper')

    def test_failed_legacy_link_replacement_restores_previous_pair(self):
        (self.destination / 'gv').write_text('previous gv')
        (self.destination / HELPER).write_text('previous helper')
        for name in install_cli.BINARIES:
            (self.destination / name).chmod(0o755)
        replace = os.replace
        failed = False

        def fail_second_replacement(source, target):
            nonlocal failed
            if not failed and Path(target).name == HELPER:
                failed = True
                raise OSError('second replacement failed')
            replace(source, target)

        with patch.object(install_cli.os, 'replace', side_effect=fail_second_replacement):
            with self.assertRaisesRegex(OSError, 'second replacement failed'):
                install_cli.install(self.source, self.destination)

        self.assertTrue(failed)
        self.assertEqual((self.destination / 'gv').read_text(), 'previous gv')
        self.assertEqual((self.destination / HELPER).read_text(), 'previous helper')
        self.assertFalse((self.destination / install_cli.RELEASES / install_cli.CURRENT).exists())

    def test_nonexecutable_helper_is_rejected(self):
        (self.source / HELPER).chmod(0o644)
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(self.destination.iterdir()), [])

    def test_builders_export_both_native_binaries(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        builders = [ts_source.method_body(source, name)
                    for name in ('cliBuild', 'cliBuildLinux')]
        self.assertEqual(len(builders), 2)
        for builder in builders:
            self.assertIn("'--bin', STRUCTURAL_HELPER", builder)
            self.assertIn('`/cli-output/${STRUCTURAL_HELPER}`', builder)
            self.assertIn("return builder.directory('/cli-output')", builder)

    def test_make_installs_exported_pair_into_development_tools(self):
        makefile = (ROOT / 'Makefile').read_text()
        build = makefile.split('build-cli:', 1)[1].split('\n.PHONY: install-cli', 1)[0]
        install = makefile.split('install-cli: build-cli', 1)[1].split('\n', 2)[1]
        self.assertIn('python3 tools/ci/install_cli.py "$$temporary" "dist/cli/$$target"', build)
        self.assertIn('CLI_INSTALL_DIR ?= ../ngg-tools', makefile)
        self.assertIn('python3 tools/ci/install_cli.py "dist/cli/$$CLI_TARGET" "$$CLI_INSTALL_DIR"', install)
        self.assertIn('test -L "$$CLI_INSTALL_DIR/gv"', makefile)
        self.assertIn('test -L "$$CLI_INSTALL_DIR/gitvane-structural-helper"', makefile)


if __name__ == '__main__':
    unittest.main()
