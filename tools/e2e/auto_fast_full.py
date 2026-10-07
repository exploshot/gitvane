import argparse
import fcntl
import hashlib
import json
import os
import shlex
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

import auto_fast
import auto_scale_ui
import drivers


RUNTIME_BUDGET_SECONDS = 60
COMMAND_LIMIT_SECONDS = 15
POLL_SECONDS = 0.1
SHUTDOWN_SECONDS = 5
CLEANUP_BUDGET_SECONDS = 10
SIGNAL_EXIT_BASE = 128
LOCAL_DOCKER_CONTEXT = 'default'
LOCAL_DOCKER_ENDPOINT_PREFIX = 'unix:///'
SSH_USER = 'root'
SSH_HOST = '127.0.0.1'
GUEST_FIXTURE_BINARY = '/usr/local/bin/e2e_fixtures'
GUEST_FIXTURE_ROOT = '/tmp/gitvane-e2e-fast'
IMAGE = drivers.DEFAULT_DOCKER_IMAGE
BROWSER_PROBE = Path(__file__).with_name('auto_fast_browser.js')
REPOSITORY = Path(__file__).resolve().parents[2]


def command(argv, deadline, check=True):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise RuntimeError('fast E2E runtime exceeded its budget')
    result = subprocess.run(argv, capture_output=True, text=True,
                            timeout=min(COMMAND_LIMIT_SECONDS, remaining), check=False)
    if check and result.returncode:
        raise RuntimeError(f'{argv[0]} exited {result.returncode}: {result.stderr.strip()}')
    return result


def configure_ssh(home, deadline):
    directory = home / '.ssh'
    directory.mkdir(mode=0o700)
    key = directory / 'id_ed25519'
    command(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(key)], deadline)
    return key


def configure_app_ssh(home):
    binary = shutil.which('ssh')
    if binary is None:
        raise RuntimeError('OpenSSH client is unavailable')
    directory = home / 'bin'
    directory.mkdir(mode=0o700)
    wrapper = directory / 'ssh'
    identity = home / '.ssh' / 'id_ed25519'
    hosts = home / '.ssh' / 'known_hosts'
    wrapper.write_text(
        f'#!/bin/sh\nexec {shlex.quote(str(Path(binary).resolve()))} -F /dev/null '
        f'-i {shlex.quote(str(identity))} '
        f'-o {shlex.quote(f"UserKnownHostsFile={hosts}")} '
        '-o IdentitiesOnly=yes -o StrictHostKeyChecking=yes "$@"\n'
    )
    wrapper.chmod(0o700)
    return directory


@contextmanager
def bridge_ownership(bridge):
    endpoint = f'{bridge.HOST}:{bridge.PORT}'
    digest = hashlib.sha256(endpoint.encode('utf8')).hexdigest()
    lock = Path(tempfile.gettempdir()) / f'gitvane-e2e-fast-{digest}.lock'
    descriptor = os.open(lock, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.getuid() or stat.S_IMODE(metadata.st_mode) != 0o600:
            raise RuntimeError('fast E2E bridge lock is unsafe')
        try:
            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RuntimeError('fast E2E bridge is owned by another run') from error
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
                probe.bind((bridge.HOST, bridge.PORT))
        except OSError as error:
            raise RuntimeError('fast E2E bridge port is occupied') from error
        yield
    finally:
        os.close(descriptor)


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


def assert_listing(listing, path, names):
    if not isinstance(listing, dict) or listing.get('path') != path:
        raise RuntimeError(f'remote directory IPC returned the wrong path for {path}')
    entries = listing.get('entries')
    if not isinstance(entries, list):
        raise RuntimeError(f'remote directory IPC returned no entries for {path}')
    found = {entry.get('name') for entry in entries
             if isinstance(entry, dict) and entry.get('isGitRepository') is True}
    if not set(names) <= found:
        raise RuntimeError(f'remote directory IPC omitted repositories: {set(names) - found}')


def wait_for_bridge(bridge, token, process, deadline):
    while time.monotonic() < deadline:
        status = process.poll()
        if status is not None:
            raise RuntimeError(f'QA app exited before MCP readiness: {status}')
        try:
            connection = bridge.connect(token)
        except (ConnectionError, OSError):
            time.sleep(POLL_SECONDS)
            continue
        try:
            driver = bridge.Driver(connection)
            driver.verify_repository(REPOSITORY)
            return connection, driver
        except BaseException:
            connection.close()
            raise
    raise RuntimeError('QA app MCP bridge did not become ready within the fast budget')


def stop_app(process):
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=SHUTDOWN_SECONDS)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=SHUTDOWN_SECONDS)
    try:
        os.killpg(process.pid, 0)
    except ProcessLookupError:
        return
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        return
    deadline = time.monotonic() + SHUTDOWN_SECONDS
    while time.monotonic() < deadline:
        try:
            os.killpg(process.pid, 0)
        except ProcessLookupError:
            return
        time.sleep(POLL_SECONDS)
    raise RuntimeError('QA app process group remains after shutdown')


