import argparse
import hashlib
import os
from pathlib import Path
import re
import signal
import subprocess
import tarfile
import time
import urllib.parse
import urllib.request


TAILSCALE_VERSION = '1.102.2'
TAILSCALE_ARCHIVE_SHA256 = 'ad2cde12f8de95f7b93a1e0401e652291c603d42b9d60a33fb1741eb38ab04d8'
TAILSCALE_ARCHIVE_URL = f'https://pkgs.tailscale.com/stable/tailscale_{TAILSCALE_VERSION}_amd64.tgz'
SOCKS_HOST = '127.0.0.1'
SOCKS_PORT = 1055
DAEMON_READY_SECONDS = 30
AUTH_SECONDS = 300
CONNECT_SECONDS = 15
DOWNLOAD_ATTEMPTS = 3
DOWNLOAD_RETRY_DELAY_SECONDS = 2
LOGOUT_TIMEOUT_WARNING = '::warning::Tailscale logout timed out; stopping the daemon so the ephemeral node expires'
PRIVATE_ADDRESS_VARIABLES = ('DAGGER_BROKER_URL', 'GUEST_IMAGE_DEV_REGISTRY')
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


def mask_private_hosts():
    for name in PRIVATE_ADDRESS_VARIABLES:
        host = urllib.parse.urlsplit(os.environ.get(name, '')).hostname
        if host:
            print(f'::add-mask::{host}', flush=True)


def start(hostname):
    mask_private_hosts()
    if not HOSTNAME.fullmatch(hostname):
        raise ValueError('invalid tailnet hostname')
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
             '--advertise-tags=tag:ci', '--accept-dns=true', '--accept-routes'],
            env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            timeout=AUTH_SECONDS, check=False,
        )
    except subprocess.TimeoutExpired:
        raise TimeoutError('Tailscale authentication timed out') from None
    if result.returncode != 0:
        raise RuntimeError('Tailscale authentication failed')
    with Path(os.environ['GITHUB_ENV']).open('a') as output:
        output.write(f'DAGGER_LEASE_PROXY=http://{SOCKS_HOST}:{SOCKS_PORT}\n')


def stop():
    directory = runner_directory()
    cli = directory / 'tailscale'
    control = directory / 'tailscaled.sock'
    if cli.exists() and control.exists():
        try:
            subprocess.run([str(cli), f'--socket={control}', 'logout'],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                           timeout=CONNECT_SECONDS, check=False)
        except subprocess.TimeoutExpired:
            print(LOGOUT_TIMEOUT_WARNING)
    pid_file = directory / 'tailscaled.pid'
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
    commands.add_parser('stop')
    args = parser.parse_args()
    if args.command == 'start':
        start(args.hostname)
    else:
        stop()


if __name__ == '__main__':
    main()
