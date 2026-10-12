import hashlib
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path


OCI_REPOSITORY = 'ghcr.io/exploshot/gitvane-agent-guest'
SHA256_HEX_LENGTH = 64
OCI_REFERENCE = re.compile(rf'{re.escape(OCI_REPOSITORY)}@sha256:[0-9a-f]{{{SHA256_HEX_LENGTH}}}')
SHA256_DIGEST = re.compile(rf'[0-9a-f]{{{SHA256_HEX_LENGTH}}}')
ARTIFACT_TYPE = 'application/vnd.gitvane.agent-guest.v1'
LAYER_TYPES = {
    'kernel': 'application/vnd.gitvane.agent-guest.kernel.v1',
    'rootfs.img.gz': 'application/vnd.gitvane.agent-guest.rootfs-gzip.v1',
    'manifest.json': 'application/vnd.gitvane.agent-guest.manifest.v1+json',
    'size-report.json': 'application/vnd.gitvane.agent-guest.size-report.v1+json',
}
CERTIFICATE_IDENTITY = (r'^https://github\.com/exploshot/next-git-gui/'
                        r'\.github/workflows/guest-image\.yml@refs/heads/main$')
OIDC_ISSUER = 'https://token.actions.githubusercontent.com'
APP_IDENTIFIER = 'dev.gitvane.app'
GUEST_DIRECTORY = 'guest-image'
MAX_MANIFEST_BYTES = 1024 * 1024
PRIVATE_DIRECTORY_MODE = 0o700
SINGLE_LINK = 1
HOST_ARCHITECTURES = {'x86_64': 'x86_64-linux', 'AMD64': 'x86_64-linux',
                      'aarch64': 'aarch64-linux', 'arm64': 'aarch64-linux'}


def run(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def data_directory():
    configured = os.environ.get('GITVANE_DATA_DIR')
    if configured is not None:
        if not configured:
            raise ValueError('GITVANE_DATA_DIR is empty')
        directory = Path(configured)
    elif sys.platform == 'darwin':
        directory = Path.home() / 'Library' / 'Application Support' / APP_IDENTIFIER
    elif sys.platform == 'linux':
        xdg = os.environ.get('XDG_DATA_HOME')
        base = Path(xdg) if xdg and Path(xdg).is_absolute() else Path.home() / '.local' / 'share'
        directory = base / APP_IDENTIFIER
    else:
        raise ValueError('unsupported platform')
    if not directory.is_absolute():
        raise ValueError('app data directory must be absolute')
    return directory


def sha256(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def validate_layers(document, directory):
    if document.get('artifactType') != ARTIFACT_TYPE:
        raise ValueError('unexpected OCI artifact type')
    layers = document.get('layers')
    if not isinstance(layers, list) or len(layers) != len(LAYER_TYPES):
        raise ValueError('unexpected OCI layer count')
    seen = set()
    for layer in layers:
        if not isinstance(layer, dict):
            raise ValueError('invalid OCI layer')
        annotations = layer.get('annotations')
        if not isinstance(annotations, dict):
            raise ValueError('missing OCI layer filename')
        name = annotations.get('org.opencontainers.image.title')
        if name not in LAYER_TYPES or name in seen:
            raise ValueError('unexpected or duplicate OCI layer')
        seen.add(name)
        if layer.get('mediaType') != LAYER_TYPES[name]:
            raise ValueError(f'{name} media type mismatch')
        digest = layer.get('digest')
        if not isinstance(digest, str) or not digest.startswith('sha256:') or SHA256_DIGEST.fullmatch(digest[7:]) is None:
            raise ValueError(f'{name} OCI digest is malformed')
        path = directory / name
        if sha256(path) != digest[7:]:
            raise ValueError(f'{name} OCI digest mismatch')
        if path.stat().st_size != layer.get('size'):
            raise ValueError(f'{name} OCI size mismatch')
    if seen != set(LAYER_TYPES):
        raise ValueError('missing OCI layer')


def validate_files(directory, oci_manifest):
    entries = {entry.name for entry in directory.iterdir()}
    if entries != set(LAYER_TYPES):
        raise ValueError('unexpected guest image files')
    for name in LAYER_TYPES:
        entry = directory / name
        info = entry.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != SINGLE_LINK:
            raise ValueError(f'{name} must be a regular file')
    validate_layers(oci_manifest, directory)
    manifest_path = directory / 'manifest.json'
    if manifest_path.stat().st_size > MAX_MANIFEST_BYTES:
        raise ValueError('guest manifest is too large')
    manifest = json.loads(manifest_path.read_text())
    architecture = HOST_ARCHITECTURES.get(platform.machine())
    if architecture is None or manifest.get('arch') != architecture:
        raise ValueError('guest architecture does not match this host')
    for name, field in (('kernel', 'kernelSha256'), ('rootfs.img.gz', 'rootfsSha256')):
        digest = manifest.get(field)
        if not isinstance(digest, str) or SHA256_DIGEST.fullmatch(digest) is None:
            raise ValueError(f'{name} manifest digest is malformed')
        if sha256(directory / name) != digest:
            raise ValueError(f'{name} manifest digest mismatch')
    report = json.loads((directory / 'size-report.json').read_text())
    if report.get('arch') != architecture:
        raise ValueError('guest size report architecture mismatch')


def install(reference):
    if OCI_REFERENCE.fullmatch(reference) is None:
        raise ValueError('GUEST_IMAGE_REF must be the guest OCI digest reference')
    run('cosign', 'verify', '--certificate-identity-regexp', CERTIFICATE_IDENTITY,
        '--certificate-oidc-issuer', OIDC_ISSUER, reference)
    destination_root = data_directory()
    destination_root.mkdir(parents=True, exist_ok=True, mode=PRIVATE_DIRECTORY_MODE)
    destination = destination_root / GUEST_DIRECTORY
    with tempfile.TemporaryDirectory(prefix='.guest-image-', dir=destination_root) as temporary:
        oci_manifest_path = Path(temporary) / 'oci-manifest.json'
        run('oras', 'manifest', 'fetch', '--output', str(oci_manifest_path), reference)
        if sha256(oci_manifest_path) != reference.rsplit('@sha256:', 1)[1]:
            raise ValueError('OCI manifest digest mismatch')
        oci_manifest = json.loads(oci_manifest_path.read_text())
        staged = Path(temporary) / GUEST_DIRECTORY
        staged.mkdir(mode=PRIVATE_DIRECTORY_MODE)
        run('oras', 'pull', '--output', str(staged), reference)
        validate_files(staged, oci_manifest)
        if destination.exists() or destination.is_symlink():
            raise ValueError(f'{destination} already exists; remove it before installing')
        staged.rename(destination)
    print(destination)


def main():
    try:
        install(os.environ.get('GUEST_IMAGE_REF', ''))
    except (OSError, ValueError, json.JSONDecodeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f'guest image install failed: {error}') from error


if __name__ == '__main__':
    main()
