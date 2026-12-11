import hashlib
import json
import os
from pathlib import Path


HOST_ARCHITECTURES = {'aarch64-linux': 'aarch64', 'x86_64-linux': 'x86_64'}


def digest(path):
    with path.open('rb') as artifact:
        return hashlib.file_digest(artifact, 'sha256').hexdigest()


def verify_record(root, arch, revision):
    record_path = root / 'dist/guest-acceptance' / f'{arch}.json'
    base = root / 'dist/guest-images' / arch / 'base'
    record = json.loads(record_path.read_text())
    manifest_path = base / 'manifest.json'
    manifest = json.loads(manifest_path.read_text())
    if not isinstance(record, dict) or not isinstance(manifest, dict):
        raise ValueError(f'{arch}: acceptance record or image manifest is not an object')
    kernel = base / 'kernel'
    rootfs = base / 'rootfs.squashfs'
    expected = {
        'arch': arch,
        'sourceRevision': revision,
        'hostArchitecture': HOST_ARCHITECTURES[arch],
        'manifestSha256': digest(manifest_path),
        'kernelSha256': digest(kernel),
        'kernelBytes': kernel.stat().st_size,
        'rootfsSha256': digest(rootfs),
        'rootfsUncompressedBytes': manifest['rootfsUncompressedBytes'],
        'rootfsShippedBytes': rootfs.stat().st_size,
        'inGuestManifestRead': True,
    }
    if manifest['arch'] != arch or manifest['kernelSha256'] != expected['kernelSha256'] or manifest['rootfsSha256'] != expected['rootfsSha256'] or manifest['rootfsShippedBytes'] != expected['rootfsShippedBytes']:
        raise ValueError(f'{arch}: base image manifest mismatch')
    if any(type(record.get(field)) is not type(value) or record[field] != value for field, value in expected.items()):
        raise ValueError(f'{arch}: driver acceptance does not match this image and revision')
    duration = record.get('launchToReadyNs')
    if type(duration) is not int or duration <= 0:
        raise ValueError(f'{arch}: missing positive launch-to-ready measurement')


def verify(root, revision):
    records = root / 'dist/guest-acceptance'
    expected = {f'{arch}.json' for arch in HOST_ARCHITECTURES}
    actual = {path.name for path in records.iterdir()}
    if not expected or actual != expected:
        raise ValueError(f'acceptance record inventory mismatch: expected {len(expected)}, actual {len(actual)}')
    for arch in HOST_ARCHITECTURES:
        verify_record(root, arch, revision)


if __name__ == '__main__':
    try:
        verify(Path(__file__).resolve().parents[2], os.environ['GITHUB_SHA'])
    except (KeyError, OSError, TypeError, ValueError) as error:
        raise SystemExit(f'guest acceptance verification failed: {error}') from error
