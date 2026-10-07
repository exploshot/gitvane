import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import threading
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

    def test_scale_fixture_checks_local_identity_before_deleting_incus_vm(self):
        client = Mock()
        identity = {'manifest': {'scale': 'large', 'head': 'a' * 40},
                    'refsSha256': 'b' * 64}
        auto_scale_incus.run(client, 'ssh-ed25519 AAAA fixture',
                             '/srv/nixpkgs', '/srv/e2e_fixtures', identity)
        commands = [call.args[1] for call in client.exec.call_args_list]
        checks = [command for command in commands if len(command) > 3
                  and command[:2] == ['python3', '-c'] and command[3] == json.dumps(identity)]
        self.assertEqual(len(checks), 1)
        self.assertIn('refsSha256', checks[0][2])
        self.assertIn('rev-parse', checks[0][2])
        compile(checks[0][2], '<incus identity check>', 'exec')
        client.delete.assert_called_once()

    def test_scale_fixture_identity_mismatch_still_deletes_incus_vm(self):
        client = Mock()
        client.exec.side_effect = [None] * 6 + [RuntimeError('fixture identity mismatch')]
        with self.assertRaisesRegex(RuntimeError, 'fixture identity mismatch'):
            auto_scale_incus.run(client, 'ssh-ed25519 AAAA fixture',
                                 '/srv/nixpkgs', '/srv/e2e_fixtures',
                                 {'manifest': {}, 'refsSha256': 'b' * 64})
        client.delete.assert_called_once()

    def test_incus_identity_check_rejects_manifest_head_and_reference_mismatches(self):
        manifest = {'scale': 'large', 'commits': auto_scale_incus.MINIMUM_COMMITS,
                    'objectFiles': 1, 'head': 'a' * 40}
        references = f"{'a' * 40} refs/heads/main\n"
        identity = {'manifest': manifest, 'refsSha256': auto_scale.refs_digest(references)}
        cases = [
            ({**identity, 'manifest': {**manifest, 'head': 'b' * 40}},
             'a' * 40, references, 'manifest identity mismatch'),
            (identity, 'b' * 40, references, 'HEAD identity mismatch'),
            (identity, 'a' * 40, f"{'b' * 40} refs/heads/main\n",
             'references identity mismatch'),
        ]
        self.assertEqual(len(cases), 3)
        for expected, head, refs, message in cases:
            with self.subTest(message=message):
                responses = [subprocess.CompletedProcess([], 0, head),
                             subprocess.CompletedProcess([], 0, refs)]
                with patch.object(auto_scale_incus.Path, 'read_text',
                                  return_value=json.dumps(manifest)):
                    with patch.object(subprocess, 'run', side_effect=responses):
                        with patch.object(sys, 'argv', ['python3', json.dumps(expected)]):
                            with self.assertRaisesRegex(AssertionError, message):
                                exec(auto_scale_incus.IDENTITY_CHECK, {})

    def test_combined_runner_passes_verified_local_identity_to_incus(self):
        runner = object.__new__(auto_scale.ScaleRunner)
        runner.args = Mock(public_key=Mock(), source='/srv/nixpkgs',
                           fixture_binary='/srv/e2e_fixtures', incus_endpoint='https://incus',
                           incus_ca=Path('/tmp/ca'), incus_cert=Path('/tmp/cert'),
                           incus_key=Path('/tmp/key'))
        runner.args.public_key.read_text.return_value = 'ssh-ed25519 AAAA fixture'
        identity = {'manifest': {'head': 'a' * 40}, 'refsSha256': 'b' * 64}
        runner.repository_identity = Mock(return_value=identity)
        with patch.object(auto_scale, 'IncusClient') as client:
            with patch.object(auto_scale.auto_scale_incus, 'run') as incus_run:
                runner.fixture()
        self.assertEqual(runner.fixture_identity, identity)
        incus_run.assert_called_once_with(client.return_value, 'ssh-ed25519 AAAA fixture',
                                          '/srv/nixpkgs', '/srv/e2e_fixtures', identity)

    def test_auto_scale_measures_release_push_and_leaves_no_resources(self):
        calls = []
        runner = Mock(digest='a' * 64)
        for name in ('fixture', 'boot', 'provision_scale_fixture', 'run_ui',
                     'audit_guest', 'shutdown', 'audit_host'):
            getattr(runner, name).side_effect = lambda step=name: calls.append(step)
        runner.release_port.side_effect = lambda: calls.append('release_port')
        runner.measure_push.side_effect = lambda: (calls.append('measure_push') or {
            'pushToEventMs': [auto_scale.PUSH_BUDGET_MS - 1] * auto_scale.MINIMUM_PUSH_SAMPLES,
        })
        with redirect_stdout(io.StringIO()) as output:
            auto_scale.run(runner)
        self.assertEqual(calls, ['fixture', 'boot', 'provision_scale_fixture',
                                 'measure_push', 'run_ui',
                                 'audit_guest', 'shutdown', 'audit_host', 'release_port'])
        self.assertIn('maximum release push event', output.getvalue())

    def test_auto_scale_rejects_slow_push_and_still_audits_resources(self):
        calls = []
        runner = Mock(digest='a' * 64)
        runner.measure_push.return_value = {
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

    def test_scale_fixture_is_copied_into_qemu_and_counted_before_probe(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.digest = 'a' * 64
            runner.args = Mock(repository=Path(directory), daemon_bundle=Path('/tmp/bundle'))
            runner.fixture_identity = {'manifest': {'commits': auto_scale_incus.MINIMUM_COMMITS,
                                                    'head': 'a' * 40},
                                       'refsSha256': auto_scale.refs_digest('ref output')}
            runner.repository_identity = Mock(return_value=runner.fixture_identity)
            runner.environment = {'GITVANE_REMOTE_VM_PORT_OWNER': 'this-run'}
            runner.metadata = Mock(return_value={
                'ssh_key': '/tmp/key', 'known_hosts': '/tmp/hosts',
                'repo_path': '/home/gitvane/fixture-repo',
            })
            count = str(auto_scale_incus.MINIMUM_COMMITS)
            runner.command = Mock(side_effect=['', count, 'a' * 40, 'ref output', '', '{}'])
            runner.provision_scale_fixture()
            transfer = runner.command.call_args_list[0]
            self.assertEqual(transfer.args[0][0], 'scp')
            self.assertEqual(transfer.args[0][-1],
                             f'{auto_scale.VM_SSH_USER}@{auto_scale.VM_SSH_HOST}:'
                             f'{auto_scale.GUEST_SCALE_REPOSITORY}')
            guest_count = runner.command.call_args_list[1]
            self.assertEqual(guest_count.args[0][-6:],
                             ['git', '-C', auto_scale.GUEST_SCALE_REPOSITORY,
                              'rev-list', '--count', '--all'])
            runner.measure_push()
            self.assertEqual(runner.command.call_args_list[4].args[0][-1],
                             f'{auto_scale.VM_SSH_USER}@{auto_scale.VM_SSH_HOST}:'
                             f'{auto_scale.GUEST_DAEMON}')
            probe = runner.command.call_args_list[5]
            self.assertEqual(probe.args[0][-3:],
                             [auto_scale.GUEST_DAEMON, auto_scale.GUEST_SCALE_REPOSITORY,
                              runner.digest])
            self.assertEqual(probe.kwargs['input_text'], auto_scale.PUSH_PROBE.read_text())

    def test_scale_fixture_rejects_qemu_count_mismatch_before_probe(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.args = Mock(repository=Path(directory))
            runner.fixture_identity = {'manifest': {'commits': auto_scale_incus.MINIMUM_COMMITS},
                                       'refsSha256': 'b' * 64}
            runner.repository_identity = Mock(return_value=runner.fixture_identity)
            runner.environment = {}
            runner.metadata = Mock(return_value={'ssh_key': '/tmp/key', 'known_hosts': '/tmp/hosts'})
            runner.command = Mock(side_effect=['', '8'])
            with self.assertRaisesRegex(RuntimeError, 'QEMU scale fixture commit count mismatch'):
                runner.provision_scale_fixture()
            self.assertFalse(hasattr(runner, 'guest_repository'))

    def test_scale_fixture_rejects_different_local_identity_before_qemu_transfer(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.args = Mock(repository=Path(directory))
            runner.fixture_identity = {'manifest': {'head': 'a' * 40},
                                       'refsSha256': 'b' * 64}
            runner.repository_identity = Mock(return_value={
                'manifest': {'head': 'c' * 40}, 'refsSha256': 'd' * 64,
            })
            runner.metadata = Mock(return_value={})
            runner.command = Mock()
            with self.assertRaisesRegex(RuntimeError, 'identity'):
                runner.provision_scale_fixture()
            runner.command.assert_not_called()

    def test_scale_repository_rejects_manifest_with_unrelated_head(self):
        with tempfile.TemporaryDirectory() as directory:
            repository = Path(directory)
            (repository / 'gitvane-e2e-fixture.json').write_text(json.dumps({
                'scale': 'large', 'commits': auto_scale_incus.MINIMUM_COMMITS,
                'branches': 1, 'objectFiles': 1, 'head': 'a' * 40,
            }))
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.args = Mock(repository=repository)
            runner.command = Mock(side_effect=['true', str(auto_scale_incus.MINIMUM_COMMITS),
                                               'b' * 40, 'refs/heads/main'])
            with self.assertRaisesRegex(RuntimeError, 'manifest'):
                runner.repository_identity()

    def test_scale_fixture_rejects_qemu_ref_identity_mismatch_before_probe(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.environment = {}
            runner.fixture_identity = {'manifest': {'commits': auto_scale_incus.MINIMUM_COMMITS,
                                                    'head': 'a' * 40}, 'refsSha256': 'b' * 64}
            runner.repository_identity = Mock(return_value=runner.fixture_identity)
            runner.metadata = Mock(return_value={'ssh_key': '/tmp/key',
                                                 'known_hosts': '/tmp/hosts'})
            runner.command = Mock(side_effect=['', str(auto_scale_incus.MINIMUM_COMMITS),
                                               'a' * 40, 'different refs'])
            runner.args = Mock(repository=Path(directory))
            with self.assertRaisesRegex(RuntimeError, 'identity'):
                runner.provision_scale_fixture()
            self.assertFalse(hasattr(runner, 'guest_repository'))

    def test_ui_probe_rejects_repository_changed_after_qemu_probe(self):
        runner = object.__new__(auto_scale.ScaleRunner)
        runner.fixture_identity = {'manifest': {'head': 'a' * 40}, 'refsSha256': 'b' * 64}
        runner.repository_identity = Mock(return_value={
            'manifest': {'head': 'c' * 40}, 'refsSha256': 'd' * 64,
        })
        with patch.object(auto_scale.auto_scale_ui, 'run_started') as ui:
            with self.assertRaisesRegex(RuntimeError, 'identity'):
                runner.run_ui()
        ui.assert_not_called()

    def test_scale_fixture_refuses_symlink_before_transfer(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'objects').mkdir()
            (root / 'objects' / 'outside').symlink_to(root.parent, target_is_directory=True)
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.args = Mock(repository=root)
            runner.metadata = Mock(return_value={})
            runner.command = Mock()
            with self.assertRaisesRegex(RuntimeError, 'contains a symlink'):
                runner.provision_scale_fixture()
            runner.command.assert_not_called()

    def test_timed_out_probe_kills_and_reaps_process_group(self):
        runner = object.__new__(auto_scale.ScaleRunner)
        runner.probe_groups = Mock()
        process = Mock(pid=73)
        timeout = subprocess.TimeoutExpired(['probe'], 1)
        process.communicate.side_effect = [timeout, ('', ''), ('', '')]
        with patch.object(auto_scale.subprocess, 'Popen', return_value=process):
            with patch.object(auto_scale.os, 'killpg') as kill:
                with patch.object(auto_scale, 'process_group_alive', return_value=True):
                    with patch.object(auto_scale, 'HOST_PROCESS_AUDIT_TIMEOUT_SECONDS', 0):
                        with self.assertRaises(subprocess.TimeoutExpired):
                            runner.command(['probe'], 1, track_process_group=True)
        self.assertEqual(kill.call_args_list, [
            unittest.mock.call(73, auto_scale.signal.SIGTERM),
            unittest.mock.call(73, auto_scale.signal.SIGKILL),
        ])
        self.assertEqual(process.communicate.call_count, 3)
        runner.probe_groups.append.assert_called_once_with(73)

    def test_shutdown_without_metadata_still_stops_owned_qemu(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.run_dir = Path(directory)
            runner.boot_attempted = True
            runner.vm = Mock()
            runner.shutdown()
            runner.vm.assert_called_once_with('down')

    def test_push_probe_process_group_is_recorded(self):
        runner = object.__new__(auto_scale.ScaleRunner)
        runner.probe_groups = Mock()
        process = Mock(pid=73, returncode=0)
        process.communicate.return_value = ('probe result', '')
        with patch.object(auto_scale.subprocess, 'Popen', return_value=process) as launch:
            self.assertEqual(runner.command(['probe'], 5, track_process_group=True), 'probe result')
        runner.probe_groups.append.assert_called_once_with(73)
        self.assertTrue(launch.call_args.kwargs['start_new_session'])

    def test_scale_audit_rejects_background_probe_descendants(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.boot_attempted = False
            runner.probe_groups = Mock(roots=[73, 83])
            runner.command = Mock()
            for group in runner.probe_groups.roots:
                with self.subTest(group=group):
                    runner.command.return_value = f'999 1 {group} child child --background'
                    runner.probe_groups.snapshot.return_value = [runner.command.return_value]
                    with patch.object(auto_scale.Path, 'home', return_value=Path(directory)):
                        with patch.object(auto_scale, 'HOST_PROCESS_AUDIT_TIMEOUT_SECONDS', 0):
                            with self.assertRaisesRegex(RuntimeError, 'probe descendants remain'):
                                runner.audit_host()

    def test_host_audit_tracks_child_after_new_session_and_reparenting(self):
        first = '73 1 73 probe probe\n84 73 84 child child --detach'
        second = '84 1 84 child child --detach'
        tracked, initial = auto_scale.descendants(first, [73], set())
        self.assertEqual(len(initial), 2)
        tracked, remaining = auto_scale.descendants(second, [73], tracked)
        self.assertEqual(tracked, {73, 84})
        self.assertEqual(remaining, ['84 1 84 child child --detach'])

    def test_host_sampler_records_failure_after_tracking_reparented_child(self):
        sampled_child = threading.Event()
        calls = []

        def sample(*args, **kwargs):
            calls.append(None)
            if len(calls) == 1:
                return subprocess.CompletedProcess(args[0], 0, '73 1 73 probe probe', '')
            if len(calls) == 2:
                sampled_child.set()
                return subprocess.CompletedProcess(args[0], 0,
                                                   '84 73 84 child child --detach', '')
            raise RuntimeError('sampler failed')

        with patch.object(auto_scale.subprocess, 'run', side_effect=sample):
            with patch.object(auto_scale, 'HOST_PROCESS_AUDIT_POLL_SECONDS', 0.001):
                tracker = auto_scale.ProcessTracker()
                tracker.append(73)
                self.assertTrue(sampled_child.wait(1))
                tracker.thread.join(1)
                self.assertIn(84, tracker.known)
                with self.assertRaisesRegex(RuntimeError, 'sampler failed'):
                    tracker.stop()

    def test_host_audit_rejects_reparented_child_in_another_group(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.boot_attempted = False
            tracker = Mock(roots=[73], known={73, 84})
            tracker.snapshot.side_effect = lambda output: auto_scale.descendants(
                output, tracker.roots, tracker.known)[1]
            runner.probe_groups = tracker
            runner.command = Mock(return_value='84 1 84 child child --detach')
            with patch.object(auto_scale.Path, 'home', return_value=Path(directory)):
                with patch.object(auto_scale, 'HOST_PROCESS_AUDIT_TIMEOUT_SECONDS', 0):
                    with self.assertRaisesRegex(RuntimeError, 'probe descendants remain'):
                        runner.audit_host()

    def test_auto_scale_rejects_invalid_measurements(self):
        valid = {'pushToEventMs': [auto_scale.PUSH_BUDGET_MS]
                 * auto_scale.MINIMUM_PUSH_SAMPLES}
        cases = [
            {**valid, 'pushToEventMs': []},
            {**valid, 'pushToEventMs': [True] * auto_scale.MINIMUM_PUSH_SAMPLES},
        ]
        self.assertEqual(len(cases), 2)
        for result in cases:
            with self.subTest(result=result):
                with self.assertRaises(RuntimeError):
                    auto_scale.assert_release_push(result)

    def test_auto_scale_audits_qemu_process_and_host_staging(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory)
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.boot_attempted = True
            runner.probe_groups = Mock(roots=[])
            runner.probe_groups.snapshot.return_value = []
            runner.run_dir = home / 'run' / '2222'
            runner.command = Mock(return_value=(
                f'42 1 42 qemu-system-x86_64 qemu-system-x86_64 '
                f'-drive file={runner.run_dir / "overlay.qcow2"}'
            ))
            with patch.object(auto_scale.Path, 'home', return_value=home):
                with self.assertRaisesRegex(RuntimeError, 'QEMU process remains'):
                    runner.audit_host()
                runner.command.return_value = '1 0 1 python3 python3 worker.py'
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

    def test_scale_keeps_port_reservation_when_vm_cleanup_fails(self):
        runner = Mock()
        runner.boot.side_effect = RuntimeError('boot timed out')
        runner.shutdown.side_effect = RuntimeError('QEMU still running')
        with self.assertRaisesRegex(ExceptionGroup, 'scale E2E failed'):
            auto_scale.run(runner)
        runner.release_port.assert_not_called()

    def test_scale_keeps_port_reservation_when_host_audit_fails(self):
        runner = Mock()
        runner.boot.side_effect = RuntimeError('boot timed out')
        runner.audit_host.side_effect = RuntimeError('QEMU still running')
        with self.assertRaisesRegex(ExceptionGroup, 'scale E2E failed'):
            auto_scale.run(runner)
        runner.release_port.assert_not_called()


if __name__ == '__main__':
    unittest.main()
