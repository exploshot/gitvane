#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / 'tools' / 'ci'))
from tools.ci import guest_image_media as media
from tools.ci import guest_image_pins
from tools.ci.guest_image_registry import OCI_REPOSITORY
from tools.ci.guest_licence_coverage import uncovered
from verify_guest_release_index import verify


REBUILT_LAYER = 'claude-code'
SETTINGS_LAYER = 'antigravity'
SETTINGS_SUFFIX = '-antigravity-settings.json'
SETTINGS_NAME = 'settings.json'
STORE_FILE = re.compile(r'^-\S+\s.*\sroot/nix/store/([a-z0-9]{32}-[^/]+)$')
COPIED = tuple(name for name in guest_image_pins.ARTIFACTS if name != REBUILT_LAYER)
TOKEN_VARIABLE = 'GUEST_SOURCE_TOKEN'
TOKEN_USER = 'x-access-token'
SOURCE_EPOCH = 1
RELEASE_TAG = 'release'
SOURCES_TAG = 'sources'
SOURCES_FILE = 'gitvane-guest-sources.tar'
COMPONENTS_FILE = 'components.txt'
STORE_ENTRY = re.compile(r'^root/nix/store/[a-z0-9]{32}-([^/]+)$')
HASH_CHUNK_BYTES = 1024 * 1024


def file_digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read_present_pins(text):
    pins = {}
    repositories = set()
    for line in text.splitlines():
        key, _, value = line.partition('=')
        architecture, _, artifact = key.partition('/')
        reference, manifest_digest, manifest_bytes = value.split(' ')
        repository, separator, digest = reference.partition('@sha256:')
        if not separator or (architecture, artifact) in pins:
            raise ValueError(f'malformed or repeated pin: {key}')
        repositories.add(repository)
        pins[architecture, artifact] = (digest, manifest_digest, int(manifest_bytes))
    expected = {(architecture, artifact) for architecture in guest_image_pins.ARCHITECTURES
                for artifact in guest_image_pins.ARTIFACTS}
    if set(pins) != expected or len(repositories) != 1:
        raise ValueError('present pins do not name every artifact of one package')
    return repositories.pop(), pins


class Oras:
    def __init__(self, token):
        self.token = token

    def read(self, *arguments):
        credentials = ['--username', TOKEN_USER, '--password-stdin'] if self.token else []
        subprocess.run(['oras', *arguments, *credentials], input=self.token.encode(), check=True)

    def manifest(self, reference, output):
        self.read('manifest', 'fetch', '--output', str(output), reference)

    def blob(self, repository, digest, output):
        self.read('blob', 'fetch', '--output', str(output), f'{repository}@sha256:{digest}')

    def push(self, layout, tag, directory, artifact_type, files):
        subprocess.run(['oras', 'push', '--oci-layout', '--image-spec', 'v1.1', '--artifact-type',
                        artifact_type, f'{layout}:{tag}',
                        *[f'{name}:{kind}' for name, kind in files]], cwd=directory, check=True)
        return self.output('resolve', '--oci-layout', f'{layout}:{tag}').strip()

    def index(self, layout, tags):
        self.output('manifest', 'index', 'create', '--oci-layout', f'{layout}:{RELEASE_TAG}', *tags)
        return self.output('manifest', 'fetch', '--oci-layout', f'{layout}:{RELEASE_TAG}')

    def output(self, *arguments):
        return subprocess.run(['oras', *arguments], check=True, capture_output=True, text=True).stdout


def copy_artifact(oras, repository, artifact, pin, directory):
    oci_digest, manifest_digest, manifest_bytes = pin
    types = media.BASE_TYPES if artifact == 'base' else media.LAYER_TYPES
    directory.mkdir(parents=True)
    document_path = directory.with_name(f'{artifact}.oci.json')
    oras.manifest(f'{repository}@sha256:{oci_digest}', document_path)
    if file_digest(document_path) != oci_digest:
        raise ValueError(f'{artifact}: manifest differs from the pin')
    layers = json.loads(document_path.read_text())['layers']
    titles = [layer['annotations']['org.opencontainers.image.title'] for layer in layers]
    if sorted(titles) != sorted(types):
        raise ValueError(f'{artifact}: unexpected files {titles}')
    for title, layer in zip(titles, layers):
        algorithm, _, digest = layer['digest'].partition(':')
        if algorithm != 'sha256' or layer['mediaType'] != types[title]:
            raise ValueError(f'{artifact}/{title}: unexpected descriptor')
        path = directory / title
        oras.blob(repository, digest, path)
        if path.stat().st_size != layer['size'] or file_digest(path) != digest:
            raise ValueError(f'{artifact}/{title}: content differs from its digest')
    manifest = directory / 'manifest.json'
    if manifest.stat().st_size != manifest_bytes or file_digest(manifest) != manifest_digest:
        raise ValueError(f'{artifact}: guest manifest differs from the pin')


