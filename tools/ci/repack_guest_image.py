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
WRAPPED_FILES = {
    'antigravity': ('antigravity-settings.json', 'settings.json', 'bin/agy'),
    'nix-builder': ('guest-layer-build.py', 'guest-layer-build.py', 'bin/gitvane-layer-build'),
}
IMAGE_DEFINITION = ROOT / 'nix' / 'agent-guest-image.nix'
GUEST_EGRESS = ROOT / 'nix' / 'guest-egress.py'
CERTIFICATE_LIFETIMES = (b'-days 365 -subj /CN=gitvane-egress',
                         b'-days 36500 -subj /CN=gitvane-egress')
STEP_FUNCTION = re.compile(r"\nstep\(\) \{[^\n]*\}\n")
BIND_HELPER = re.compile(r'\n(    bind_store_path\(\) \{\n.*?\n    \}\n)', re.DOTALL)
INLINE_BINDING = re.compile(
    r'\n([ \t]*)target=/nix/store/\$\{storePath##\*/\}\n'
    r'\1if \[ ! -e "\$target" \]; then\n'
    r'[ \t]*(\S+)/mkdir -p "\$target"\n'
    r'[ \t]*\2/mount --bind "\$storePath" "\$target"\n'
    r'[ \t]*\2/mount -o remount,bind,(\S+) "\$target"\n'
    r'\1fi(?=\n)')
USER_DIRECTORIES = '[ -d "$storePath" ] || continue'
USER_ENTRIES = '[ -d "$storePath" ] || [ -f "$storePath" ] || continue'
STORE_FILE = re.compile(r'^[-l]\S+\s.*\sroot/nix/store/([a-z0-9]{32}-[^/ ]+)(?: -> .*)?$')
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
    directory.mkdir(parents=True)
    document_path = directory.with_name(f'{artifact}.oci.json')
    oras.manifest(f'{repository}@sha256:{oci_digest}', document_path)
    if file_digest(document_path) != oci_digest:
        raise ValueError(f'{artifact}: manifest differs from the pin')
    document = json.loads(document_path.read_text())
    types = media.expected_types(artifact, document)
    layers = document['layers']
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


def move_file_into_directory(root, stored, name, reader):
    store = root / 'nix' / 'store'
    found = list(store.glob(f'*-{stored}'))
    if len(found) != 1:
        raise ValueError(f'the layer must hold {stored} once, not {len(found)} times')
    entry = found[0]
    if entry.is_dir():
        return 0
    content = entry.read_bytes()
    entry.unlink()
    entry.mkdir()
    (entry / name).write_bytes(content)
    (entry / name).chmod(0o444)
    entry.chmod(0o555)
    reference = f'/nix/store/{entry.name}'.encode()
    readers = [path for path in store.glob(f'*/{reader}') if reference in path.read_bytes()]
    if len(readers) != 1 or readers[0].read_bytes().count(reference) != 1:
        raise ValueError(f'{reader} must read {stored} once')
    script = readers[0]
    mode = script.stat().st_mode
    script.chmod(mode | 0o200)
    script.write_bytes(script.read_bytes().replace(reference, reference + f'/{name}'.encode()))
    script.chmod(mode)
    return len(name) + 1


