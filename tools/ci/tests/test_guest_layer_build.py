import importlib.util
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[3] / 'nix/guest-layer-build.py'
SPEC = importlib.util.spec_from_file_location('guest_layer_build', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
builder = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(builder)
REVISION = 'a' * 40


class GuestLayerBuildTests(unittest.TestCase):
    def test_refuses_mismatched_revision_and_external_flake(self):
        cases = (
            ['--nixpkgs-revision', 'b' * 40, '--packages', 'jq'],
            ['--nixpkgs-revision', REVISION, '--flake-ref', 'github:other/tool'],
            ['--nixpkgs-revision', REVISION, '--packages', 'jq;touch /tmp/unsafe'],
            ['--nixpkgs-revision', REVISION, '--images', '../outside'],
        )
        self.assertGreater(len(cases), 0)
        for source in cases:
            with self.subTest(source=source), mock.patch.dict(os.environ, {
                    builder.NIXPKGS_REVISION_ENV: REVISION}), mock.patch.object(sys, 'argv', [
                    'guest-layer-build', '--name', 'tools', *source]):
                with self.assertRaises(SystemExit):
                    builder.parse_arguments()

    def test_writes_local_digest_manifest_and_additive_command_links(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = root / 'store'
            package = store / 'package'
            source = store / 'nixpkgs-source'
            text_path = store / 'source-text'
            (package / 'bin').mkdir(parents=True)
            source.mkdir()
            text_path.write_bytes(b'source')
            (package / 'bin/tool').write_bytes(b'command')
            output = root / 'output'
            build = root / 'build'
            commands = []

            def run(*command):
                commands.append(command)
                if command[0] == '/bin/mksquashfs':
                    Path(command[2]).write_bytes(b'hsqslayer')
                    return ''
                if command[1] == '--query':
                    return str(package) + '\n' + str(text_path) + '\n'
                return str(package) + '\n'

            arguments = SimpleNamespace(name='tools', nixpkgs_revision=REVISION,
                                        packages='tool', flake_ref=None, images=None,
                                        builds=False)
            with mock.patch.dict(os.environ, {builder.NIXPKGS_SOURCE_ENV: str(source)}), \
                    mock.patch.object(builder, 'GUEST_STORE', store), \
                    mock.patch.object(builder, 'BUILD_DIRECTORY', build), \
                    mock.patch.object(builder, 'OUTPUT_DIRECTORY', output), \
                    mock.patch.object(builder, 'run', side_effect=run):
                builder.build(arguments)
            self.assertGreater(len(commands), 0)
            manifest = json.loads((output / builder.MANIFEST_NAME).read_text())
            self.assertEqual(manifest['nixpkgsRevision'], REVISION)
            self.assertEqual(manifest['packages'], [str(package)])
            self.assertFalse(manifest['verified'])
            self.assertTrue((build / 'root/bin/tool').is_symlink())
            self.assertEqual((build / 'root/nix/store/source-text').read_bytes(), b'source')
            self.assertEqual(manifest['shippedBytes'], (output / builder.IMAGE_NAME).stat().st_size)

    def test_builds_a_service_from_its_dockerfile_and_keeps_its_configuration(self):
        commands, built = [], []

        def run(*command):
            commands.append(command)
            if 'inspect' in command:
                return json.dumps({'Docker': {'config': {
                    'Cmd': ['serve'], 'Env': ['PATH=/bin', 'HTTPS_PROXY=http://proxy']}}})
            return 'id\n'

        def process(command):
            built.append(command)
            return SimpleNamespace(returncode=status)

        build = {'service': 'api', 'context': 'contexts/api', 'dockerfile': 'Dockerfile',
                 'args': {'PROFILE': 'dev'}, 'target': None,
                 'bases': [{'reference': 'rust:1-slim', 'layout': 'images/base-0'}]}
        environment = {'HTTPS_PROXY': 'http://proxy', 'SSL_CERT_FILE': '/run/ca.pem'}
        with mock.patch.object(builder, 'run', side_effect=run), \
                mock.patch.object(builder.subprocess, 'run', side_effect=process), \
                mock.patch.object(builder, 'bind_rootfs'):
            status = 0
            config = builder.build_service(('buildah',), 'policy', build, environment)
            status = 137
            with self.assertRaisesRegex(ValueError, 'service api needs more memory'):
                builder.build_service(('buildah',), 'policy', build, environment)
        self.assertEqual(config, {'Cmd': ['serve'], 'Env': ['PATH=/bin']})
        self.assertIn(('buildah', 'tag', 'id', 'rust:1-slim'), commands)
        self.assertIn('--pull=never', built[0])
        self.assertIn('PROFILE=dev', built[0])

    def test_equal_services_are_built_once_and_the_cache_disk_holds_the_layers(self):
        commands, built = [], []

        def run(*command):
            commands.append(command)
            if 'inspect' in command:
                return json.dumps({'Docker': {'config': {'Cmd': ['serve']}}})
            return 'id\n'

        def process(command):
            built.append(command)
            return SimpleNamespace(returncode=0)

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            build, output, cache = root / 'build', root / 'output', root / 'cache'
            output.mkdir()
            routes, roots, authority = root / 'routes.json', root / 'roots', root / 'authority'
            roots.write_bytes(b'public\n')
            authority.write_bytes(b'gitvane\n')

            def bind_rootfs(_buildah, name, _container):
                (build / 'root/services' / name).mkdir(parents=True)

            builds = {'cache': True, 'tunnels': ['dl.example.org'],
                      'environment': {'SSL_CERT_FILE': str(authority)},
                      'builds': [{'service': 'api', 'same': ['worker'], 'context': 'contexts/api',
                                  'dockerfile': 'Dockerfile', 'args': {}, 'target': None,
                                  'bases': []}]}
            with mock.patch.object(builder, 'run', side_effect=run), \
                    mock.patch.object(builder.subprocess, 'run', side_effect=process), \
                    mock.patch.object(builder, 'bind_rootfs', side_effect=bind_rootfs), \
                    mock.patch.object(builder.stat, 'S_ISBLK', return_value=True), \
                    mock.patch.object(builder, 'CACHE_DEVICE', str(roots)), \
                    mock.patch.object(builder, 'CACHE_DIRECTORY', cache), \
                    mock.patch.object(builder, 'BUILD_DIRECTORY', build), \
                    mock.patch.object(builder, 'OUTPUT_DIRECTORY', output), \
                    mock.patch.object(builder, 'ROUTES_PATH', routes), \
                    mock.patch.object(builder, 'PUBLIC_ROOTS_PATH', roots), \
                    mock.patch.dict(os.environ, {builder.BUILDAH_ENV: 'buildah'}):
                names = builder.unpack_images([], builds)
            self.assertEqual(names, ['api', 'worker'])
            self.assertEqual(len(built), 1)
            self.assertIn('--layers', built[0])
            self.assertIn(f'{build / "authority.pem"}:{authority}:ro', built[0])
            self.assertEqual((build / 'authority.pem').read_bytes(), b'gitvane\npublic\n')
            self.assertEqual(json.loads(routes.read_text()), {'tunnels': ['dl.example.org']})
            self.assertEqual(os.readlink(build / 'root/services/worker'), 'api')
            self.assertEqual(sorted(json.loads((output / builder.CONFIGS_NAME).read_text())),
                             ['api', 'worker'])
            self.assertTrue((cache / 'storage').is_dir())
            self.assertIn(str(cache / 'storage/root'), built[0])

    def test_a_damaged_cache_disk_is_formatted_and_mounted_again(self):
        commands = []

        def run(*command):
            commands.append(command)
            if len(commands) == 1:
                raise builder.subprocess.CalledProcessError(32, command)

        with tempfile.TemporaryDirectory() as temporary:
            cache = Path(temporary)
            with mock.patch.object(builder, 'run', side_effect=run), \
                    mock.patch.object(builder.stat, 'S_ISBLK', return_value=True), \
                    mock.patch.object(builder, 'CACHE_DEVICE', temporary), \
                    mock.patch.object(builder, 'CACHE_DIRECTORY', cache), \
                    mock.patch.dict(os.environ, {builder.MKFS_ENV: 'mkfs'}):
                self.assertEqual(builder.open_cache(), cache / 'storage')
        self.assertEqual([command[0] for command in commands], ['mount', 'mkfs', 'mount'])
        self.assertEqual(commands[1][-1], temporary)


if __name__ == '__main__':
    unittest.main()
