import argparse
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
import threading
import time
from pathlib import Path

import auto_scale_incus
import auto_scale_ui
from drivers import IncusClient, validate_ssh_key


ROOT = Path(__file__).resolve().parents[2]
VM = ROOT / 'tools' / 'remote-vm' / 'vm'
PUSH_BUDGET_MS = 150
MINIMUM_PUSH_SAMPLES = 7
VM_TIMEOUT_SECONDS = 900
PUSH_TIMEOUT_SECONDS = 120
FIXTURE_TRANSFER_TIMEOUT_SECONDS = 3600
AUDIT_TIMEOUT_SECONDS = 15
HOST_PROCESS_AUDIT_TIMEOUT_SECONDS = 5
HOST_PROCESS_AUDIT_POLL_SECONDS = 0.05
PORT_RESERVATION_ATTEMPTS = 32
PORT_OWNER_BYTES = 16
BUNDLE_SCHEMA_VERSION = 1
VM_SSH_HOST = '127.0.0.1'
VM_SSH_USER = 'gitvane'
GUEST_SCALE_REPOSITORY = f'/home/{VM_SSH_USER}/scale.git'
GUEST_DAEMON = f'/home/{VM_SSH_USER}/gitvane-daemon'
FIXTURE_MANIFEST = 'gitvane-e2e-fixture.json'
PUSH_PROBE = Path(__file__).with_name('auto_scale_push.py')
EXPECTED_DAEMON_TARGETS = {
    ('Linux', 'x86_64'): 'x86_64-unknown-linux-musl',
    ('Darwin', 'arm64'): 'aarch64-unknown-linux-musl',
    ('Darwin', 'aarch64'): 'aarch64-unknown-linux-musl',
}
GUEST_AUDIT_COMMAND = "python3 - <<'PY'\n" + auto_scale_incus.GUEST_AUDIT + "\nPY\n"


def release_daemon_digest(bundle):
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
            or manifest.get('sha256') != digest or not os.access(binary_path, os.X_OK)):
        raise RuntimeError('release daemon bundle manifest does not match its executable')
    return digest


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


def reserve_port(state_dir, owner):
    reservations = state_dir / 'port-reservations'
    reservations.mkdir(parents=True, exist_ok=True)
    for _ in range(PORT_RESERVATION_ATTEMPTS):
        with socket.socket() as listener:
            listener.bind((VM_SSH_HOST, 0))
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


def descendants(processes, roots, known):
    entries = {}
    for line in processes.splitlines():
        parts = line.split(None, 4)
        if len(parts) >= 4 and all(value.isdigit() for value in parts[:3]):
            entries[int(parts[0])] = (int(parts[1]), int(parts[2]), line)
    if not entries:
        raise RuntimeError('host process audit found no process population')
    tracked = set(roots) | set(known)
    changed = True
    while changed:
        before = len(tracked)
        tracked.update(pid for pid, (parent, group, _) in entries.items()
                       if parent in tracked or group in roots)
        changed = len(tracked) != before
    return tracked, [line for pid, (_, _, line) in entries.items() if pid in tracked]


