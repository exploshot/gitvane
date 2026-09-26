import importlib.util
import json
import ssl
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch


DRIVER_PATH = Path(__file__).resolve().parents[1] / 'drivers.py'
SPEC = importlib.util.spec_from_file_location('e2e_drivers', DRIVER_PATH)
drivers = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(drivers)
NAME = 'gitvane-e2e-012345abcdef'
OPERATION = '/1.0/operations/01234567-89ab-cdef-0123-456789abcdef'
KEY = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJv1234567890abcdefghijklmnop fixture'


class FakeResponse:
    def __init__(self, status, body):
        self.status = status
        self.body = json.dumps(body).encode()

    def read(self, size):
        return self.body[:size]


class FakeConnection:
    def __init__(self, responses):
        self.responses = responses
        self.calls = []

    def request(self, method, path, body=None, headers=None):
        self.calls.append((method, path, body, headers))

    def getresponse(self):
        return self.responses.pop(0)

    def close(self):
        pass


class DriverTests(unittest.TestCase):
    def test_name_and_ssh_key_reject_injected_input(self):
        with self.assertRaises(drivers.DriverError):
            drivers.validate_instance_name('gitvane-e2e-x/../victim')
        with self.assertRaises(drivers.DriverError):
            drivers.validate_instance_name('gitvane-e2e-123;rm -rf /')
        with self.assertRaises(drivers.DriverError):
            drivers.validate_ssh_key(KEY + '\ncommand=evil')
        with self.assertRaises(drivers.DriverError):
            drivers.validate_ssh_key('command="echo bad" ' + KEY)

    def test_docker_driver_uses_exact_argv_and_validates_port(self):
        with tempfile.TemporaryDirectory() as directory:
            key_path = Path(directory) / 'key.pub'
            key_path.write_text(KEY + '\n')
            calls = []

            def command(argv):
                calls.append(argv)
                if argv[1] == 'port':
                    return '127.0.0.1:49152'
                return ''

            driver = drivers.DockerDriver(command=command)
            driver.create(NAME, key_path)
            self.assertEqual(driver.ssh_port(NAME), 49152)
            driver.exec(NAME, ['/bin/true'])
            driver.delete(NAME)
        self.assertEqual(len(calls), 4)
        self.assertEqual(calls[0][:6], ['docker', 'run', '--rm', '--detach', '--name', NAME])
        self.assertEqual(calls[2], ['docker', 'exec', NAME, '/bin/true'])
        self.assertEqual(calls[3], ['docker', 'rm', '--force', NAME])

    def test_docker_smoke_authenticates_ssh_with_pinned_host_key(self):
        with tempfile.TemporaryDirectory() as directory:
            private_key = Path(directory) / 'id_ed25519'
            public_key = Path(directory) / 'id_ed25519.pub'
            private_key.write_text('fixture private key')
            public_key.write_text(KEY + '\n')
            calls = []

            def command(argv):
                calls.append(argv)
                if argv[:2] == ['docker', 'port']:
                    return '127.0.0.1:49152'
                if argv[:3] == ['docker', 'exec', NAME] and argv[3] == 'cat':
                    return KEY
                if argv[0] == 'ssh':
                    known_hosts = Path(next(part.split('=', 1)[1] for part in argv
                                            if part.startswith('UserKnownHostsFile=')))
                    self.assertEqual(known_hosts.read_text(),
                                     '[127.0.0.1]:49152 ' + ' '.join(KEY.split()[:2]) + '\n')
                    return 'git version 2.43.0'
                return ''

            drivers.run_smoke(drivers.DockerDriver(command=command), NAME, public_key)
        ssh_call = next(call for call in calls if call[0] == 'ssh')
        self.assertIn('StrictHostKeyChecking=yes', ssh_call)
        self.assertIn(str(private_key), ssh_call)
        self.assertEqual(ssh_call[-3:], ['root@127.0.0.1', 'git', '--version'])
        self.assertEqual(calls[-1], ['docker', 'rm', '--force', NAME])

    def test_docker_smoke_fails_and_cleans_up_when_ssh_login_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            private_key = Path(directory) / 'id_ed25519'
            public_key = Path(directory) / 'id_ed25519.pub'
            private_key.write_text('fixture private key')
            public_key.write_text(KEY + '\n')
            calls = []

            def command(argv):
                calls.append(argv)
                if argv[:2] == ['docker', 'port']:
                    return '127.0.0.1:49152'
                if argv[:3] == ['docker', 'exec', NAME] and argv[3] == 'cat':
                    return KEY
                if argv[0] == 'ssh':
                    raise drivers.DriverError('entrypoint did not install authorized key')
                return ''

            with patch.object(drivers.time, 'monotonic', side_effect=[0, 0, 16]), \
                    patch.object(drivers.time, 'sleep'):
                with self.assertRaises(drivers.DriverError):
                    drivers.run_smoke(drivers.DockerDriver(command=command), NAME, public_key)
        self.assertEqual(len([call for call in calls if call[0] == 'ssh']), 1)
        self.assertEqual(calls[-1], ['docker', 'rm', '--force', NAME])

    def test_incus_create_injects_key_before_start_and_is_project_scoped(self):
        responses = [
            FakeResponse(202, {'type': 'async', 'operation': OPERATION}),
            FakeResponse(200, {'type': 'sync', 'status_code': 200,
                               'metadata': {'status_code': 200, 'metadata': {}}}),
        ]
        connection = FakeConnection(responses)
        client = drivers.IncusClient(project='acceptance', connection_factory=lambda: connection)
        client.create(NAME, KEY)
        self.assertEqual(len(connection.calls), 2)
        method, path, body, _ = connection.calls[0]
        self.assertEqual((method, path), ('POST', '/1.0/instances?project=acceptance'))
        payload = json.loads(body)
        self.assertEqual(payload['type'], 'virtual-machine')
        self.assertIn(KEY, payload['config']['cloud-init.user-data'])
        self.assertEqual(connection.calls[1][1], OPERATION + '/wait?project=acceptance&timeout=120')

    def test_incus_create_mounts_scale_sources_read_only(self):
        responses = [
            FakeResponse(202, {'type': 'async', 'operation': OPERATION}),
            FakeResponse(200, {'type': 'sync', 'status_code': 200,
                               'metadata': {'status_code': 200, 'metadata': {}}}),
        ]
        connection = FakeConnection(responses)
        client = drivers.IncusClient(connection_factory=lambda: connection)
        client.create(NAME, KEY, mounts={
            'nixpkgs': ('/srv/nixpkgs', '/nixpkgs'),
            'fixture': ('/srv/e2e_fixtures', '/e2e_fixtures'),
        })
        devices = json.loads(connection.calls[0][2])['devices']
        self.assertEqual(len(devices), 2)
        self.assertEqual(devices['nixpkgs']['readonly'], 'true')
        self.assertEqual(devices['fixture']['path'], '/e2e_fixtures')
        with self.assertRaises(drivers.DriverError):
            client.create(NAME, KEY, mounts={'nixpkgs': ('relative/path', '/nixpkgs')})

    def test_incus_exec_rejects_nonzero_guest_exit(self):
        responses = [
            FakeResponse(202, {'type': 'async', 'operation': OPERATION}),
            FakeResponse(200, {'type': 'sync', 'status_code': 200,
                               'metadata': {'status_code': 200, 'metadata': {'return': 23}}}),
        ]
        connection = FakeConnection(responses)
        client = drivers.IncusClient(connection_factory=lambda: connection)
        with self.assertRaises(drivers.DriverError):
            client.exec(NAME, ['/bin/false'])
        self.assertEqual(len(connection.calls), 2)
        self.assertEqual(json.loads(connection.calls[0][2])['command'], ['/bin/false'])

    def test_incus_wait_polls_running_scale_operation_until_completion(self):
        client = drivers.IncusClient(connection_factory=Mock())
        client.request = Mock(side_effect=[
            {'metadata': {'status_code': drivers.RUNNING_OPERATION_STATUS}},
            {'metadata': {'status_code': 200, 'metadata': {'return': 0}}},
        ])
        result = client.wait({'type': 'async', 'operation': OPERATION},
                             total_timeout=drivers.SCALE_EXEC_TIMEOUT_SECONDS)
        self.assertEqual(result, {'return': 0})
        self.assertEqual(client.request.call_count, 2)

    def test_incus_rejects_untrusted_operation_path(self):
        client = drivers.IncusClient(connection_factory=Mock())
        with self.assertRaises(drivers.DriverError):
            client.wait({'type': 'async', 'operation': 'https://untrusted.test/1.0/operations/123'})

    def test_incus_delete_stopped_vm_without_redundant_stop(self):
        responses = [
            FakeResponse(200, {'type': 'sync', 'status_code': 200,
                               'metadata': {'status_code': drivers.STOPPED_STATUS}}),
            FakeResponse(202, {'type': 'async', 'operation': OPERATION}),
            FakeResponse(200, {'type': 'sync', 'status_code': 200,
                               'metadata': {'status_code': 200, 'metadata': {}}}),
        ]
        connection = FakeConnection(responses)
        client = drivers.IncusClient(connection_factory=lambda: connection)
        client.delete(NAME)
        self.assertEqual(len(connection.calls), 3)
        self.assertEqual([call[0] for call in connection.calls], ['GET', 'DELETE', 'GET'])
        self.assertEqual(connection.calls[1][1], f'/1.0/instances/{NAME}?project=default')

    def test_incus_failed_create_attempts_to_remove_partial_vm(self):
        responses = [
            FakeResponse(202, {'type': 'async', 'operation': OPERATION}),
            FakeResponse(200, {'type': 'sync', 'status_code': 200,
                               'metadata': {'status_code': 400, 'err': 'image failed'}}),
            FakeResponse(200, {'type': 'sync', 'status_code': 200,
                               'metadata': {'status_code': drivers.STOPPED_STATUS}}),
            FakeResponse(202, {'type': 'async', 'operation': OPERATION}),
            FakeResponse(200, {'type': 'sync', 'status_code': 200,
                               'metadata': {'status_code': 200, 'metadata': {}}}),
        ]
        connection = FakeConnection(responses)
        client = drivers.IncusClient(connection_factory=lambda: connection)
        with self.assertRaises(drivers.DriverError):
            client.create(NAME, KEY)
        self.assertEqual(len(connection.calls), 5)
        self.assertEqual(connection.calls[3][0], 'DELETE')

    def test_incus_create_cleans_up_post_and_wait_network_faults(self):
        faults = (OSError('socket lost'), ssl.SSLError('TLS alert'), TimeoutError('timed out'))
        for stage in ('post', 'wait'):
            for fault in faults:
                with self.subTest(stage=stage, fault=type(fault).__name__):
                    responses = [FakeResponse(202, {'type': 'async', 'operation': OPERATION})]
                    connection = FakeConnection(responses)
                    if stage == 'post':
                        connection.getresponse = Mock(side_effect=fault)
                    else:
                        connection.getresponse = Mock(side_effect=[responses[0], fault])
                    client = drivers.IncusClient(connection_factory=lambda: connection)
                    client.delete = Mock()
                    with self.assertRaises(drivers.DriverError) as raised:
                        client.create(NAME, KEY)
                    self.assertIs(raised.exception.__cause__, fault)
                    client.delete.assert_called_once_with(NAME)
                    expected_requests = 1 if stage == 'post' else 2
                    self.assertEqual(len(connection.calls), expected_requests)

    def test_incus_create_reports_cleanup_failure_as_typed_error(self):
        fault = TimeoutError('timed out')
        connection = FakeConnection([])
        connection.getresponse = Mock(side_effect=fault)
        client = drivers.IncusClient(connection_factory=lambda: connection)
        client.delete = Mock(side_effect=OSError('cleanup socket lost'))
        with self.assertRaisesRegex(drivers.DriverError, 'cleanup failed') as raised:
            client.create(NAME, KEY)
        self.assertIs(raised.exception.__cause__, fault)
        client.delete.assert_called_once_with(NAME)

    def test_smoke_cleans_up_when_guest_command_fails(self):
        class FailingDocker:
            def __init__(self):
                self.calls = []

            def create(self, name, key):
                self.calls.append('create')

            def exec(self, name, argv):
                self.calls.append('exec')
                raise drivers.DriverError('guest failed')

            def delete(self, name):
                self.calls.append('delete')

        driver = FailingDocker()
        with self.assertRaises(drivers.DriverError):
            drivers.run_smoke(driver, NAME, KEY)
        self.assertEqual(driver.calls, ['create', 'exec', 'delete'])


if __name__ == '__main__':
    unittest.main()