def run_ui(app_binary, home, port, deadline, termination):
    bridge = auto_scale_ui.load_bridge()
    with bridge_ownership(bridge):
        ssh_directory = configure_app_ssh(home)
        token = auto_scale_ui.rotate_private_token()
        environment = dict(os.environ, HOME=str(home), GITVANE_MCP_ENABLED='1',
                           GITVANE_MCP_TOKEN=token, XDG_CONFIG_HOME=str(home / '.config'),
                           XDG_DATA_HOME=str(home / '.local' / 'share'),
                           PATH=f'{ssh_directory}{os.pathsep}{os.environ.get("PATH", os.defpath)}')
        environment.pop('GITVANE_E2E_REPOSITORY_PATH', None)
        argv = [str(app_binary)]
        if sys.platform.startswith('linux'):
            argv = ['dbus-run-session', '--', 'xvfb-run', '-a', *argv]
        process = None
        try:
            with termination.deferred():
                process = subprocess.Popen(argv, cwd=REPOSITORY, env=environment,
                                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                           stderr=subprocess.DEVNULL, start_new_session=True)
            termination.raise_if_pending()
            connection, driver = wait_for_bridge(bridge, token, process, deadline)
            try:
                source = BROWSER_PROBE.read_text(encoding='utf8').strip()
                ready = driver.request('execute_js', {'script': f'return await ({source})', 'windowLabel': 'main'})
                if not isinstance(ready, dict) or ready.get('ready') is not True:
                    raise RuntimeError('fast browser probe did not initialize')
                args = json.dumps([SSH_HOST, SSH_USER, port, GUEST_FIXTURE_ROOT])
                started = driver.request('execute_js', {
                    'script': f'return window.gitvaneFastProbe.start(...{args})', 'windowLabel': 'main',
                })
                if not isinstance(started, dict) or started.get('kind') != 'pending':
                    raise RuntimeError('fast browser probe did not start')
                while time.monotonic() < deadline:
                    result = driver.request('execute_js', {
                        'script': 'return window.gitvaneFastProbe.status()', 'windowLabel': 'main',
                    })
                    if isinstance(result, dict) and result.get('kind') == 'complete':
                        assert_listing(result.get('listing'), GUEST_FIXTURE_ROOT, auto_fast.EXPECTED_FIXTURES)
                        if result.get('selected') != list(auto_fast.EXPECTED_FIXTURES):
                            raise RuntimeError('UI did not select both remote repositories')
                        return result
                    if not isinstance(result, dict) or result.get('kind') != 'pending':
                        raise RuntimeError(f'fast browser probe failed: {result}')
                    time.sleep(POLL_SECONDS)
                raise RuntimeError('fast browser probe exceeded its budget')
            finally:
                connection.close()
        finally:
            if process is not None:
                with termination.deferred():
                    stop_app(process)


def audit_container(name, deadline):
    result = command(['docker', 'ps', '-a', '--filter', f'name=^{name}$',
                      '--format', '{{.Names}}'], deadline)
    offenders = [line for line in result.stdout.splitlines() if line == name]
    if offenders:
        raise RuntimeError(f'E2E container remains: {offenders}')
    return offenders


def remove_container(name, deadline):
    result = command(['docker', 'rm', '--force', name], deadline, check=False)
    if result.returncode and result.stderr.strip() != f'Error response from daemon: No such container: {name}':
        raise RuntimeError(f'docker could not remove E2E container {name}: {result.stderr.strip()}')


def assert_acceptance(manifests, elapsed, orphans):
    if set(manifests) != set(auto_fast.EXPECTED_FIXTURES):
        raise RuntimeError('fast E2E did not populate both repositories')
    for name in auto_fast.EXPECTED_FIXTURES:
        auto_fast.assert_manifest(name, json.dumps(manifests[name]))
    if elapsed >= RUNTIME_BUDGET_SECONDS:
        raise RuntimeError(f'fast E2E took {elapsed:.3f}s, budget {RUNTIME_BUDGET_SECONDS}s')
    if orphans != []:
        raise RuntimeError(f'E2E containers remain: {orphans}')


def verify_fixture_git(driver, container, scale, path, manifest):
    head = driver.exec(container, ['git', '-C', path, 'rev-parse', '--verify', 'HEAD^{commit}'])
    if head != manifest['head']:
        raise RuntimeError(f'{scale} fixture Git HEAD differs from manifest')
    count = driver.exec(container, ['git', '-C', path, 'rev-list', '--count', '--all'])
    if count != str(manifest['commits']):
        raise RuntimeError(f'{scale} fixture Git commit count differs from manifest: {count}')


