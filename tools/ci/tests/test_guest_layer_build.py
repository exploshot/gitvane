import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

INPUTS = (
    'nix/guest-layer-build.py',
    'tools/**',
)


MODULE_PATH = Path(__file__).resolve().parents[3] / 'nix/guest-layer-build.py'
SPEC = importlib.util.spec_from_file_location('guest_layer_build', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
builder = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(builder)
REVISION = 'a' * 40


class GuestLayerBuildTests(unittest.TestCase):
    def test_accepts_pinned_package_attributes_and_nixpkgs_flake_alias(self):
        cases = (['--packages', 'jq,python3'], ['--flake-ref', 'nixpkgs#jq'])
        self.assertGreater(len(cases), 0)
        for source in cases:
            with self.subTest(source=source), mock.patch.dict(os.environ, {
                    builder.NIXPKGS_REVISION_ENV: REVISION}), mock.patch.object(sys, 'argv', [
                    'guest-layer-build', '--name', 'tools', '--nixpkgs-revision', REVISION,
                    *source]):
                self.assertEqual(builder.parse_arguments().name, 'tools')

    def test_refuses_mismatched_revision_and_external_flake(self):
        cases = (
            ['--nixpkgs-revision', 'b' * 40, '--packages', 'jq'],
            ['--nixpkgs-revision', REVISION, '--flake-ref', 'github:other/tool'],
            ['--nixpkgs-revision', REVISION, '--packages', 'jq;touch /tmp/unsafe'],
        )
        self.assertGreater(len(cases), 0)
        for source in cases:
            with self.subTest(source=source), mock.patch.dict(os.environ, {
                    builder.NIXPKGS_REVISION_ENV: REVISION}), mock.patch.object(sys, 'argv', [
                    'guest-layer-build', '--name', 'tools', *source]):
                with self.assertRaises(SystemExit):
                    builder.parse_arguments()

    def test_dotted_package_attribute_uses_nix_list_syntax(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'store/nixpkgs-source'
            source.mkdir(parents=True)
            expressions = []

            def run(*command):
                if command[0] == '/bin/nix':
                    expressions.append(command[command.index('--expr') + 1])
                    raise subprocess.CalledProcessError(1, command)
                return ''

            arguments = SimpleNamespace(name='tools', nixpkgs_revision=REVISION,
                                        packages='python3Packages.requests', flake_ref=None)
            with mock.patch.dict(os.environ, {builder.NIXPKGS_SOURCE_ENV: str(source)}), \
                    mock.patch.object(builder, 'GUEST_STORE', root / 'store'), \
                    mock.patch.object(builder, 'run', side_effect=run):
                with self.assertRaises(subprocess.CalledProcessError):
                    builder.build(arguments)
            self.assertEqual(len(expressions), 1)
            self.assertIn('[ "python3Packages" "requests" ]', expressions[0])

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
                                        packages='tool', flake_ref=None)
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


if __name__ == '__main__':
    unittest.main()