def store_names(image):
    listing = subprocess.run(['unsquashfs', '-l', '-d', 'root', str(image)], check=True,
                             capture_output=True, text=True).stdout
    return {match.group(1) for match in map(STORE_ENTRY.match, listing.splitlines()) if match}


def build_launcher(architecture, directory, notices):
    directory.mkdir(parents=True)
    subprocess.run([sys.executable, str(ROOT / 'nix' / 'guest-claude-layer.py'), architecture,
                    str(directory), str(SOURCE_EPOCH), str(notices)], check=True)
    shutil.rmtree(directory / 'root')
    manifest = json.loads((directory / 'manifest.json').read_text())
    size = manifest['uncompressedBytes']
    if manifest['shippedBytes'] > size:
        raise ValueError('the launcher layer is larger packed than unpacked, GitVane refuses that')
    report = {'arch': architecture, 'uncompressedBytes': size,
              'shippedBytes': manifest['shippedBytes'],
              'topContributors': [{'storePath': 'bin/claude', 'narBytes': size,
                                   'closureBytes': size}]}
    (directory / 'size-report.json').write_text(json.dumps(report, sort_keys=True, indent=2) + '\n')
    return manifest


def squash(root, image):
    environment = {key: value for key, value in os.environ.items() if key != 'SOURCE_DATE_EPOCH'}
    subprocess.run(['mksquashfs', str(root), str(image), '-noappend', '-comp', 'xz', '-all-root',
                    '-no-xattrs', '-all-time', str(SOURCE_EPOCH), '-mkfs-time', str(SOURCE_EPOCH),
                    '-quiet'], check=True, env=environment)


def move_settings_into_directory(root):
    found = list((root / 'nix' / 'store').glob(f'*{SETTINGS_SUFFIX}'))
    if len(found) != 1:
        raise ValueError(f'the Antigravity layer must hold one settings entry, not {len(found)}')
    settings = found[0]
    if settings.is_dir():
        return 0
    content = settings.read_bytes()
    settings.unlink()
    settings.mkdir()
    (settings / SETTINGS_NAME).write_bytes(content)
    (settings / SETTINGS_NAME).chmod(0o444)
    settings.chmod(0o555)
    reference = f'/nix/store/{settings.name}'.encode()
    launchers = [path for path in (root / 'nix' / 'store').glob('*/bin/agy')
                 if reference in path.read_bytes()]
    if len(launchers) != 1:
        raise ValueError('the Antigravity launcher must read the settings entry once')
    launcher = launchers[0]
    script = launcher.read_bytes()
    if script.count(reference) != 1:
        raise ValueError('the Antigravity launcher must read the settings entry once')
    mode = launcher.stat().st_mode
    launcher.chmod(mode | 0o200)
    launcher.write_bytes(script.replace(reference, reference + f'/{SETTINGS_NAME}'.encode()))
    launcher.chmod(mode)
    return len(SETTINGS_NAME) + 1


