#!/usr/bin/env python3
import subprocess
import tempfile
import time
from pathlib import Path


SSH_READY_SECONDS = 15
SSH_RETRY_SECONDS = 0.2


def main():
    with tempfile.TemporaryDirectory() as directory:
        base = Path(directory)
        private_key = base / 'id_ed25519'
        public_key = base / 'id_ed25519.pub'
        known_hosts = base / 'known_hosts'
        subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(private_key)], check=True)
        authorized_key = Path('/run/gitvane/authorized_key')
        authorized_key.parent.mkdir(parents=True, exist_ok=True)
        authorized_key.write_bytes(public_key.read_bytes())
        server = subprocess.Popen(['/usr/local/bin/ssh-entrypoint'], stdout=subprocess.DEVNULL,
                                  stderr=subprocess.PIPE)
        try:
            deadline = time.monotonic() + SSH_READY_SECONDS
            while time.monotonic() < deadline:
                if server.poll() is not None:
                    raise RuntimeError('SSH server exited before readiness')
                if Path('/etc/ssh/ssh_host_ed25519_key.pub').is_file():
                    host_key = Path('/etc/ssh/ssh_host_ed25519_key.pub').read_text().split()
                    known_hosts.write_text(f'127.0.0.1 {host_key[0]} {host_key[1]}\n')
                    result = subprocess.run([
                        'ssh', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
                        '-o', f'UserKnownHostsFile={known_hosts}', '-o', 'ConnectTimeout=1',
                        '-i', str(private_key), 'root@127.0.0.1', 'git', '--version',
                    ], capture_output=True, text=True, check=False)
                    if result.returncode == 0 and result.stdout.startswith('git version '):
                        print('Ubuntu SSH driver passed')
                        return
                time.sleep(SSH_RETRY_SECONDS)
            raise RuntimeError('SSH server did not accept the injected key')
        finally:
            server.terminate()
            try:
                server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()


if __name__ == '__main__':
    main()
