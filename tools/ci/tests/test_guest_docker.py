import importlib.util
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import types
import unittest
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[3]
FIXTURE = Path(__file__).resolve().parent / 'fixtures/preview-start.sh'


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


egress = load('egress', ROOT / 'nix/guest-egress.py')
with mock.patch.dict(sys.modules, {'egress': egress}):
    docker = load('guest_docker', ROOT / 'nix/guest-docker.py')
    services = load('guest_services_for_docker', ROOT / 'nix/guest-services.py')

SHIM = '''#!{python}
import importlib.util, sys
from pathlib import Path
def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module
load('egress', {egress!r})
docker = load('guest_docker', {docker!r})
docker.SOCKET = {socket!r}
docker.WORKSPACE = Path({workspace!r})
sys.exit(docker.main(sys.argv[1:]))
'''


def service(name, **changes):
    return {'name': name, 'arguments': ['serve'], 'environment': {}, 'directory': '/',
            'user': '', 'aliases': [], 'ports': [], 'mounts': [], 'after': [],
            'health': {'arguments': ['true'], 'interval': 1, 'timeout': 1, 'retries': 1,
                       'startPeriod': 0},
            'stopSignal': 'SIGTERM', 'stopSeconds': 1, 'restarts': 0, **changes}


def document(*entries, **changes):
    return {'version': services.CONTRACT, 'services': list(entries), 'onRequest': True,
            'tags': ['fixture-local'], **changes}


