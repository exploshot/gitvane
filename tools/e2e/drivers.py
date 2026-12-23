#!/usr/bin/env python3
import argparse
import http.client
import json
import re
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path
from urllib.parse import quote


API_VERSION = '/1.0'
DEFAULT_INCUS_SOCKET = '/var/lib/incus/unix.socket'
DEFAULT_INCUS_IMAGE = 'ubuntu/24.04/cloud'
DEFAULT_DOCKER_IMAGE = 'gitvane-e2e-ssh:ubuntu24.04'
DEFAULT_PROJECT = 'default'
OPERATION_TIMEOUT_SECONDS = 120
SCALE_EXEC_TIMEOUT_SECONDS = 3600
BOOT_TIMEOUT_SECONDS = 90
POLL_INTERVAL_SECONDS = 1
HTTP_TIMEOUT_SECONDS = 130
SSH_READY_SECONDS = 15
SSH_RETRY_SECONDS = 0.2
SSH_CONNECT_TIMEOUT_SECONDS = 1
MAX_RESPONSE_BYTES = 1024 * 1024
SUCCESS_STATUS = 200
ASYNC_STATUS = 202
RUNNING_STATUS = 101
RUNNING_OPERATION_STATUS = 103
STOPPED_STATUS = 102
STARTING_STATUS = 106
INSTANCE_NAME_PATTERN = re.compile(r'^gitvane-e2e-[a-f0-9]{12}$')
OPERATION_PATH_PATTERN = re.compile(r'^/1\.0/operations/[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$')
SSH_KEY_PATTERN = re.compile(r'^(ssh-ed25519|ssh-rsa|ecdsa-sha2-nistp256) [A-Za-z0-9+/=]+(?: [^\r\n]*)?$')


class DriverError(Exception):
    pass


def new_instance_name():
    return f'gitvane-e2e-{uuid.uuid4().hex[:12]}'


def validate_instance_name(name):
    if not INSTANCE_NAME_PATTERN.fullmatch(name):
        raise DriverError(f'invalid E2E instance name: {name!r}')
    return name


def validate_ssh_key(key):
    if not SSH_KEY_PATTERN.fullmatch(key):
        raise DriverError('SSH public key must be one authorized_keys line')
    return key


def run_command(argv, timeout=OPERATION_TIMEOUT_SECONDS):
    result = subprocess.run(argv, capture_output=True, text=True, timeout=timeout, check=False)
    if result.returncode != 0:
        raise DriverError(f'{argv[0]} failed ({result.returncode}): {result.stderr.strip()}')
    return result.stdout.strip()