def rebuild_layer(directory, artifact):
    root = directory / 'root'
    image = directory / 'layer.squashfs'
    subprocess.run(['unsquashfs', '-n', '-d', str(root), str(image)], check=True, capture_output=True)
    added = move_file_into_directory(root, *WRAPPED_FILES[artifact])
    manifest = json.loads((directory / 'manifest.json').read_text())
    if added:
        squash(root, image)
        manifest.update(sha256=file_digest(image), shippedBytes=image.stat().st_size,
                        uncompressedBytes=manifest['uncompressedBytes'] + added)
        (directory / 'manifest.json').write_text(
            json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n')
        report_path = directory / 'size-report.json'
        report = json.loads(report_path.read_text())
        report.update(uncompressedBytes=manifest['uncompressedBytes'],
                      shippedBytes=manifest['shippedBytes'])
        report_path.write_text(json.dumps(report, sort_keys=True, indent=2) + '\n')
    files = sorted(path.name for path in (root / 'nix' / 'store').iterdir()
                   if path.is_symlink() or not path.is_dir())
    if files:
        raise ValueError(f'{artifact}: the layer still holds store files: {", ".join(files)}')
    discard(root)
    return manifest


def discard(root):
    for folder in (path for path in root.rglob('*') if path.is_dir() and not path.is_symlink()):
        folder.chmod(0o755)
    shutil.rmtree(root)


def lasting_certificates(script):
    short, long = CERTIFICATE_LIFETIMES
    found = script.count(short), script.count(long)
    if found not in ((2, 0), (0, 2)):
        raise ValueError(f'the init script must make its two certificates, not {found}')
    return script.replace(short, long)


def bind_store_files(script):
    text = script.decode()
    definition = BIND_HELPER.search(IMAGE_DEFINITION.read_text(encoding='utf-8'))
    tools = INLINE_BINDING.search(text) or re.search(r'(\S+)/mkdir -p ', text)
    if definition is None or tools is None:
        raise ValueError('the runtime mount or its definition has no store binding')
    busybox = tools.group(2 if tools.re is INLINE_BINDING else 1)
    helper = ''.join(line[4:] for line in definition.group(1).splitlines(keepends=True))
    helper = helper.replace("''${", '${').replace('${busybox}/bin', busybox)
    if helper in text:
        return script
    step = STEP_FUNCTION.search(text)
    if step is None or text.count(USER_DIRECTORIES) != 1 or 'bind_store_path' in text:
        raise ValueError('the runtime mount is not the one this repacker can change')
    text = text[:step.end()] + helper + text[step.end():]
    text, bindings = INLINE_BINDING.subn(r'\n\1bind_store_path "$storePath" \3', text)
    if bindings < 2:
        raise ValueError(f'the runtime mount must bind its layers, not {bindings} times')
    return text.replace(USER_DIRECTORIES, USER_ENTRIES).encode()


def rewrite_file(path, change):
    content = path.read_bytes()
    changed = change(content)
    mode = path.stat().st_mode
    path.chmod(mode | 0o200)
    path.write_bytes(changed)
    path.chmod(mode)
    return len(changed) - len(content)


def patch_base(directory):
    root = directory / 'root'
    image = directory / 'rootfs.squashfs'
    subprocess.run(['unsquashfs', '-n', '-d', str(root), str(image)], check=True, capture_output=True)
    scripts = root / 'etc' / 'gitvane'
    added = sum((rewrite_file(scripts / 'egress.py', lambda _: GUEST_EGRESS.read_bytes()),
                 rewrite_file(scripts / 'runtime-mount', bind_store_files),
                 rewrite_file(root / 'init', lasting_certificates)))
    squash(root, image)
    discard(root)
    path = directory / 'manifest.json'
    manifest = json.loads(path.read_text())
    manifest.update(rootfsSha256=file_digest(image), rootfsShippedBytes=image.stat().st_size,
                    rootfsUncompressedBytes=manifest['rootfsUncompressedBytes'] + added)
    path.write_text(json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n')
    report_path = directory / 'size-report.json'
    report = json.loads(report_path.read_text())
    report.update(rootfsBytes=manifest['rootfsUncompressedBytes'],
                  shippedBytes=manifest['rootfsShippedBytes'])
    report_path.write_text(json.dumps(report, sort_keys=True, indent=2) + '\n')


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
            if artifact != 'base' and artifact not in WRAPPED_FILES:
                loose = store_files(work / artifact / disk)
                if loose:
                    raise ValueError(f'{artifact}: the runtime mount cannot bind store files: '
                                     f'{", ".join(loose)}')
        patch_base(work / 'base')
        for artifact in WRAPPED_FILES:
            rewrite_base(work / 'base' / 'manifest.json',
                         rebuild_layer(work / artifact, artifact), revision)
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
