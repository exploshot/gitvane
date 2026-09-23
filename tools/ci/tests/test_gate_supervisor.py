import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock
import subprocess
import signal
import os
import time
import shutil


SOURCE = Path(__file__).resolve().parents[1] / 'gate.py'
SPEC = importlib.util.spec_from_file_location('gate', SOURCE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class Arguments:
    def __init__(self, **values):
        self.__dict__.update(values)


class GateSupervisorTests(unittest.TestCase):
    def test_both_gate_targets_use_preflight_and_supervisor(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        targets = {}
        for name in ('verify-fast', 'verify'):
            marker = f'\n{name}: gate-lock-acquire\n'
            self.assertIn(marker, make)
            targets[name] = make.split(marker, 1)[1].split('\n\n', 1)[0]
        self.assertEqual(len(targets), 2)
        for recipe in targets.values():
            self.assertIn('gate.py preflight', recipe)
            self.assertIn('gate.py run', recipe)
            self.assertIn('$(GATE_DAGGER_RUN) verify', recipe)

    def test_verify_fast_preserves_green_evidence_and_streams_output(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        fast = make.split('\nverify-fast: gate-lock-acquire\n', 1)[1].split('\n\n', 1)[0]
        self.assertNotIn('rm -f .gate.log .gate.sha', fast)
        self.assertIn('gate.py run --stream', fast)
        self.assertIn('GATE_SILENCE_DEFAULT_SECONDS := 1500', make)
        self.assertIn('GATE_SILENCE_SECONDS ?= $(GATE_SILENCE_DEFAULT_SECONDS)', make)

    def test_cleanup_targets_use_releasable_token(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        targets = ('daemon-bundle', 'remote-live-testbin',
                   'tauri-macos-experimental-build')
        self.assertEqual(len(targets), 3)
        self.assertIn('export GATE_LOCK_TOKEN', make)
        self.assertIn('gate.py release --lock "$(GATE_LOCK)" --token "$$GATE_LOCK_TOKEN"', make)
        for target in targets:
            recipe = make.split(f'\n{target}: gate-lock-acquire\n', 1)[1].split('\n\n', 1)[0]
            self.assertIn('gate-lock-release', recipe)

    def test_remote_live_export_releases_lock_on_success(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(SOURCE.parents[2] / 'Makefile', root / 'Makefile')
            gate_copy = root / 'tools/ci/gate.py'
            gate_copy.parent.mkdir(parents=True)
            shutil.copyfile(SOURCE, gate_copy)
            binary = root / 'bin'
            binary.mkdir()
            nix = binary / 'nix'
            nix.write_text('#!/bin/sh\nexit 99\n')
            nix.chmod(0o700)
            exporter = root / 'exporter'
            exporter.write_text(
                f'#!{sys.executable}\n'
                'import pathlib,sys\n'
                'path=next(arg.split("=",1)[1] for arg in sys.argv if arg.startswith("--path="))\n'
                'pathlib.Path(path).write_text("fixture")\n')
            exporter.chmod(0o700)
            lock = root / 'gate.lock'
            result = subprocess.run(
                ['make', 'remote-live-testbin', f'DAGGER_RUN={exporter}',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234', f'GATE_LOCK={lock}',
                 'GATE_RAW_LOG=unused'],
                cwd=root, env={**os.environ, 'PATH': f'{binary}{os.pathsep}{os.environ["PATH"]}'},
                capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(lock.exists())
            self.assertEqual((root / 'dist/live-remote/live_remote').read_text(), 'fixture')

    def test_stream_copies_child_output_to_raw_and_terminal(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1, stream=True,
                             command=[sys.executable, '-c', 'print("fixture output", flush=True)'])
            with mock.patch.object(gate.sys.stdout.buffer, 'write') as terminal:
                self.assertEqual(gate.run(args), 0)
            self.assertEqual(args.raw.read_text(), 'fixture output\n')
            terminal.assert_called()

    def test_absent_daemon_has_recovery(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=0)):
                with mock.patch.object(gate, 'daemon_states', return_value=[]):
                    self.assertIsNone(gate.nix_check())

    def test_zombie_daemon_has_recovery(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=0)):
                with mock.patch.object(gate, 'daemon_states', return_value=['Z']):
                    self.assertIn('zombie', gate.nix_check())

    def test_socket_failure_names_socket(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=False):
            self.assertIn('socket', gate.nix_check())

    def test_nix_protocol_failure_names_recovery(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=1)):
                failure = gate.nix_check()
        self.assertIn('protocol probe failed', failure)
        self.assertIn(gate.NIX_RECOVERY, failure)

    def test_nix_protocol_timeout_names_recovery(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate.subprocess, 'run',
                                   side_effect=subprocess.TimeoutExpired('nix', gate.PROBE_SECONDS)):
                self.assertIn(gate.NIX_RECOVERY, gate.nix_check())

    def test_preflight_writes_red_first_line(self):
        with tempfile.TemporaryDirectory() as temporary:
            log = Path(temporary) / 'gate.log'
            args = Arguments(engine='docker-image://engine', docker_host='', log=log)
            with mock.patch.object(gate, 'nix_check', return_value='Nix daemon absent; recover: restart'):
                self.assertEqual(gate.preflight(args), 1)
            self.assertEqual(log.read_text().splitlines()[0], gate.RED)

    def test_unreachable_container_engine_names_recovery(self):
        result = mock.Mock(returncode=1, stdout='')
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate.subprocess, 'run', return_value=result):
                failure = gate.engine_check('docker-container://engine', '')
        self.assertIn('Dagger engine unreachable', failure)
        self.assertIn('docker info', failure)

    def test_timed_out_engine_is_named(self):
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate.subprocess, 'run',
                                   side_effect=subprocess.TimeoutExpired('docker info', 5)):
                failure = gate.engine_check('docker-container://engine', '')
        self.assertIn('Dagger engine unreachable', failure)
        self.assertIn('docker info', failure)

    def test_dead_owner_lock_is_recovered(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            (lock / 'pid').write_text('4321\n')
            with mock.patch.object(gate, 'alive', return_value=False):
                self.assertEqual(gate.stale(Arguments(lock=lock)), 0)
            self.assertFalse(lock.exists())

    def test_live_owner_lock_is_retained(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            (lock / 'pid').write_text('4321\n')
            with mock.patch.object(gate, 'alive', return_value=True):
                self.assertEqual(gate.stale(Arguments(lock=lock)), 1)
            self.assertTrue(lock.exists())

    def test_only_current_owner_releases_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='first'))
            self.assertEqual(gate.release(Arguments(lock=lock, token='second')), 1)
            self.assertTrue(lock.exists())
            self.assertEqual(gate.release(Arguments(lock=lock, token='first')), 0)
            self.assertFalse(lock.exists())

    def test_stale_recovery_does_not_remove_new_owner(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='old'))
            def race(_pid):
                (lock / 'pid').write_text('9876 new\n')
                return False
            with mock.patch.object(gate, 'alive', side_effect=race):
                self.assertEqual(gate.stale(Arguments(lock=lock)), 1)
            self.assertEqual((lock / 'pid').read_text(), '9876 new\n')

    def test_signal_stops_child_before_supervisor_exits(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            child = root / 'child.pid'
            command = 'import os,time,pathlib; pathlib.Path(os.environ["CHILD_PID"]).write_text(str(os.getpid())); time.sleep(30)'
            process = subprocess.Popen([sys.executable, str(SOURCE), 'run',
                                        '--log', str(root / 'gate.log'),
                                        '--raw', str(root / 'gate.raw.log'),
                                        '--silence-seconds', '30',
                                        '--', sys.executable, '-c', command],
                                       env={**os.environ, 'CHILD_PID': str(child)})
            try:
                for _ in range(100):
                    if child.exists():
                        break
                    time.sleep(0.01)
                self.assertTrue(child.exists())
                process.send_signal(signal.SIGTERM)
                self.assertEqual(process.wait(timeout=5), 128 + signal.SIGTERM)
                self.assertFalse(gate.alive(int(child.read_text())))
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()

    def test_silent_process_is_stopped_and_marked_stalled(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.1, stream=False,
                             command=[sys.executable, '-c', 'import time; time.sleep(30)'])
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                with mock.patch('sys.stderr') as stderr:
                    self.assertEqual(gate.run(args), 1)
            stderr.write.assert_called()
            self.assertEqual(args.log.read_text().splitlines()[0], gate.STALLED)

    def test_growing_log_survives_silence_bound(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = 'import time; [print(i, flush=True) or time.sleep(0.08) for i in range(5)]'
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.2, stream=False, command=[sys.executable, '-c', script])
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                self.assertEqual(gate.run(args), 0)
            self.assertFalse(args.log.exists())
