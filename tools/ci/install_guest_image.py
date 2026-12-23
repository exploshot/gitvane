import hashlib
import json
import os
import platform
import re
import stat
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.ci import guest_image_media
from tools.ci.guest_image_registry import dev_registry, open_registry


OCI_REPOSITORY = 'ghcr.io/exploshot/gitvane-agent-guest'
SHA256_HEX_LENGTH = 64
OCI_REFERENCE = re.compile(rf'{re.escape(OCI_REPOSITORY)}@sha256:[0-9a-f]{{{SHA256_HEX_LENGTH}}}')
SHA256_DIGEST = re.compile(rf'[0-9a-f]{{{SHA256_HEX_LENGTH}}}')
NIXPKGS_REVISION = re.compile(r'[0-9a-f]{40}')
MANIFEST_BYTES = re.compile(r'[0-9]+')
ARTIFACT_TYPE = guest_image_media.ARTIFACT_TYPE
BASE_TYPES = guest_image_media.BASE_TYPES
LAYER_TYPES = guest_image_media.LAYER_TYPES
CORE_ARTIFACTS = ('base', 'codex', 'claude-code', 'rust-toolchain')
BUILDER_ARTIFACT = 'nix-builder'
ARTIFACTS = (*CORE_ARTIFACTS, BUILDER_ARTIFACT, 'antigravity')
LAYER_SETS = tuple(set(names) - {'base'} for names in
                   (CORE_ARTIFACTS, (*CORE_ARTIFACTS, BUILDER_ARTIFACT), ARTIFACTS))
ARCHITECTURES = ('x86_64-linux', 'aarch64-linux')
CERTIFICATE_IDENTITY = (r'^https://github\.com/exploshot/(?:next-git-gui|gitvane)/'
                        r'\.github/workflows/guest-image\.yml@refs/heads/main$')
OIDC_ISSUER = 'https://token.actions.githubusercontent.com'
APP_IDENTIFIER = 'dev.gitvane.app'
GUEST_DIRECTORY = 'guest-image'
MAX_MANIFEST_BYTES = 1024 * 1024
HASH_CHUNK_BYTES = 64 * 1024
PRIVATE_DIRECTORY_MODE = 0o700
READ_ONLY_FILE_MODE = 0o444
SINGLE_LINK = 1
HOST_ARCHITECTURES = {'x86_64': 'x86_64-linux', 'AMD64': 'x86_64-linux',
                      'aarch64': 'aarch64-linux', 'arm64': 'aarch64-linux'}
SQUASHFS_MAGIC = b'hsqs'
PINS_FILE = Path(__file__).resolve().parents[2] / 'crates' / 'workspace-runtime' / 'src' / 'guest_image_pins.txt'
PIN_VALUE_FIELDS = 3
MAX_BLOB_BYTES = 4 * 1024 * 1024 * 1024
MAX_CONFIG_BYTES = MAX_MANIFEST_BYTES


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


def read_pinned(path, expected_bytes):
    with path.open('rb') as stream:
        content = stream.read(expected_bytes + 1)
    if len(content) != expected_bytes:
        raise ValueError(f'{path.name} size mismatch')
    return content


def sha256_pinned(path, expected_bytes):
    if type(expected_bytes) is not int or expected_bytes <= 0:
        raise ValueError(f'{path.name} size mismatch')
    digest = hashlib.sha256()
    read = 0
    with path.open('rb') as stream:
        while read < expected_bytes:
            chunk = stream.read(min(HASH_CHUNK_BYTES, expected_bytes - read))
            if not chunk:
                raise ValueError(f'{path.name} size mismatch')
            read += len(chunk)
            digest.update(chunk)
        if stream.read(1):
            raise ValueError(f'{path.name} size mismatch')
    return digest.hexdigest()