class DockerDriver:
    def __init__(self, image=DEFAULT_DOCKER_IMAGE, command=run_command):
        self.image = image
        self.command = command

    def create(self, name, public_key_path):
        validate_instance_name(name)
        key = validate_ssh_key(Path(public_key_path).read_text().strip())
        if not key:
            raise DriverError('empty SSH public key')
        self.command([
            'docker', 'run', '--rm', '--detach', '--name', name, '--publish', '127.0.0.1::22',
            '--mount', f'type=bind,src={Path(public_key_path).resolve()},dst=/run/gitvane/authorized_key,readonly',
            '--label', 'dev.gitvane.e2e=drivers', self.image,
        ])

    def ssh_port(self, name):
        validate_instance_name(name)
        output = self.command(['docker', 'port', name, '22/tcp'])
        match = re.fullmatch(r'127\.0\.0\.1:([1-9][0-9]{0,4})', output)
        if match is None or int(match.group(1)) > 65535:
            raise DriverError(f'unexpected Docker SSH port: {output!r}')
        return int(match.group(1))

    def exec(self, name, argv):
        validate_instance_name(name)
        if not argv:
            raise DriverError('empty guest command')
        return self.command(['docker', 'exec', name, *argv])

    def ssh_login(self, name, public_key_path):
        public_key_path = Path(public_key_path)
        if public_key_path.suffix != '.pub':
            raise DriverError('Docker SSH public key path must end in .pub')
        private_key_path = public_key_path.with_suffix('')
        if not private_key_path.is_file():
            raise DriverError(f'Docker SSH private key is missing: {private_key_path}')
        port = self.ssh_port(name)
        deadline = time.monotonic() + SSH_READY_SECONDS
        with tempfile.TemporaryDirectory() as directory:
            known_hosts = Path(directory) / 'known_hosts'
            while time.monotonic() < deadline:
                try:
                    host_key = self.exec(name, ['cat', '/etc/ssh/ssh_host_ed25519_key.pub'])
                except DriverError:
                    time.sleep(SSH_RETRY_SECONDS)
                    continue
                parts = validate_ssh_key(host_key).split()
                if parts[0] != 'ssh-ed25519':
                    raise DriverError('Docker returned an unexpected SSH host key')
                known_hosts.write_text(f'[127.0.0.1]:{port} {parts[0]} {parts[1]}\n')
                try:
                    result = self.command([
                        'ssh', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
                        '-o', f'UserKnownHostsFile={known_hosts}', '-o', 'IdentitiesOnly=yes',
                        '-o', f'ConnectTimeout={SSH_CONNECT_TIMEOUT_SECONDS}',
                        '-i', str(private_key_path), '-p', str(port),
                        'root@127.0.0.1', 'git', '--version',
                    ])
                    if result.startswith('git version '):
                        return
                except DriverError:
                    pass
                time.sleep(SSH_RETRY_SECONDS)
        raise DriverError('Docker SSH did not accept the injected key before timeout')

    def delete(self, name):
        validate_instance_name(name)
        self.command(['docker', 'rm', '--force', name])


class UnixHTTPConnection(http.client.HTTPConnection):
    def __init__(self, socket_path):
        super().__init__('incus', timeout=HTTP_TIMEOUT_SECONDS)
        self.socket_path = socket_path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.socket_path)


