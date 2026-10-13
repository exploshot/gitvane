import argparse
import ctypes
import hashlib
import json
import math
import os
import platform
import re
import secrets
import signal
import socket
import stat
import subprocess
import sys
import time
from pathlib import Path

import auto_scale_incus
import auto_scale_ui
from drivers import DEFAULT_INCUS_SOCKET, IncusClient, validate_ssh_key


ROOT = Path(__file__).resolve().parents[2]
VM = ROOT / 'tools' / 'remote-vm' / 'vm'
PUSH_BUDGET_MS = 150
MINIMUM_PUSH_SAMPLES = 7
VM_TIMEOUT_SECONDS = 900
PUSH_TIMEOUT_SECONDS = 120
STAGE_LIFECYCLE_TIMEOUT_SECONDS = 300
FIXTURE_TRANSFER_TIMEOUT_SECONDS = 3600
AUDIT_TIMEOUT_SECONDS = 15
HOST_PROCESS_AUDIT_TIMEOUT_SECONDS = 5
HOST_PROCESS_AUDIT_POLL_SECONDS = 0.05
PR_SET_CHILD_SUBREAPER = 36
SUBREAPER_ENABLED = 1
PROC_ROOT = Path('/proc')
PORT_RESERVATION_ATTEMPTS = 32
PORT_OWNER_BYTES = 16
BUNDLE_SCHEMA_VERSION = 1
DEFAULT_VM_SSH_HOST = '127.0.0.1'
VM_SSH_USER = 'gitvane'
GUEST_SCALE_REPOSITORY = f'/home/{VM_SSH_USER}/scale.git'
GUEST_DAEMON = f'/home/{VM_SSH_USER}/gitvane-daemon'
FIXTURE_MANIFEST = 'gitvane-e2e-fixture.json'
PUSH_PROBE = Path(__file__).with_name('auto_scale_push.py')
STAGE_LIFECYCLE_TEST = 'consented_stage_lifecycle_cleans_remote_resources'
STAGE_LIFECYCLE_CASE_RESULT = f'test {STAGE_LIFECYCLE_TEST} ... ok'
STAGE_LIFECYCLE_RESULT = 'test result: ok. 1 passed; 0 failed;'
DEFAULT_LIVE_TEST_BINARY = ROOT / 'dist/live-remote/live_remote'
EXPECTED_DAEMON_TARGETS = {
    ('Linux', 'x86_64'): 'x86_64-unknown-linux-musl',
}
GUEST_AUDIT_COMMAND = "python3 - <<'PY'\n" + auto_scale_incus.GUEST_AUDIT + "\nPY\n"


def release_daemon_identity(bundle):
    target = EXPECTED_DAEMON_TARGETS.get((platform.system(), platform.machine()))
    if target is None:
        raise RuntimeError('unsupported headless QEMU host')
    manifest_path = bundle / 'manifest.json'
    binary_path = bundle / 'gitvane-daemon'
    manifest = json.loads(manifest_path.read_text())
    binary = binary_path.read_bytes()
    digest = hashlib.sha256(binary).hexdigest()
    if (not isinstance(manifest, dict)
            or type(manifest.get('schemaVersion')) is not int
            or manifest['schemaVersion'] != BUNDLE_SCHEMA_VERSION
            or manifest.get('product') != 'gitvane-daemon'
            or manifest.get('target') != target
            or manifest.get('byteLength') != len(binary)
            or type(manifest.get('protocolVersion')) is not int
            or manifest.get('sha256') != digest or not os.access(binary_path, os.X_OK)):
        raise RuntimeError('release daemon bundle manifest does not match its executable')
    return digest, manifest['protocolVersion']


def assert_release_push(result):
    if not isinstance(result, dict):
        raise RuntimeError('release daemon probe returned invalid measurements')
    samples = result.get('pushToEventMs')
    if not isinstance(samples, list) or len(samples) < MINIMUM_PUSH_SAMPLES:
        raise RuntimeError('push probe returned too few latency samples')
    if any(type(value) not in (int, float) or not math.isfinite(value)
           or value < 0 or value > PUSH_BUDGET_MS for value in samples):
        raise RuntimeError(f'release daemon push event exceeded {PUSH_BUDGET_MS} ms')
    return max(samples)


def refs_digest(output):
    return hashlib.sha256('\n'.join(sorted(output.splitlines())).encode()).hexdigest()


def configured_ssh_endpoint(args):
    host = getattr(args, 'ssh_host', None) or DEFAULT_VM_SSH_HOST
    port = getattr(args, 'ssh_port', None)
    return host, port


