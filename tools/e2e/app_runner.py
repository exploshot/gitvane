import ctypes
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
PR_SET_CHILD_SUBREAPER = 36
PR_GET_CHILD_SUBREAPER = 37
LINUX_PROC_GROUP_FIELD = 2
LINUX_PROC_PARENT_FIELD = 1
LINUX_PROC_STATE_FIELD = 0
DEAD_PROCESS_STATES = ('Z', 'X')


@dataclass(frozen=True, order=True)
class ProcessIdentity:
    pid: int
    started: str
    command: str = ''


class HostProcessOrphans(RuntimeError):
    def __init__(self, processes, group=None):
        self.processes = tuple(processes)
        self.group = group
        details = [f'process group {group} survived SIGKILL'] if group is not None else []
        details.extend(f'PID {process.pid}: {process.command}' for process in self.processes)
        super().__init__(f'E2E host process orphans: {", ".join(details)}')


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
    subreaper = None
    if sys.platform.startswith('linux'):
        libc = ctypes.CDLL(None, use_errno=True)
        subreaper = ctypes.c_int()
        if libc.prctl(PR_GET_CHILD_SUBREAPER, ctypes.byref(subreaper), 0, 0, 0) != 0:
            raise OSError(ctypes.get_errno(), 'could not read child subreaper state')
        if libc.prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) != 0:
            raise OSError(ctypes.get_errno(), 'could not enable child subreaper')
    os.environ[RUN_TOKEN_ENV] = token
    try:
        yield token
    finally:
        if previous is None:
            os.environ.pop(RUN_TOKEN_ENV, None)
        else:
            os.environ[RUN_TOKEN_ENV] = previous
        if subreaper is not None:
            if libc.prctl(PR_SET_CHILD_SUBREAPER, subreaper.value, 0, 0, 0) != 0:
                raise OSError(ctypes.get_errno(), 'could not restore child subreaper state')


def app_exit_status(process):
    result = os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)
    if result is None:
        return None
    if result.si_code == os.CLD_EXITED:
        return result.si_status
    return -result.si_status


def linux_processes():
    for entry in Path('/proc').iterdir():
        if not entry.name.isdecimal():
            continue
        try:
            fields = (entry / 'stat').read_bytes().rpartition(b') ')[2].split()
        except (FileNotFoundError, ProcessLookupError):
            continue
        yield int(entry.name), fields


def group_has_live_members(pgid):
    if sys.platform.startswith('linux'):
        return any(int(fields[LINUX_PROC_GROUP_FIELD]) == pgid
                   and fields[LINUX_PROC_STATE_FIELD].decode() not in DEAD_PROCESS_STATES
                   for _, fields in linux_processes())
    result = subprocess.run(['ps', '-ax', '-o', 'pgid=', '-o', 'state='],
                            capture_output=True, text=True, check=True,
                            timeout=COMMAND_LIMIT_SECONDS)
    return any(int(parts[0]) == pgid and parts[1][0] not in DEAD_PROCESS_STATES
               for line in result.stdout.splitlines()
               if len(parts := line.split()) == 2)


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
                before = (entry / 'stat').read_bytes().rpartition(b') ')[2].split()
                if before[LINUX_PROC_STATE_FIELD].decode() in DEAD_PROCESS_STATES:
                    continue
                try:
                    environment = (entry / 'environ').read_bytes()
                except PermissionError:
                    after = (entry / 'stat').read_bytes().rpartition(b') ')[2].split()
                    if (after[LINUX_PROC_START_FIELD] != before[LINUX_PROC_START_FIELD]
                            or after[LINUX_PROC_STATE_FIELD].decode() in DEAD_PROCESS_STATES):
                        continue
                    if int(after[LINUX_PROC_PARENT_FIELD]) == own_pid:
                        raise
                    continue
                if assignment in environment.split(b'\0'):
                    after = (entry / 'stat').read_bytes().rpartition(b') ')[2].split()
                    if (before[LINUX_PROC_START_FIELD] == after[LINUX_PROC_START_FIELD]
                            and after[LINUX_PROC_STATE_FIELD].decode() not in DEAD_PROCESS_STATES):
                        offenders.append(ProcessIdentity(pid, after[LINUX_PROC_START_FIELD].decode()))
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


def wait_for_process_group(pgid, deadline):
    while True:
        if not group_has_live_members(pgid):
            return False
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return True
        time.sleep(min(POLL_SECONDS, remaining))