def driver_command(argv, deadline):
    try:
        return command(argv, deadline).stdout.strip()
    except (OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        raise drivers.DriverError(str(error)) from error


def verify_local_docker_context(deadline):
    if os.environ.get('DOCKER_CONTEXT') != LOCAL_DOCKER_CONTEXT or 'DOCKER_HOST' in os.environ:
        raise RuntimeError('fast E2E requires the default local Docker context')
    endpoint = command(['docker', 'context', 'inspect', LOCAL_DOCKER_CONTEXT,
                        '--format', '{{.Endpoints.docker.Host}}'], deadline).stdout.strip()
    if not endpoint.startswith(LOCAL_DOCKER_ENDPOINT_PREFIX):
        raise RuntimeError(f'fast E2E Docker context is not local: {endpoint}')


def run_fast(fixture_binary, app_binary, image=IMAGE):
    with termination_cleanup() as termination:
        return run_fast_owned(fixture_binary, app_binary, image, termination)


def run_fast_owned(fixture_binary, app_binary, image, termination):
    if not fixture_binary.is_file() or not os.access(fixture_binary, os.X_OK):
        raise RuntimeError(f'fixture binary is missing or not executable: {fixture_binary}')
    if not app_binary.is_file() or not os.access(app_binary, os.X_OK):
        raise RuntimeError(f'QA MCP app is missing or not executable: {app_binary}')
    started = time.monotonic()
    deadline = started + RUNTIME_BUDGET_SECONDS
    name = drivers.new_instance_name()
    manifests = {}
    with tempfile.TemporaryDirectory(prefix='gitvane-e2e-fast-') as directory:
        home = Path(directory)
        driver = drivers.DockerDriver(image=image, command=lambda argv: driver_command(argv, deadline))
        launched = False
        try:
            verify_local_docker_context(deadline)
            command(['docker', 'image', 'inspect', image], deadline)
            key = configure_ssh(home, deadline)
            launched = True
            driver.create(name, key.with_suffix('.pub'))
            port = driver.ssh_port(name)
            driver.ssh_login(name, key.with_suffix('.pub'))
            host_key = driver.exec(name, ['cat', '/etc/ssh/ssh_host_ed25519_key.pub'])
            configure_runtime_ssh(home, port, host_key)
            command(['docker', 'cp', str(fixture_binary), f'{name}:{GUEST_FIXTURE_BINARY}'], deadline)
            driver.exec(name, ['chmod', '755', GUEST_FIXTURE_BINARY])
            driver.exec(name, ['mkdir', '-p', GUEST_FIXTURE_ROOT])
            ssh = ['ssh', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
                   '-o', f'UserKnownHostsFile={home / ".ssh" / "known_hosts"}',
                   '-o', 'IdentitiesOnly=yes',
                   '-i', str(key), '-p', str(port), f'{SSH_USER}@{SSH_HOST}']
            for scale in auto_fast.EXPECTED_FIXTURES:
                path = f'{GUEST_FIXTURE_ROOT}/{scale}'
                output = command([*ssh, GUEST_FIXTURE_BINARY, scale, path], deadline).stdout
                manifest = auto_fast.assert_manifest(scale, output)
                stored = json.loads(driver.exec(name, ['cat', f'{path}/.git/gitvane-e2e-fixture.json']))
                if stored != manifest:
                    raise RuntimeError(f'{scale} fixture manifest differs from disk')
                verify_fixture_git(driver, name, scale, path, manifest)
                manifests[scale] = manifest
            ui = run_ui(app_binary, home, port, deadline, termination)
        finally:
            with termination.deferred():
                cleanup_deadline = time.monotonic() + CLEANUP_BUDGET_SECONDS
                try:
                    if launched:
                        remove_container(name, cleanup_deadline)
                finally:
                    orphans = audit_container(name, cleanup_deadline)
    elapsed = time.monotonic() - started
    assert_acceptance(manifests, elapsed, orphans)
    return {'containerName': name, 'manifests': manifests, 'ui': ui,
            'elapsedSeconds': elapsed, 'orphans': orphans}


def configure_runtime_ssh(home, port, host_key):
    fields = drivers.validate_ssh_key(host_key).split()
    if fields[0] != 'ssh-ed25519':
        raise RuntimeError('Docker SSH host key is not ed25519')
    hosts = home / '.ssh' / 'known_hosts'
    hosts.write_text(f'[{SSH_HOST}]:{port} {fields[0]} {fields[1]}\n')
    hosts.chmod(0o600)


def main(argv=None):
    parser = argparse.ArgumentParser()
    parser.add_argument('--fixture-bin', type=Path, required=True)
    parser.add_argument('--app-binary', type=Path, required=True)
    parser.add_argument('--image', default=IMAGE)
    options = parser.parse_args(argv)
    print(json.dumps(run_fast(options.fixture_bin.resolve(), options.app_binary.resolve(), options.image), sort_keys=True))


if __name__ == '__main__':
    main()
