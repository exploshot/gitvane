import argparse
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import app_runner
import auto_fast
import auto_scale_ui
import drivers


RUNTIME_BUDGET_SECONDS = 60
COMMAND_LIMIT_SECONDS = 15
POLL_SECONDS = 0.1
CLEANUP_BUDGET_SECONDS = 10
FINAL_CLEANUP_RESERVE_SECONDS = 3
FINAL_CLEANUP_PHASE_COUNT = 3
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
        status = app_runner.app_exit_status(process)
        if status is not None:
            raise RuntimeError(f'QA app exited before MCP readiness: {status}')
        try:
            connection = bridge.connect(token, deadline=deadline)
        except (ConnectionError, OSError):
            time.sleep(min(POLL_SECONDS, max(0, deadline - time.monotonic())))
            continue
        try:
            driver = bridge.Driver(connection)
            driver.verify_repository(REPOSITORY, deadline=deadline)
            return connection, driver
        except BaseException:
            connection.close()
            raise
    raise RuntimeError('QA app MCP bridge did not become ready within the fast budget')


def run_ui(app_binary, home, port, deadline, termination, run_token):
    bridge = auto_scale_ui.load_bridge()
    with app_runner.bridge_ownership(bridge):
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
        pgid = None
        try:
            with termination.deferred():
                process = subprocess.Popen(argv, cwd=REPOSITORY, env=environment,
                                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                           stderr=subprocess.DEVNULL, start_new_session=True)
                pgid = process.pid
            termination.raise_if_pending()
            connection, driver = wait_for_bridge(bridge, token, process, deadline)
            try:
                source = BROWSER_PROBE.read_text(encoding='utf8').strip()
                ready = driver.request('execute_js', {'script': f'return await ({source})', 'windowLabel': 'main'},
                                       deadline=deadline)
                if not isinstance(ready, dict) or ready.get('ready') is not True:
                    raise RuntimeError('fast browser probe did not initialize')
                args = json.dumps([SSH_HOST, SSH_USER, port, GUEST_FIXTURE_ROOT])
                started = driver.request('execute_js', {
                    'script': f'return window.gitvaneFastProbe.start(...{args})', 'windowLabel': 'main',
                }, deadline=deadline)
                if not isinstance(started, dict) or started.get('kind') != 'pending':
                    raise RuntimeError('fast browser probe did not start')
                while time.monotonic() < deadline:
                    result = driver.request('execute_js', {
                        'script': 'return window.gitvaneFastProbe.status()', 'windowLabel': 'main',
                    }, deadline=deadline)
                    if isinstance(result, dict) and result.get('kind') == 'complete':
                        assert_listing(result.get('listing'), GUEST_FIXTURE_ROOT, auto_fast.EXPECTED_FIXTURES)
                        if result.get('selected') != list(auto_fast.EXPECTED_FIXTURES):
                            raise RuntimeError('UI did not select both remote repositories')
                        return result
                    if not isinstance(result, dict) or result.get('kind') != 'pending':
                        raise RuntimeError(f'fast browser probe failed: {result}')
                    time.sleep(min(POLL_SECONDS, max(0, deadline - time.monotonic())))
                raise RuntimeError('fast browser probe exceeded its budget')
            finally:
                connection.close()
        finally:
            if process is not None:
                with termination.deferred():
                    app_runner.stop_app(process, pgid, run_token)


def audit_container(name, deadline):
    result = command(['docker', 'ps', '-a', '--filter', f'name=^{name}$',
                      '--format', '{{.Names}}'], deadline)
    offenders = [line for line in result.stdout.splitlines() if line == name]
    return offenders


def remove_container(name, deadline):
    result = command(['docker', 'rm', '--force', name], deadline, check=False)
    if not result.returncode:
        return True
    if result.stderr.strip() != f'Error response from daemon: No such container: {name}':
        raise RuntimeError(f'docker could not remove E2E container {name}: {result.stderr.strip()}')
    return False


def cleanup_container(name, deadline):
    remaining_budget = max(0, deadline - time.monotonic())
    final_cleanup_budget = min(FINAL_CLEANUP_RESERVE_SECONDS, remaining_budget / 2)
    phase_budget = final_cleanup_budget / FINAL_CLEANUP_PHASE_COUNT
    retry_deadline = deadline - final_cleanup_budget
    final_audit_deadline = retry_deadline + phase_budget
    removal_deadline = deadline - phase_budget
    removed = False
    try:
        removed = remove_container(name, retry_deadline)
        if removed:
            remaining = audit_container(name, retry_deadline)
            if not remaining:
                return remaining
    except (OSError, RuntimeError, subprocess.TimeoutExpired):
        pass
    while time.monotonic() < retry_deadline:
        try:
            remaining = audit_container(name, retry_deadline)
            if not remaining and removed:
                return remaining
            if remaining:
                removed = remove_container(name, retry_deadline)
                if removed:
                    remaining = audit_container(name, retry_deadline)
                    if not remaining:
                        return remaining
        except (OSError, RuntimeError, subprocess.TimeoutExpired):
            pass
        remaining = retry_deadline - time.monotonic()
        if remaining > 0:
            time.sleep(min(POLL_SECONDS, remaining))
    remaining = audit_container(name, final_audit_deadline)
    if remaining:
        try:
            remove_container(name, removal_deadline)
        except (OSError, RuntimeError, subprocess.TimeoutExpired):
            pass
        remaining = audit_container(name, deadline)
    if remaining:
        raise RuntimeError(f'E2E container remains after cleanup: {remaining}')
    return remaining


def assert_acceptance(manifests, elapsed, orphans):
    if orphans != []:
        raise RuntimeError(f'E2E orphans found before cleanup: {orphans}')
    if set(manifests) != set(auto_fast.EXPECTED_FIXTURES):
        raise RuntimeError('fast E2E did not populate both repositories')
    for name in auto_fast.EXPECTED_FIXTURES:
        auto_fast.assert_manifest(name, json.dumps(manifests[name]))
    if elapsed >= RUNTIME_BUDGET_SECONDS:
        raise RuntimeError(f'fast E2E took {elapsed:.3f}s, budget {RUNTIME_BUDGET_SECONDS}s')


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
    with app_runner.termination_cleanup() as termination:
        with app_runner.run_ownership() as token:
            return run_fast_owned(fixture_binary, app_binary, image, termination, token)


def run_fast_owned(fixture_binary, app_binary, image, termination, token):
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
            ui = run_ui(app_binary, home, port, deadline, termination, token)
        finally:
            with termination.deferred():
                cleanup_deadline = time.monotonic() + CLEANUP_BUDGET_SECONDS
                container_error = None
                try:
                    if launched:
                        containers = cleanup_container(name, cleanup_deadline)
                    else:
                        containers = audit_container(name, cleanup_deadline)
                except Exception as error:
                    container_error = error
                try:
                    processes = app_runner.audit_host_processes(token)
                except Exception as error:
                    if container_error is not None:
                        raise ExceptionGroup('E2E cleanup failed', [container_error, error]) from None
                    raise
                if container_error is not None:
                    raise container_error
                orphans = containers + processes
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