class IncusClient:
    def __init__(self, project=DEFAULT_PROJECT, socket_path=DEFAULT_INCUS_SOCKET,
                 endpoint=None, ca_file=None, cert_file=None, key_file=None,
                 connection_factory=None):
        if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_-]*', project):
            raise DriverError('invalid Incus project name')
        if endpoint is not None and (not endpoint.startswith('https://') or '/' in endpoint[8:]):
            raise DriverError('remote Incus endpoint must be an HTTPS origin')
        if endpoint is not None and not all((ca_file, cert_file, key_file)):
            raise DriverError('remote Incus requires CA, client certificate and key')
        self.project = project
        self.socket_path = socket_path
        self.endpoint = endpoint
        self.ca_file = ca_file
        self.cert_file = cert_file
        self.key_file = key_file
        self.connection_factory = connection_factory

    def _connection(self):
        if self.connection_factory is not None:
            return self.connection_factory()
        if self.endpoint is None:
            return UnixHTTPConnection(self.socket_path)
        context = ssl.create_default_context(cafile=self.ca_file)
        context.load_cert_chain(self.cert_file, self.key_file)
        return http.client.HTTPSConnection(self.endpoint[8:], timeout=HTTP_TIMEOUT_SECONDS, context=context)

    def request(self, method, path, payload=None, timeout=None):
        if not path.startswith(f'{API_VERSION}/') or '?' in path or '#' in path:
            raise DriverError('invalid Incus API path')
        connection = self._connection()
        body = None if payload is None else json.dumps(payload).encode('utf-8')
        headers = {'Accept': 'application/json'}
        if body is not None:
            headers['Content-Type'] = 'application/json'
        query = f'project={quote(self.project)}'
        if timeout is not None:
            if timeout != OPERATION_TIMEOUT_SECONDS:
                raise DriverError('invalid Incus operation timeout')
            query += f'&timeout={timeout}'
        try:
            connection.request(method, f'{path}?{query}', body=body, headers=headers)
            response = connection.getresponse()
            data = response.read(MAX_RESPONSE_BYTES + 1)
        finally:
            connection.close()
        if len(data) > MAX_RESPONSE_BYTES:
            raise DriverError('Incus response exceeded size limit')
        try:
            result = json.loads(data)
        except (ValueError, UnicodeDecodeError) as error:
            raise DriverError('Incus returned invalid JSON') from error
        if not isinstance(result, dict):
            raise DriverError('Incus returned a non-object response')
        if response.status not in (SUCCESS_STATUS, ASYNC_STATUS) or result.get('type') == 'error':
            raise DriverError(f'Incus {method} {path} failed: {result.get("error", response.status)}')
        return result

    def wait(self, response, total_timeout=OPERATION_TIMEOUT_SECONDS):
        if response.get('type') != 'async':
            if response.get('type') != 'sync' or response.get('status_code') != SUCCESS_STATUS:
                raise DriverError('unexpected Incus operation response')
            return response.get('metadata')
        operation = response.get('operation')
        if not isinstance(operation, str) or not OPERATION_PATH_PATTERN.fullmatch(operation):
            raise DriverError('Incus returned an invalid operation path')
        if total_timeout not in (OPERATION_TIMEOUT_SECONDS, SCALE_EXEC_TIMEOUT_SECONDS):
            raise DriverError('invalid Incus total operation timeout')
        deadline = time.monotonic() + total_timeout
        while True:
            result = self.request('GET', f'{operation}/wait', timeout=OPERATION_TIMEOUT_SECONDS)
            metadata = result.get('metadata')
            if not isinstance(metadata, dict):
                raise DriverError('Incus operation returned no metadata')
            status = metadata.get('status_code')
            if status == SUCCESS_STATUS:
                return metadata.get('metadata')
            if status != RUNNING_OPERATION_STATUS:
                raise DriverError(f'Incus operation failed: {metadata.get("err")}')
            if time.monotonic() >= deadline:
                raise DriverError('Incus operation exceeded its total timeout')

    def create(self, name, public_key, image=DEFAULT_INCUS_IMAGE, mounts=None):
        validate_instance_name(name)
        key = validate_ssh_key(public_key)
        devices = {}
        if mounts is not None:
            for mount_name, paths in mounts.items():
                if not re.fullmatch(r'[a-z][a-z0-9_-]*', mount_name) or len(paths) != 2:
                    raise DriverError('invalid Incus scale mount')
                source, destination = paths
                if (not isinstance(source, str) or not isinstance(destination, str)
                        or not source.startswith('/') or not destination.startswith('/')
                        or '..' in Path(source).parts or '..' in Path(destination).parts
                        or source == '/' or destination == '/'):
                    raise DriverError('Incus scale mounts require absolute paths')
                devices[mount_name] = {'type': 'disk', 'source': source,
                                       'path': destination, 'readonly': 'true'}
        cloud_init = '\n'.join(('#cloud-config', 'users:', '  - name: gitvane',
                                 '    lock_passwd: true', '    ssh_authorized_keys:',
                                 f'      - {json.dumps(key)}', 'packages:',
                                 '  - openssh-server', '  - python3', ''))
        payload = {
            'name': name,
            'type': 'virtual-machine',
            'profiles': ['default'],
            'config': {'cloud-init.user-data': cloud_init},
            'devices': devices,
            'source': {'type': 'image', 'mode': 'pull',
                       'server': 'https://images.linuxcontainers.org',
                       'protocol': 'simplestreams', 'alias': image},
        }
        try:
            self.wait(self.request('POST', f'{API_VERSION}/instances', payload))
        except Exception as error:
            try:
                self.delete(name)
            except Exception as cleanup_error:
                raise DriverError(f'Incus create failed: {error}; cleanup failed: {cleanup_error}') from error
            raise DriverError(f'Incus create failed: {error}') from error

    def start(self, name):
        validate_instance_name(name)
        self.wait(self.request('PUT', f'{API_VERSION}/instances/{name}/state',
                               {'action': 'start', 'timeout': BOOT_TIMEOUT_SECONDS}))

    def exec(self, name, argv, timeout=OPERATION_TIMEOUT_SECONDS):
        validate_instance_name(name)
        if not argv or any(not isinstance(part, str) or not part for part in argv):
            raise DriverError('invalid guest command')
        metadata = self.wait(self.request('POST', f'{API_VERSION}/instances/{name}/exec',
                                          {'command': argv, 'wait-for-websocket': False,
                                           'record-output': False, 'interactive': False}),
                             total_timeout=timeout)
        if not isinstance(metadata, dict) or metadata.get('return') != 0:
            raise DriverError(f'Incus guest command failed: {metadata!r}')

    def ready(self, name):
        deadline = time.monotonic() + BOOT_TIMEOUT_SECONDS
        while time.monotonic() < deadline:
            try:
                self.exec(name, ['/bin/true'])
                return
            except DriverError:
                time.sleep(POLL_INTERVAL_SECONDS)
        raise DriverError('Incus VM did not become ready before timeout')

    def snapshot(self, name, snapshot_name):
        validate_instance_name(name)
        if not re.fullmatch(r'gitvane-e2e-[a-f0-9]{12}', snapshot_name):
            raise DriverError('invalid E2E snapshot name')
        self.wait(self.request('POST', f'{API_VERSION}/instances/{name}/snapshots',
                               {'name': snapshot_name, 'stateful': False}))

    def delete(self, name):
        validate_instance_name(name)
        state = self.request('GET', f'{API_VERSION}/instances/{name}/state').get('metadata')
        if not isinstance(state, dict) or state.get('status_code') not in (RUNNING_STATUS, STOPPED_STATUS, STARTING_STATUS):
            raise DriverError('Incus returned an unexpected instance state')
        if state['status_code'] != STOPPED_STATUS:
            self.wait(self.request('PUT', f'{API_VERSION}/instances/{name}/state',
                                   {'action': 'stop', 'force': True, 'timeout': 0}))
        self.wait(self.request('DELETE', f'{API_VERSION}/instances/{name}'))


