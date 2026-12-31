import importlib.util
import json
import os
import socket
import sys
import tempfile
import threading
import types
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[3] / 'nix/guest-services.py'
SPEC = importlib.util.spec_from_file_location('guest_services', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
services = importlib.util.module_from_spec(SPEC)
frames = types.ModuleType('egress')
frames.read_message = frames.write_message = None
with mock.patch.dict(sys.modules, {'egress': frames}):
    SPEC.loader.exec_module(services)
PASSWD = 'root:x:0:0:root:/root:/bin/sh\npostgres:x:70:71:db:/var/lib/postgresql:/bin/sh\n'
GROUP = 'root:x:0:\nssl:x:101:postgres\npostgres:x:71:\n'


def service(name, **changes):
    return {'name': name, 'arguments': ['serve'], 'environment': {}, 'directory': '/',
            'user': '', 'aliases': [], 'ports': [], 'mounts': [], 'after': [],
            'stopSignal': 'SIGTERM', 'stopSeconds': 10, 'restarts': 0, **changes}


def plan(*entries):
    return {'version': services.CONTRACT, 'services': list(entries)}


def after(name, condition='healthy'):
    return [{'service': name, 'condition': condition}]


class GuestServicesTests(unittest.TestCase):
    def test_orders_services_after_what_they_need(self):
        ordered = services.validate(plan(service('web', after=after('api')),
                                         service('api', after=after('db')), service('db')))
        self.assertEqual(list(ordered), ['db', 'api', 'web'])

    def test_refuses_plans_that_leave_their_bounds(self):
        refused = {
            'no services': plan(),
            'same name': plan(service('db'), service('db')),
            'name': plan(service('../db')),
            'cycle': plan(service('a', after=after('b')), service('b', after=after('a'))),
            'unknown dependency': plan(service('a', after=after('b'))),
            'no command': plan(service('a', arguments=[])),
            'parent of the repository': plan(service('a', mounts=[
                {'kind': 'workspace', 'source': '../x', 'target': '/x'}])),
            'host path': plan(service('a', mounts=[
                {'kind': 'workspace', 'source': '/etc', 'target': '/x'}])),
            'whole root': plan(service('a', mounts=[
                {'kind': 'volume', 'source': 'x', 'target': '/'}])),
            'port': plan(service('a', ports=[{'container': 0, 'published': 1}])),
            'memory': plan(service('a', memory=True)),
            'version': {**plan(service('a')), 'version': 0},
        }
        self.assertTrue(refused)
        for name, document in refused.items():
            with self.subTest(name), self.assertRaises(ValueError):
                services.validate(document)

    def test_container_keeps_the_image_users_away_from_guest_users(self):
        db = service('db', environment={'HOME': '/data'})
        root = services.container(db, 100000, (0, 0, [], '/root'), [], '/net')
        user = services.container(db, 100000, (70, 71, [101], '/x'), [], '/net')
        self.assertEqual(root['linux']['uidMappings'],
                         [{'containerID': 0, 'hostID': 100000, 'size': 65536}])
        self.assertTrue(root['process']['noNewPrivileges'])
        self.assertIn('HOME=/data', root['process']['env'])
        self.assertEqual(user['process']['capabilities']['effective'], [])
        self.assertNotIn('CAP_SYS_ADMIN', root['process']['capabilities']['bounding'])
        sockets = [call for call in root['linux']['seccomp']['syscalls']
                   if 'socket' in call['names']]
        self.assertEqual([call['args'][0]['value'] for call in sockets], [40])

    @unittest.skipUnless(hasattr(os, 'O_PATH'), 'needs Linux')
    def test_finds_users_inside_the_image_and_follows_no_link_out_of_it(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'etc').mkdir()
            (root / 'etc/passwd').write_text(PASSWD)
            (root / 'etc/group').write_text(GROUP)
            self.assertEqual(services.identity(root, ''), (0, 0, [], '/root'))
            self.assertEqual(services.identity(root, 'postgres'),
                             (70, 71, [101], '/var/lib/postgresql'))
            self.assertEqual(services.identity(root, '70:ssl')[:3], (70, 101, []))
            with self.assertRaises(ValueError):
                services.identity(root, 'absent')
            (root / 'out').symlink_to('/etc')
            with self.assertRaises(ValueError):
                services.beneath(root, 'out/passwd')

    def test_a_dependent_starts_only_after_a_healthy_service_and_fails_with_it(self):
        sent = []
        for reached, expected in (('ready', None), ('failed', ValueError)):
            supervisor = services.Supervisor(None, services.validate(
                plan(service('api', after=after('db')), service('db'))))
            supervisor.send = lambda **message: sent.append(message)
            supervisor.enter('db', 'running')
            outcome = []

            def wait():
                try:
                    supervisor.wait_for(supervisor.services['api'])
                    outcome.append(None)
                except ValueError as error:
                    outcome.append(type(error))

            waiting = threading.Thread(target=wait)
            waiting.start()
            waiting.join(0.1)
            self.assertTrue(waiting.is_alive())
            supervisor.enter('db', reached)
            waiting.join(5)
            self.assertEqual(outcome, [expected])
        self.assertEqual(len(sent), 4)

    def test_holds_the_services_still_only_between_freeze_and_thaw(self):
        with tempfile.TemporaryDirectory() as directory:
            groups = Path(directory)
            (groups / 'service-db').mkdir()
            (groups / 'service-db/cgroup.events').write_text('populated 1\nfrozen 1\n')
            supervisor = services.Supervisor(None, services.validate(plan(service('db'))))
            written, sent = [], []
            actions = iter(['freeze', 'thaw', 'stop'])

            def read(_):
                action = next(actions)
                if action == 'stop':
                    events = groups / 'service-db/cgroup.events'
                    written.append((groups / 'service-db/cgroup.freeze').read_text())
                    events.write_text('frozen 0\n')
                return json.dumps({'action': action}).encode()

            def send(**message):
                written.append((groups / 'service-db/cgroup.freeze').read_text())
                sent.append(message)
                (groups / 'service-db/cgroup.events').write_text('frozen 0\n')

            supervisor.send = send
            with mock.patch.object(services, 'CGROUP', groups), \
                    mock.patch.object(services, 'read_message', read), \
                    mock.patch.object(services.os, 'sync'):
                supervisor.follow()
            self.assertEqual(sent, [{'state': 'frozen'}])
            self.assertEqual(written, ['1', '0'])

    def test_only_a_built_service_starts_without_its_earlier_layer(self):
        class Stop(Exception):
            pass

        for built, kept in ((True, False), (False, True)):
            with self.subTest(built=built), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                (root / 'images/api/rootfs').mkdir(parents=True)
                earlier = root / 'state/containers/api/upper/main.py'
                earlier.parent.mkdir(parents=True)
                earlier.write_text('old')
                supervisor = services.Supervisor(None, services.validate(
                    plan(service('api', built=built))))
                with mock.patch.object(services, 'IMAGES', root / 'images'), \
                        mock.patch.object(services, 'BUNDLES', root / 'bundles'), \
                        mock.patch.object(services, 'STATE', root / 'state'), \
                        mock.patch.object(services, 'MAPPED_IDS', 0), \
                        mock.patch.object(services, 'attach', side_effect=Stop), \
                        self.assertRaises(Stop):
                    supervisor.prepare('api', 0)
                self.assertEqual(earlier.exists(), kept)
                self.assertTrue(earlier.parent.is_dir())

    def test_a_finished_one_shot_service_is_not_run_again(self):
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory)
            (state / 'completed').mkdir()
            (state / 'completed/migrate').touch()
            supervisor = services.Supervisor(None, services.validate(plan(
                service('api', after=after('migrate', 'completed')), service('migrate'))))
            sent = []
            supervisor.send = lambda **message: sent.append(message)
            supervisor.prepare = lambda *_: self.fail('the service was started again')
            with mock.patch.object(services, 'STATE', state):
                supervisor.run('migrate', 0)
            self.assertEqual(sent, [{'service': 'migrate', 'state': 'completed'}])

    def test_relay_carries_both_directions(self):
        with socket.create_server(('127.0.0.1', 0)) as target:
            relay = services.RelayServer(0, target.getsockname())
            threading.Thread(target=relay.serve_forever, daemon=True).start()
            with socket.create_connection(relay.server_address) as client:
                with target.accept()[0] as answer:
                    client.sendall(b'question')
                    client.shutdown(socket.SHUT_WR)
                    self.assertEqual(answer.recv(64), b'question')
                    self.assertEqual(answer.recv(64), b'')
                    answer.sendall(b'reply')
                self.assertEqual(client.recv(64), b'reply')
            relay.shutdown()
            relay.server_close()

    def test_plan_survives_the_json_it_is_sent_as(self):
        document = json.loads(json.dumps(plan(service('db', memory=1 << 28, health={
            'arguments': ['pg_isready'], 'interval': 5, 'timeout': 5, 'retries': 5,
            'startPeriod': 0}))))
        self.assertEqual(services.validate(document)['db']['memory'], 1 << 28)


if __name__ == '__main__':
    unittest.main()