class ProcessTracker:
    def __init__(self):
        self.roots = []
        self.known = set()
        self.error = None
        self.lock = threading.Lock()
        self.stop_event = threading.Event()
        self.thread = threading.Thread(target=self.watch, daemon=True)
        self.thread.start()

    def append(self, pid):
        with self.lock:
            self.roots.append(pid)
            self.known.add(pid)
        try:
            self.scan()
        except Exception as error:
            self.error = error

    def scan(self):
        result = subprocess.run(['ps', '-axo', 'pid=,ppid=,pgid=,comm=,args='],
                                capture_output=True, text=True, check=False,
                                timeout=HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
        if result.returncode:
            raise RuntimeError('host descendant sampler failed')
        self.snapshot(result.stdout)

    def snapshot(self, processes):
        with self.lock:
            tracked, offenders = descendants(processes, self.roots, self.known)
            self.known.update(tracked)
            return offenders

    def watch(self):
        while not self.stop_event.wait(HOST_PROCESS_AUDIT_POLL_SECONDS):
            with self.lock:
                active = bool(self.roots)
            if not active:
                continue
            try:
                self.scan()
            except Exception as error:
                self.error = error
                return

    def stop(self):
        self.stop_event.set()
        self.thread.join(timeout=HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
        if self.thread.is_alive():
            raise RuntimeError('host descendant sampler did not stop')
        if self.error is not None:
            raise self.error


class ScaleRunner:
    def __init__(self, args):
        self.args = args
        self.state_dir = Path(os.environ.get('GITVANE_REMOTE_VM_STATE_DIR',
                                             Path.home() / '.local/state/gitvane-remote-vm')).resolve()
        self.digest = release_daemon_digest(args.daemon_bundle)
        self.owner = secrets.token_hex(PORT_OWNER_BYTES)
        self.port, self.reservation = reserve_port(self.state_dir, self.owner)
        self.run_dir = self.state_dir / 'run' / str(self.port)
        self.environment = dict(os.environ, GITVANE_REMOTE_VM_STATE_DIR=str(self.state_dir),
                                GITVANE_REMOTE_VM_PORT_OWNER=self.owner)
        self.boot_attempted = False
        self.probe_groups = ProcessTracker()

    def command(self, argv, timeout, input_text=None, environment=None, track_process_group=False):
        if track_process_group:
            process = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                       stderr=subprocess.PIPE, text=True, env=environment,
                                       start_new_session=True)
            self.probe_groups.append(process.pid)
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

    def vm(self, action, timeout=VM_TIMEOUT_SECONDS, input_text=None):
        return self.command([sys.executable, str(VM), action, '--port', str(self.port)],
                            timeout, input_text, self.environment)

    def fixture(self):
        self.fixture_identity = self.repository_identity()
        public_key = validate_ssh_key(self.args.public_key.read_text().strip())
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
        self.vm('up')

    def metadata(self):
        value = json.loads((self.run_dir / 'meta.json').read_text())
        if (not isinstance(value, dict) or value.get('port') != self.port
                or value.get('owner_token') != self.owner
                or value.get('qemu_identity') != str(self.run_dir / 'overlay.qcow2')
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
            f'{VM_SSH_USER}@{VM_SSH_HOST}:{GUEST_SCALE_REPOSITORY}',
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
            f'{VM_SSH_USER}@{VM_SSH_HOST}:{GUEST_DAEMON}',
        ], FIXTURE_TRANSFER_TIMEOUT_SECONDS, track_process_group=True)
        output = self.command([
            sys.executable, str(VM), 'ssh', '--port', str(self.port),
            'python3', '-', GUEST_DAEMON, self.guest_repository, self.digest,
        ], PUSH_TIMEOUT_SECONDS, input_text=PUSH_PROBE.read_text(),
            environment=self.environment, track_process_group=True)
        return json.loads(output)

    def run_ui(self):
        if self.repository_identity() != self.fixture_identity:
            raise RuntimeError('local scale fixture identity changed before UI probe')
        auto_scale_ui.run_started(self.args.repository, self.args.app_binary, self.probe_groups)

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
        processes = ''
        self.probe_groups.stop()
        if self.boot_attempted or self.probe_groups.roots:
            deadline = time.monotonic() + HOST_PROCESS_AUDIT_TIMEOUT_SECONDS
            while True:
                processes = self.command(['ps', '-axo', 'pid=,ppid=,pgid=,comm=,args='],
                                         HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
                offenders = self.probe_groups.snapshot(processes)
                if not offenders:
                    break
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise RuntimeError(f'probe descendants remain after shutdown: {offenders}')
                time.sleep(min(HOST_PROCESS_AUDIT_POLL_SECONDS, remaining))
        if self.boot_attempted:
            if self.run_dir.exists():
                raise RuntimeError(f'headless QEMU run directory remains: {self.run_dir}')
            token = str(self.run_dir / 'overlay.qcow2')
            if any(token in line and re.search(r'\bqemu', line, re.IGNORECASE)
                   for line in processes.splitlines()):
                raise RuntimeError('headless QEMU process remains after shutdown')
        staging = list(Path.home().glob('.gitvane-stage-*'))
        if staging:
            raise RuntimeError(f'host staging directories remain: {staging}')


def run(runner):
    failures = []
    booted = False
    maximum = None
    try:
        runner.fixture()
        runner.boot()
        booted = True
        runner.provision_scale_fixture()
        maximum = assert_release_push(runner.measure_push())
        runner.run_ui()
    except Exception as error:
        failures.append(error)
    finally:
        if booted:
            try:
                runner.audit_guest()
            except Exception as error:
                failures.append(error)
        cleaned = True
        for cleanup in (runner.shutdown, runner.audit_host):
            try:
                cleanup()
            except Exception as error:
                failures.append(error)
                cleaned = False
        if cleaned:
            try:
                runner.release_port()
            except Exception as error:
                failures.append(error)
    if failures:
        raise ExceptionGroup('scale E2E failed', failures)
    print(f'scale E2E passed; maximum release push event {maximum:.3f} ms')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--incus-endpoint', default=os.environ.get('INCUS_ENDPOINT'))
    parser.add_argument('--incus-ca', type=Path, default=os.environ.get('INCUS_CA'))
    parser.add_argument('--incus-cert', type=Path, default=os.environ.get('INCUS_CERT'))
    parser.add_argument('--incus-key', type=Path, default=os.environ.get('INCUS_KEY'))
    parser.add_argument('--public-key', type=Path, default=os.environ.get('E2E_PUBLIC_KEY'))
    parser.add_argument('--source', default=os.environ.get('E2E_INCUS_SOURCE'))
    parser.add_argument('--fixture-binary', default=os.environ.get('E2E_INCUS_FIXTURE_BINARY'))
    parser.add_argument('--repository', type=Path, default=os.environ.get('E2E_SCALE_REPOSITORY'))
    parser.add_argument('--app-binary', type=Path, default=os.environ.get('E2E_APP_BINARY'))
    parser.add_argument('--daemon-bundle', type=Path, default=os.environ.get('E2E_DAEMON_BUNDLE'))
    args = parser.parse_args()
    for name, value in vars(args).items():
        if value is None:
            parser.error(f'{name.replace("_", "-")} is required')
    for path in (args.public_key, args.incus_ca, args.incus_cert, args.incus_key,
                 args.app_binary):
        if not path.is_file():
            parser.error(f'missing required file: {path}')
    for path in (args.app_binary,):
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
