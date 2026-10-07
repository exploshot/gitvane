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
import subprocess
import sys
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


def assert_release_push(result, digest):
    if (not isinstance(result, dict) or result.get('profile') != 'release'
            or result.get('daemonSha256') != digest):
        raise RuntimeError('push probe did not use the verified release daemon')
    samples = result.get('pushToEventMs')
    if not isinstance(samples, list) or len(samples) < MINIMUM_PUSH_SAMPLES:
        raise RuntimeError('push probe returned too few latency samples')
    if any(type(value) not in (int, float) or not math.isfinite(value)
           or value < 0 or value > PUSH_BUDGET_MS for value in samples):
        raise RuntimeError(f'release daemon push event exceeded {PUSH_BUDGET_MS} ms')
    return max(samples)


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
        self.probe_groups = []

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
        public_key = validate_ssh_key(self.args.public_key.read_text().strip())
        client = IncusClient(endpoint=self.args.incus_endpoint, ca_file=self.args.incus_ca,
                             cert_file=self.args.incus_cert, key_file=self.args.incus_key)
        auto_scale_incus.run(client, public_key, self.args.source, self.args.fixture_binary)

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
        metadata = self.metadata()
        source = self.args.repository.resolve()
        bare = self.command(['git', '-C', str(source), 'rev-parse', '--is-bare-repository'],
                            AUDIT_TIMEOUT_SECONDS)
        if bare != 'true':
            raise RuntimeError('scale repository must be bare for guest transfer')
        expected = int(self.command(['git', '-C', str(source), 'rev-list', '--count', '--all'],
                                    FIXTURE_TRANSFER_TIMEOUT_SECONDS))
        if expected < auto_scale_incus.MINIMUM_COMMITS:
            raise RuntimeError('host scale repository has too few commits')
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
        self.guest_repository = GUEST_SCALE_REPOSITORY

    def measure_push(self):
        metadata = self.metadata()
        if not hasattr(self, 'guest_repository'):
            raise RuntimeError('QEMU scale fixture was not verified')
        environment = dict(self.environment,
                           GITVANE_LIVE_SSH_HOST=VM_SSH_HOST,
                           GITVANE_LIVE_SSH_PORT=str(self.port),
                           GITVANE_LIVE_SSH_USER=VM_SSH_USER,
                           GITVANE_LIVE_SSH_KEY=metadata['ssh_key'],
                           GITVANE_LIVE_SSH_KNOWN_HOSTS=metadata['known_hosts'],
                           GITVANE_LIVE_REPO_PATH=self.guest_repository,
                           GITVANE_LIVE_DAEMON_BUNDLE=str(self.args.daemon_bundle))
        output = self.command([str(self.args.push_probe)], PUSH_TIMEOUT_SECONDS,
                              environment=environment, track_process_group=True)
        return json.loads(output)

    def run_ui(self):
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
        if self.boot_attempted or self.probe_groups:
            deadline = time.monotonic() + HOST_PROCESS_AUDIT_TIMEOUT_SECONDS
            groups = set(self.probe_groups)
            while True:
                processes = self.command(['ps', '-axo', 'pid=,pgid=,comm=,args='],
                                         HOST_PROCESS_AUDIT_TIMEOUT_SECONDS)
                if not processes:
                    raise RuntimeError('host process audit found no process population')
                offenders = []
                for line in processes.splitlines():
                    parts = line.split(None, 3)
                    if len(parts) >= 3 and parts[1].isdigit() and int(parts[1]) in groups:
                        offenders.append(line)
                if not offenders:
                    break
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise RuntimeError(f'probe process groups remain after shutdown: {offenders}')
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
        maximum = assert_release_push(runner.measure_push(), runner.digest)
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
    parser.add_argument('--push-probe', type=Path, default=os.environ.get('E2E_PUSH_PROBE'))
    args = parser.parse_args()
    for name, value in vars(args).items():
        if value is None:
            parser.error(f'{name.replace("_", "-")} is required')
    for path in (args.public_key, args.incus_ca, args.incus_cert, args.incus_key,
                 args.app_binary, args.push_probe):
        if not path.is_file():
            parser.error(f'missing required file: {path}')
    for path in (args.app_binary, args.push_probe):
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