def read_pins(source, architecture, trust='release'):
    if not source:
        raise ValueError('pins file is empty')
    if architecture not in ARCHITECTURES:
        raise ValueError('unsupported host architecture')
    if trust == 'dev':
        repository = dev_registry()[1]
        reference_pattern = re.compile(rf'{re.escape(repository)}@sha256:[0-9a-f]{{{SHA256_HEX_LENGTH}}}')
    elif trust == 'release':
        reference_pattern = OCI_REFERENCE
    else:
        raise ValueError('unsupported GUEST_IMAGE_TRUST')
    pins = {}
    for line in source.splitlines():
        key, separator, value = line.partition('=')
        arch, artifact_separator, artifact = key.partition('/')
        fields = value.split(' ')
        if not separator or not artifact_separator or len(fields) != PIN_VALUE_FIELDS:
            raise ValueError('malformed pins artifact line')
        reference, manifest_digest, manifest_bytes = fields
        if arch not in ARCHITECTURES or artifact not in ARTIFACTS:
            raise ValueError('unsupported pins artifact')
        if (reference_pattern.fullmatch(reference) is None
                or SHA256_DIGEST.fullmatch(manifest_digest) is None
                or MANIFEST_BYTES.fullmatch(manifest_bytes) is None
                or not 0 < int(manifest_bytes) <= MAX_MANIFEST_BYTES):
            raise ValueError('malformed pins digest')
        if key in pins:
            raise ValueError('duplicate pins artifact')
        pins[key] = (reference, manifest_digest, int(manifest_bytes))
    present_architectures = {key.partition('/')[0] for key in pins}
    required = {f'{arch}/{artifact}' for arch in present_architectures
                for artifact in CORE_ARTIFACTS}
    if architecture not in present_architectures or not required <= set(pins):
        raise ValueError('missing pins artifact')
    return {artifact: pins[f'{architecture}/{artifact}'] for artifact in ARTIFACTS
            if f'{architecture}/{artifact}' in pins}


def validate_oci(document, directory, expected_types):
    if document.get('artifactType') != ARTIFACT_TYPE:
        raise ValueError('unexpected OCI artifact type')
    layers = document.get('layers')
    if not isinstance(layers, list) or len(layers) != len(expected_types):
        raise ValueError('unexpected OCI layer count')
    seen = set()
    for layer in layers:
        if not isinstance(layer, dict) or not isinstance(layer.get('annotations'), dict):
            raise ValueError('invalid OCI layer')
        name = layer['annotations'].get('org.opencontainers.image.title')
        if name not in expected_types or name in seen:
            raise ValueError('unexpected or duplicate OCI layer')
        seen.add(name)
        if layer.get('mediaType') != expected_types[name]:
            raise ValueError(f'{name} media type mismatch')
        digest = layer.get('digest')
        if not isinstance(digest, str) or not digest.startswith('sha256:') or SHA256_DIGEST.fullmatch(digest[7:]) is None:
            raise ValueError(f'{name} OCI digest is malformed')
        path = directory / name
        size = layer.get('size')
        if type(size) is not int or size <= 0 or path.stat().st_size != size:
            raise ValueError(f'{name} OCI size mismatch')
        if sha256_pinned(path, size) != digest[7:]:
            raise ValueError(f'{name} OCI digest mismatch')
    if seen != set(expected_types):
        raise ValueError('missing OCI layer')


def validate_single(artifact, directory, oci_manifest, manifest_digest, manifest_bytes,
                    architecture, base_manifest=None):
    expected_types = BASE_TYPES if artifact == 'base' else LAYER_TYPES
    if {entry.name for entry in directory.iterdir()} != set(expected_types):
        raise ValueError(f'{artifact} files mismatch')
    for name in expected_types:
        info = (directory / name).lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != SINGLE_LINK:
            raise ValueError(f'{artifact}/{name} must be a regular file')
    validate_oci(oci_manifest, directory, expected_types)
    manifest_path = directory / 'manifest.json'
    if manifest_path.stat().st_size != manifest_bytes or sha256_pinned(manifest_path, manifest_bytes) != manifest_digest:
        raise ValueError(f'{artifact} manifest digest mismatch')
    manifest = json.loads(read_pinned(manifest_path, manifest_bytes))
    if artifact == 'base':
        if manifest.get('arch') != architecture or manifest.get('format') != 'squashfs':
            raise ValueError('guest architecture or format mismatch')
        layers = manifest.get('layers')
        if not isinstance(layers, list) or len(layers) not in {len(names) for names in LAYER_SETS}:
            raise ValueError('unexpected guest layer set')
        layer_names = {entry['name'] for entry in layers}
        if len(layer_names) != len(layers) or layer_names not in LAYER_SETS:
            raise ValueError('unexpected guest layer names')
        if BUILDER_ARTIFACT in layer_names and manifest.get('userLayerDevice') != {
                'name': 'user', 'device': '/dev/vdg',
                'mountPoint': '/run/gitvane/layers/user'}:
            raise ValueError('unexpected user layer device')
        if BUILDER_ARTIFACT in layer_names:
            builder = next(entry for entry in layers if entry['name'] == BUILDER_ARTIFACT)
            revision = manifest.get('nixpkgsRevision')
            if not isinstance(revision, str) or NIXPKGS_REVISION.fullmatch(revision) is None \
                    or builder.get('nixpkgsRevision') != revision:
                raise ValueError('nix-builder revision mismatch')
        if sha256_pinned(directory / 'kernel', manifest['kernelBytes']) != manifest['kernelSha256']:
            raise ValueError('kernel manifest digest mismatch')
        image = directory / 'rootfs.squashfs'
        expected_sha = manifest['rootfsSha256']
        expected_bytes = manifest['rootfsShippedBytes']
    else:
        if base_manifest is None:
            raise ValueError('base manifest required for optional layer')
        matching = [entry for entry in base_manifest['layers'] if entry['name'] == artifact]
        manifest.pop('packages', None)
        if len(matching) != 1 or matching[0] != manifest:
            raise ValueError(f'{artifact} base manifest mismatch')
        image = directory / 'layer.squashfs'
        expected_sha = manifest['sha256']
        expected_bytes = manifest['shippedBytes']
    with image.open('rb') as stream:
        if stream.read(len(SQUASHFS_MAGIC)) != SQUASHFS_MAGIC:
            raise ValueError(f'{artifact} is not squashfs')
    if sha256_pinned(image, expected_bytes) != expected_sha or image.stat().st_size != expected_bytes:
        raise ValueError(f'{artifact} image digest or size mismatch')
    return manifest