def run_smoke(driver, name, key):
    created = False
    try:
        driver.create(name, key)
        created = True
        if isinstance(driver, IncusClient):
            driver.start(name)
            driver.ready(name)
            driver.exec(name, ['cloud-init', 'status', '--wait'])
            driver.exec(name, ['grep', '-Fx', key, '/home/gitvane/.ssh/authorized_keys'])
            driver.exec(name, ['systemctl', 'is-active', '--quiet', 'ssh'])
            driver.snapshot(name, name)
        else:
            driver.exec(name, ['/bin/true'])
            driver.ssh_login(name, key)
    finally:
        if created:
            driver.delete(name)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('driver', choices=('docker', 'incus'))
    parser.add_argument('--public-key', required=True, type=Path)
    parser.add_argument('--incus-socket', default=DEFAULT_INCUS_SOCKET)
    parser.add_argument('--incus-endpoint')
    parser.add_argument('--incus-ca', type=Path)
    parser.add_argument('--incus-cert', type=Path)
    parser.add_argument('--incus-key', type=Path)
    parser.add_argument('--incus-project', default=DEFAULT_PROJECT)
    args = parser.parse_args()
    name = new_instance_name()
    try:
        key = validate_ssh_key(args.public_key.read_text().strip())
        if args.driver == 'docker':
            run_smoke(DockerDriver(), name, args.public_key)
        else:
            client = IncusClient(project=args.incus_project, socket_path=args.incus_socket,
                                 endpoint=args.incus_endpoint, ca_file=args.incus_ca,
                                 cert_file=args.incus_cert, key_file=args.incus_key)
            run_smoke(client, name, key)
    except (DriverError, OSError, subprocess.TimeoutExpired) as error:
        print(f'e2e {args.driver}: {error}', file=sys.stderr)
        return 1
    print(f'e2e {args.driver}: lifecycle passed for {name}')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