def reserve_port(state_dir, owner, requested_port=None, bind_host=DEFAULT_VM_SSH_HOST):
    reservations = state_dir / 'port-reservations'
    reservations.mkdir(parents=True, exist_ok=True)
    attempts = 1 if requested_port is not None else PORT_RESERVATION_ATTEMPTS
    for _ in range(attempts):
        with socket.socket() as listener:
            listener.bind((bind_host, requested_port or 0))
            port = listener.getsockname()[1]
            reservation = reservations / str(port)
            try:
                descriptor = os.open(reservation, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            except FileExistsError:
                continue
            try:
                with os.fdopen(descriptor, 'w') as handle:
                    handle.write(owner)
                if (state_dir / 'run' / str(port)).exists():
                    reservation.unlink()
                    continue
                return port, reservation
            except BaseException:
                reservation.unlink(missing_ok=True)
                raise
    raise RuntimeError('could not reserve a free headless QEMU port')


def process_group_alive(pgid):
    try:
        os.killpg(pgid, 0)
    except ProcessLookupError:
        return False
    return True


def reject_transfer_links(root):
    if not stat.S_ISDIR(root.lstat().st_mode):
        raise RuntimeError('scale transfer source must be a real directory')
    def fail_scan(error):
        raise RuntimeError(f'scale transfer cannot be scanned: {error}')
    for directory, names, files in os.walk(root, followlinks=False, onerror=fail_scan):
        for name in names + files:
            path = Path(directory) / name
            mode = path.lstat().st_mode
            if stat.S_ISLNK(mode):
                raise RuntimeError(f'scale transfer contains a symlink: {path}')
            if not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
                raise RuntimeError(f'scale transfer contains a special file: {path}')


class ProcessContainmentError(RuntimeError):
    pass


class ProbeDescendantsError(RuntimeError):
    def __init__(self, pids):
        super().__init__(f'probe descendants remain after shutdown: {pids}')
        self.cleaned = False


class ScaleTerminated(RuntimeError):
    pass


def ignore_scale_termination(_signum, _frame):
    return None


def terminate_scale(signum, _frame):
    signal.signal(signum, ignore_scale_termination)
    raise ScaleTerminated('scale E2E received SIGTERM')


def require_linux_subreaper_host():
    if platform.system() != 'Linux':
        raise ProcessContainmentError(
            'combined scale E2E is Linux-only: child subreaper containment is required')


def enable_subreaper():
    require_linux_subreaper_host()
    try:
        libc = ctypes.CDLL(None, use_errno=True)
        result = libc.prctl(PR_SET_CHILD_SUBREAPER, SUBREAPER_ENABLED, 0, 0, 0)
    except (AttributeError, OSError) as error:
        raise ProcessContainmentError(f'could not enable child subreaper: {error}') from error
    if result != 0:
        raise ProcessContainmentError(
            f'could not enable child subreaper: {os.strerror(ctypes.get_errno())}')


def descendant_pids(parents, root):
    if root not in parents:
        raise ProcessContainmentError('host process audit could not find the driver')
    found = set()
    pending = {root}
    while pending:
        children = {pid for pid, parent in parents.items() if parent in pending and pid != root}
        children.difference_update(found)
        found.update(children)
        pending = children
    return sorted(found)


def host_descendants():
    parents = {}
    try:
        paths = list(PROC_ROOT.iterdir())
        for path in paths:
            if not path.name.isdigit():
                continue
            try:
                status = (path / 'status').read_text()
            except (FileNotFoundError, ProcessLookupError):
                continue
            parent = next((line.split(':', 1)[1].strip() for line in status.splitlines()
                           if line.startswith('PPid:')), None)
            if parent is None or not parent.isdigit():
                raise ProcessContainmentError(f'host process audit found invalid PPid: {path}')
            parents[int(path.name)] = int(parent)
    except OSError as error:
        raise ProcessContainmentError(f'host process audit failed: {error}') from error
    return descendant_pids(parents, os.getpid())


def reap_children():
    while True:
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:
            return
        if pid == 0:
            return


def wait_for_descendants(timeout):
    deadline = time.monotonic() + timeout
    while True:
        reap_children()
        remaining = host_descendants()
        remaining_seconds = deadline - time.monotonic()
        if not remaining or remaining_seconds <= 0:
            return remaining
        time.sleep(min(HOST_PROCESS_AUDIT_POLL_SECONDS, remaining_seconds))


def signal_descendants(pids, signal_number):
    for pid in pids:
        try:
            os.kill(pid, signal_number)
        except ProcessLookupError:
            pass


def stop_descendants(pids):
    signal_descendants(pids, signal.SIGTERM)
    remaining = wait_for_descendants(HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
    deadline = time.monotonic() + HOST_PROCESS_AUDIT_TIMEOUT_SECONDS
    while remaining:
        signal_descendants(remaining, signal.SIGKILL)
        remaining = wait_for_descendants(HOST_PROCESS_AUDIT_POLL_SECONDS)
        if time.monotonic() >= deadline:
            return


class ScaleRunner:
    def __init__(self, args):
        enable_subreaper()
        self.args = args
        self.state_dir = Path(os.environ.get('GITVANE_REMOTE_VM_STATE_DIR',
                                             Path.home() / '.local/state/gitvane-remote-vm')).resolve()
        self.digest, self.protocol_version = release_daemon_identity(args.daemon_bundle)
        self.owner = secrets.token_hex(PORT_OWNER_BYTES)
        self.ssh_host, requested_port = configured_ssh_endpoint(args)
        self.port, self.reservation = reserve_port(
            self.state_dir, self.owner, requested_port, self.ssh_host)
        self.run_dir = self.state_dir / 'run' / str(self.port)
        self.environment = dict(os.environ, GITVANE_REMOTE_VM_STATE_DIR=str(self.state_dir),
                                GITVANE_REMOTE_VM_PORT_OWNER=self.owner)
        self.boot_attempted = False

    def command(self, argv, timeout, input_text=None, environment=None, track_process_group=False):
        if track_process_group:
            process = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                       stderr=subprocess.PIPE, text=True, env=environment,
                                       start_new_session=True)
            try:
                stdout, stderr = process.communicate(input=input_text, timeout=timeout)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(process.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                deadline = time.monotonic() + HOST_PROCESS_AUDIT_TIMEOUT_SECONDS
                try:
                    process.communicate(timeout=HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
                except subprocess.TimeoutExpired:
                    pass
                while process_group_alive(process.pid):
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        break
                    time.sleep(min(HOST_PROCESS_AUDIT_POLL_SECONDS, remaining))
                if process_group_alive(process.pid):
                    try:
                        os.killpg(process.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                process.communicate(timeout=HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
                raise
            returncode = process.returncode
        else:
            result = subprocess.run(argv, input=input_text, capture_output=True, text=True,
                                    timeout=timeout, env=environment, check=False)
            stdout, stderr, returncode = result.stdout, result.stderr, result.returncode
        if returncode != 0:
            raise RuntimeError(f'{argv[0]} exited {returncode}: {stderr.strip()}')
        return stdout.strip()

    def vm(self, action, timeout=VM_TIMEOUT_SECONDS, input_text=None, bind=None):
        argv = [sys.executable, str(VM), action, '--port', str(self.port)]
        if bind is not None:
            argv.extend(['--bind', bind])
        return self.command(argv, timeout, input_text, self.environment)

    def fixture(self):
        self.fixture_identity = self.repository_identity()
        public_key = validate_ssh_key(self.args.public_key.read_text().strip())
        if self.args.incus_endpoint is None:
            client = IncusClient(socket_path=str(self.args.incus_socket))
        else:
            client = IncusClient(endpoint=self.args.incus_endpoint, ca_file=self.args.incus_ca,
                                 cert_file=self.args.incus_cert, key_file=self.args.incus_key)
        auto_scale_incus.run(client, public_key, self.args.source, self.args.fixture_binary,
                             self.fixture_identity)

    def repository_identity(self):
        source = self.args.repository.resolve()
        bare = self.command(['git', '-C', str(source), 'rev-parse', '--is-bare-repository'],
                            AUDIT_TIMEOUT_SECONDS)
        if bare != 'true':
            raise RuntimeError('scale repository must be bare')
        manifest = json.loads((source / FIXTURE_MANIFEST).read_text())
        if (not isinstance(manifest, dict)
                or manifest.get('scale') != auto_scale_incus.SCALE_NAME
                or type(manifest.get('commits')) is not int
                or manifest['commits'] < auto_scale_incus.MINIMUM_COMMITS
                or type(manifest.get('branches')) is not int or manifest['branches'] <= 0
                or type(manifest.get('objectFiles')) is not int or manifest['objectFiles'] <= 0
                or not isinstance(manifest.get('head'), str)
                or len(manifest['head']) != auto_scale_incus.HEAD_OID_HEX_DIGITS
                or re.fullmatch(r'[0-9a-f]+', manifest['head']) is None):
            raise RuntimeError('local scale fixture manifest is invalid')
        count = int(self.command(['git', '-C', str(source), 'rev-list', '--count', '--all'],
                                 FIXTURE_TRANSFER_TIMEOUT_SECONDS))
        head = self.command(['git', '-C', str(source), 'rev-parse', 'HEAD'],
                            AUDIT_TIMEOUT_SECONDS)
        branches = self.command(['git', '-C', str(source), 'for-each-ref',
                                 '--format=%(refname)', 'refs/heads/'], AUDIT_TIMEOUT_SECONDS)
        if (count != manifest['commits'] or head != manifest['head']
                or len(branches.splitlines()) != manifest['branches']):
            raise RuntimeError('local scale repository does not match its manifest')
        refs = self.command(['git', '-C', str(source), 'show-ref'], AUDIT_TIMEOUT_SECONDS)
        return {'manifest': manifest, 'refsSha256': refs_digest(refs)}

    def boot(self):
        if self.run_dir.exists():
            raise RuntimeError('QEMU run directory already exists')
        self.boot_attempted = True
        self.vm('up', bind=self.ssh_host)

    def metadata(self):
        value = json.loads((self.run_dir / 'meta.json').read_text())
        if (not isinstance(value, dict) or value.get('port') != self.port
                or value.get('owner_token') != self.owner
                or value.get('qemu_identity') != str(self.run_dir / 'overlay.qcow2')
                or value.get('host') != self.ssh_host or value.get('user') != VM_SSH_USER
                or type(value.get('pid')) is not int or value['pid'] <= 0):
            raise RuntimeError('headless QEMU returned invalid run metadata')
        for name in ('ssh_key', 'known_hosts', 'repo_path'):
            if not isinstance(value.get(name), str) or not value[name]:
                raise RuntimeError(f'headless QEMU omitted {name}')
        self.vm('status')
        return value

    def provision_scale_fixture(self):
        reject_transfer_links(self.args.repository)
        if self.repository_identity() != self.fixture_identity:
            raise RuntimeError('local scale fixture identity changed after Incus verification')
        metadata = self.metadata()
        source = self.args.repository.resolve()
        expected = self.fixture_identity['manifest']['commits']
        self.command([
            'scp', '-r', '-i', metadata['ssh_key'], '-P', str(self.port),
            '-o', f'UserKnownHostsFile={metadata["known_hosts"]}',
            '-o', 'StrictHostKeyChecking=yes', '-o', 'BatchMode=yes',
            '-o', 'ConnectTimeout=5', str(source),
            f'{VM_SSH_USER}@{self.ssh_host}:{GUEST_SCALE_REPOSITORY}',
        ], FIXTURE_TRANSFER_TIMEOUT_SECONDS, track_process_group=True)
        actual = int(self.command([
            sys.executable, str(VM), 'ssh', '--port', str(self.port),
            'git', '-C', GUEST_SCALE_REPOSITORY, 'rev-list', '--count', '--all',
        ], FIXTURE_TRANSFER_TIMEOUT_SECONDS, environment=self.environment))
        if actual != expected:
            raise RuntimeError(f'QEMU scale fixture commit count mismatch: {actual} != {expected}')
        head = self.command([
            sys.executable, str(VM), 'ssh', '--port', str(self.port),
            'git', '-C', GUEST_SCALE_REPOSITORY, 'rev-parse', 'HEAD',
        ], AUDIT_TIMEOUT_SECONDS, environment=self.environment)
        refs = self.command([
            sys.executable, str(VM), 'ssh', '--port', str(self.port),
            'git', '-C', GUEST_SCALE_REPOSITORY, 'show-ref',
        ], AUDIT_TIMEOUT_SECONDS, environment=self.environment)
        if (head != self.fixture_identity['manifest']['head']
                or refs_digest(refs) != self.fixture_identity['refsSha256']):
            raise RuntimeError('QEMU scale fixture identity mismatch')
        self.guest_repository = GUEST_SCALE_REPOSITORY

    def measure_push(self):
        metadata = self.metadata()
        if not hasattr(self, 'guest_repository'):
            raise RuntimeError('QEMU scale fixture was not verified')
        self.command([
            'scp', '-p', '-i', metadata['ssh_key'], '-P', str(self.port),
            '-o', f'UserKnownHostsFile={metadata["known_hosts"]}',
            '-o', 'StrictHostKeyChecking=yes', '-o', 'BatchMode=yes',
            '-o', 'ConnectTimeout=5', str(self.args.daemon_bundle / 'gitvane-daemon'),
            f'{VM_SSH_USER}@{self.ssh_host}:{GUEST_DAEMON}',
        ], FIXTURE_TRANSFER_TIMEOUT_SECONDS, track_process_group=True)
        output = self.command([
            sys.executable, str(VM), 'ssh', '--port', str(self.port),
            'python3', '-', GUEST_DAEMON, self.guest_repository, self.digest,
            str(self.protocol_version),
        ], PUSH_TIMEOUT_SECONDS, input_text=PUSH_PROBE.read_text(),
            environment=self.environment, track_process_group=True)
        return json.loads(output)

    def run_ui(self):
        if self.repository_identity() != self.fixture_identity:
            raise RuntimeError('local scale fixture identity changed before UI probe')
        auto_scale_ui.run_started(self.args.repository, self.args.app_binary)

    def consented_stage_lifecycle(self):
        metadata = self.metadata()
        environment = dict(self.environment,
                           GITVANE_LIVE_SSH_HOST=self.ssh_host,
                           GITVANE_LIVE_SSH_PORT=str(self.port),
                           GITVANE_LIVE_SSH_USER=metadata['user'],
                           GITVANE_LIVE_SSH_KEY=metadata['ssh_key'],
                           GITVANE_LIVE_SSH_KNOWN_HOSTS=metadata['known_hosts'],
                           GITVANE_LIVE_REPO_PATH=metadata['repo_path'],
                           GITVANE_LIVE_DAEMON_BUNDLE=str(self.args.daemon_bundle))
        output = self.command([str(self.args.live_test_binary), '--ignored', '--exact',
                               STAGE_LIFECYCLE_TEST], STAGE_LIFECYCLE_TIMEOUT_SECONDS,
                              environment=environment, track_process_group=True)
        if STAGE_LIFECYCLE_CASE_RESULT not in output or STAGE_LIFECYCLE_RESULT not in output:
            raise RuntimeError('consented stage lifecycle test did not run exactly once')

    def audit_guest(self):
        self.command([sys.executable, str(VM), 'ssh', '--port', str(self.port),
                      'bash', '-s'], AUDIT_TIMEOUT_SECONDS, GUEST_AUDIT_COMMAND,
                     self.environment)

    def shutdown(self):
        if self.boot_attempted:
            path = self.run_dir / 'meta.json'
            if path.is_file():
                value = json.loads(path.read_text())
                if not isinstance(value, dict) or value.get('owner_token') != self.owner:
                    raise RuntimeError('refusing to shut down an unowned headless QEMU VM')
            self.vm('down')

    def release_port(self):
        if self.reservation.read_text() != self.owner:
            raise RuntimeError('headless QEMU port reservation changed owner')
        self.reservation.unlink()

    def audit_host(self):
        offenders = wait_for_descendants(HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
        failure = None
        if offenders:
            failure = ProbeDescendantsError(offenders)
            try:
                stop_descendants(offenders)
            except Exception as error:
                failure.add_note(f'host descendant cleanup failed: {error}')
            try:
                remaining = wait_for_descendants(0)
                if remaining:
                    signal_descendants(remaining, signal.SIGKILL)
                    remaining = wait_for_descendants(HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
                    if remaining:
                        failure.add_note(f'host descendants survived cleanup: {remaining}')
            except Exception as error:
                failure.add_note(f'final host descendant audit failed: {error}')
                remaining = offenders
        try:
            if self.boot_attempted:
                if self.run_dir.exists():
                    raise RuntimeError(f'headless QEMU run directory remains: {self.run_dir}')
                processes = self.command(['ps', '-axo', 'pid=,ppid=,pgid=,comm=,args='],
                                         HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
                token = str(self.run_dir / 'overlay.qcow2')
                if any(token in line and re.search(r'\bqemu', line, re.IGNORECASE)
                       for line in processes.splitlines()):
                    raise RuntimeError('headless QEMU process remains after shutdown')
            staging = list(Path.home().glob('.gitvane-stage-*'))
            if staging:
                raise RuntimeError(f'host staging directories remain: {staging}')
        except Exception as error:
            if failure is None:
                raise
            failure.add_note(f'additional host audit failure: {error}')
            remaining = offenders
        if failure is not None:
            failure.cleaned = not remaining
            raise failure


def run(runner):
    previous_handler = signal.signal(signal.SIGTERM, terminate_scale)
    failures = []
    booted = False
    maximum = None
    try:
        runner.fixture()
        runner.boot()
        booted = True
        runner.provision_scale_fixture()
        maximum = assert_release_push(runner.measure_push())
        runner.consented_stage_lifecycle()
        runner.run_ui()
    except Exception as error:
        failures.append(error)
    finally:
        signal.signal(signal.SIGTERM, ignore_scale_termination)
        try:
            if booted:
                try:
                    runner.audit_guest()
                except Exception as error:
                    failures.append(error)
            cleaned = True
            for cleanup in (runner.shutdown, runner.audit_host):
                try:
                    cleanup()
                except ProbeDescendantsError as error:
                    failures.append(error)
                    cleaned = cleaned and error.cleaned
                except Exception as error:
                    failures.append(error)
                    cleaned = False
            if cleaned:
                try:
                    runner.release_port()
                except Exception as error:
                    failures.append(error)
        finally:
            signal.signal(signal.SIGTERM, previous_handler)
    if failures:
        raise ExceptionGroup('scale E2E failed', failures)
    print(f'scale E2E passed; maximum release push event {maximum:.3f} ms')


def main():
    require_linux_subreaper_host()
    parser = argparse.ArgumentParser()
    parser.add_argument('--incus-endpoint', default=os.environ.get('INCUS_ENDPOINT'))
    parser.add_argument('--incus-socket', type=Path,
                        default=Path(os.environ.get('INCUS_SOCKET', DEFAULT_INCUS_SOCKET)))
    parser.add_argument('--incus-ca', type=Path, default=os.environ.get('INCUS_CA'))
    parser.add_argument('--incus-cert', type=Path, default=os.environ.get('INCUS_CERT'))
    parser.add_argument('--incus-key', type=Path, default=os.environ.get('INCUS_KEY'))
    parser.add_argument('--public-key', type=Path, default=os.environ.get('E2E_PUBLIC_KEY'))
    parser.add_argument('--source', default=os.environ.get('E2E_INCUS_SOURCE'))
    parser.add_argument('--fixture-binary', default=os.environ.get('E2E_INCUS_FIXTURE_BINARY'))
    parser.add_argument('--repository', type=Path, default=os.environ.get('E2E_SCALE_REPOSITORY'))
    parser.add_argument('--app-binary', type=Path, default=os.environ.get('E2E_APP_BINARY'))
    parser.add_argument('--daemon-bundle', type=Path, default=os.environ.get('E2E_DAEMON_BUNDLE'))
    parser.add_argument('--ssh-host', default=os.environ.get(
        'GITVANE_E2E_SSH_HOST', DEFAULT_VM_SSH_HOST))
    parser.add_argument('--ssh-port', type=int, default=os.environ.get('GITVANE_E2E_SSH_PORT'))
    parser.add_argument('--live-test-binary', type=Path,
                        default=os.environ.get('E2E_LIVE_TEST_BINARY', DEFAULT_LIVE_TEST_BINARY))
    args = parser.parse_args()
    for name in ('public_key', 'source', 'fixture_binary', 'repository',
                 'app_binary', 'daemon_bundle'):
        if getattr(args, name) is None:
            parser.error(f'{name.replace("_", "-")} is required')
    if args.incus_endpoint is None:
        if not args.incus_socket.is_socket():
            parser.error(f'missing local Incus socket: {args.incus_socket}')
    else:
        for name in ('incus_ca', 'incus_cert', 'incus_key'):
            if getattr(args, name) is None:
                parser.error(f'{name.replace("_", "-")} is required')
    required_files = [args.public_key, args.app_binary, args.live_test_binary]
    if args.incus_endpoint is not None:
        required_files.extend((args.incus_ca, args.incus_cert, args.incus_key))
    for path in required_files:
        if not path.is_file():
            parser.error(f'missing required file: {path}')
    for path in (args.app_binary, args.live_test_binary):
        if not os.access(path, os.X_OK):
            parser.error(f'file is not executable: {path}')
    if not args.repository.is_dir():
        parser.error(f'missing scale repository: {args.repository}')
    if not args.source or not Path(args.source).is_absolute():
        parser.error('Incus source must be an absolute host path')
    if not args.fixture_binary or not Path(args.fixture_binary).is_absolute():
        parser.error('Incus fixture binary must be an absolute host path')
    run(ScaleRunner(args))


if __name__ == '__main__':
    main()
