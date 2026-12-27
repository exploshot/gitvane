import hashlib
import json
import pathlib
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = pathlib.Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT))
from tools.ci import guest_image_media as media
from tools.ci import guest_image_pins
from tools.ci import repack_guest_image as repack

OLD = 'ghcr.io/owner/old'
NEW = 'ghcr.io/owner/new'
REVISION = 'locked'


def sha(content):
    return hashlib.sha256(content).hexdigest()


class Registry:
    def __init__(self):
        self.contents = {}
        self.fetched = []
        self.pushed = {}
        self.pins = []
        for architecture in guest_image_pins.ARCHITECTURES:
            for artifact in guest_image_pins.ARTIFACTS:
                self.add(architecture, artifact)

    def add(self, architecture, artifact):
        types = media.BASE_TYPES if artifact == 'base' else media.LAYER_TYPES
        files = {name: f'{architecture} {artifact} {name}'.encode() for name in types}
        if artifact == 'base':
            layers = [{'name': name} for name in ('claude-code', 'codex', 'antigravity', 'nix-builder')]
            files['manifest.json'] = json.dumps(
                {'arch': architecture, 'layers': layers, 'nixpkgsRevision': REVISION}).encode()
        types = {**types, media.LICENCE_FILE: media.LICENCE_TYPE}
        files[media.LICENCE_FILE] = f'{architecture} {artifact} licences'.encode()
        for content in files.values():
            self.contents[sha(content)] = content
        document = json.dumps({'layers': [
            {'mediaType': types[name], 'digest': f'sha256:{sha(content)}', 'size': len(content),
             'annotations': {'org.opencontainers.image.title': name}}
            for name, content in files.items()]}).encode()
        self.contents[sha(document)] = document
        manifest = files['manifest.json']
        self.pins.append(f'{architecture}/{artifact}={OLD}@sha256:{sha(document)} '
                         f'{sha(manifest)} {len(manifest)}\n')

    def manifest(self, reference, output):
        self.fetched.append(reference.rsplit(':', 1)[1])
        output.write_bytes(self.contents[reference.rsplit(':', 1)[1]])

    def blob(self, repository, digest, output):
        self.fetched.append(digest)
        output.write_bytes(self.contents[digest])

    def push(self, layout, tag, directory, artifact_type, files):
        self.pushed[tag] = {name: (directory / name).read_bytes() for name, _ in files}
        return f'sha256:{sha(tag.encode())}'

    def index(self, layout, tags):
        return json.dumps(tags)


def launcher(architecture, directory, notices):
    directory.mkdir(parents=True)
    for name in media.LAYER_TYPES:
        (directory / name).write_text(f'new {architecture} {name}')
    return {'name': 'claude-code', 'sha256': architecture, 'packages': ['script']}


def rebuilt_layer(directory, artifact):
    return {'name': artifact, 'sha256': 'rebuilt'}


INLINE = ('  target=/nix/store/${{storePath##*/}}\n'
          '  if [ ! -e "$target" ]; then\n'
          '    /store/bin/mkdir -p "$target"\n'
          '    /store/bin/mount --bind "$storePath" "$target"\n'
          '    /store/bin/mount -o remount,bind,{options} "$target"\n'
          '  fi\n')


