#!/usr/bin/env python3
import argparse
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import time
from urllib.parse import urlparse


NIX_SOCKET = Path('/nix/var/nix/daemon-socket/socket')
DAEMON_NAMES = frozenset({'determinate-nixd', 'nix-daemon'})
PROBE_SECONDS = 5
POLL_SECONDS = 1
STOP_SECONDS = 3
RED = 'GATE RED'
STALLED = 'GATE STALLED'
NIX_RECOVERY = ('sudo launchctl kickstart -k system/systems.determinate.nix-daemon'
                if sys.platform == 'darwin' else 'sudo systemctl restart nix-daemon')


def verdict(path, state, message):
    Path(path).write_text(f'{state}\n{message}\n')


def daemon_states():
    result = subprocess.run(['ps', '-axo', 'stat=,command='], capture_output=True,
                            text=True, timeout=PROBE_SECONDS, check=True)
    states = []
    for line in result.stdout.splitlines():
        fields = line.split(maxsplit=1)
        if len(fields) != 2:
            continue
        name = Path(fields[1].split()[0]).name
        if name in DAEMON_NAMES:
            states.append(fields[0])
    return states


def nix_check(socket_path=NIX_SOCKET):
    try:
        states = daemon_states()
    except (OSError, subprocess.SubprocessError) as error:
        return f'Nix daemon process probe failed ({error}); recover: {NIX_RECOVERY}'
    if not states:
        return f'Nix daemon process absent; recover: {NIX_RECOVERY}'
    if all(state.startswith('Z') for state in states):
        return f'Nix daemon process is a zombie; recover: {NIX_RECOVERY}'
    try:
        with socket.socket(socket.AF_UNIX) as connection:
            connection.settimeout(PROBE_SECONDS)
            connection.connect(str(socket_path))
    except OSError as error:
        return f'Nix daemon socket {socket_path} is not accepting connections ({error}); recover: {NIX_RECOVERY}'
    return None


def engine_check(engine, docker_host):
    parsed = urlparse(engine)
    if parsed.scheme in {'docker-container', 'docker-image'}:
        if shutil.which('docker') is None:
            return 'Dagger engine unreachable: docker is missing; recover: start Docker and run docker info'
        try:
            result = subprocess.run(['docker', 'info'], capture_output=True, text=True,
                                    timeout=PROBE_SECONDS, check=False)
        except (OSError, subprocess.SubprocessError) as error:
            return f'Dagger engine unreachable at {docker_host or "local Docker"} ({error}); recover: start Docker and run docker info'
        if result.returncode:
            return f'Dagger engine unreachable at {docker_host or "local Docker"}; recover: start Docker and run docker info'
        if parsed.scheme == 'docker-container':
            name = parsed.netloc or parsed.path.lstrip('/')
            try:
                result = subprocess.run(['docker', 'inspect', '--format', '{{.State.Running}}', name],
                                        capture_output=True, text=True, timeout=PROBE_SECONDS,
                                        check=False)
            except (OSError, subprocess.SubprocessError) as error:
                return f'Dagger engine unreachable at {engine} ({error}); recover: docker ps -a'
            if result.returncode:
                return f'Dagger engine unreachable at {engine}; recover: docker ps -a'
            if result.stdout.strip() != 'true':
                return f'Dagger engine unreachable at {engine}; recover: docker start {name}'
        return None
    if parsed.scheme in {'tcp', 'http', 'https'}:
        try:
            with socket.create_connection((parsed.hostname, parsed.port), PROBE_SECONDS):
                return None
        except (OSError, ValueError, TypeError) as error:
            return f'Dagger engine unreachable at {engine} ({error}); recover: verify the runner host and restart the engine'
    if parsed.scheme == 'unix':
        try:
            with socket.socket(socket.AF_UNIX) as connection:
                connection.settimeout(PROBE_SECONDS)
                connection.connect(parsed.path)
        except OSError as error:
            return f'Dagger engine unreachable at {engine} ({error}); recover: start the engine at {parsed.path}'
        return None
    return f'Dagger engine address {engine!r} is unsupported; recover: set _EXPERIMENTAL_DAGGER_RUNNER_HOST to a reachable engine'


