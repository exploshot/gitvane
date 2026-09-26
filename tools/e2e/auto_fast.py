#!/usr/bin/env python3
import errno
import json
import os
import re
import signal
import subprocess
import tempfile
import time
from pathlib import Path

import ssh_smoke


RUNTIME_BUDGET_SECONDS = 60
PROCESS_EXIT_TIMEOUT_SECONDS = 5
PROCESS_AUDIT_TIMEOUT_SECONDS = 5
PROCESS_AUDIT_POLL_SECONDS = 0.05
FIXTURE_BINARY = Path('/usr/local/bin/e2e_fixtures')
EXPECTED_FIXTURES = {
    'small': {'commits': 8, 'files': 600},
    'medium': {'commits': 10_000, 'branches': 50, 'conflictPairs': 49},
}


def assert_manifest(name, payload):
    manifest = json.loads(payload)
    if not isinstance(manifest, dict) or manifest.get('scale') != name:
        raise RuntimeError(f'{name} fixture returned an invalid manifest')
    observed = {key: manifest.get(key) for key in EXPECTED_FIXTURES[name]}
    if observed != EXPECTED_FIXTURES[name]:
        raise RuntimeError(f'{name} fixture shape mismatch: {observed}')
    if not isinstance(manifest.get('head'), str) or re.fullmatch(r'[0-9a-f]{40}', manifest['head']) is None:
        raise RuntimeError(f'{name} fixture has no commit HEAD')
    return manifest


def run(argv, timeout=RUNTIME_BUDGET_SECONDS):
    result = subprocess.run(argv, capture_output=True, text=True, timeout=timeout, check=False)
    if result.returncode:
        raise RuntimeError(f'{argv[0]} exited {result.returncode}: {result.stderr.strip()}')
    return result.stdout.strip()


def process_names():
    names = []
    for entry in Path('/proc').iterdir():
        if entry.name.isdecimal():
            try:
                names.append((int(entry.name), (entry / 'comm').read_text().strip()))
            except (FileNotFoundError, ProcessLookupError):
                continue
    return names


def assert_clean_processes():
    own_pid = os.getpid()
    deadline = time.monotonic() + PROCESS_AUDIT_TIMEOUT_SECONDS
    while True:
        observed = process_names()
        if not observed or not any(pid == own_pid for pid, _ in observed):
            raise RuntimeError('E2E process audit did not observe its own process')
        offenders = [(pid, name) for pid, name in observed
                     if pid != own_pid and name in {'sshd', 'e2e_fixtures'}]
        if not offenders:
            return
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise RuntimeError(f'E2E processes remain: {offenders}')
        time.sleep(min(PROCESS_AUDIT_POLL_SECONDS, remaining))


def stop_server(server):
    if server.poll() is None:
        os.killpg(server.pid, signal.SIGTERM)
        try:
            server.wait(timeout=PROCESS_EXIT_TIMEOUT_SECONDS)
        except subprocess.TimeoutExpired:
            os.killpg(server.pid, signal.SIGKILL)
            server.wait(timeout=PROCESS_EXIT_TIMEOUT_SECONDS)
    try:
        os.killpg(server.pid, 0)
    except ProcessLookupError:
        return
    except OSError as error:
        if error.errno == errno.ESRCH:
            return
        raise
    raise RuntimeError('SSH process group remains after shutdown')


def main():
    if not FIXTURE_BINARY.is_file():
        raise RuntimeError(f'missing git-engine fixture binary: {FIXTURE_BINARY}')
    started = time.monotonic()
    try:
        with tempfile.TemporaryDirectory(prefix='gitvane-e2e-') as directory:
            base = Path(directory)
            private_key, known_hosts = ssh_smoke.prepare_ssh(base)
            server = ssh_smoke.launch_ssh(start_new_session=True, stderr=subprocess.DEVNULL)
            try:
                ssh_smoke.wait_for_ssh(private_key, known_hosts, server)
                ssh = ssh_smoke.ssh_arguments(private_key, known_hosts)
                for name in EXPECTED_FIXTURES:
                    path = base / name
                    manifest = assert_manifest(name, run([*ssh, str(FIXTURE_BINARY), name, str(path)]))
                    stored = json.loads(run([*ssh, 'cat', str(path / '.git' / 'gitvane-e2e-fixture.json')]))
                    if stored != manifest:
                        raise RuntimeError(f'{name} fixture manifest differs from disk')
                    print(f'{name}: {manifest["commits"]} commits')
            finally:
                stop_server(server)
    finally:
        assert_clean_processes()
    elapsed = time.monotonic() - started
    if elapsed >= RUNTIME_BUDGET_SECONDS:
        raise RuntimeError(f'fast fixture runtime {elapsed:.3f}s exceeded {RUNTIME_BUDGET_SECONDS}s')
    print(f'fast fixture and SSH checks passed in {elapsed:.3f}s')


if __name__ == '__main__':
    main()
