import importlib.util
import io
import json
import socket
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_constants import PROTOCOL_VERSION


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
    def test_configured_ssh_endpoint_is_used(self):
        args = Mock(ssh_host='remote-host', ssh_port=2222)
        self.assertEqual(auto_scale.configured_ssh_endpoint(args), ('remote-host', 2222))

    def test_ssh_endpoint_defaults_to_local_qemu(self):
        self.assertEqual(auto_scale.configured_ssh_endpoint(Mock(ssh_host=None, ssh_port=None)),
                         (auto_scale.DEFAULT_VM_SSH_HOST, None))

    def test_boot_binds_qemu_ssh_forward_to_configured_host(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.ssh_host = '192.0.2.10'
            runner.run_dir = Path(directory) / 'run'
            runner.environment = {}
            runner.command = Mock()

            runner.boot()

            self.assertEqual(runner.command.call_args.args[0], [
                sys.executable, str(auto_scale.VM), 'up', '--port', '2222',
                '--bind', '192.0.2.10',
            ])

    def test_auto_scale_target_runs_combined_runner(self):
        makefile = SCALE_SOURCE.parents[2] / 'Makefile'
        self.assertIn('test-e2e-auto-scale:\n\t$(GATE_PRECOMMAND) python3 tools/e2e/auto_scale.py',
                      makefile.read_text())

    def test_combined_runner_rejects_darwin_before_validation_or_launch(self):
        with patch.object(auto_scale.platform, 'system', return_value='Darwin'):
            with patch.object(sys, 'argv', ['auto_scale.py']):
                with patch.object(auto_scale.subprocess, 'Popen') as launch:
                    with patch.object(auto_scale, 'reserve_port') as reserve:
                        with self.assertRaisesRegex(
                                auto_scale.ProcessContainmentError,
                                'Linux-only.*child subreaper containment'):
                            auto_scale.main()
        launch.assert_not_called()
        reserve.assert_not_called()

    def test_combined_runner_rejects_darwin_daemon_target(self):
        with patch.object(auto_scale.platform, 'system', return_value='Darwin'):
            with patch.object(auto_scale.platform, 'machine', return_value='arm64'):
                with self.assertRaisesRegex(RuntimeError, 'unsupported headless QEMU host'):
                    auto_scale.release_daemon_identity(Path('/nonexistent/daemon-bundle'))

    def test_combined_runner_requires_live_provider_test_binary(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ('key', 'ca', 'cert', 'incus-key', 'app'):
                (root / name).touch(mode=0o700)
            (root / 'repository').mkdir()
            (root / 'bundle').mkdir()
            missing = root / 'live_remote'
            args = ['auto_scale.py', '--incus-endpoint', 'https://incus.example',
                    '--public-key', str(root / 'key'), '--incus-ca', str(root / 'ca'),
                    '--incus-cert', str(root / 'cert'), '--incus-key', str(root / 'incus-key'),
                    '--source', '/srv/nixpkgs', '--fixture-binary', '/srv/e2e_fixtures',
                    '--repository', str(root / 'repository'), '--app-binary', str(root / 'app'),
                    '--daemon-bundle', str(root / 'bundle'), '--live-test-binary', str(missing)]
            with patch.object(auto_scale, 'require_linux_subreaper_host'):
                with patch.object(auto_scale, 'ScaleRunner') as runner:
                    with patch.object(sys, 'argv', args), redirect_stderr(io.StringIO()) as output:
                        with self.assertRaises(SystemExit) as caught:
                            auto_scale.main()
            self.assertEqual(caught.exception.code, 2)
            self.assertIn(f'missing required file: {missing}', output.getvalue())
            runner.assert_not_called()

    def test_combined_runner_accepts_local_incus_socket(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ('key', 'app', 'live_remote'):
                path = root / name
                path.touch(mode=0o700)
            (root / 'repository').mkdir()
            (root / 'bundle').mkdir()
            incus_socket = root / 'incus.socket'
            args = ['auto_scale.py', '--incus-socket', str(incus_socket),
                    '--public-key', str(root / 'key'), '--source', '/srv/nixpkgs',
                    '--fixture-binary', '/srv/e2e_fixtures', '--repository',
                    str(root / 'repository'), '--app-binary', str(root / 'app'),
                    '--daemon-bundle', str(root / 'bundle'), '--live-test-binary',
                    str(root / 'live_remote')]
            with socket.socket(socket.AF_UNIX) as listener:
                listener.bind(str(incus_socket))
                with patch.dict(auto_scale.os.environ, {}, clear=True):
                    with patch.object(auto_scale, 'require_linux_subreaper_host'):
                        with patch.object(auto_scale, 'ScaleRunner') as runner:
                            with patch.object(auto_scale, 'run') as run:
                                with patch.object(sys, 'argv', args):
                                    auto_scale.main()
            selected = runner.call_args.args[0]
            self.assertIsNone(selected.incus_endpoint)
            self.assertEqual(selected.incus_socket, incus_socket)
            run.assert_called_once_with(runner.return_value)

    def test_combined_runner_rejects_missing_local_incus_socket(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            missing = root / 'incus.socket'
            for name in ('key', 'app', 'live_remote'):
                (root / name).touch(mode=0o700)
            (root / 'repository').mkdir()
            (root / 'bundle').mkdir()
            args = ['auto_scale.py', '--incus-socket', str(missing),
                    '--public-key', str(root / 'key'), '--source', '/srv/nixpkgs',
                    '--fixture-binary', '/srv/e2e_fixtures', '--repository',
                    str(root / 'repository'), '--app-binary', str(root / 'app'),
                    '--daemon-bundle', str(root / 'bundle'), '--live-test-binary',
                    str(root / 'live_remote')]
            with patch.dict(auto_scale.os.environ, {}, clear=True):
                with patch.object(auto_scale, 'require_linux_subreaper_host'):
                    with patch.object(sys, 'argv', args), redirect_stderr(io.StringIO()) as output:
                        with self.assertRaises(SystemExit) as caught:
                            auto_scale.main()
            self.assertEqual(caught.exception.code, 2)
            self.assertIn(f'missing local Incus socket: {missing}', output.getvalue())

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
                           incus_socket=Path('/tmp/incus.socket'),
                           incus_ca=Path('/tmp/ca'), incus_cert=Path('/tmp/cert'),
                           incus_key=Path('/tmp/key'))
        runner.args.public_key.read_text.return_value = 'ssh-ed25519 AAAA fixture'
        identity = {'manifest': {'head': 'a' * 40}, 'refsSha256': 'b' * 64}
        runner.repository_identity = Mock(return_value=identity)
        with patch.object(auto_scale, 'IncusClient') as client:
            with patch.object(auto_scale.auto_scale_incus, 'run') as incus_run:
                runner.fixture()
        self.assertEqual(runner.fixture_identity, identity)
        client.assert_called_once_with(endpoint='https://incus', ca_file=Path('/tmp/ca'),
                                       cert_file=Path('/tmp/cert'), key_file=Path('/tmp/key'))
        incus_run.assert_called_once_with(client.return_value, 'ssh-ed25519 AAAA fixture',
                                          '/srv/nixpkgs', '/srv/e2e_fixtures', identity)

    def test_combined_runner_uses_local_incus_socket_for_fixture(self):
        runner = object.__new__(auto_scale.ScaleRunner)
        runner.args = Mock(public_key=Mock(), source='/srv/nixpkgs',
                           fixture_binary='/srv/e2e_fixtures', incus_endpoint=None,
                           incus_socket=Path('/tmp/incus.socket'))
        runner.args.public_key.read_text.return_value = 'ssh-ed25519 AAAA fixture'
        identity = {'manifest': {'head': 'a' * 40}, 'refsSha256': 'b' * 64}
        runner.repository_identity = Mock(return_value=identity)
        with patch.object(auto_scale, 'IncusClient') as client:
            with patch.object(auto_scale.auto_scale_incus, 'run') as incus_run:
                runner.fixture()
        client.assert_called_once_with(socket_path='/tmp/incus.socket')
        incus_run.assert_called_once_with(client.return_value, 'ssh-ed25519 AAAA fixture',
                                          '/srv/nixpkgs', '/srv/e2e_fixtures', identity)

    def test_auto_scale_measures_release_push_and_leaves_no_resources(self):
        calls = []
        runner = Mock(digest='a' * 64)
        for name in ('fixture', 'boot', 'provision_scale_fixture', 'consented_stage_lifecycle', 'run_ui',
                     'audit_guest', 'shutdown', 'audit_host'):
            getattr(runner, name).side_effect = lambda step=name: calls.append(step)
        runner.release_port.side_effect = lambda: calls.append('release_port')
        runner.measure_push.side_effect = lambda: (calls.append('measure_push') or {
            'pushToEventMs': [auto_scale.PUSH_BUDGET_MS - 1] * auto_scale.MINIMUM_PUSH_SAMPLES,
        })
        with redirect_stdout(io.StringIO()) as output:
            auto_scale.run(runner)
        self.assertEqual(calls, ['fixture', 'boot', 'provision_scale_fixture',
                                 'measure_push', 'consented_stage_lifecycle', 'run_ui',
                                 'audit_guest', 'shutdown', 'audit_host', 'release_port'])
        self.assertIn('maximum release push event', output.getvalue())

    def test_consented_stage_lifecycle_cleans_remote_resources(self):
        runner = object.__new__(auto_scale.ScaleRunner)
        runner.port = 2222
        runner.ssh_host = auto_scale.DEFAULT_VM_SSH_HOST
        runner.environment = {'GITVANE_REMOTE_VM_PORT_OWNER': 'this-run'}
        runner.args = Mock(daemon_bundle=Path('/tmp/bundle'),
                           live_test_binary=Path('/tmp/live_remote'))
        runner.metadata = Mock(return_value={
            'host': '127.0.0.1', 'user': 'gitvane', 'ssh_key': '/tmp/key',
            'known_hosts': '/tmp/known_hosts', 'repo_path': '/home/gitvane/fixture-repo',
        })
        success = (f'{auto_scale.STAGE_LIFECYCLE_CASE_RESULT}\n'
                   f'{auto_scale.STAGE_LIFECYCLE_RESULT} 0 ignored;')
        runner.command = Mock(return_value=success)
        runner.consented_stage_lifecycle()
        args, timeout = runner.command.call_args.args
        self.assertEqual(args, ['/tmp/live_remote', '--ignored', '--exact',
                                auto_scale.STAGE_LIFECYCLE_TEST])
        self.assertEqual(timeout, auto_scale.STAGE_LIFECYCLE_TIMEOUT_SECONDS)
        self.assertTrue(runner.command.call_args.kwargs['track_process_group'])
        environment = runner.command.call_args.kwargs['environment']
        self.assertEqual(environment['GITVANE_LIVE_SSH_HOST'], runner.ssh_host)
        self.assertEqual(environment['GITVANE_LIVE_SSH_PORT'], '2222')
        self.assertEqual(environment['GITVANE_LIVE_SSH_USER'], auto_scale.VM_SSH_USER)
        self.assertEqual(environment['GITVANE_LIVE_SSH_KEY'], '/tmp/key')
        self.assertEqual(environment['GITVANE_LIVE_SSH_KNOWN_HOSTS'], '/tmp/known_hosts')
        self.assertEqual(environment['GITVANE_LIVE_REPO_PATH'], '/home/gitvane/fixture-repo')
        self.assertEqual(environment['GITVANE_LIVE_DAEMON_BUNDLE'], '/tmp/bundle')
        self.assertNotIn('GITVANE_LIVE_STOP_SSH_AGENT', environment)
        runner.command.return_value = 'running 0 tests\ntest result: ok. 0 passed; 0 failed;'
        with self.assertRaisesRegex(RuntimeError, 'did not run exactly once'):
            runner.consented_stage_lifecycle()

        for failure in ('denied consent', 'leftover stage path', 'orphaned daemon'):
            with self.subTest(failure=failure):
                calls = []
                owned = Mock()
                owned.measure_push.return_value = {
                    'pushToEventMs': [auto_scale.PUSH_BUDGET_MS - 1]
                                     * auto_scale.MINIMUM_PUSH_SAMPLES,
                }
                owned.consented_stage_lifecycle.side_effect = RuntimeError(failure)
                for name in ('audit_guest', 'shutdown', 'audit_host', 'release_port'):
                    getattr(owned, name).side_effect = lambda step=name: calls.append(step)
                with self.assertRaises(ExceptionGroup) as caught:
                    auto_scale.run(owned)
                self.assertTrue(any(failure in str(error) for error in caught.exception.exceptions))
                owned.run_ui.assert_not_called()
                self.assertEqual(calls, ['audit_guest', 'shutdown', 'audit_host', 'release_port'])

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

    def test_sigterm_during_probe_runs_teardown_and_restores_handler(self):
        calls = []
        runner = Mock()
        for name in ('audit_guest', 'shutdown', 'audit_host', 'release_port'):
            getattr(runner, name).side_effect = lambda step=name: calls.append(step)

        def terminate():
            handler = auto_scale.signal.getsignal(auto_scale.signal.SIGTERM)
            self.assertTrue(callable(handler))
            handler(auto_scale.signal.SIGTERM, None)

        runner.measure_push.side_effect = terminate
        previous = auto_scale.signal.getsignal(auto_scale.signal.SIGTERM)
        with self.assertRaises(ExceptionGroup) as failure:
            auto_scale.run(runner)
        self.assertIn('SIGTERM', str(failure.exception.exceptions[0]))
        self.assertEqual(calls, ['audit_guest', 'shutdown', 'audit_host', 'release_port'])
        self.assertEqual(auto_scale.signal.getsignal(auto_scale.signal.SIGTERM), previous)

    def test_sigterm_during_incus_fixture_deletes_instance_before_teardown(self):
        calls = []
        client = Mock()
        runner = Mock()

        def terminate():
            handler = auto_scale.signal.getsignal(auto_scale.signal.SIGTERM)
            self.assertTrue(callable(handler))
            handler(auto_scale.signal.SIGTERM, None)

        client.start.side_effect = lambda name: terminate()
        client.delete.side_effect = lambda name: calls.append('delete')
        runner.fixture.side_effect = lambda: auto_scale_incus.run(
            client, 'ssh-ed25519 AAAA fixture', '/srv/nixpkgs', '/srv/e2e_fixtures')
        for name in ('shutdown', 'audit_host', 'release_port'):
            getattr(runner, name).side_effect = lambda step=name: calls.append(step)

        with self.assertRaises(ExceptionGroup) as failure:
            auto_scale.run(runner)
        self.assertIsInstance(failure.exception.exceptions[0], auto_scale.ScaleTerminated)
        client.delete.assert_called_once_with(client.create.call_args.args[0])
        runner.boot.assert_not_called()
        runner.audit_guest.assert_not_called()
        self.assertEqual(calls, ['delete', 'shutdown', 'audit_host', 'release_port'])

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
                listener.getsockname.return_value = (auto_scale.DEFAULT_VM_SSH_HOST, port)
            with patch.object(auto_scale.socket, 'socket', side_effect=sockets):
                port, reservation = auto_scale.reserve_port(state_dir, 'this-run')
            self.assertEqual(port, 2223)
            self.assertEqual(reservation.read_text(), 'this-run')
            self.assertEqual((reservations / '2222').read_text(), 'another-run')

    def test_scale_port_reservation_binds_configured_ssh_host(self):
        with tempfile.TemporaryDirectory() as directory:
            listener = MagicMock()
            listener.__enter__ = Mock(return_value=listener)
            listener.__exit__ = Mock(return_value=False)
            listener.getsockname.return_value = ('192.0.2.10', 2222)
            with patch.object(auto_scale.socket, 'socket', return_value=listener):
                port, _reservation = auto_scale.reserve_port(
                    Path(directory), 'this-run', 2222, '192.0.2.10')
            self.assertEqual(port, 2222)
            listener.bind.assert_called_once_with(('192.0.2.10', 2222))

    def test_scale_refuses_foreign_vm_for_measurement_and_shutdown(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.owner = 'this-run'
            runner.ssh_host = auto_scale.DEFAULT_VM_SSH_HOST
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
            runner.ssh_host = auto_scale.DEFAULT_VM_SSH_HOST
            runner.run_dir = Path(directory)
            runner.vm = Mock()
            metadata = {
                'port': runner.port,
                'owner_token': runner.owner,
                'qemu_identity': str(runner.run_dir / 'overlay.qcow2'),
                'pid': 42,
                'host': auto_scale.DEFAULT_VM_SSH_HOST,
                'user': auto_scale.VM_SSH_USER,
                'ssh_key': '/tmp/key',
                'known_hosts': '/tmp/known_hosts',
                'repo_path': '/tmp/repo',
            }
            (runner.run_dir / 'meta.json').write_text(auto_scale.json.dumps(metadata))
            self.assertEqual(runner.metadata(), metadata)
            runner.vm.assert_called_once_with('status')
            runner.ssh_host = '192.0.2.10'
            metadata['host'] = runner.ssh_host
            (runner.run_dir / 'meta.json').write_text(auto_scale.json.dumps(metadata))
            self.assertEqual(runner.metadata(), metadata)
            metadata['host'] = auto_scale.DEFAULT_VM_SSH_HOST
            (runner.run_dir / 'meta.json').write_text(auto_scale.json.dumps(metadata))
            with self.assertRaisesRegex(RuntimeError, 'invalid run metadata'):
                runner.metadata()

    def test_scale_fixture_is_copied_into_qemu_and_counted_before_probe(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.digest = 'a' * 64
            runner.protocol_version = PROTOCOL_VERSION
            runner.ssh_host = 'remote-host'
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
                             f'{auto_scale.VM_SSH_USER}@{runner.ssh_host}:'
                             f'{auto_scale.GUEST_SCALE_REPOSITORY}')
            guest_count = runner.command.call_args_list[1]
            self.assertEqual(guest_count.args[0][-6:],
                             ['git', '-C', auto_scale.GUEST_SCALE_REPOSITORY,
                              'rev-list', '--count', '--all'])
            runner.measure_push()
            self.assertEqual(runner.command.call_args_list[4].args[0][-1],
                             f'{auto_scale.VM_SSH_USER}@{runner.ssh_host}:'
                             f'{auto_scale.GUEST_DAEMON}')
            probe = runner.command.call_args_list[5]
            self.assertEqual(probe.args[0][-4:],
                             [auto_scale.GUEST_DAEMON, auto_scale.GUEST_SCALE_REPOSITORY,
                              runner.digest, str(runner.protocol_version)])
            self.assertEqual(probe.kwargs['input_text'], auto_scale.PUSH_PROBE.read_text())

    def test_scale_fixture_rejects_qemu_count_mismatch_before_probe(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.port = 2222
            runner.ssh_host = auto_scale.DEFAULT_VM_SSH_HOST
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
            runner.ssh_host = auto_scale.DEFAULT_VM_SSH_HOST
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

    def test_shutdown_without_metadata_still_stops_owned_qemu(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.run_dir = Path(directory)
            runner.boot_attempted = True
            runner.vm = Mock()
            runner.shutdown()
            runner.vm.assert_called_once_with('down')

    def test_push_probe_starts_new_process_group(self):
        runner = object.__new__(auto_scale.ScaleRunner)
        process = Mock(pid=73, returncode=0)
        process.communicate.return_value = ('probe result', '')
        with patch.object(auto_scale.subprocess, 'Popen', return_value=process) as launch:
            self.assertEqual(runner.command(['probe'], 5, track_process_group=True), 'probe result')
        self.assertTrue(launch.call_args.kwargs['start_new_session'])

    def test_scale_runner_enables_subreaper_before_reserving_port(self):
        calls = []
        args = Mock(daemon_bundle=Path('/tmp/bundle'))
        with patch.object(auto_scale, 'enable_subreaper', side_effect=lambda: calls.append('subreaper')):
            with patch.object(auto_scale, 'release_daemon_identity', return_value=('a' * 64, 15)):
                with patch.object(auto_scale, 'reserve_port',
                                  side_effect=lambda *_: (calls.append('reserve') or (2222, Mock()))):
                    auto_scale.ScaleRunner(args)
        self.assertEqual(calls, ['subreaper', 'reserve'])

    def test_subreaper_rejects_unsupported_host_and_prctl_failure(self):
        with patch.object(auto_scale.platform, 'system', return_value='Darwin'):
            with self.assertRaises(auto_scale.ProcessContainmentError):
                auto_scale.enable_subreaper()
        libc = Mock()
        libc.prctl.return_value = -1
        with patch.object(auto_scale.platform, 'system', return_value='Linux'):
            with patch.object(auto_scale.ctypes, 'CDLL', return_value=libc):
                with patch.object(auto_scale.ctypes, 'get_errno', return_value=1):
                    with self.assertRaisesRegex(auto_scale.ProcessContainmentError,
                                                'could not enable child subreaper'):
                        auto_scale.enable_subreaper()
        libc.prctl.assert_called_once_with(auto_scale.PR_SET_CHILD_SUBREAPER,
                                           auto_scale.SUBREAPER_ENABLED, 0, 0, 0)
        with patch.object(auto_scale.platform, 'system', return_value='Linux'):
            with patch.object(auto_scale.ctypes, 'CDLL', side_effect=OSError('unavailable')):
                with self.assertRaises(auto_scale.ProcessContainmentError):
                    auto_scale.enable_subreaper()

    def test_subreaper_finds_child_reparented_before_first_audit(self):
        with tempfile.TemporaryDirectory() as directory:
            proc = Path(directory)
            for pid, parent in ((72, 1), (84, 72), (85, 84)):
                entry = proc / str(pid)
                entry.mkdir()
                (entry / 'status').write_text(f'Name:\tprobe\nPPid:\t{parent}\n')
            with patch.object(auto_scale, 'PROC_ROOT', proc):
                with patch.object(auto_scale.os, 'getpid', return_value=72):
                    self.assertEqual(auto_scale.host_descendants(), [84, 85])

    def test_failed_host_audit_terminates_reaps_and_reaudits_descendants(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.boot_attempted = False
            with patch.object(auto_scale.Path, 'home', return_value=Path(directory)):
                with patch.object(auto_scale, 'wait_for_descendants',
                                  side_effect=[[84], [84], [], []]) as wait:
                    with patch.object(auto_scale.os, 'kill') as kill:
                        with self.assertRaisesRegex(auto_scale.ProbeDescendantsError,
                                                    'probe descendants remain') as caught:
                            runner.audit_host()
        self.assertTrue(caught.exception.cleaned)
        self.assertEqual(kill.call_args_list, [
            unittest.mock.call(84, auto_scale.signal.SIGTERM),
            unittest.mock.call(84, auto_scale.signal.SIGKILL),
        ])
        self.assertEqual(wait.call_count, 4)
        self.assertEqual(wait.call_args_list[-1], unittest.mock.call(0))

    def test_host_descendant_wait_reaps_before_final_scan(self):
        calls = []
        with patch.object(auto_scale, 'reap_children', side_effect=lambda: calls.append('reap')):
            with patch.object(auto_scale, 'host_descendants',
                              side_effect=lambda: (calls.append('audit') or [])):
                self.assertEqual(auto_scale.wait_for_descendants(0), [])
        self.assertEqual(calls, ['reap', 'audit'])

    def test_final_host_audit_kills_newly_identified_descendant(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = object.__new__(auto_scale.ScaleRunner)
            runner.boot_attempted = False
            with patch.object(auto_scale.Path, 'home', return_value=Path(directory)):
                with patch.object(auto_scale, 'wait_for_descendants',
                                  side_effect=[[84], [], [85], []]) as wait:
                    with patch.object(auto_scale.os, 'kill') as kill:
                        with self.assertRaises(auto_scale.ProbeDescendantsError) as caught:
                            runner.audit_host()
        self.assertTrue(caught.exception.cleaned)
        self.assertEqual(kill.call_args_list, [
            unittest.mock.call(84, auto_scale.signal.SIGTERM),
            unittest.mock.call(85, auto_scale.signal.SIGKILL),
        ])
        self.assertEqual(wait.call_count, 4)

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
            runner.run_dir = home / 'run' / '2222'
            runner.command = Mock(return_value=(
                f'42 1 42 qemu-system-x86_64 qemu-system-x86_64 '
                f'-drive file={runner.run_dir / "overlay.qcow2"}'
            ))
            with patch.object(auto_scale.Path, 'home', return_value=home):
                with patch.object(auto_scale, 'wait_for_descendants', return_value=[]):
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

    def test_scale_releases_port_after_failed_audit_cleans_descendants(self):
        runner = Mock()
        failure = auto_scale.ProbeDescendantsError([84])
        failure.cleaned = True
        runner.audit_host.side_effect = failure
        with self.assertRaisesRegex(ExceptionGroup, 'scale E2E failed'):
            auto_scale.run(runner)
        runner.release_port.assert_called_once_with()


if __name__ == '__main__':
    unittest.main()
