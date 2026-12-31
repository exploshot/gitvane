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


if __name__ == '__main__':
    unittest.main()
