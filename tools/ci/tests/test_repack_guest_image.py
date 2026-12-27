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
            layers = [{'name': name} for name in ('claude-code', 'codex', 'antigravity')]
            files['manifest.json'] = json.dumps(
                {'arch': architecture, 'layers': layers, 'nixpkgsRevision': REVISION}).encode()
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


def rebuilt_antigravity(directory):
    return {'name': 'antigravity', 'sha256': 'rebuilt'}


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
                    patch.object(repack, 'rebuild_antigravity', rebuilt_antigravity), \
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
        self.assertEqual(base['layers'][2], {'name': 'antigravity', 'sha256': 'rebuilt'})

    def test_a_store_file_in_another_layer_stops_the_repack(self):
        with self.assertRaisesRegex(ValueError, 'cannot bind store files: aaa-hook.sh'):
            self.run_repack(Registry(), loose=['aaa-hook.sh'])

    def test_the_settings_entry_becomes_a_directory_the_launcher_reads(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            store = root / 'nix' / 'store'
            (store / 'bbb-agy' / 'bin').mkdir(parents=True)
            settings = store / 'aaa-antigravity-settings.json'
            settings.write_text('{}')
            launcher_script = store / 'bbb-agy' / 'bin' / 'agy'
            launcher_script.write_text('cat /nix/store/aaa-antigravity-settings.json > out\n')
            launcher_script.chmod(0o555)
            added = repack.move_settings_into_directory(root)
            self.assertEqual((settings / 'settings.json').read_text(), '{}')
            self.assertEqual(launcher_script.read_text(),
                             'cat /nix/store/aaa-antigravity-settings.json/settings.json > out\n')
            self.assertEqual(added, len('/settings.json'))
            self.assertEqual(launcher_script.stat().st_mode & 0o777, 0o555)
            self.assertEqual(repack.move_settings_into_directory(root), 0)
            settings.rename(store / 'other')
            with self.assertRaisesRegex(ValueError, 'one settings entry, not 0'):
                repack.move_settings_into_directory(root)
            (store / 'other').rename(settings)
            settings.chmod(0o755)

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