def preflight(args):
    try:
        failure = nix_check() or engine_check(args.engine, args.docker_host)
    except (OSError, subprocess.SubprocessError) as error:
        failure = f'Gate preflight failed ({error}); recover: check the Nix daemon and Dagger engine'
    if failure:
        verdict(args.log, RED, failure)
        print(f'gate-preflight: {failure}', file=sys.stderr)
        return 1
    return 0


def owner_file(lock):
    return Path(lock) / 'pid'


def owner(args):
    owner_file(args.lock).write_text(f'{args.pid}\n')
    return 0


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def stale(args):
    path = owner_file(args.lock)
    try:
        pid = int(path.read_text().strip())
    except (OSError, ValueError):
        return 1
    if pid <= 0 or alive(pid):
        return 1
    try:
        path.unlink()
        Path(args.lock).rmdir()
    except OSError:
        return 1
    print(f'gate-lock: recovered stale lock at {args.lock} (owner pid {pid} exited)', file=sys.stderr)
    return 0


def release(args):
    path = owner_file(args.lock)
    try:
        if int(path.read_text().strip()) != args.pid:
            return 1
        path.unlink()
        Path(args.lock).rmdir()
    except (OSError, ValueError):
        return 1
    return 0


def stop(group):
    os.killpg(group.pid, signal.SIGTERM)
    try:
        group.wait(timeout=STOP_SECONDS)
    except subprocess.TimeoutExpired:
        os.killpg(group.pid, signal.SIGKILL)
        group.wait()


def run(args):
    if args.silence_seconds <= 0:
        verdict(args.log, RED, 'Invalid silence bound; recover: set GATE_SILENCE_SECONDS to a positive number')
        return 1
    raw = Path(args.raw)
    with raw.open('wb') as output:
        try:
            process = subprocess.Popen(args.command, stdout=output, stderr=subprocess.STDOUT,
                                       start_new_session=True)
        except OSError as error:
            verdict(args.log, RED, f'Gate command could not start ({error})')
            return 1
        last_size = 0
        last_growth = time.monotonic()
        while process.poll() is None:
            size = raw.stat().st_size
            if size > last_size:
                last_size = size
                last_growth = time.monotonic()
            if time.monotonic() - last_growth >= args.silence_seconds:
                stop(process)
                message = (f'No gate.raw.log growth for {args.silence_seconds:g}s; '
                           'recover: check the Nix daemon and Dagger engine, then run make verify')
                verdict(args.log, STALLED, message)
                print(f'gate: {STALLED}: {message}', file=sys.stderr)
                return 1
            time.sleep(POLL_SECONDS)
        if process.returncode:
            verdict(args.log, RED, f'Gate command exited {process.returncode}; inspect {raw}')
        return process.returncode


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest='action', required=True)
    check = commands.add_parser('preflight')
    check.add_argument('--engine', required=True)
    check.add_argument('--docker-host', default='')
    check.add_argument('--log', required=True)
    for action in ('owner', 'stale', 'release'):
        sub = commands.add_parser(action)
        sub.add_argument('--lock', required=True)
        if action != 'stale':
            sub.add_argument('--pid', required=True, type=int)
    supervise = commands.add_parser('run')
    supervise.add_argument('--log', required=True)
    supervise.add_argument('--raw', required=True)
    supervise.add_argument('--silence-seconds', required=True, type=float)
    supervise.add_argument('command', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.action == 'run':
        if args.command[:1] == ['--']:
            args.command = args.command[1:]
        if not args.command:
            parser.error('run requires a command')
    return {'preflight': preflight, 'owner': owner, 'stale': stale,
            'release': release, 'run': run}[args.action](args)


if __name__ == '__main__':
    sys.exit(main())