def rebuild_antigravity(directory):
    root = directory / 'root'
    image = directory / 'layer.squashfs'
    subprocess.run(['unsquashfs', '-n', '-d', str(root), str(image)], check=True, capture_output=True)
    added = move_settings_into_directory(root)
    manifest = json.loads((directory / 'manifest.json').read_text())
    if added:
        squash(root, image)
        manifest.update(sha256=file_digest(image), shippedBytes=image.stat().st_size,
                        uncompressedBytes=manifest['uncompressedBytes'] + added)
        (directory / 'manifest.json').write_text(
            json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n')
    files = sorted(path.name for path in (root / 'nix' / 'store').iterdir() if not path.is_dir())
    if files:
        raise ValueError(f'the layer still holds store files: {", ".join(files)}')
    shutil.rmtree(root)
    return manifest


def store_files(image):
    listing = subprocess.run(['unsquashfs', '-ll', '-d', 'root', str(image)], check=True,
                             capture_output=True, text=True).stdout
    return sorted(match.group(1) for match in map(STORE_FILE.match, listing.splitlines()) if match)


def locked_revision(lock_text):
    nodes = json.loads(lock_text)['nodes']
    return nodes[nodes['root']['inputs']['nixpkgs']]['locked']['rev']


def rewrite_base(path, launcher, revision):
    manifest = json.loads(path.read_text())
    if manifest['nixpkgsRevision'] != revision:
        raise ValueError('the sources are of another nixpkgs revision than the base image')
    entry = {key: value for key, value in launcher.items() if key != 'packages'}
    names = [layer['name'] for layer in manifest['layers']]
    if names.count(entry['name']) != 1:
        raise ValueError(f'base manifest must name {entry["name"]} once: {names}')
    manifest['layers'][names.index(entry['name'])] = entry
    path.write_text(json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n')


def repack(oras, pins_text, sources, output, destination, notices, revision):
    repository, pins = read_present_pins(pins_text)
    components = (sources / COMPONENTS_FILE).read_text().split()
    layout = output / 'layout'
    records = []
    tags = []
    missing = set()
    for architecture in guest_image_pins.ARCHITECTURES:
        work = output / 'work' / architecture
        for artifact in COPIED:
            copy_artifact(oras, repository, artifact, pins[architecture, artifact], work / artifact)
            disk = 'rootfs.squashfs' if artifact == 'base' else 'layer.squashfs'
            missing.update(uncovered(store_names(work / artifact / disk), components))
            if artifact not in ('base', SETTINGS_LAYER):
                loose = store_files(work / artifact / disk)
                if loose:
                    raise ValueError(f'{artifact}: the runtime mount cannot bind store files: '
                                     f'{", ".join(loose)}')
        rewrite_base(work / 'base' / 'manifest.json', rebuild_antigravity(work / SETTINGS_LAYER),
                     revision)
        rewrite_base(work / 'base' / 'manifest.json',
                     build_launcher(architecture, work / REBUILT_LAYER, notices), revision)
        for artifact in guest_image_pins.ARTIFACTS:
            directory = work / artifact
            types = media.BASE_TYPES if artifact == 'base' else media.LAYER_TYPES
            shutil.copyfile(sources / media.LICENCE_FILE, directory / media.LICENCE_FILE)
            tag = f'{architecture}-{artifact}'
            digest = oras.push(layout, tag, directory, media.ARTIFACT_TYPE,
                               [*types.items(), (media.LICENCE_FILE, media.LICENCE_TYPE)])
            manifest = directory / 'manifest.json'
            records.append(guest_image_pins.format_record(
                architecture, artifact, f'{destination}@{digest}', file_digest(manifest),
                str(manifest.stat().st_size), repository=destination))
            tags.append(tag)
    if missing:
        raise ValueError(f'no licence text collected for: {", ".join(sorted(missing))}')
    index = oras.index(layout, tags)
    shutil.copyfile(sources / SOURCES_FILE, output / 'work' / SOURCES_FILE)
    oras.push(layout, SOURCES_TAG, output / 'work', media.SOURCES_ARTIFACT_TYPE,
              [(SOURCES_FILE, media.SOURCES_TYPE)])
    record_text = ''.join(records)
    (output / 'release-index.json').write_text(index)
    (output / 'pins.txt').write_text(record_text)
    (output / 'guest_image_pins.txt').write_text(
        guest_image_pins.convert(record_text, repository=destination))
    shutil.rmtree(output / 'work')
    return record_text, index


def main():
    parser = argparse.ArgumentParser(description='repack the guest image for the public package')
    parser.add_argument('--pins', type=Path, required=True)
    parser.add_argument('--sources', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    arguments = parser.parse_args()
    try:
        records, index = repack(
            Oras(os.environ.get(TOKEN_VARIABLE, '')), arguments.pins.read_text(),
            arguments.sources, arguments.output, OCI_REPOSITORY,
            ROOT / 'docs' / 'guest-image-licenses.md',
            locked_revision((ROOT / 'flake.lock').read_text()))
        verify(records, index)
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f'guest image repack failed: {error}') from error


if __name__ == '__main__':
    main()