class RepackGuestImageTest(unittest.TestCase):
    def run_repack(self, registry, names=frozenset({'glibc-2.42'}), components='glibc-2.42\nmusl-1.2\n',
                   revision=REVISION, loose=()):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            sources = root / 'sources'
            sources.mkdir()
            (sources / repack.COMPONENTS_FILE).write_text(components)
            (sources / media.LICENCE_FILE).write_bytes(b'texts')
            (sources / repack.SOURCES_FILE).write_bytes(b'sources')
            with patch.object(repack, 'store_names', return_value=set(names)), \
                    patch.object(repack, 'store_files', return_value=list(loose)), \
                    patch.object(repack, 'patch_base', lambda directory: None), \
                    patch.object(repack, 'rebuild_layer', rebuilt_layer), \
                    patch.object(repack, 'build_launcher', launcher):
                repack.repack(registry, ''.join(registry.pins), sources, root / 'out', NEW, root, revision)
            return (root / 'out' / 'guest_image_pins.txt').read_text()

    def test_only_the_named_artifacts_leave_the_old_package(self):
        registry = Registry()
        old = [line for line in registry.pins if '/claude-code=' in line]
        self.assertEqual(len(old), 2)
        pins = self.run_repack(registry)
        self.assertGreaterEqual(len(registry.fetched), 30)
        for line in old:
            self.assertNotIn(line.split('@sha256:')[1].split()[0], registry.fetched)
        self.assertEqual(len(pins.splitlines()), 12)
        self.assertNotIn(OLD, pins)
        self.assertEqual(len(registry.pushed), 13)
        artifacts = {tag: files for tag, files in registry.pushed.items() if tag != 'sources'}
        self.assertEqual(len(artifacts), 12)
        self.assertEqual({files[media.LICENCE_FILE] for files in artifacts.values()}, {b'texts'})
        base = json.loads(artifacts['x86_64-linux-base']['manifest.json'])
        self.assertEqual(base['layers'][0], {'name': 'claude-code', 'sha256': 'x86_64-linux'})
        self.assertEqual(base['layers'][2:], [{'name': name, 'sha256': 'rebuilt'}
                                              for name in ('antigravity', 'nix-builder')])

    def test_a_store_file_in_another_layer_stops_the_repack(self):
        with self.assertRaisesRegex(ValueError, 'cannot bind store files: aaa-hook.sh'):
            self.run_repack(Registry(), loose=['aaa-hook.sh'])

    def test_a_store_file_becomes_a_directory_its_reader_reads(self):
        self.assertGreaterEqual(len(repack.WRAPPED_FILES), 2)
        for stored, name, reader in repack.WRAPPED_FILES.values():
            with tempfile.TemporaryDirectory() as temporary:
                root = pathlib.Path(temporary)
                store = root / 'nix' / 'store'
                script = store / 'bbb-package' / reader
                script.parent.mkdir(parents=True)
                entry = store / f'aaa-{stored}'
                entry.write_text('{}')
                script.write_text(f'read /nix/store/aaa-{stored} > out\n')
                script.chmod(0o555)
                added = repack.move_file_into_directory(root, stored, name, reader)
                self.assertEqual((entry / name).read_text(), '{}')
                self.assertEqual(script.read_text(), f'read /nix/store/aaa-{stored}/{name} > out\n')
                self.assertEqual(added, len(name) + 1)
                self.assertEqual(script.stat().st_mode & 0o777, 0o555)
                self.assertEqual(repack.move_file_into_directory(root, stored, name, reader), 0)
                entry.rename(store / 'other')
                with self.assertRaisesRegex(ValueError, 'once, not 0 times'):
                    repack.move_file_into_directory(root, stored, name, reader)
                (store / 'other').rename(entry)
                entry.chmod(0o755)

    def test_the_published_runtime_mount_gets_the_store_binding_of_the_image_definition(self):
        definition = (ROOT / 'nix' / 'agent-guest-image.nix').read_text().replace("''${", '${')
        published = ('#!/store/bin/sh\n'
                     'step() { stage="$1"; }\n'
                     'for storePath in "$layer"/nix/store/*; do\n'
                     + INLINE.format(options='ro') + 'done\n'
                     'for storePath in "$user"/nix/store/*; do\n'
                     '  [ -d "$storePath" ] || continue\n'
                     + INLINE.format(options='ro,nosuid,nodev') + 'done\n').encode()
        patched = repack.bind_store_files(published).decode()
        helper = patched[patched.index('bind_store_path() {'):patched.index('for storePath')]
        source = definition[definition.index('bind_store_path() {'):definition.index('scratchMagic=')]
        self.assertEqual([line.strip() for line in helper.splitlines()],
                         [line.strip().replace('${busybox}/bin', '/store/bin')
                          for line in source.splitlines() if line.strip()])
        self.assertIn('  bind_store_path "$storePath" ro\ndone', patched)
        self.assertIn('[ -f "$storePath" ] || continue\n  bind_store_path "$storePath" '
                      'ro,nosuid,nodev\n', patched)
        self.assertNotIn('target=/nix/store', patched.split('for storePath', 1)[1])
        self.assertEqual(repack.bind_store_files(patched.encode()), patched.encode())
        with self.assertRaisesRegex(ValueError, 'no store binding'):
            repack.bind_store_files(b'exit 0\n')

    def test_the_certificates_of_the_published_init_outlast_a_late_clock(self):
        short, long = repack.CERTIFICATE_LIFETIMES
        definition = (ROOT / 'nix' / 'agent-guest-image.nix').read_bytes()
        self.assertEqual((definition.count(short), definition.count(long)), (0, 2))
        published = short + b'-ca\n' + short + b'\n'
        patched = repack.lasting_certificates(published)
        self.assertEqual(patched, long + b'-ca\n' + long + b'\n')
        self.assertEqual(repack.lasting_certificates(patched), patched)
        with self.assertRaisesRegex(ValueError, 'two certificates'):
            repack.lasting_certificates(short)

    def test_content_that_differs_from_the_pin_stops_the_repack(self):
        registry = Registry()
        for digest, content in list(registry.contents.items()):
            if content == b'x86_64-linux codex layer.squashfs':
                registry.contents[digest] = b'something else'
        with self.assertRaisesRegex(ValueError, 'differs from its digest'):
            self.run_repack(registry)

    def test_a_package_without_a_licence_text_stops_the_repack(self):
        with self.assertRaisesRegex(ValueError, 'zlib-1.3'):
            self.run_repack(Registry(), names={'glibc-2.42-bin', 'zlib-1.3', 'guest-egress.py'})

    def test_the_static_library_of_the_guest_programs_needs_its_text(self):
        with self.assertRaisesRegex(ValueError, 'musl'):
            self.run_repack(Registry(), components='glibc-2.42\n')

    def test_sources_of_another_nixpkgs_revision_stop_the_repack(self):
        with self.assertRaisesRegex(ValueError, 'another nixpkgs revision'):
            self.run_repack(Registry(), revision='moved')


if __name__ == '__main__':
    unittest.main()