def dev_fetch_blob(origin, repository, blob_digest, size, name, path):
    blob_url = f'{origin}/v2/{repository}/blobs/{blob_digest}'
    actual = hashlib.sha256()
    with open_registry(blob_url) as response, path.open('wb') as output:
        remaining = size
        while remaining:
            chunk = response.read(min(HASH_CHUNK_BYTES, remaining))
            if not chunk:
                raise ValueError(f'{name} OCI size mismatch')
            output.write(chunk)
            actual.update(chunk)
            remaining -= len(chunk)
        if response.read(1):
            raise ValueError(f'{name} OCI size mismatch')
    if actual.hexdigest() != blob_digest[7:]:
        raise ValueError(f'{name} OCI digest mismatch')


def dev_fetch(origin, repository, reference, artifact, staged, oci_path):
    digest = reference.rsplit('@sha256:', 1)[1]
    manifest_url = f'{origin}/v2/{repository}/manifests/sha256:{digest}'
    manifest_request = urllib.request.Request(
        manifest_url, headers={'Accept': guest_image_media.OCI_MANIFEST_TYPE})
    with open_registry(manifest_request) as response:
        encoded = response.read(MAX_MANIFEST_BYTES + 1)
    if len(encoded) > MAX_MANIFEST_BYTES or hashlib.sha256(encoded).hexdigest() != digest:
        raise ValueError(f'{artifact} OCI manifest digest mismatch')
    oci_path.write_bytes(encoded)
    document = json.loads(encoded)
    expected = BASE_TYPES if artifact == 'base' else LAYER_TYPES
    layers = document.get('layers')
    if (document.get('schemaVersion') != 2
            or document.get('mediaType') != guest_image_media.OCI_MANIFEST_TYPE
            or document.get('artifactType') != ARTIFACT_TYPE
            or not isinstance(layers, list) or len(layers) != len(expected)):
        raise ValueError('invalid OCI artifact manifest')
    config = document.get('config')
    if not isinstance(config, dict) or config.get('mediaType') != guest_image_media.OCI_EMPTY_TYPE:
        raise ValueError('invalid OCI config descriptor')
    config_digest = config.get('digest')
    config_size = config.get('size')
    if (not isinstance(config_digest, str) or not config_digest.startswith('sha256:')
            or SHA256_DIGEST.fullmatch(config_digest[7:]) is None
            or type(config_size) is not int or not 0 < config_size <= MAX_CONFIG_BYTES):
        raise ValueError('invalid OCI config descriptor')
    dev_fetch_blob(origin, repository, config_digest, config_size, 'config',
                   oci_path.with_name('oci-config'))
    seen = set()
    for layer in layers:
        if not isinstance(layer, dict) or not isinstance(layer.get('annotations'), dict):
            raise ValueError('invalid OCI layer')
        name = layer['annotations'].get('org.opencontainers.image.title')
        blob_digest = layer.get('digest')
        size = layer.get('size')
        if (name not in expected or name in seen or layer.get('mediaType') != expected[name]
                or not isinstance(blob_digest, str) or not blob_digest.startswith('sha256:')
                or SHA256_DIGEST.fullmatch(blob_digest[7:]) is None
                or type(size) is not int or not 0 < size <= MAX_BLOB_BYTES):
            raise ValueError('invalid OCI layer descriptor')
        seen.add(name)
        dev_fetch_blob(origin, repository, blob_digest, size, name, staged / name)
    return document


