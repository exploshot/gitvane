import hashlib
import gzip
import json
import os
from pathlib import Path


X86_64_SHIPPED_BYTES_CEILING = 2 * 1024 * 1024 * 1024
AARCH64_SHIPPED_BYTES_CEILING = 2 * 1024 * 1024 * 1024
X86_64_ROOTFS_BYTES_CEILING = 2 * 1024 * 1024 * 1024
AARCH64_ROOTFS_BYTES_CEILING = 2 * 1024 * 1024 * 1024
SHIPPED_BYTES_CEILINGS = {
    'x86_64-linux': X86_64_SHIPPED_BYTES_CEILING,
    'aarch64-linux': AARCH64_SHIPPED_BYTES_CEILING,
}
ROOTFS_BYTES_CEILINGS = {
    'x86_64-linux': X86_64_ROOTFS_BYTES_CEILING,
    'aarch64-linux': AARCH64_ROOTFS_BYTES_CEILING,
}
ROOTFS_READ_CHUNK_BYTES = 1024 * 1024
REPORT_SIZE_FIELDS = ('rootfsBytes', 'shippedBytes')
CONTRIBUTOR_SIZE_FIELDS = ('narBytes', 'closureBytes')


def positive_integer(document, field):
    value = document[field]
    if type(value) is not int or value <= 0:
        raise ValueError(f'{field} must be a positive integer')
    return value


def validate(image, architecture):
    if architecture not in SHIPPED_BYTES_CEILINGS:
        raise ValueError(f'unsupported guest architecture: {architecture}')
    manifest = json.loads((image / 'manifest.json').read_text())
    report = json.loads((image / 'size-report.json').read_text())
    if manifest['arch'] != architecture or report['arch'] != architecture:
        raise ValueError('guest architecture mismatch')
    for name, key in (('kernel', 'kernelSha256'), ('rootfs.img.gz', 'rootfsSha256')):
        path = image / name
        with path.open('rb') as artifact:
            digest = hashlib.file_digest(artifact, 'sha256').hexdigest()
        if digest != manifest[key]:
            raise ValueError(f'{name} digest mismatch')
    for field in REPORT_SIZE_FIELDS:
        positive_integer(report, field)
    contributors = report['topContributors']
    if not isinstance(contributors, list) or not contributors:
        raise ValueError('topContributors must be nonempty')
    for contributor in contributors:
        for field in CONTRIBUTOR_SIZE_FIELDS:
            positive_integer(contributor, field)
    rootfs_bytes = 0
    rootfs_digest = hashlib.sha256()
    with gzip.open(image / 'rootfs.img.gz', 'rb') as artifact:
        while chunk := artifact.read(ROOTFS_READ_CHUNK_BYTES):
            rootfs_bytes += len(chunk)
            rootfs_digest.update(chunk)
    if rootfs_bytes != positive_integer(manifest, 'rootfsUncompressedBytes'):
        raise ValueError('rootfs size does not match manifest')
    if rootfs_digest.hexdigest() != manifest['rootfsUncompressedSha256']:
        raise ValueError('rootfs digest mismatch')
    if report['rootfsBytes'] != rootfs_bytes:
        raise ValueError('rootfs size does not match artifact')
    if report['shippedBytes'] != (image / 'rootfs.img.gz').stat().st_size:
        raise ValueError('shipped size does not match artifact')
    rootfs_ceiling = ROOTFS_BYTES_CEILINGS[architecture]
    if rootfs_bytes > rootfs_ceiling:
        raise ValueError(f'rootfs size exceeds {architecture} ceiling of {rootfs_ceiling} bytes')
    ceiling = SHIPPED_BYTES_CEILINGS[architecture]
    if report['shippedBytes'] > ceiling:
        raise ValueError(f'shipped size exceeds {architecture} ceiling of {ceiling} bytes')
    print(f'{architecture}: rootfs {rootfs_bytes} bytes (ceiling {rootfs_ceiling}), '
          f'shipped {report["shippedBytes"]} bytes (ceiling {ceiling})')


if __name__ == '__main__':
    architecture = os.environ['GUEST_IMAGE_ARCH']
    try:
        validate(Path('dist/guest-images') / architecture, architecture)
    except (OSError, ValueError, KeyError, TypeError) as error:
        raise SystemExit(f'guest image validation failed: {error}') from error
