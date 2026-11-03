import argparse
import hashlib
import ipaddress
import os
from pathlib import Path
import re
import select
import signal
import socket
import struct
import subprocess
import sys
import tarfile
import threading
import time
import urllib.parse
import urllib.request


TAILSCALE_VERSION = '1.102.2'
TAILSCALE_ARCHIVE_SHA256 = 'ad2cde12f8de95f7b93a1e0401e652291c603d42b9d60a33fb1741eb38ab04d8'
TAILSCALE_ARCHIVE_URL = f'https://pkgs.tailscale.com/stable/tailscale_{TAILSCALE_VERSION}_amd64.tgz'
SOCKS_HOST = '127.0.0.1'
SOCKS_PORT = 1055
ENGINE_PORT = 12340
DAEMON_READY_SECONDS = 30
BRIDGE_READY_SECONDS = 10
AUTH_SECONDS = 300
CONNECT_SECONDS = 15
DOWNLOAD_ATTEMPTS = 3
DOWNLOAD_RETRY_DELAY_SECONDS = 2
HOSTNAME = re.compile(r'^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$')


def runner_directory():
    directory = Path(os.environ['RUNNER_TEMP']) / 'tailnet-ci'
    directory.mkdir(parents=True, exist_ok=True)
    return directory


def install_binaries(directory):
    archive = directory / 'tailscale.tgz'
    for attempt in range(DOWNLOAD_ATTEMPTS):
        try:
            with urllib.request.urlopen(TAILSCALE_ARCHIVE_URL, timeout=CONNECT_SECONDS) as response:
                archive.write_bytes(response.read())
            break
        except OSError:
            if attempt + 1 == DOWNLOAD_ATTEMPTS:
                raise
            time.sleep(DOWNLOAD_RETRY_DELAY_SECONDS)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != TAILSCALE_ARCHIVE_SHA256:
        raise ValueError('Tailscale archive checksum mismatch')
    with tarfile.open(archive, mode='r:gz') as package:
        for name in ('tailscale', 'tailscaled'):
            member = package.getmember(f'tailscale_{TAILSCALE_VERSION}_amd64/{name}')
            if not member.isfile():
                raise ValueError(f'Tailscale archive member is not a file: {name}')
            source = package.extractfile(member)
            if source is None:
                raise ValueError(f'Tailscale archive member is unreadable: {name}')
            destination = directory / name
            with source, destination.open('wb') as output:
                while chunk := source.read(1024 * 1024):
                    output.write(chunk)
            destination.chmod(0o700)
    archive.unlink()


def wait_for_daemon(cli, daemon, control):
    deadline = time.monotonic() + DAEMON_READY_SECONDS
    while time.monotonic() < deadline:
        if daemon.poll() is not None:
            raise RuntimeError('Tailscale daemon exited before becoming ready')
        result = subprocess.run([str(cli), f'--socket={control}', 'status', '--json'],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                timeout=CONNECT_SECONDS, check=False)
        if result.returncode == 0:
            return
        time.sleep(0.25)
    raise TimeoutError('Tailscale daemon did not become ready')


def engine_target(value):
    parsed = urllib.parse.urlsplit(value)
    if parsed.scheme != 'tcp' or parsed.username or parsed.password or parsed.path or parsed.query or parsed.fragment:
        raise ValueError('invalid Dagger engine address')
    host = parsed.hostname
    port = parsed.port
    if not host or not port:
        raise ValueError('invalid Dagger engine address')
    try:
        address = ipaddress.ip_address(host)
    except ValueError:
        if not host.endswith('.ts.net'):
            raise ValueError('Dagger engine must be a tailnet name or LAN address') from None
        return host, port, True
    if not address.is_private:
        raise ValueError('Dagger engine address must be private')
    return host, port, False


def socks_connection(host, port):
    remote = socket.create_connection((SOCKS_HOST, SOCKS_PORT), timeout=CONNECT_SECONDS)
    try:
        remote.sendall(b'\x05\x01\x00')
        if receive_exact(remote, 2) != b'\x05\x00':
            raise ConnectionError('Tailscale SOCKS authentication failed')
        encoded = host.encode('ascii')
        if len(encoded) > 255:
            raise ValueError('Dagger engine hostname is too long')
        remote.sendall(b'\x05\x01\x00\x03' + bytes([len(encoded)]) + encoded + struct.pack('!H', port))
        answer = receive_exact(remote, 4)
        if answer[:2] != b'\x05\x00':
            raise ConnectionError('Tailscale SOCKS connection failed')
        address_length = {1: 4, 3: None, 4: 16}.get(answer[3])
        if address_length is None:
            if answer[3] != 3:
                raise ConnectionError('invalid Tailscale SOCKS reply')
            address_length = receive_exact(remote, 1)[0]
        receive_exact(remote, address_length + 2)
        remote.settimeout(None)
        return remote
    except BaseException:
        remote.close()
        raise