def seal_read_only(staged):
    for entry in staged.iterdir():
        info = entry.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != SINGLE_LINK:
            raise ValueError(f'{entry.name} must be a regular file')
        entry.chmod(READ_ONLY_FILE_MODE)


def install(pins_path, artifact, trust='release'):
    architecture = HOST_ARCHITECTURES.get(platform.machine())
    if architecture is None:
        raise ValueError('unsupported host architecture')
    if artifact not in ARTIFACTS:
        raise ValueError('unsupported guest artifact')
    pins = read_pins(Path(pins_path).read_text(), architecture, trust)
    if artifact not in pins:
        raise ValueError(f'{artifact} pin unavailable')
    reference, manifest_digest, manifest_bytes = pins[artifact]
    destination_root = data_directory()
    destination_root.mkdir(parents=True, exist_ok=True, mode=PRIVATE_DIRECTORY_MODE)
    guest = destination_root / GUEST_DIRECTORY
    destination = guest if artifact == 'base' else guest / 'layers' / artifact
    base_manifest = None
    if artifact != 'base':
        guest_info = guest.lstat()
        if not stat.S_ISDIR(guest_info.st_mode):
            raise ValueError('base guest directory must be a directory')
        base_path = guest / 'manifest.json'
        info = base_path.lstat()
        if (not stat.S_ISREG(info.st_mode) or info.st_nlink != SINGLE_LINK
                or info.st_size != pins['base'][2]):
            raise ValueError('base manifest must be a regular file')
        if sha256_pinned(base_path, pins['base'][2]) != pins['base'][1]:
            raise ValueError('base manifest digest mismatch')
        base_manifest = json.loads(read_pinned(base_path, pins['base'][2]))
        if base_manifest.get('arch') != architecture:
            raise ValueError('base architecture mismatch')
    if trust == 'release':
        run('cosign', 'verify', '--certificate-identity-regexp', CERTIFICATE_IDENTITY,
            '--certificate-oidc-issuer', OIDC_ISSUER, reference)
    with tempfile.TemporaryDirectory(prefix='.guest-image-', dir=destination_root) as temporary:
        oci_path = Path(temporary) / 'oci-manifest.json'
        if trust == 'release':
            run('oras', 'manifest', 'fetch', '--output', str(oci_path), reference)
        else:
            origin, dev_repository = dev_registry()
            repository = dev_repository.partition('/')[2]
        staged = Path(temporary) / artifact
        staged.mkdir(mode=PRIVATE_DIRECTORY_MODE)
        if trust == 'release':
            oci_manifest = json.loads(oci_path.read_text())
            run('oras', 'pull', '--output', str(staged), reference)
        else:
            oci_manifest = dev_fetch(origin, repository, reference, artifact, staged, oci_path)
        if sha256(oci_path) != reference.rsplit('@sha256:', 1)[1]:
            raise ValueError(f'{artifact} OCI manifest digest mismatch')
        validate_single(artifact, staged, oci_manifest, manifest_digest, manifest_bytes,
                        architecture, base_manifest)
        if destination.exists() or destination.is_symlink():
            raise ValueError(f'{destination} already exists; remove it before installing')
        if artifact != 'base' and destination.parent.exists():
            parent_info = destination.parent.lstat()
            if not stat.S_ISDIR(parent_info.st_mode):
                raise ValueError('layer directory must be a directory')
        destination.parent.mkdir(parents=True, exist_ok=True, mode=PRIVATE_DIRECTORY_MODE)
        seal_read_only(staged)
        staged.rename(destination)
    print(destination)


def main():
    try:
        pins_path = os.environ.get('GUEST_IMAGE_PINS_FILE') or PINS_FILE
        install(pins_path, os.environ.get('GUEST_IMAGE_ARTIFACT', 'base'),
                os.environ.get('GUEST_IMAGE_TRUST', 'release'))
    except (OSError, ValueError, KeyError, TypeError, StopIteration, json.JSONDecodeError,
            subprocess.CalledProcessError, urllib.error.URLError) as error:
        raise SystemExit(f'guest image install failed: {error}') from error


if __name__ == '__main__':
    main()
