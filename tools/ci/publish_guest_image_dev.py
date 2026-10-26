import hashlib
import http.client
import json
import os
import stat
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.ci import guest_image_media, guest_image_pins
from tools.ci.guest_image_registry import dev_registry, open_registry


DIST = Path(__file__).resolve().parents[2] / 'dist' / 'guest-images'
EMPTY_CONFIG = b'{}'
TITLE = 'org.opencontainers.image.title'
SHORT_SHA_LENGTH = 12
CHUNK_BYTES = 1024 * 1024
MANIFEST_LIMIT = 1024 * 1024


def digest(contents):
    return hashlib.sha256(contents).hexdigest()


def request(url, method, data=None, headers=None):
    outgoing = urllib.request.Request(url, data=data, headers=headers or {}, method=method)
    try:
        return open_registry(outgoing)
    except urllib.error.HTTPError as error:
        if method == 'HEAD' and error.code == 404:
            error.close()
            return None
        raise


def checked_location(origin, repository, location):
    resolved = urllib.parse.urljoin(origin, location)
    parsed = urllib.parse.urlsplit(resolved)
    trusted = urllib.parse.urlsplit(origin)
    if (parsed.scheme, parsed.netloc) != (trusted.scheme, trusted.netloc) or not parsed.path.startswith(
            f'/v2/{repository}/blobs/uploads/'):
        raise ValueError('registry returned an untrusted upload location')
    return resolved


def upload_blob(origin, repository, content, path=None):
    blob_digest = digest(content) if path is None else file_digest(path)
    blob_url = f'{origin}/v2/{repository}/blobs/sha256:{blob_digest}'
    existing = request(blob_url, 'HEAD')
    if existing is not None:
        existing.close()
        return blob_digest
    with request(f'{origin}/v2/{repository}/blobs/uploads/', 'POST', data=b'') as response:
        if response.status not in (202, 201):
            raise ValueError('registry refused blob upload')
        location = response.headers.get('Location')
    if not location:
        raise ValueError('registry omitted blob upload location')
    upload_url = checked_location(origin, repository, location)
    separator = '&' if urllib.parse.urlsplit(upload_url).query else '?'
    upload_url = f'{upload_url}{separator}digest=sha256:{blob_digest}'
    parsed = urllib.parse.urlsplit(upload_url)
    connection_type = (http.client.HTTPSConnection if parsed.scheme == 'https'
                       else http.client.HTTPConnection)
    connection = connection_type(parsed.netloc, timeout=1800)
    length = len(content) if path is None else path.stat().st_size
    try:
        connection.putrequest('PUT', parsed.path + '?' + parsed.query)
        connection.putheader('Content-Type', 'application/octet-stream')
        connection.putheader('Content-Length', str(length))
        connection.endheaders()
        if path is None:
            connection.send(content)
        else:
            with path.open('rb') as stream:
                while chunk := stream.read(CHUNK_BYTES):
                    connection.send(chunk)
        response = connection.getresponse()
        response.read()
        if response.status != 201 or response.getheader('Docker-Content-Digest') != f'sha256:{blob_digest}':
            raise ValueError('registry blob digest mismatch')
    finally:
        connection.close()
    return blob_digest


def file_digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def publish_artifact(origin, repository, architecture, artifact, image):
    types = guest_image_media.BASE_TYPES if artifact == 'base' else guest_image_media.LAYER_TYPES
    config_digest = upload_blob(origin, repository, EMPTY_CONFIG)
    layers = []
    for name, media_type in types.items():
        path = image / name
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size <= 0:
            raise ValueError(f'{path} must be a nonempty regular file')
        layer_digest = upload_blob(origin, repository, b'', path)
        layers.append({'mediaType': media_type, 'digest': f'sha256:{layer_digest}',
                       'size': info.st_size, 'annotations': {TITLE: name}})
    document = {'schemaVersion': 2, 'mediaType': guest_image_media.OCI_MANIFEST_TYPE,
                'artifactType': guest_image_media.ARTIFACT_TYPE,
                'config': {'mediaType': guest_image_media.OCI_EMPTY_TYPE,
                           'digest': f'sha256:{config_digest}', 'size': len(EMPTY_CONFIG)},
                'layers': layers}
    encoded = json.dumps(document, separators=(',', ':'), ensure_ascii=False).encode()
    manifest_digest = digest(encoded)
    tag = f'dev-{architecture}-{artifact}-{manifest_digest[:SHORT_SHA_LENGTH]}'
    url = f'{origin}/v2/{repository}/manifests/{tag}'
    with request(url, 'PUT', encoded, {'Content-Type': guest_image_media.OCI_MANIFEST_TYPE}) as response:
        resolved = response.headers.get('Docker-Content-Digest')
        if response.status != 201 or resolved != f'sha256:{manifest_digest}':
            raise ValueError('registry OCI manifest digest mismatch')
    guest_manifest = image / 'manifest.json'
    guest_size = guest_manifest.stat().st_size
    if not 0 < guest_size <= MANIFEST_LIMIT:
        raise ValueError('guest manifest size is invalid')
    registry_host = urllib.parse.urlsplit(origin).netloc
    reference_repository = f'{registry_host}/{repository}'
    reference = f'{reference_repository}@{resolved}'
    return guest_image_pins.format_record(architecture, artifact, reference,
                                          file_digest(guest_manifest), str(guest_size),
                                          reference_repository)


def publish(architecture, root=DIST):
    if architecture not in guest_image_pins.ARCHITECTURES:
        raise ValueError('GUEST_IMAGE_ARCH must name a supported architecture')
    origin, reference_repository = dev_registry()
    repository = reference_repository.partition('/')[2]
    for selected_architecture in guest_image_pins.ARCHITECTURES:
        image_root = root / selected_architecture
        if not image_root.is_dir():
            raise ValueError(f'guest image directory is missing: {image_root}')
    records = []
    for selected_architecture in guest_image_pins.ARCHITECTURES:
        image_root = root / selected_architecture
        for artifact in guest_image_pins.ARTIFACTS:
            image = image_root / 'base' if artifact == 'base' else image_root / 'layers' / artifact
            records.append(publish_artifact(origin, repository, selected_architecture, artifact, image))
    if len(records) != len(guest_image_pins.ARCHITECTURES) * len(guest_image_pins.ARTIFACTS):
        raise ValueError('incomplete guest image publish')
    converted = guest_image_pins.convert(''.join(records), guest_image_pins.ARCHITECTURES,
                                         reference_repository)
    output = root / architecture / 'dev-pins.txt'
    with tempfile.NamedTemporaryFile(mode='w', dir=output.parent, delete=False) as temporary:
        temporary.write(converted)
        temporary_path = Path(temporary.name)
    temporary_path.replace(output)
    return output


def main():
    try:
        architecture = os.environ.get('GUEST_IMAGE_ARCH')
        output = publish(architecture)
        print(output)
    except (OSError, ValueError, urllib.error.URLError, http.client.HTTPException) as error:
        raise SystemExit(f'guest image dev publish failed: {error}') from error


if __name__ == '__main__':
    main()
