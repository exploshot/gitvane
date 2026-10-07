import importlib.util
import io
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch


SOURCE = Path(__file__).resolve().parents[1] / 'auto_scale_incus.py'
sys.path.insert(0, str(SOURCE.parent))
SPEC = importlib.util.spec_from_file_location('auto_scale_incus', SOURCE)
auto_scale_incus = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_scale_incus)
SCALE_SOURCE = SOURCE.with_name('auto_scale.py')
SCALE_SPEC = importlib.util.spec_from_file_location('auto_scale', SCALE_SOURCE)
auto_scale = importlib.util.module_from_spec(SCALE_SPEC)
SCALE_SPEC.loader.exec_module(auto_scale)


class AutoScaleIncusTests(unittest.TestCase):
    def test_auto_scale_target_runs_combined_runner(self):
        makefile = SCALE_SOURCE.parents[2] / 'Makefile'
        self.assertIn('test-e2e-auto-scale:\n\tpython3 tools/e2e/auto_scale.py',
                      makefile.read_text())

    def test_scale_fixture_uses_read_only_mounts_and_deletes_vm(self):
        client = Mock()
        auto_scale_incus.run(client, 'ssh-ed25519 AAAA fixture',
                             '/srv/nixpkgs', '/srv/e2e_fixtures')
        self.assertEqual(client.create.call_args.kwargs['mounts'], {
            'nixpkgs': ('/srv/nixpkgs', '/nixpkgs'),
            'fixture': ('/srv/e2e_fixtures', '/e2e_fixtures'),
        })
        commands = [call.args[1] for call in client.exec.call_args_list]
        fixture = ['/e2e_fixtures', 'large', '/nixpkgs',
                   '/var/tmp/gitvane-e2e-scale/large.git']
        self.assertIn(fixture, commands)
        fixture_call = next(call for call in client.exec.call_args_list if call.args[1] == fixture)
        self.assertEqual(fixture_call.kwargs['timeout'], auto_scale_incus.SCALE_EXEC_TIMEOUT_SECONDS)
        self.assertTrue(any('gitvane-e2e-fixture.json' in ' '.join(command)
                            for command in commands))
        self.assertTrue(any('.gitvane-stage-' in ' '.join(command)
                            for command in commands))
        client.delete.assert_called_once_with(client.create.call_args.args[0])

    def test_scale_fixture_deletes_vm_after_fixture_failure(self):
        client = Mock()
        client.exec.side_effect = [None, None, None, None, RuntimeError('fixture failed')]
        with self.assertRaisesRegex(RuntimeError, 'fixture failed'):
            auto_scale_incus.run(client, 'ssh-ed25519 AAAA fixture',
                                 '/srv/nixpkgs', '/srv/e2e_fixtures')
        client.delete.assert_called_once()

    def test_auto_scale_measures_release_push_and_leaves_no_resources(self):
        calls = []
        runner = Mock(digest='a' * 64)
        for name in ('fixture', 'boot', 'run_ui', 'audit_guest', 'shutdown', 'audit_host'):
            getattr(runner, name).side_effect = lambda step=name: calls.append(step)
        runner.release_port.side_effect = lambda: calls.append('release_port')
        runner.measure_push.side_effect = lambda: (calls.append('measure_push') or {
            'profile': 'release', 'daemonSha256': runner.digest,
            'pushToEventMs': [auto_scale.PUSH_BUDGET_MS - 1] * auto_scale.MINIMUM_PUSH_SAMPLES,
        })
        with redirect_stdout(io.StringIO()) as output:
            auto_scale.run(runner)
        self.assertEqual(calls, ['fixture', 'boot', 'measure_push', 'run_ui',
                                 'audit_guest', 'shutdown', 'audit_host', 'release_port'])
        self.assertIn('maximum release push event', output.getvalue())

    def test_auto_scale_rejects_slow_push_and_still_audits_resources(self):
        calls = []
        runner = Mock(digest='a' * 64)
        runner.measure_push.return_value = {
            'profile': 'release', 'daemonSha256': runner.digest,
            'pushToEventMs': [auto_scale.PUSH_BUDGET_MS - 1]
                             * (auto_scale.MINIMUM_PUSH_SAMPLES - 1)
                             + [auto_scale.PUSH_BUDGET_MS + 1],
        }
        for name in ('audit_guest', 'shutdown', 'audit_host', 'release_port'):
            getattr(runner, name).side_effect = lambda step=name: calls.append(step)
        with self.assertRaisesRegex(ExceptionGroup, 'scale E2E failed'):
            auto_scale.run(runner)
        runner.run_ui.assert_not_called()
        self.assertEqual(calls, ['audit_guest', 'shutdown', 'audit_host', 'release_port'])

    def test_scale_port_reservation_skips_an_existing_owner(self):
        with tempfile.TemporaryDirectory() as directory:
            state_dir = Path(directory)
            reservations = state_dir / 'port-reservations'
            reservations.mkdir()
            (reservations / '2222').write_text('another-run')
            sockets = [MagicMock(), MagicMock()]
            for port, listener in zip((2222, 2223), sockets):
                listener.__enter__ = Mock(return_value=listener)
                listener.__exit__ = Mock(return_value=False)
                listener.getsockname.return_value = (auto_scale.VM_SSH_HOST, port)
            with patch.object(auto_scale.socket, 'socket', side_effect=sockets):
                port, reservation = auto_scale.reserve_port(state_dir, 'this-run')
            self.assertEqual(port, 2223)
            self.assertEqual(reservation.read_text(), 'this-run')
            self.assertEqual((reservations / '2222').read_text(), 'another-run')

    def test_scale_refuses_foreign_vm_for_measurement_and_shutdown(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.owner = 'this-run'
            runner.run_dir = Path(directory)
            runner.boot_attempted = True
            runner.vm = Mock()
            (runner.run_dir / 'meta.json').write_text('{"port":2222,"owner_token":"another-run"}')
            with self.assertRaisesRegex(RuntimeError, 'invalid run metadata'):
                runner.metadata()
            with self.assertRaisesRegex(RuntimeError, 'unowned'):
                runner.shutdown()
            runner.vm.assert_not_called()

    def test_scale_measurement_checks_owned_qemu_is_running(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.owner = 'this-run'
            runner.run_dir = Path(directory)
            runner.vm = Mock()
            metadata = {
                'port': runner.port,
                'owner_token': runner.owner,
                'qemu_identity': str(runner.run_dir / 'overlay.qcow2'),
                'pid': 42,
                'ssh_key': '/tmp/key',
                'known_hosts': '/tmp/known_hosts',
                'repo_path': '/tmp/repo',
            }
            (runner.run_dir / 'meta.json').write_text(auto_scale.json.dumps(metadata))
            self.assertEqual(runner.metadata(), metadata)
            runner.vm.assert_called_once_with('status')

    def test_push_probe_process_group_is_recorded(self):
        runner = object.__new__(auto_scale.ScaleRunner)
        runner.probe_groups = []
        process = Mock(pid=73, returncode=0)
        process.communicate.return_value = ('probe result', '')
        with patch.object(auto_scale.subprocess, 'Popen', return_value=process) as launch:
            self.assertEqual(runner.command(['probe'], 5, track_process_group=True), 'probe result')
        self.assertEqual(runner.probe_groups, [73])
        self.assertTrue(launch.call_args.kwargs['start_new_session'])

    def test_scale_audit_rejects_background_probe_descendants(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.boot_attempted = False
            runner.probe_groups = [73, 83]
            runner.command = Mock()
            for group in runner.probe_groups:
                with self.subTest(group=group):
                    runner.command.return_value = f'999 {group} child child --background'
                    with patch.object(auto_scale.Path, 'home', return_value=Path(directory)):
                        with patch.object(auto_scale, 'HOST_PROCESS_AUDIT_TIMEOUT_SECONDS', 0):
                            with self.assertRaisesRegex(RuntimeError, 'probe process groups remain'):
                                runner.audit_host()

    def test_auto_scale_rejects_unverified_probe_result(self):
        valid = {
            'profile': 'release', 'daemonSha256': 'a' * 64,
            'pushToEventMs': [auto_scale.PUSH_BUDGET_MS] * auto_scale.MINIMUM_PUSH_SAMPLES,
        }
        cases = [
            {**valid, 'profile': 'debug'},
            {**valid, 'daemonSha256': 'b' * 64},
            {**valid, 'pushToEventMs': []},
            {**valid, 'pushToEventMs': [True] * auto_scale.MINIMUM_PUSH_SAMPLES},
        ]
        self.assertEqual(len(cases), 4)
        for result in cases:
            with self.subTest(result=result):
                with self.assertRaises(RuntimeError):
                    auto_scale.assert_release_push(result, valid['daemonSha256'])

    def test_auto_scale_audits_qemu_process_and_host_staging(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory)
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.boot_attempted = True
            runner.probe_groups = []
            runner.run_dir = home / 'run' / '2222'
            runner.command = Mock(return_value=(
                f'42 42 qemu-system-x86_64 qemu-system-x86_64 '
                f'-drive file={runner.run_dir / "overlay.qcow2"}'
            ))
            with patch.object(auto_scale.Path, 'home', return_value=home):
                with self.assertRaisesRegex(RuntimeError, 'QEMU process remains'):
                    runner.audit_host()
                runner.command.return_value = '1 1 python3 python3 worker.py'
                staging = home / '.gitvane-stage-leftover'
                staging.mkdir()
                with self.assertRaisesRegex(RuntimeError, 'staging directories remain'):
                    runner.audit_host()
                staging.rmdir()
                runner.audit_host()

    def test_auto_scale_cleans_up_after_vm_boot_failure(self):
        runner = Mock()
        runner.boot.side_effect = RuntimeError('boot failed')
        with self.assertRaisesRegex(ExceptionGroup, 'scale E2E failed'):
            auto_scale.run(runner)
        runner.measure_push.assert_not_called()
        runner.audit_guest.assert_not_called()
        runner.shutdown.assert_called_once()
        runner.audit_host.assert_called_once()
        runner.release_port.assert_called_once()


if __name__ == '__main__':
    unittest.main()
