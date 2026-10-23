import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from accept_guest_image import require_host
from validate_guest_image import validate


SIDECAR_NAMES = ('cloud-hypervisor', 'virtiofsd')
SIDECAR_SCHEMA = 1
MANIFEST_PREFIX = 'GITVANE_MANIFEST='
OUTER_MANIFEST_FIELDS = ('rootfsSha256', 'rootfsUncompressedBytes', 'rootfsShippedBytes')
BOOT_TIMEOUT_SECONDS = 120
BOOT_MEMORY_BYTES = 512 * 1024 * 1024


def digest(path):
    with path.open('rb') as artifact:
        return hashlib.file_digest(artifact, 'sha256').hexdigest()


def validate_sidecars(directory, arch):
    manifest = json.loads((directory / 'manifest.json').read_text())
    if not isinstance(manifest, dict):
        raise ValueError('native sidecar manifest is not an object')
    if manifest.get('schemaVersion') != SIDECAR_SCHEMA or manifest.get('arch') != arch:
        raise ValueError('native sidecar manifest mismatch')
    binaries = manifest.get('binaries')
    if not isinstance(binaries, list) or len(binaries) != len(SIDECAR_NAMES):
        raise ValueError('native sidecar inventory mismatch')
    if any(not isinstance(binary, dict) for binary in binaries):
        raise ValueError('native sidecar entry is not an object')
    if [binary.get('name') for binary in binaries] != list(SIDECAR_NAMES):
        raise ValueError('native sidecar names mismatch')
    for binary in binaries:
        path = directory / binary['name']
        if path.is_symlink() or not path.is_file() or not os.access(path, os.X_OK):
            raise ValueError(f'native sidecar missing: {binary["name"]}')
        if path.stat().st_size != binary.get('byteLength') or digest(path) != binary.get('sha256'):
            raise ValueError(f'native sidecar digest mismatch: {binary["name"]}')
    return directory / SIDECAR_NAMES[0]


def guest_manifest(output, outer):
    lines = [line[len(MANIFEST_PREFIX):] for line in output.splitlines() if line.startswith(MANIFEST_PREFIX)]
    if len(lines) != 1:
        raise ValueError('expected exactly one in-guest manifest read')
    embedded = json.loads(lines[0])
    expected = dict(outer)
    for field in OUTER_MANIFEST_FIELDS:
        if field not in expected:
            raise ValueError(f'outer manifest missing {field}')
        del expected[field]
    if embedded != expected:
        raise ValueError('in-guest manifest differs from built image manifest')
    return embedded


def probe(arch):
    require_host(arch)
    root = Path(__file__).resolve().parents[2]
    image = root / 'dist/guest-images' / arch
    sidecars = root / 'dist/sidecars' / arch
    validate(image, arch)
    cloud = validate_sidecars(sidecars, arch)
    base = image / 'base'
    outer = json.loads((base / 'manifest.json').read_text())
    destination = root / 'dist/guest-probe' / f'{arch}.json'
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='boot-', dir=destination.parent) as directory:
        command = [
            str(cloud),
            '--kernel', str(base / 'kernel'),
            '--disk', f'path={base / "rootfs.squashfs"},readonly=on',
            '--cmdline', 'console=hvc0 root=/dev/vda rootfstype=squashfs ro init=/etc/gitvane/manifest-probe',
            '--memory', f'size={BOOT_MEMORY_BYTES}',
            '--cpus', 'boot=1',
            '--api-socket', str(Path(directory) / 'api.sock'),
            '--serial', 'off', '--console', 'tty',
            '--rng', 'src=/dev/urandom',
            '--seccomp', 'true',
        ]
        result = subprocess.run(
            command, cwd=root, capture_output=True, text=True,
            timeout=BOOT_TIMEOUT_SECONDS, check=False,
        )
    output = result.stdout + result.stderr
    print(output, end='')
    if result.returncode != 0:
        raise ValueError(f'native guest probe exited {result.returncode}')
    guest_manifest(output, outer)
    record = {
        'arch': arch,
        'sourceRevision': os.environ['GITHUB_SHA'],
        'manifestSha256': digest(base / 'manifest.json'),
        'kernelSha256': outer['kernelSha256'],
        'kernelBytes': outer['kernelBytes'],
        'rootfsSha256': outer['rootfsSha256'],
        'rootfsUncompressedBytes': outer['rootfsUncompressedBytes'],
        'rootfsShippedBytes': outer['rootfsShippedBytes'],
        'inGuestManifestRead': True,
    }
    destination.write_text(json.dumps(record, sort_keys=True, indent=2) + '\n')
    print(destination)


if __name__ == '__main__':
    try:
        probe(sys.argv[1])
    except (IndexError, KeyError, OSError, ValueError, subprocess.TimeoutExpired) as error:
        raise SystemExit(f'guest manifest probe failed: {error}') from error
