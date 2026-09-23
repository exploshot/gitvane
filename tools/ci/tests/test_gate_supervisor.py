import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock
import subprocess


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

    def test_absent_daemon_has_recovery(self):
        with mock.patch.object(gate, 'daemon_states', return_value=[]):
            self.assertIn(gate.NIX_RECOVERY, gate.nix_check())
            self.assertIn('absent', gate.nix_check())

    def test_zombie_daemon_has_recovery(self):
        with mock.patch.object(gate, 'daemon_states', return_value=['Z']):
            self.assertIn('zombie', gate.nix_check())

    def test_socket_failure_names_socket(self):
        with mock.patch.object(gate, 'daemon_states', return_value=['S']):
            with mock.patch.object(gate.socket, 'socket') as connection:
                connection.return_value.__enter__.return_value.connect.side_effect = ConnectionRefusedError()
                self.assertIn('socket', gate.nix_check())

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
            gate.owner(Arguments(lock=lock, pid=4321))
            self.assertEqual(gate.release(Arguments(lock=lock, pid=4322)), 1)
            self.assertTrue(lock.exists())
            self.assertEqual(gate.release(Arguments(lock=lock, pid=4321)), 0)
            self.assertFalse(lock.exists())

    def test_silent_process_is_stopped_and_marked_stalled(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.1,
                             command=[sys.executable, '-c', 'import time; time.sleep(30)'])
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                self.assertEqual(gate.run(args), 1)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.STALLED)

    def test_growing_log_survives_silence_bound(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = 'import time; [print(i, flush=True) or time.sleep(0.08) for i in range(5)]'
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.2, command=[sys.executable, '-c', script])
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                self.assertEqual(gate.run(args), 0)
            self.assertFalse(args.log.exists())
