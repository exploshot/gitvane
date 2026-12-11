import base64
import hashlib
import json
import os
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path


SAMPLES = 7
PUSH_BUDGET_MS = 150
EVENT_TIMEOUT_SECONDS = 10
STARTUP_TIMEOUT_SECONDS = 15
SHUTDOWN_TIMEOUT_SECONDS = 10
SOCKET_POLL_SECONDS = 0.01
MAX_FRAME_BYTES = 32768
TOKEN_BYTES = 32
WEBSOCKET_KEY_BYTES = 16
WEBSOCKET_FIN = 0x80
WEBSOCKET_MASK = 0x80
WEBSOCKET_RESERVED = 0x70
WEBSOCKET_OPCODE_MASK = 0x0f
WEBSOCKET_TEXT = 0x1
WEBSOCKET_CLOSE = 0x8
WEBSOCKET_PING = 0x9
WEBSOCKET_PONG = 0xA
WEBSOCKET_NORMAL_CLOSURE = (1000).to_bytes(2, 'big')
WEBSOCKET_SHORT_LIMIT = 126
WEBSOCKET_LONG_MARKER = 127
NANOSECONDS_PER_MILLISECOND = 1_000_000
MIN_SOCKET_TIMEOUT_SECONDS = 0.001
PRIVATE_DIRECTORY_MODE = 0o700
PRIVATE_FILE_MODE = 0o600
WEBSOCKET_GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'


def checked(command, **kwargs):
    result = subprocess.run(command, capture_output=True, text=True, check=False, **kwargs)
    if result.returncode:
        raise RuntimeError(f'{command[0]} exited {result.returncode}: {result.stderr.strip()}')
    return result.stdout.strip()


def read_exact(connection, length):
    data = bytearray()
    while len(data) < length:
        part = connection.recv(length - len(data))
        if not part:
            raise RuntimeError('daemon socket closed before invalidation')
        data.extend(part)
    return bytes(data)


def send_frame(connection, opcode, payload):
    mask = secrets.token_bytes(4)
    size = len(payload)
    if size < WEBSOCKET_SHORT_LIMIT:
        header = bytes((WEBSOCKET_FIN | opcode, WEBSOCKET_MASK | size))
    else:
        header = bytes((WEBSOCKET_FIN | opcode,
                        WEBSOCKET_MASK | WEBSOCKET_SHORT_LIMIT)) + size.to_bytes(2, 'big')
    masked = bytes(byte ^ mask[index % len(mask)] for index, byte in enumerate(payload))
    connection.sendall(header + mask + masked)


def receive_frame(connection):
    first, second = read_exact(connection, 2)
    if first & WEBSOCKET_RESERVED or not first & WEBSOCKET_FIN or second & WEBSOCKET_MASK:
        raise RuntimeError('invalid daemon WebSocket frame')
    size = second & 0x7f
    if size == WEBSOCKET_SHORT_LIMIT:
        size = int.from_bytes(read_exact(connection, 2), 'big')
    elif size == WEBSOCKET_LONG_MARKER:
        size = int.from_bytes(read_exact(connection, 8), 'big')
    if size > MAX_FRAME_BYTES:
        raise RuntimeError('daemon event frame exceeds probe limit')
    return first & WEBSOCKET_OPCODE_MASK, read_exact(connection, size)


def receive_json(connection):
    while True:
        opcode, payload = receive_frame(connection)
        if opcode == WEBSOCKET_PING:
            send_frame(connection, WEBSOCKET_PONG, payload)
            continue
        if opcode != WEBSOCKET_TEXT:
            raise RuntimeError('daemon did not send a text event')
        return json.loads(payload)


def close_daemon(connection):
    send_frame(connection, WEBSOCKET_CLOSE, WEBSOCKET_NORMAL_CLOSURE)
    connection.settimeout(EVENT_TIMEOUT_SECONDS)
    while connection.recv(MAX_FRAME_BYTES):
        pass


def connect_daemon(runtime, token, protocol_version):
    connection = socket.socket(socket.AF_UNIX)
    connection.settimeout(EVENT_TIMEOUT_SECONDS)
    connection.connect(str(runtime / 'gitvane.sock'))
    key = base64.b64encode(secrets.token_bytes(WEBSOCKET_KEY_BYTES)).decode('ascii')
    request = (f'GET /gitvane HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n'
               f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n'
               f'Sec-WebSocket-Version: 13\r\nAuthorization: Bearer {token.hex()}\r\n\r\n')
    connection.sendall(request.encode('ascii'))
    response = bytearray()
    while b'\r\n\r\n' not in response:
        if len(response) > MAX_FRAME_BYTES:
            raise RuntimeError('daemon handshake is oversized')
        response.extend(read_exact(connection, 1))
    lines = response.decode('ascii').split('\r\n')
    accept = base64.b64encode(hashlib.sha1((key + WEBSOCKET_GUID).encode('ascii')).digest())
    if lines[0] != 'HTTP/1.1 101 Switching Protocols' or not any(
            line.lower() == f'sec-websocket-accept: {accept.decode("ascii")}'.lower()
            for line in lines[1:]):
        raise RuntimeError('daemon authentication or WebSocket upgrade failed')
    hello = {'protocolVersion': protocol_version,
             'clientNonce': secrets.token_hex(WEBSOCKET_KEY_BYTES),
             'clientVersion': 'scale-probe'}
    send_frame(connection, WEBSOCKET_TEXT, json.dumps(hello).encode('utf8'))
    welcome = receive_json(connection)
    catalog = receive_json(connection)
    if (welcome.get('protocolVersion') != protocol_version
            or welcome.get('clientNonce') != hello['clientNonce']
            or catalog.get('method') != 'repository.grants'
            or catalog.get('protocolVersion') != protocol_version
            or catalog.get('sessionId') != welcome.get('sessionId')
            or catalog.get('incarnation') != welcome.get('incarnation')
            or len(catalog.get('repositories', [])) != 1):
        raise RuntimeError('daemon returned an invalid repository catalog')
    return connection, welcome, catalog['repositories'][0]


