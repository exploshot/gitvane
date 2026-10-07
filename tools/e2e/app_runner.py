import fcntl
import hashlib
import os
import re
import secrets
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path


RUN_TOKEN_ENV = 'GITVANE_E2E_RUN_TOKEN'
RUN_TOKEN_BYTES = 16
LINUX_PROC_START_FIELD = 19
MAC_PS_IDENTITY_FIELDS = 7
COMMAND_LIMIT_SECONDS = 15
SHUTDOWN_SECONDS = 5
POLL_SECONDS = 0.1
SIGNAL_EXIT_BASE = 128


@dataclass(frozen=True, order=True)
class ProcessIdentity:
    pid: int
    started: str
    command: str = ''


class HostProcessOrphans(RuntimeError):
    def __init__(self, processes):
        self.processes = tuple(processes)
        details = ', '.join(f'PID {process.pid}: {process.command}' for process in self.processes)
        super().__init__(f'E2E host process orphans: {details}')


class Termination:
    def __init__(self):
        self.signum = None
        self.defer_count = 0

    def handle(self, signum, frame):
        if self.signum is not None:
            return
        self.signum = signum
        if self.defer_count == 0:
            raise SystemExit(SIGNAL_EXIT_BASE + signum)

    @contextmanager
    def deferred(self):
        self.defer_count += 1
        try:
            yield
        finally:
            self.defer_count -= 1

    def raise_if_pending(self):
        if self.signum is not None:
            raise SystemExit(SIGNAL_EXIT_BASE + self.signum)


@contextmanager
def termination_cleanup():
    signals = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
    previous = {signum: signal.getsignal(signum) for signum in signals}
    termination = Termination()
    for signum in signals:
        signal.signal(signum, termination.handle)
    try:
        yield termination
    finally:
        for signum in signals:
            signal.signal(signum, previous[signum])
    termination.raise_if_pending()


@contextmanager
def bridge_ownership(bridge):
    endpoint = f'{bridge.HOST}:{bridge.PORT}'
    digest = hashlib.sha256(endpoint.encode('utf8')).hexdigest()
    lock = Path(tempfile.gettempdir()) / f'gitvane-e2e-bridge-{digest}.lock'
    descriptor = os.open(lock, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.getuid() or stat.S_IMODE(metadata.st_mode) != 0o600:
            raise RuntimeError('E2E bridge lock is unsafe')
        try:
            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RuntimeError('E2E bridge is owned by another run') from error
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
                probe.bind((bridge.HOST, bridge.PORT))
        except OSError as error:
            raise RuntimeError('E2E bridge port is occupied') from error
        yield
    finally:
        os.close(descriptor)


@contextmanager
def run_ownership():
    previous = os.environ.get(RUN_TOKEN_ENV)
    token = secrets.token_hex(RUN_TOKEN_BYTES)
    os.environ[RUN_TOKEN_ENV] = token
    try:
        yield token
    finally:
        if previous is None:
            os.environ.pop(RUN_TOKEN_ENV, None)
        else:
            os.environ[RUN_TOKEN_ENV] = previous


def scan_runner_processes(token):
    own_pid = os.getpid()
    if sys.platform.startswith('linux'):
        assignment = f'{RUN_TOKEN_ENV}={token}'.encode()
        offenders = []
        for entry in Path('/proc').iterdir():
            if not entry.name.isdecimal():
                continue
            pid = int(entry.name)
            if pid == own_pid:
                continue
            try:
                if entry.stat().st_uid != os.getuid():
                    continue
                if assignment in (entry / 'environ').read_bytes().split(b'\0'):
                    fields = (entry / 'stat').read_bytes().rpartition(b') ')[2].split()
                    offenders.append(ProcessIdentity(pid, fields[LINUX_PROC_START_FIELD].decode()))
            except (FileNotFoundError, ProcessLookupError):
                continue
        return sorted(offenders)
    if sys.platform == 'darwin':
        environment = dict(os.environ)
        environment.pop(RUN_TOKEN_ENV, None)
        result = subprocess.run(['ps', '-Ewwx', '-U', str(os.getuid()), '-o', 'pid=',
                                 '-o', 'lstart=', '-o', 'command='],
                                capture_output=True, text=True, check=True,
                                timeout=COMMAND_LIMIT_SECONDS, env=environment)
        assignment = re.compile(rf'(?<!\S){RUN_TOKEN_ENV}={re.escape(token)}(?!\S)')
        offenders = []
        for line in result.stdout.splitlines():
            parts = line.strip().split(maxsplit=MAC_PS_IDENTITY_FIELDS - 1)
            if len(parts) == MAC_PS_IDENTITY_FIELDS and parts[0].isdecimal() and int(parts[0]) != own_pid:
                if assignment.search(parts[-1]):
                    command_line = assignment.sub(f'{RUN_TOKEN_ENV}=<redacted>', parts[-1])
                    offenders.append(ProcessIdentity(int(parts[0]), ' '.join(parts[1:-1]), command_line))
        return sorted(offenders)
    raise RuntimeError(f'unsupported host process audit platform: {sys.platform}')


def wait_for_process_group(process, pgid, deadline):
    while True:
        process.poll()
        try:
            os.killpg(pgid, 0)
        except ProcessLookupError:
            return False
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return True
        time.sleep(min(POLL_SECONDS, remaining))


def signal_owned_processes(token, identities, signum):
    for identity in identities:
        current = scan_runner_processes(token)
        if not any(process.pid == identity.pid and process.started == identity.started
                   for process in current):
            continue
        try:
            os.kill(identity.pid, signum)
        except ProcessLookupError:
            continue


def wait_for_owned_processes(token, deadline):
    while True:
        remaining = scan_runner_processes(token)
        remaining_seconds = deadline - time.monotonic()
        if not remaining or remaining_seconds <= 0:
            return remaining
        time.sleep(min(POLL_SECONDS, remaining_seconds))


def audit_host_processes(token):
    orphans = scan_runner_processes(token)
    if orphans:
        signal_owned_processes(token, orphans, signal.SIGTERM)
        orphans = wait_for_owned_processes(token, time.monotonic() + SHUTDOWN_SECONDS)
    if orphans:
        signal_owned_processes(token, orphans, signal.SIGKILL)
        orphans = wait_for_owned_processes(token, time.monotonic() + SHUTDOWN_SECONDS)
    if orphans:
        raise HostProcessOrphans(orphans)
    return []


def stop_app(process, pgid, token):
    try:
        try:
            os.killpg(pgid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        if wait_for_process_group(process, pgid, time.monotonic() + SHUTDOWN_SECONDS):
            try:
                os.killpg(pgid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            wait_for_process_group(process, pgid, time.monotonic() + SHUTDOWN_SECONDS)
        process.wait(timeout=SHUTDOWN_SECONDS)
    finally:
        audit_host_processes(token)