class DockerCommandTests(unittest.TestCase):
    def test_knows_only_its_commands_and_keeps_paths_in_the_workspace(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory) / 'workspace'
            workspace.mkdir()
            outside = Path(directory) / 'outside'
            outside.write_text('A=1\n')
            (workspace / 'link').symlink_to(outside)
            refused = [
                [], ['run', 'x'], ['rm', 'x'], ['pull', 'x'], ['compose'], ['compose', 'down'],
                ['compose', 'run', 'db', 'sh'], ['compose', 'config'],
                ['compose', 'exec', '--privileged', 'db', 'sh'],
                ['compose', '-f', str(outside), 'up'],
                ['compose', '--env-file', str(workspace / 'link'), 'up'],
                ['build', '-t', 'x', str(Path(directory))],
            ]
            with mock.patch.object(docker, 'WORKSPACE', workspace), \
                    mock.patch.object(docker.sys, 'stdin', None):
                for arguments in refused:
                    with self.subTest(arguments), self.assertRaises(docker.Refused):
                        docker.parse(arguments)
                request = docker.parse(['compose', 'exec', '-T', 'db', 'psql', '-c', 'a; b $(c)'])
            self.assertEqual(request['arguments'], ['psql', '-c', 'a; b $(c)'])

    def test_fills_open_values_and_masks_them_in_logs(self):
        opened = service('db', open={'URL': [
            {'name': 'USER'}, '://', {'name': 'PASSWORD', 'secret': True}, '@db', {'name': 'NO'}]})
        plan = document(opened, secrets=['kept-value'])
        supervisor = services.Supervisor(None, services.validate(plan), *services.requests(plan))
        filled, missing = supervisor.filled(
            'db', {'USER': 'appuser', 'PASSWORD': 'generated-password'})
        self.assertEqual(filled['environment'], {'URL': 'appuser://generated-password@db'})
        self.assertEqual(missing, {'NO'})
        read, write = os.pipe()
        os.write(write, b'with generated-')
        os.write(write, b'password as appuser with kept-value\n')
        os.close(write)
        sent = []
        supervisor.send = lambda **message: sent.append(message)
        with os.fdopen(read, 'rb') as stream:
            supervisor.forward_log('db', stream)
        self.assertEqual(''.join(message['log'] for message in sent),
                         'with *** as appuser with ***\n')
        self.assertIn(b'generated-password', supervisor.tails['db'])
        self.assertEqual(supervisor.shown('stopped at kept-value'), 'stopped at ***')

    def test_masks_a_value_that_the_cut_of_a_long_line_splits(self):
        mask = services.Mask({'generated-password'})
        line = b'x' * services.LOG_CHUNK_BYTES + b'generated-password' + b'y' * 40
        cut = services.LOG_CHUNK_BYTES + 9
        shown = mask.feed(line[:cut]) + mask.feed(line[cut:]) + mask.feed(b'')
        self.assertEqual(shown, line.replace(b'generated-password', b'***'))

    def test_prints_no_line_that_holds_a_short_value(self):
        mask = services.Mask({'pin7'})
        self.assertEqual(mask.feed(b'kept\nthe pin7 here\n'), b'kept\n***\n')
        long = b'z' * (services.LOG_CHUNK_BYTES + 1)
        self.assertEqual(mask.feed(long), b'***')
        self.assertEqual(mask.feed(b'pin7\nnext\n'), b'\nnext\n')

    def test_answers_exec_inside_the_machine_unmasked(self):
        with tempfile.TemporaryDirectory() as directory:
            crun = Path(directory) / 'crun'
            crun.write_text('#!/bin/sh\necho generated-password\necho generated-password >&2\n')
            crun.chmod(0o755)
            supervisor = services.Supervisor(None, {'db': service('db')}, True)
            supervisor.states['db'] = 'ready'
            supervisor.secrets.add('generated-password')
            written = []
            answer = types.SimpleNamespace(write=lambda kind, data: written.append((kind, data)))
            with mock.patch.object(services, 'JOIN', ('/bin/sh', '-c', 'exec "$@"')), \
                    mock.patch.object(services, 'CRUN', (str(crun),)):
                self.assertEqual(supervisor.execute('db', ['env'], b'', answer), 0)
            self.assertEqual(sorted(item for item in written if item[1]),
                             [('err', b'generated-password\n'),
                              ('out', b'generated-password\n')])

    @unittest.skipUnless(shutil.which('bash'), 'needs bash')
    def test_masks_the_log_of_the_start_script_where_it_leaves(self):
        with tempfile.TemporaryDirectory(dir='/tmp') as directory:
            base = Path(directory).resolve()
            listening = str(base / 'docker.sock')
            shim = base / 'docker'
            shim.write_text(SHIM.format(
                python=sys.executable, egress=str(ROOT / 'nix/guest-egress.py'),
                docker=str(ROOT / 'nix/guest-docker.py'), socket=listening,
                workspace=str(base)))
            shim.chmod(0o755)
            start = base / 'start.sh'
            start.write_text('read -r line\necho "one kept-value $line"\n'
                             'printf "two kept-value" >&2\nexit 3\n')
            supervisor = services.Supervisor(None, {}, True, secrets=['kept-value'])
            with mock.patch.object(services, 'peer_user', lambda _: services.TASK_UID), \
                    services.RequestServer(listening, supervisor) as server:
                threading.Thread(target=server.serve_forever, daemon=True).start()
                done = subprocess.run([str(shim), '--script', str(start)], capture_output=True,
                                      input='typed\n', text=True, timeout=60)
                server.shutdown()
            self.assertEqual((done.returncode, done.stdout), (3, 'one *** \ntwo ***'),
                             done.stderr)

    def test_never_repeats_a_value_in_an_error(self):
        with self.assertRaises(ValueError) as refused:
            services.text('generated\0password')
        self.assertNotIn('generated', str(refused.exception))

    def test_refuses_open_values_without_a_start_script(self):
        plan = document(service('db', open={'A': [{'name': 'B'}]}), onRequest=False)
        with self.assertRaises(ValueError):
            services.requests(plan)

    @unittest.skipUnless(shutil.which('bash') and shutil.which('awk'), 'needs bash and awk')
    def test_runs_a_start_script_against_the_services(self):
        with tempfile.TemporaryDirectory(dir='/tmp') as directory:
            base = Path(directory).resolve()
            workspace = base / 'workspace'
            workspace.mkdir()
            shutil.copy(FIXTURE, workspace / 'start.sh')
            for name in ('compose.local.yml', 'Dockerfile.local'):
                (workspace / name).touch()
            (workspace / 'schemas.txt').write_text('one\ntwo\n')
            listening = str(base / 'docker.sock')
            shim = base / 'docker'
            shim.write_text(SHIM.format(
                python=sys.executable, egress=str(ROOT / 'nix/guest-egress.py'),
                docker=str(ROOT / 'nix/guest-docker.py'), socket=listening,
                workspace=str(workspace)))
            shim.chmod(0o755)
            executed = base / 'executed'
            crun = base / 'crun'
            crun.write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" > {executed}\necho provisioned\n')
            crun.chmod(0o755)
            plan = document(
                service('postgres', open={'POSTGRES_PASSWORD': [{'name': 'DB_PASSWORD'}]}),
                service('api', after=[{'service': 'postgres', 'condition': 'healthy'}]))
            supervisor = services.Supervisor(
                None, services.validate(plan), *services.requests(plan))
            supervisor.send = lambda **message: None
            started = []

            def run(name, index):
                supervisor.wait_for(supervisor.services[name])
                started.append(name)
                supervisor.enter(name, 'ready')

            supervisor.run = run
            with mock.patch.object(services, 'peer_user', lambda _: services.TASK_UID), \
                    mock.patch.object(services, 'JOIN', ('/bin/sh', '-c', 'exec "$@"')), \
                    mock.patch.object(services, 'CRUN', (str(crun),)), \
                    services.RequestServer(listening, supervisor) as server:
                threading.Thread(target=server.serve_forever, daemon=True).start()
                done = subprocess.run(
                    ['bash', str(workspace / 'start.sh')], capture_output=True, text=True,
                    env={'PATH': f'{base}{os.pathsep}{os.environ["PATH"]}'},
                    stdin=subprocess.DEVNULL, timeout=60)
                server.shutdown()
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertEqual(done.stdout.splitlines(), [
                'fixture-local:latest is already built', 'provisioned',
                'postgres\thealthy\tUp (healthy)', 'api\thealthy\tUp (healthy)', 'READY 2/2'])
            self.assertEqual(started, ['postgres', 'api'])
            self.assertEqual(supervisor.services['postgres']['environment'],
                             {'POSTGRES_PASSWORD': 'generated-password'})
            self.assertEqual(executed.read_text().splitlines(), [
                'exec', 'postgres', 'psql', '-v', 'ON_ERROR_STOP=1', '-q', '-U', 'app',
                '-d', 'app_dev', '-c',
                'CREATE SCHEMA IF NOT EXISTS one;CREATE SCHEMA IF NOT EXISTS two;'])

    @unittest.skipUnless(hasattr(socket, 'SO_PEERCRED'), 'needs Linux')
    def test_names_the_user_at_the_other_end(self):
        first, second = socket.socketpair(socket.AF_UNIX)
        with first, second:
            self.assertEqual(services.peer_user(first), os.getuid())


if __name__ == '__main__':
    unittest.main()
