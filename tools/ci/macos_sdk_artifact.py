#!/usr/bin/env python3
import argparse
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import tempfile
import subprocess
import tarfile
import urllib.error
import urllib.parse
import urllib.request


MANIFEST_TYPE = 'application/vnd.oci.image.manifest.v1+json'
EMPTY_CONFIG_TYPE = 'application/vnd.oci.empty.v1+json'
EMPTY_CONFIG = b'{}'
LAYER_TYPE = 'application/vnd.gitvane.directory.v1.tar'
REGISTRY_VARIABLE = 'GUEST_IMAGE_DEV_REGISTRY'
DIGEST = re.compile(r'^sha256:[0-9a-f]{64}$')
REFERENCE = re.compile(r'^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$')
REPOSITORY = re.compile(r'^[a-z0-9]+(?:[._-][a-z0-9]+)*$')


def sha256(data):
    return 'sha256:' + hashlib.sha256(data).hexdigest()


def checked_digest(value):
    if not DIGEST.fullmatch(value):
        raise ValueError(f'invalid or pending artifact digest: {value}')
    return value


def request(url, method='GET', body=None, content_type=None):
    headers = {}
    if content_type:
        headers['Content-Type'] = content_type
    if method == 'GET':
        headers['Accept'] = MANIFEST_TYPE
    call = urllib.request.Request(url, data=body, headers=headers, method=method)
    try:
        with urllib.request.urlopen(call, timeout=120) as response:
            return response.read(), response.headers
    except urllib.error.HTTPError as error:
        with error:
            raise RuntimeError(f'registry {method} failed: HTTP {error.code} {url}') from error


def registry_url(registry, repository, suffix):
    if not REPOSITORY.fullmatch(repository):
        raise ValueError('invalid OCI repository')
    parsed = urllib.parse.urlparse(registry)
    if parsed.scheme not in ('http', 'https') or not parsed.netloc or parsed.path not in ('', '/'):
        raise ValueError('invalid registry URL')
    return f'{registry.rstrip("/")}/v2/{repository}/{suffix}'


def upload_blob(registry, repository, data):
    digest = sha256(data)
    url = registry_url(registry, repository, f'blobs/{digest}')
    try:
        request(url, 'HEAD')
        return digest
    except RuntimeError as error:
        if 'HTTP 404' not in str(error):
            raise
    _, headers = request(registry_url(registry, repository, 'blobs/uploads/'), 'POST', b'')
    location = headers.get('Location')
    if not location:
        raise RuntimeError('registry omitted upload location')
    upload = urllib.parse.urljoin(registry + '/', location)
    separator = '&' if '?' in upload else '?'
    request(f'{upload}{separator}digest={urllib.parse.quote(digest)}', 'PUT', data, 'application/octet-stream')
    return digest


def archive_directory(directory):
    directory = Path(directory)
    if not directory.is_dir():
        raise ValueError(f'not a directory: {directory}')
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode='w') as archive:
        for path in sorted(directory.rglob('*')):
            name = path.relative_to(directory).as_posix()
            info = archive.gettarinfo(str(path), arcname=name)
            info.uid = info.gid = 0
            info.uname = info.gname = ''
            info.mtime = 0
            if info.isfile():
                with path.open('rb') as source:
                    archive.addfile(info, source)
            else:
                archive.addfile(info)
    return stream.getvalue()


def publish(registry, repository, tag, directory):
    if not REFERENCE.fullmatch(tag):
        raise ValueError('invalid OCI tag')
    layer = archive_directory(directory)
    config_digest = upload_blob(registry, repository, EMPTY_CONFIG)
    layer_digest = upload_blob(registry, repository, layer)
    manifest = {
        'schemaVersion': 2,
        'mediaType': MANIFEST_TYPE,
        'artifactType': LAYER_TYPE,
        'config': {'mediaType': EMPTY_CONFIG_TYPE, 'digest': config_digest,
                   'size': len(EMPTY_CONFIG)},
        'layers': [{'mediaType': LAYER_TYPE, 'digest': layer_digest, 'size': len(layer)}],
    }
    body = json.dumps(manifest, sort_keys=True, separators=(',', ':')).encode()
    digest = sha256(body)
    request(registry_url(registry, repository, f'manifests/{tag}'), 'PUT', body, MANIFEST_TYPE)
    received, _ = request(registry_url(registry, repository, f'manifests/{digest}'))
    if sha256(received) != digest:
        raise ValueError('registry returned a different manifest digest')
    return digest


def blob(registry, repository, descriptor):
    digest = checked_digest(descriptor['digest'])
    data, _ = request(registry_url(registry, repository, f'blobs/{digest}'))
    if sha256(data) != digest or len(data) != descriptor['size']:
        raise ValueError(f'blob digest or size mismatch: {digest}')
    return data