def receive_exact(connection, length):
    result = bytearray()
    while len(result) < length:
        chunk = connection.recv(length - len(result))
        if not chunk:
            raise ConnectionError('Tailscale SOCKS connection closed')
        result.extend(chunk)
    return bytes(result)


def relay(client, host, port):
    try:
        with client, socks_connection(host, port) as remote:
            readable = [client, remote]
            while readable:
                ready, _, _ = select.select(readable, [], [])
                for source in ready:
                    data = source.recv(65536)
                    destination = remote if source is client else client
                    if data:
                        destination.sendall(data)
                    else:
                        readable.remove(source)
                        destination.shutdown(socket.SHUT_WR)
    except (ConnectionError, OSError):
        return


def bridge(host, port):
    with socket.socket() as listener:
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind((SOCKS_HOST, ENGINE_PORT))
        listener.listen()
        while True:
            client, _ = listener.accept()
            threading.Thread(target=relay, args=(client, host, port), daemon=True).start()


def wait_for_bridge(process):
    deadline = time.monotonic() + BRIDGE_READY_SECONDS
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError('Dagger engine bridge exited before becoming ready')
        try:
            with socket.create_connection((SOCKS_HOST, ENGINE_PORT), timeout=0.5):
                return
        except OSError:
            time.sleep(0.25)
    raise TimeoutError('Dagger engine bridge did not become ready')


def start(hostname, engine):
    if not HOSTNAME.fullmatch(hostname):
        raise ValueError('invalid tailnet hostname')
    target = engine_target(engine) if engine else None
    secret = os.environ['TS_OAUTH_SECRET']
    if not secret:
        raise ValueError('TS_OAUTH_SECRET is required')
    directory = runner_directory()
    install_binaries(directory)
    control = directory / 'tailscaled.sock'
    with (directory / 'tailscaled.log').open('wb') as log:
        daemon = subprocess.Popen(
            [str(directory / 'tailscaled'), '--state=mem:', '--tun=userspace-networking',
             f'--socket={control}', f'--socks5-server={SOCKS_HOST}:{SOCKS_PORT}',
             f'--outbound-http-proxy-listen={SOCKS_HOST}:{SOCKS_PORT}'],
            stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
        )
    (directory / 'tailscaled.pid').write_text(str(daemon.pid))
    wait_for_daemon(directory / 'tailscale', daemon, control)
    environment = {**os.environ, 'TS_EXPERIMENT_OAUTH_AUTHKEY': 'true'}
    authentication = f'{secret}?preauthorized=true&ephemeral=true'
    try:
        result = subprocess.run(
            [str(directory / 'tailscale'), f'--socket={control}', 'up',
             f'--authkey={authentication}', f'--hostname={hostname}',
             '--advertise-tags=tag:ci', '--accept-dns=false', '--accept-routes'],
            env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            timeout=AUTH_SECONDS, check=False,
        )
    except subprocess.TimeoutExpired:
        raise TimeoutError('Tailscale authentication timed out') from None
    if result.returncode != 0:
        raise RuntimeError('Tailscale authentication failed')
    if target:
        host, port, needs_bridge = target
        address = engine
        if needs_bridge:
            with (directory / 'bridge.log').open('wb') as log:
                process = subprocess.Popen(
                    [sys.executable, str(Path(__file__).resolve()), 'bridge', host, str(port)],
                    stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
                )
            (directory / 'bridge.pid').write_text(str(process.pid))
            wait_for_bridge(process)
            address = f'tcp://{SOCKS_HOST}:{ENGINE_PORT}'
        with Path(os.environ['GITHUB_ENV']).open('a') as output:
            output.write(f'_EXPERIMENTAL_DAGGER_RUNNER_HOST={address}\n')


def stop():
    directory = runner_directory()
    cli = directory / 'tailscale'
    control = directory / 'tailscaled.sock'
    if cli.exists() and control.exists():
        subprocess.run([str(cli), f'--socket={control}', 'logout'],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       timeout=CONNECT_SECONDS, check=False)
    for name in ('bridge', 'tailscaled'):
        pid_file = directory / f'{name}.pid'
        if pid_file.exists():
            try:
                os.kill(int(pid_file.read_text()), signal.SIGTERM)
            except ProcessLookupError:
                pass
            pid_file.unlink()


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest='command', required=True)
    start_command = commands.add_parser('start')
    start_command.add_argument('--hostname', required=True)
    start_command.add_argument('--engine')
    commands.add_parser('stop')
    bridge_command = commands.add_parser('bridge')
    bridge_command.add_argument('host')
    bridge_command.add_argument('port', type=int)
    args = parser.parse_args()
    if args.command == 'start':
        start(args.hostname, args.engine)
    elif args.command == 'stop':
        stop()
    else:
        bridge(args.host, args.port)


if __name__ == '__main__':
    main()