def process_is_owned(identity, token):
    return any(process.pid == identity.pid and process.started == identity.started
               for process in scan_runner_processes(token))


def reap_owned_child(identity, deadline=None):
    if not sys.platform.startswith('linux'):
        return
    while True:
        try:
            fields = (Path('/proc') / str(identity.pid) / 'stat').read_bytes().rpartition(b') ')[2].split()
        except (FileNotFoundError, ProcessLookupError):
            return
        if (fields[LINUX_PROC_START_FIELD].decode() != identity.started
                or int(fields[LINUX_PROC_PARENT_FIELD]) != os.getpid()):
            return
        if fields[LINUX_PROC_STATE_FIELD].decode() in DEAD_PROCESS_STATES:
            try:
                os.waitpid(identity.pid, os.WNOHANG)
            except ChildProcessError:
                pass
            return
        if deadline is None:
            return
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return
        time.sleep(min(POLL_SECONDS, remaining))


def wait_for_owned_process(identity, token, deadline):
    while True:
        try:
            owned = process_is_owned(identity, token)
        except PermissionError as error:
            entry = Path('/proc') / str(identity.pid)
            if not sys.platform.startswith('linux') or error.filename != str(entry / 'environ'):
                raise
            try:
                fields = (entry / 'stat').read_bytes().rpartition(b') ')[2].split()
            except (FileNotFoundError, ProcessLookupError):
                reap_owned_child(identity, deadline)
                return False
            if fields[LINUX_PROC_START_FIELD].decode() != identity.started:
                return False
            if int(fields[LINUX_PROC_PARENT_FIELD]) != os.getpid():
                raise
            if fields[LINUX_PROC_STATE_FIELD].decode() in DEAD_PROCESS_STATES:
                reap_owned_child(identity, deadline)
                return False
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise
            time.sleep(min(POLL_SECONDS, remaining))
            continue
        if not owned:
            reap_owned_child(identity, deadline)
            return False
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return True
        time.sleep(min(POLL_SECONDS, remaining))


def stop_owned_process(identity, token):
    for signum in (signal.SIGTERM, signal.SIGKILL):
        if not process_is_owned(identity, token):
            reap_owned_child(identity)
            return
        try:
            os.kill(identity.pid, signum)
        except ProcessLookupError:
            pass
        if not wait_for_owned_process(identity, token, time.monotonic() + SHUTDOWN_SECONDS):
            return


def stop_adopted_children(token, leader_pid):
    if not sys.platform.startswith('linux'):
        return
    for pid, fields in linux_processes():
        if (pid != leader_pid and int(fields[LINUX_PROC_PARENT_FIELD]) == os.getpid()
                and fields[LINUX_PROC_STATE_FIELD].decode() in DEAD_PROCESS_STATES):
            try:
                os.waitpid(pid, os.WNOHANG)
            except ChildProcessError:
                pass
    for identity in scan_runner_processes(token):
        try:
            fields = (Path('/proc') / str(identity.pid) / 'stat').read_bytes().rpartition(b') ')[2].split()
        except (FileNotFoundError, ProcessLookupError):
            continue
        if (fields[LINUX_PROC_START_FIELD].decode() == identity.started
                and int(fields[LINUX_PROC_PARENT_FIELD]) == os.getpid()):
            stop_owned_process(identity, token)


def audit_host_processes(token, remaining_group=None):
    orphans = scan_runner_processes(token)
    for orphan in orphans:
        stop_owned_process(orphan, token)
    if orphans or remaining_group is not None:
        raise HostProcessOrphans(orphans, remaining_group)
    return []


def stop_app(process, pgid, token):
    if pgid != process.pid:
        raise ValueError('E2E app process group is not owned by its leader')
    app_exit_status(process)
    group_remains = True
    try:
        try:
            os.killpg(pgid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        group_remains = wait_for_process_group(pgid, time.monotonic() + SHUTDOWN_SECONDS)
        if group_remains:
            try:
                os.killpg(pgid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            group_remains = wait_for_process_group(pgid, time.monotonic() + SHUTDOWN_SECONDS)
    finally:
        try:
            stop_adopted_children(token, process.pid)
            audit_host_processes(token, pgid if group_remains else None)
        finally:
            if not group_remains:
                process.wait(timeout=SHUTDOWN_SECONDS)