def extract_archive(data, destination):
    destination = Path(destination)
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.is_symlink() or (destination.exists() and
                                    (not destination.is_dir() or any(destination.iterdir()))):
        raise ValueError('artifact destination must be empty')
    with tempfile.TemporaryDirectory(prefix=f'.{destination.name}.', dir=destination.parent) as temporary:
        staging = Path(temporary)
        with tarfile.open(fileobj=io.BytesIO(data), mode='r:') as archive:
            members = archive.getmembers()
            names = set()
            symlinks = set()
            for member in members:
                path = PurePosixPath(member.name)
                if (path.is_absolute() or '..' in path.parts or not path.parts or
                        path.as_posix() != member.name or member.name in names):
                    raise ValueError('unsafe artifact archive path')
                if not (member.isfile() or member.isdir() or member.issym()):
                    raise ValueError('unsupported artifact archive entry')
                if member.issym():
                    link = PurePosixPath(member.linkname)
                    if not member.linkname or link.is_absolute():
                        raise ValueError('unsafe artifact symlink')
                    parts = list(path.parts[:-1])
                    for part in link.parts:
                        if part == '..':
                            if not parts:
                                raise ValueError('unsafe artifact symlink')
                            parts.pop()
                        elif part != '.':
                            parts.append(part)
                    symlinks.add(member.name)
                names.add(member.name)
            for member in members:
                if any(parent.as_posix() in symlinks for parent in PurePosixPath(member.name).parents):
                    raise ValueError('artifact entry beneath symlink')
            for member in members:
                target = staging / member.name
                target.parent.mkdir(parents=True, exist_ok=True)
                if member.isdir():
                    target.mkdir(exist_ok=True)
                elif member.issym():
                    target.symlink_to(member.linkname)
                else:
                    source = archive.extractfile(member)
                    if source is None:
                        raise ValueError('missing artifact file body')
                    with target.open('wb') as output:
                        output.write(source.read())
                    target.chmod(member.mode & 0o777)
        for name in symlinks:
            if not (staging / name).resolve().is_relative_to(staging.resolve()):
                raise ValueError('unsafe artifact symlink')
        os.replace(staging, destination)


def fetch(registry, repository, reference, destination):
    if reference.startswith('sha256:') or reference == 'sha256:pending':
        checked_digest(reference)
    elif not REFERENCE.fullmatch(reference):
        raise ValueError('invalid OCI reference')
    body, headers = request(registry_url(registry, repository, f'manifests/{reference}'))
    if reference.startswith('sha256:') and sha256(body) != reference:
        raise ValueError('manifest digest mismatch')
    header_digest = headers.get('Docker-Content-Digest')
    if header_digest is None or checked_digest(header_digest) != sha256(body):
        raise ValueError('registry manifest digest mismatch')
    manifest = json.loads(body)
    if (manifest.get('schemaVersion') != 2 or manifest.get('mediaType') != MANIFEST_TYPE
            or manifest.get('artifactType') != LAYER_TYPE):
        raise ValueError('unexpected artifact manifest type')
    config = manifest.get('config')
    if not isinstance(config, dict) or config.get('mediaType') != EMPTY_CONFIG_TYPE:
        raise ValueError('unexpected artifact config type')
    if blob(registry, repository, config) != EMPTY_CONFIG:
        raise ValueError('unexpected artifact config')
    layers = manifest.get('layers')
    if (not isinstance(layers, list) or len(layers) != 1
            or not isinstance(layers[0], dict) or layers[0].get('mediaType') != LAYER_TYPE):
        raise ValueError('artifact must have one directory layer')
    extract_archive(blob(registry, repository, layers[0]), destination)
    return sha256(body)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--registry', default=os.environ.get(REGISTRY_VARIABLE))
    command = parser.add_subparsers(dest='command', required=True)
    publish_parser = command.add_parser('publish')
    publish_parser.add_argument('--repository', default='gitvane-macos-sdk')
    publish_parser.add_argument('--tag')
    publish_parser.add_argument('--directory')
    publish_parser.add_argument('--sdk', action='store_true')
    fetch_parser = command.add_parser('fetch')
    fetch_parser.add_argument('--repository', default='gitvane-macos-sdk')
    references = fetch_parser.add_mutually_exclusive_group(required=True)
    references.add_argument('--digest')
    references.add_argument('--tag')
    fetch_parser.add_argument('--directory', required=True)
    args = parser.parse_args()
    if not args.registry:
        parser.error(f'set {REGISTRY_VARIABLE} or pass --registry')
    if args.command == 'publish':
        if args.sdk:
            if args.directory or args.tag:
                parser.error('--sdk selects the local SDK and version automatically')
            directory = subprocess.check_output(['xcrun', '--sdk', 'macosx', '--show-sdk-path'], text=True).strip()
            version = subprocess.check_output(['xcrun', '--sdk', 'macosx', '--show-sdk-version'], text=True).strip()
            tag = version
        else:
            if not args.directory or not args.tag:
                parser.error('publish requires --directory and --tag')
            directory, tag = args.directory, args.tag
        print(publish(args.registry, args.repository, tag, directory))
    else:
        print(fetch(args.registry, args.repository, args.digest or args.tag, args.directory))


if __name__ == '__main__':
    main()
