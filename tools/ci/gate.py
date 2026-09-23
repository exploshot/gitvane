#!/usr/bin/env python3
import argparse
import fcntl
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
import uuid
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
    if not socket_path.is_socket():
        return f'Nix daemon socket {socket_path} is unavailable; recover: {NIX_RECOVERY}'
    try:
        result = subprocess.run(['nix', 'store', 'ping', '--store', 'daemon'],
                                capture_output=True, text=True, timeout=PROBE_SECONDS,
                                check=False)
    except (OSError, subprocess.SubprocessError) as error:
        return f'Nix daemon protocol probe failed ({error}); recover: {NIX_RECOVERY}'
    if result.returncode:
        return f'Nix daemon protocol probe failed at {socket_path}; recover: {NIX_RECOVERY}'
    try:
        states = daemon_states()
    except (OSError, subprocess.SubprocessError) as error:
        return f'Nix daemon process probe failed ({error}); recover: {NIX_RECOVERY}'
    if states and all(state.startswith('Z') for state in states):
        return f'Nix daemon process is a zombie; recover: {NIX_RECOVERY}'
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
    owner_file(args.lock).write_text(f'{args.pid} {args.token}\n')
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
    lock = Path(args.lock)
    recovery = lock.with_name(f'{lock.name}.recovery')
    with recovery.open('a+b') as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        try:
            recorded = owner_file(lock).read_text().strip()
            pid = int(recorded.split()[0])
            if pid <= 0 or alive(pid) or owner_file(lock).read_text().strip() != recorded:
                return 1
            tombstone = lock.with_name(f'{lock.name}.stale.{uuid.uuid4().hex}')
            lock.rename(tombstone)
        except (OSError, ValueError, IndexError):
            return 1
        try:
            (tombstone / 'pid').unlink()
            tombstone.rmdir()
        except OSError:
            return 1
    print(f'gate-lock: recovered stale lock at {args.lock} (owner pid {pid} exited)', file=sys.stderr)
    return 0


def release(args):
    path = owner_file(args.lock)
    try:
        if path.read_text().strip().split()[1:] != [args.token]:
            return 1
        path.unlink()
        Path(args.lock).rmdir()
    except (OSError, ValueError):
        return 1
    return 0


def stop(group):
    try:
        os.killpg(group.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        group.wait(timeout=STOP_SECONDS)
    except subprocess.TimeoutExpired:
        pass
    try:
        os.killpg(group.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    group.wait()


def run(args):
    if args.silence_seconds <= 0:
        verdict(args.log, RED, 'Invalid silence bound; recover: set GATE_SILENCE_SECONDS to a positive number')
        return 1
    raw = Path(args.raw)
    with raw.open('wb') as output:
        try:
            process = subprocess.Popen(args.command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                       start_new_session=True)
        except OSError as error:
            verdict(args.log, RED, f'Gate command could not start ({error})')
            return 1
        def copy_output():
            with process.stdout:
                while chunk := process.stdout.read1(65536):
                    output.write(chunk)
                    output.flush()
                    if args.stream:
                        sys.stdout.buffer.write(chunk)
                        sys.stdout.buffer.flush()

        copier = threading.Thread(target=copy_output, daemon=True)
        copier.start()
        received = []
        previous = {}
        def forward(signum, _frame):
            received.append(signum)
            stop(process)

        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            previous[signum] = signal.signal(signum, forward)
        last_size = 0
        last_growth = time.monotonic()
        try:
            while process.poll() is None and not received:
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
        finally:
            for signum, handler in previous.items():
                signal.signal(signum, handler)
            copier.join(timeout=STOP_SECONDS)
        if received:
            verdict(args.log, RED, f'Gate command interrupted by signal {received[0]}')
            return 128 + received[0]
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
        if action == 'owner':
            sub.add_argument('--pid', required=True, type=int)
        if action != 'stale':
            sub.add_argument('--token', required=True)
    supervise = commands.add_parser('run')
    supervise.add_argument('--log', required=True)
    supervise.add_argument('--raw', required=True)
    supervise.add_argument('--silence-seconds', required=True, type=float)
    supervise.add_argument('--stream', action='store_true')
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