def wait_for_head(connection, welcome, grant, oid, sequence, expected_ref=None):
    deadline = time.monotonic() + EVENT_TIMEOUT_SECONDS
    while True:
        connection.settimeout(max(MIN_SOCKET_TIMEOUT_SECONDS, deadline - time.monotonic()))
        event = receive_json(connection)
        received = time.monotonic_ns()
        if (event.get('method') != 'repository.invalidated'
                or event.get('protocolVersion') != welcome['protocolVersion']
                or event.get('sessionId') != welcome['sessionId']
                or event.get('incarnation') != welcome['incarnation']
                or event.get('grantId') != grant['grantId']):
            raise RuntimeError('daemon emitted an unrelated event')
        current = int(event['sequence'])
        if current <= sequence:
            raise RuntimeError('daemon invalidation sequence did not advance')
        sequence = current
        if event.get('headOid') == oid:
            if (event.get('kind') != 'changed'
                    or (expected_ref is not None
                        and expected_ref not in event.get('updatedRefs', []))):
                raise RuntimeError('matching daemon invalidation is incomplete')
            return received, sequence
        if time.monotonic() >= deadline:
            raise RuntimeError('matching daemon invalidation timed out')


def measure(repository, connection, welcome, grant, scratch):
    clone = scratch / 'push.git'
    checked(['git', 'clone', '--bare', '--shared', str(repository), str(clone)])
    branch = checked(['git', '-C', str(repository), 'symbolic-ref', 'HEAD'])
    parent = checked(['git', '-C', str(repository), 'rev-parse', 'HEAD'])
    tree = checked(['git', '-C', str(clone), 'hash-object', '-t', 'tree', '-w', '--stdin'], input='')
    initial, sequence = wait_for_head(connection, welcome, grant, parent, 0)
    if initial <= 0:
        raise RuntimeError('daemon did not establish initial watch')
    samples = []
    for index in range(SAMPLES):
        oid = checked(['git', '-C', str(clone), '-c', 'user.name=Scale Probe',
                       '-c', 'user.email=scale-probe@example.invalid', 'commit-tree', tree,
                       '-p', parent, '-m', f'Scale probe {index}'])
        pushed = time.monotonic_ns()
        checked(['git', '-C', str(clone), 'push', str(repository), f'{oid}:{branch}'])
        received, sequence = wait_for_head(connection, welcome, grant, oid, sequence, branch)
        if checked(['git', '-C', str(repository), 'rev-parse', 'HEAD']) != oid:
            raise RuntimeError('guest push did not update the watched repository')
        elapsed = max(0, received - pushed) / NANOSECONDS_PER_MILLISECOND
        if elapsed > PUSH_BUDGET_MS:
            raise RuntimeError('release daemon push event exceeded budget')
        samples.append(elapsed)
        parent = oid
    return samples


def run(binary, repository, expected_digest, protocol_version):
    if hashlib.sha256(binary.read_bytes()).hexdigest() != expected_digest:
        raise RuntimeError('guest daemon executable digest differs from release bundle')
    identity = json.loads(checked([str(binary), '--probe']))
    if (identity.get('product') != 'gitvane-daemon'
            or identity.get('protocolVersion') != protocol_version):
        raise RuntimeError('guest executable is not the expected daemon protocol')
    with tempfile.TemporaryDirectory(prefix='gitvane-scale-', dir=str(Path.home())) as name:
        scratch = Path(name)
        runtime = scratch / 'runtime'
        runtime.mkdir(mode=PRIVATE_DIRECTORY_MODE)
        token = secrets.token_bytes(TOKEN_BYTES)
        (runtime / 'token').write_bytes(token)
        (runtime / 'config.json').write_text(json.dumps({
            'version': 1, 'repositories': [{'label': 'Scale fixture', 'path': str(repository)}],
        }))
        for path in (runtime / 'token', runtime / 'config.json'):
            path.chmod(PRIVATE_FILE_MODE)
        daemon = subprocess.Popen([str(binary), str(runtime)], stdin=subprocess.DEVNULL,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                  start_new_session=True)
        try:
            deadline = time.monotonic() + STARTUP_TIMEOUT_SECONDS
            while not (runtime / 'gitvane.sock').exists():
                if daemon.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError('release daemon did not start')
                time.sleep(SOCKET_POLL_SECONDS)
            connection, welcome, grant = connect_daemon(runtime, token, protocol_version)
            with connection:
                if grant.get('repositoryPath') != str(repository):
                    raise RuntimeError('daemon watched the wrong repository')
                samples = measure(repository, connection, welcome, grant, scratch)
                close_daemon(connection)
        finally:
            try:
                os.killpg(daemon.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                daemon.communicate(timeout=SHUTDOWN_TIMEOUT_SECONDS)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(daemon.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                daemon.communicate(timeout=SHUTDOWN_TIMEOUT_SECONDS)
            if daemon.returncode:
                raise RuntimeError('release daemon did not shut down cleanly')
            if (runtime / 'gitvane.sock').exists():
                raise RuntimeError('release daemon socket remains after shutdown')
    return samples


if __name__ == '__main__':
    values = run(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3], int(sys.argv[4]))
    print(json.dumps({'pushToEventMs': values}))
