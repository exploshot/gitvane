#!/usr/bin/env python3
import subprocess
import tempfile
import time
from pathlib import Path


SSH_READY_SECONDS = 15
SSH_RETRY_SECONDS = 0.2
SSH_CONNECT_TIMEOUT_SECONDS = 1


def ssh_arguments(private_key, known_hosts):
    return [
        'ssh', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
        '-o', f'UserKnownHostsFile={known_hosts}', '-o', 'IdentitiesOnly=yes',
        '-o', f'ConnectTimeout={SSH_CONNECT_TIMEOUT_SECONDS}',
        '-i', str(private_key), 'root@127.0.0.1',
    ]


def prepare_ssh(base):
    private_key = base / 'id_ed25519'
    public_key = base / 'id_ed25519.pub'
    known_hosts = base / 'known_hosts'
    subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(private_key)], check=True)
    authorized_key = Path('/run/gitvane/authorized_key')
    authorized_key.parent.mkdir(parents=True, exist_ok=True)
    authorized_key.write_bytes(public_key.read_bytes())
    return private_key, known_hosts


def launch_ssh(start_new_session=False, stderr=subprocess.PIPE):
    return subprocess.Popen(['/usr/local/bin/ssh-entrypoint'], start_new_session=start_new_session,
                            stdout=subprocess.DEVNULL, stderr=stderr)


def wait_for_ssh(private_key, known_hosts, server):
    deadline = time.monotonic() + SSH_READY_SECONDS
    host_key_path = Path('/etc/ssh/ssh_host_ed25519_key.pub')
    command = [*ssh_arguments(private_key, known_hosts), 'git', '--version']
    while time.monotonic() < deadline:
        if server.poll() is not None:
            raise RuntimeError('SSH server exited before readiness')
        if host_key_path.is_file():
            fields = host_key_path.read_text().split()
            if len(fields) < 2 or fields[0] != 'ssh-ed25519':
                raise RuntimeError('SSH server has an invalid host key')
            known_hosts.write_text(f'127.0.0.1 {fields[0]} {fields[1]}\n')
            try:
                result = subprocess.run(command, capture_output=True, text=True,
                                        timeout=SSH_CONNECT_TIMEOUT_SECONDS + 2, check=False)
            except subprocess.TimeoutExpired:
                result = None
            if result is not None and result.returncode == 0 and result.stdout.startswith('git version '):
                return
        time.sleep(SSH_RETRY_SECONDS)
    raise RuntimeError('SSH server did not accept the injected key')


def main():
    with tempfile.TemporaryDirectory() as directory:
        private_key, known_hosts = prepare_ssh(Path(directory))
        server = launch_ssh()
        try:
            wait_for_ssh(private_key, known_hosts, server)
            print('Ubuntu SSH driver passed')
        finally:
            server.terminate()
            try:
                server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()


if __name__ == '__main__':
    main()
