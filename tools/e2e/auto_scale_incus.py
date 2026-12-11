#!/usr/bin/env python3
import argparse
import json
from pathlib import Path

from drivers import IncusClient, SCALE_EXEC_TIMEOUT_SECONDS, new_instance_name, validate_ssh_key


GUEST_SOURCE = '/nixpkgs'
GUEST_BINARY = '/e2e_fixtures'
GUEST_FIXTURE = '/var/tmp/gitvane-e2e-scale/large.git'
SCALE_NAME = 'large'
HEAD_OID_HEX_DIGITS = 40
MINIMUM_COMMITS = 1_186_094
MANIFEST_CHECK = '\n'.join((
    'import json',
    'from pathlib import Path',
    f"value = json.loads(Path({GUEST_FIXTURE!r}, 'gitvane-e2e-fixture.json').read_text())",
    f"assert value.get('scale') == {SCALE_NAME!r} and type(value.get('commits')) is int and value['commits'] >= {MINIMUM_COMMITS}",
    "assert type(value.get('objectFiles')) is int and value['objectFiles'] > 0",
    f"assert isinstance(value.get('head'), str) and len(value['head']) == {HEAD_OID_HEX_DIGITS}",
))
IDENTITY_CHECK = '\n'.join((
    MANIFEST_CHECK,
    'import hashlib',
    'import subprocess',
    'import sys',
    'expected = json.loads(sys.argv[1])',
    "assert value == expected['manifest'], 'fixture manifest identity mismatch'",
    f"head = subprocess.run(['git', '-C', {GUEST_FIXTURE!r}, 'rev-parse', 'HEAD'], capture_output=True, text=True, check=True).stdout.strip()",
    "assert head == value['head'], 'fixture HEAD identity mismatch'",
    f"refs = subprocess.run(['git', '-C', {GUEST_FIXTURE!r}, 'show-ref'], capture_output=True, text=True, check=True).stdout",
    "digest = hashlib.sha256('\\n'.join(sorted(refs.splitlines())).encode()).hexdigest()",
    "assert digest == expected['refsSha256'], 'fixture references identity mismatch'",
))
GUEST_AUDIT = '\n'.join((
    'import os',
    'from pathlib import Path',
    'processes = []',
    "for path in Path('/proc').iterdir():",
    '    if path.name.isdecimal():',
    '        try:',
    "            processes.append((int(path.name), (path / 'comm').read_text().strip()))",
    '        except FileNotFoundError:',
    '            pass',
    "assert any(pid == os.getpid() for pid, _ in processes), 'empty process population'",
    "assert not [(pid, name) for pid, name in processes if pid != os.getpid() and name in {'e2e_fixtures', 'gitvane-daemon'}], 'orphaned E2E process'",
    "staging = [path for home in (Path('/root'), Path('/home/gitvane')) if home.is_dir() for path in home.glob('.gitvane-stage-*')]",
    "assert not staging, f'leftover remote staging directories: {staging}'",
))


def run(client, public_key, source_path, fixture_binary, expected_identity=None):
    name = new_instance_name()
    created = False
    try:
        client.create(name, public_key, mounts={
            'nixpkgs': (source_path, GUEST_SOURCE),
            'fixture': (fixture_binary, GUEST_BINARY),
        })
        created = True
        client.start(name)
        client.ready(name)
        client.exec(name, ['cloud-init', 'status', '--wait'])
        client.exec(name, ['grep', '-Fx', public_key, '/home/gitvane/.ssh/authorized_keys'])
        client.exec(name, ['systemctl', 'is-active', '--quiet', 'ssh'])
        client.exec(name, ['mkdir', '-p', '/var/tmp/gitvane-e2e-scale'])
        client.exec(name, [GUEST_BINARY, SCALE_NAME, GUEST_SOURCE, GUEST_FIXTURE],
                    timeout=SCALE_EXEC_TIMEOUT_SECONDS)
        client.exec(name, ['python3', '-c', MANIFEST_CHECK])
        if expected_identity is not None:
            client.exec(name, ['python3', '-c', IDENTITY_CHECK, json.dumps(expected_identity)])
        client.exec(name, ['python3', '-c', GUEST_AUDIT])
    finally:
        if created:
            client.delete(name)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--public-key', type=Path, required=True)
    parser.add_argument('--source', required=True)
    parser.add_argument('--fixture-binary', required=True)
    parser.add_argument('--incus-endpoint', required=True)
    parser.add_argument('--incus-ca', type=Path, required=True)
    parser.add_argument('--incus-cert', type=Path, required=True)
    parser.add_argument('--incus-key', type=Path, required=True)
    parser.add_argument('--incus-project', default='default')
    args = parser.parse_args()
    public_key = validate_ssh_key(args.public_key.read_text().strip())
    client = IncusClient(project=args.incus_project, endpoint=args.incus_endpoint,
                         ca_file=args.incus_ca, cert_file=args.incus_cert,
                         key_file=args.incus_key)
    run(client, public_key, args.source, args.fixture_binary)


if __name__ == '__main__':
    main()
