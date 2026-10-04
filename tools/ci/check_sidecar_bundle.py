import hashlib
import json
from pathlib import Path
import sys


SIDECAR_NAMES = ('cloud-hypervisor', 'virtiofsd')
MANIFEST_NAME = 'sidecar-manifest.json'
SCHEMA_VERSION = 1


def verify_bundle(root: Path, expected_arch: str) -> None:
    manifests = list(root.rglob(MANIFEST_NAME))
    if len(manifests) != 1:
        raise ValueError(f'expected one {MANIFEST_NAME}, found {len(manifests)}')
    manifest = json.loads(manifests[0].read_bytes())
    if manifest.get('schemaVersion') != SCHEMA_VERSION:
        raise ValueError('sidecar manifest schema mismatch')
    if manifest.get('arch') != expected_arch:
        raise ValueError('sidecar manifest architecture mismatch')
    binaries = manifest.get('binaries')
    if not isinstance(binaries, list) or len(binaries) != len(SIDECAR_NAMES):
        raise ValueError('sidecar manifest inventory mismatch')
    if [binary.get('name') for binary in binaries] != list(SIDECAR_NAMES):
        raise ValueError('sidecar manifest names mismatch')
    for binary in binaries:
        name = binary['name']
        shipped = root / 'usr' / 'bin' / name
        if not shipped.is_file() or shipped.is_symlink():
            raise ValueError(f'missing shipped sidecar: {name}')
        data = shipped.read_bytes()
        if len(data) != binary.get('byteLength'):
            raise ValueError(f'shipped sidecar length mismatch: {name}')
        if hashlib.sha256(data).hexdigest() != binary.get('sha256'):
            raise ValueError(f'shipped sidecar digest mismatch: {name}')


if __name__ == '__main__':
    try:
        verify_bundle(Path(sys.argv[1]), sys.argv[2])
    except (IndexError, OSError, ValueError, TypeError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
