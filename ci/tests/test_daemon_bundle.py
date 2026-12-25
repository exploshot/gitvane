import contextlib
import hashlib
import io
import importlib.util
import json
import os
import plistlib
import re
import subprocess
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, patch

from make_fixture import fixture_gate_lock, initialize_fixture_repository, install_dagger_fixture

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('daemon_bundle', ROOT / 'tools/ci/daemon_bundle.py')
bundle = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(bundle)
VALIDATOR_SPEC = importlib.util.spec_from_file_location('gpui_macos_validate', ROOT / 'tools/ci/gpui_macos_validate.py')
validator = importlib.util.module_from_spec(VALIDATOR_SPEC)
with patch.dict(sys.modules, {'daemon_bundle': bundle}):
    VALIDATOR_SPEC.loader.exec_module(validator)
TARGET = 'x86_64-unknown-linux-musl'
ARM64_TARGET = 'aarch64-unknown-linux-musl'
ARM64_ELF_MACHINE = 183
MACOS_TARGET = 'aarch64-apple-darwin'
VERSION = '0.1.0'
PT_NOTE = 4
ELF_PADDING_BYTES = 32
SECOND_PROGRAM_HEADER = bundle.ELF_HEADER_SIZE + bundle.PROGRAM_HEADER_SIZE


def install_make_fixture(directory, overrides=''):
    git = initialize_fixture_repository(directory)
    (directory / '.git/info/exclude').write_text('*\n')
    subprocess.run([git, '-c', 'user.name=fixture', '-c', 'user.email=fixture@example.invalid',
                    '-c', 'commit.gpgsign=false', 'commit', '--quiet', '--allow-empty', '-m', 'fixture'],
                   cwd=directory, capture_output=True, text=True, check=True)
    (directory / 'Makefile').write_text((ROOT / 'Makefile').read_text() + overrides)
    gate = directory / 'tools/ci/gate.py'
    gate.parent.mkdir(parents=True)
    gate.write_text((ROOT / 'tools/ci/gate.py').read_text())
    gate.with_name('read_dagger_var.py').write_text(
        (ROOT / 'tools/ci/read_dagger_var.py').read_text())
    binary = directory / 'bin'
    binary.mkdir()
    nix = binary / 'nix'
    nix.write_text('#!/bin/sh\ntest "$1" = develop && test "$2" = --command || exit 99\nshift 2\nexec "$@"\n')
    nix.chmod(0o700)
    return binary


def elf(machine=62, extra_type=None, dynamic_tag=0):
    count = 1 if extra_type is None else 2
    data = bytearray(bundle.ELF_HEADER_SIZE + bundle.PROGRAM_HEADER_SIZE * count + ELF_PADDING_BYTES)
    data[:7] = b'\x7fELF\x02\x01\x01'
    struct.pack_into('<HHI', data, 16, 2, machine, 1)
    struct.pack_into('<Q', data, 32, 64)
    struct.pack_into('<HHH', data, 52, 64, 56, count)
    struct.pack_into('<IIQQQQQQ', data, 64, 1, 5, 0, 0, 0, len(data), len(data), 4096)
    if extra_type is not None:
        offset = 64 + 56 * count
        struct.pack_into('<IIQQQQQQ', data, 120, extra_type, 0, offset, 0, 0, 16, 16, 8)
        struct.pack_into('<qQ', data, offset, dynamic_tag, 0)
    return data


def identity():
    return dict(schemaVersion=1, product='gitvane-daemon', binaryVersion=VERSION,
                protocolVersion=1, os='linux', arch='x86_64')


def linux_bundle_fixture(temporary):
    directory = Path(temporary) / 'bundle'
    directory.mkdir()
    binary = directory / 'gitvane-daemon'
    pins = Path(temporary) / 'expected-guest-pins.txt'
    pins.write_bytes(b'fixture guest pins')
    data = elf(machine=ARM64_ELF_MACHINE)
    data[-pins.stat().st_size:] = pins.read_bytes()
    binary.write_bytes(data)
    binary.chmod(0o755)
    cargo = Path(temporary) / 'Cargo.toml'
    cargo.write_text('[workspace.package]\nversion = "0.1.0"\n')
    return directory, binary, cargo, pins


def macho():
    segment_size = bundle.MACHO_SEGMENT_HEADER_SIZE
    command_size = segment_size + 16
    signature_offset = bundle.MACHO_HEADER_SIZE + command_size + 27
    header = struct.pack('<IIIIIIII', 0xfeedfacf, bundle.MACHO_CPU_ARM64, 0, 2, 2,
                         command_size, 0, 0)
    segment = struct.pack('<II', bundle.MACHO_SEGMENT_64, segment_size) + bytes(segment_size - 8)
    signature = struct.pack('<IIII', bundle.MACHO_CODE_SIGNATURE, 16, signature_offset, 4)
    return header + segment + signature + b'populated executable fixture' + b'sign'


def built_for(major, minor=0):
    command = struct.pack('<IIIIII', validator.MACHO_BUILD_VERSION, validator.MACHO_BUILD_VERSION_SIZE,
                          1, major << 16 | minor << 8, 0, 0)
    header = struct.pack('<IIIIIIII', 0xfeedfacf, bundle.MACHO_CPU_ARM64, 0, 2, 1, len(command), 0, 0)
    return header + command


def count_macho_rejections(cases):
    rejected = 0
    for data in cases:
        try:
            bundle.verify_macho(data)
        except ValueError:
            rejected += 1
    return rejected


class DaemonBundle(unittest.TestCase):
    def test_packaged_linux_resources_validate_manifests_and_directory_links(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            app = root / 'GitVane.app'
            info = {key: key for key in validator.REQUIRED_KEYS}
            info['CFBundleExecutable'] = 'gitvane'
            info['CFBundleIconFile'] = 'gitvane.icns'
            info['LSMinimumSystemVersion'] = '13.0'
            tools = [f'Contents/MacOS/{name}' for name in validator.COMMAND_LINE_TOOLS]
            for path in ('Contents/MacOS/gitvane', *tools, 'Contents/Resources/gitvane.icns', validator.SEAL):
                destination = app / path
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(b'fixture')
            (app / 'Contents/MacOS/gitvane').write_bytes(built_for(13))
            plist = app / 'Contents/Info.plist'
            plist.write_bytes(plistlib.dumps(info))
            cargo = root / 'Cargo.toml'
            cargo.write_text(f'[workspace.package]\nversion = "{VERSION}"\n')
            for target in (bundle.MACOS_TARGET, *bundle.TARGETS):
                directory = app / validator.DAEMON_BUNDLES / target
                directory.mkdir(parents=True)
                binary = directory / 'gitvane-daemon'
                binary.write_bytes(macho() if target == bundle.MACOS_TARGET else elf(bundle.TARGETS[target][0]))
                binary.chmod(0o755)
                if target == bundle.MACOS_TARGET:
                    with patch.object(bundle, 'bounded_process', return_value=json.dumps(identity()).encode()):
                        bundle.produce_macos(directory, VERSION, Path('/native/gitvane-daemon'))
                else:
                    probe = identity() | {'arch': bundle.TARGETS[target][1]}
                    bundle.produce(directory, target, VERSION, json.dumps(probe))
            validator.validate(app, cargo)
            without_network_text = {key: value for key, value in info.items()
                                    if key != 'NSLocalNetworkUsageDescription'}
            for broken in (without_network_text, info | {'LSMinimumSystemVersion': '11.0'}):
                plist.write_bytes(plistlib.dumps(broken))
                with self.assertRaises(ValueError):
                    validator.validate(app, cargo)
            plist.write_bytes(plistlib.dumps(info))
            self.assertEqual(len(bundle.TARGETS), 2)
            for target in bundle.TARGETS:
                directory = app / validator.DAEMON_BUNDLES / target
                manifest = directory / 'manifest.json'
                original = manifest.read_bytes()
                for field, value in (('sha256', '0' * 64), ('target', bundle.MACOS_TARGET),
                                     ('binaryVersion', 'wrong'), ('byteLength', 1)):
                    with self.subTest(target=target, field=field):
                        manifest.write_text(json.dumps(json.loads(original) | {field: value}))
                        with self.assertRaises(ValueError):
                            validator.validate(app, cargo)
                        manifest.write_bytes(original)
                moved = root / target
                directory.rename(moved)
                directory.symlink_to(moved, target_is_directory=True)
                with self.assertRaises(ValueError):
                    validator.validate(app, cargo)
                directory.unlink()
                moved.rename(directory)
            validator.validate(app, cargo)

    def test_signer_uses_shared_resource_location(self):
        signer = (ROOT / 'tools/ci/gpui_macos_sign.sh').read_text()
        command = re.search(r"python3 -c '([^']+)'", signer)
        self.assertIsNotNone(command)
        output = io.StringIO()
        with patch.dict(sys.modules, {'daemon_bundle': bundle}), \
                patch.object(bundle, 'DAEMON_BUNDLES', 'fixture-resources'), \
                patch.object(bundle, 'MACOS_TARGET', 'fixture-target'), \
                contextlib.redirect_stdout(output):
            exec(command.group(1), {})
        self.assertEqual(output.getvalue(), 'fixture-resources/fixture-target\n')
        self.assertNotIn(bundle.MACOS_TARGET, signer)
        self.assertNotIn(bundle.DAEMON_BUNDLES, signer)
        self.assertEqual(validator.DAEMON_BUNDLES, bundle.DAEMON_BUNDLES)

    def test_signed_macos_binary_refreshes_manifest_before_export(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            binary.write_bytes(macho())
            binary.chmod(0o755)
            with patch.object(bundle, 'bounded_process', return_value=json.dumps(identity()).encode()):
                previous = bundle.produce_macos(temporary, VERSION, Path('/native/gitvane-daemon'))
            binary.write_bytes(macho() + b'signed')
            with self.assertRaises(ValueError):
                bundle.verify_exported(temporary, VERSION)
            current = bundle.verify_exported(temporary, VERSION, refresh_signed=True)
            self.assertNotEqual(current['sha256'], previous['sha256'])
            self.assertEqual(bundle.verify_exported(temporary, VERSION), current)

    def test_packaged_macos_resource_rechecks_exact_manifest_and_binary(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            binary.write_bytes(macho())
            binary.chmod(0o755)
            with patch.object(bundle, 'bounded_process', return_value=json.dumps(identity()).encode()):
                manifest = bundle.produce_macos(temporary, VERSION, Path('/native/gitvane-daemon'))
            self.assertEqual(bundle.verify_exported(temporary, VERSION), manifest)
            binary.write_bytes(macho() + b'changed')
            with self.assertRaises(ValueError):
                bundle.verify_exported(temporary, VERSION)

    def test_arm64_macho_requires_bounded_code_signature_command(self):
        valid = macho()
        bundle.verify_macho(valid)
        unsigned = bytearray(valid)
        struct.pack_into('<II', unsigned, bundle.MACHO_HEADER_SIZE + bundle.MACHO_SEGMENT_HEADER_SIZE,
                         0, 16)
        missing = bytearray(valid)
        struct.pack_into('<II', missing, 16, 1, bundle.MACHO_SEGMENT_HEADER_SIZE)
        out_of_bounds = bytearray(valid)
        struct.pack_into('<I', out_of_bounds,
                         bundle.MACHO_HEADER_SIZE + bundle.MACHO_SEGMENT_HEADER_SIZE + 8,
                         len(valid))
        cases = [unsigned, missing, out_of_bounds]
        rejected = count_macho_rejections(cases)
        self.assertEqual(rejected, len(cases))
        self.assertGreater(rejected, 0)

    def test_macho_rejection_count_excludes_accepted_data(self):
        valid = macho()
        invalid = bytearray(valid)
        struct.pack_into('<II', invalid,
                         bundle.MACHO_HEADER_SIZE + bundle.MACHO_SEGMENT_HEADER_SIZE, 0, 16)
        self.assertEqual(count_macho_rejections([valid, invalid]), 1)

    def test_macos_bundle_verifies_macho_and_native_probe_before_manifest(self):
        cases = [macho(), b'', bytes(elf()), macho()[:32],
                 macho()[:4] + struct.pack('<I', 62) + macho()[8:]]
        rejected = 0
        for data in cases[1:]:
            with self.subTest(data=data[:8]), self.assertRaises(ValueError):
                bundle.verify_macho(data)
            rejected += 1
        self.assertGreaterEqual(rejected, 4)
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            binary.write_bytes(cases[0])
            binary.chmod(0o755)
            with patch.object(bundle, 'bounded_process', return_value=json.dumps(identity()).encode()) as run:
                manifest = bundle.produce_macos(temporary, VERSION, Path('/native/gitvane-daemon'))
            run.assert_called_once_with(['/native/gitvane-daemon', '--probe'])
            self.assertEqual(manifest['target'], MACOS_TARGET)
            self.assertEqual(manifest['sha256'], hashlib.sha256(cases[0]).hexdigest())
            self.assertEqual(json.loads((Path(temporary) / 'manifest.json').read_text()), manifest)

    def test_macos_bundle_rejects_mismatched_native_probe_and_changed_binary(self):
        variants = [identity() | {'protocolVersion': 0}, identity() | {'os': 'macos'},
                    identity() | {'binaryVersion': 'other'}]
        rejected = 0
        for probe in variants:
            with self.subTest(probe=probe), tempfile.TemporaryDirectory() as temporary:
                binary = Path(temporary) / 'gitvane-daemon'
                binary.write_bytes(macho())
                binary.chmod(0o755)
                with patch.object(bundle, 'bounded_process', return_value=json.dumps(probe).encode()), self.assertRaises(ValueError):
                    bundle.produce_macos(temporary, VERSION, Path('/native/gitvane-daemon'))
                self.assertFalse((Path(temporary) / 'manifest.json').exists())
                rejected += 1
        self.assertGreaterEqual(rejected, 3)
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            binary.write_bytes(macho())
            binary.chmod(0o755)
            def mutate(_):
                binary.write_bytes(macho() + b'changed')
                return json.dumps(identity()).encode()
            with patch.object(bundle, 'bounded_process', side_effect=mutate), self.assertRaises(ValueError):
                bundle.produce_macos(temporary, VERSION, Path('/native/gitvane-daemon'))
            self.assertFalse((Path(temporary) / 'manifest.json').exists())

    def test_macos_dagger_bundle_command_executes_native_verifier(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'bundle'
            directory.mkdir()
            binary = directory / 'gitvane-daemon'
            binary.write_bytes(macho())
            binary.chmod(0o755)
            cargo = Path(temporary) / 'Cargo.toml'
            cargo.write_text('[workspace.package]\nversion = "0.1.0"\n')
            arguments = ['daemon_bundle.py', str(directory), MACOS_TARGET, str(cargo),
                         '/native/verify_daemon_bundle', '/native/gitvane-daemon']
            with patch.object(bundle.sys, 'argv', arguments), patch.object(bundle, 'bounded_process',
                    side_effect=[json.dumps(identity()).encode(), b'']) as run:
                bundle.main()
            self.assertGreaterEqual(run.call_count, 2)
            run.assert_any_call(['/native/verify_daemon_bundle', str(directory), MACOS_TARGET, VERSION])
            self.assertTrue((directory / 'manifest.json').is_file())

    def test_both_real_target_architectures_and_static_pie(self):
        self.assertEqual(len(bundle.TARGETS), 2)
        for target, (machine, _) in bundle.TARGETS.items():
            with self.subTest(target=target):
                data = elf(machine, extra_type=2)
                struct.pack_into('<H', data, 16, 3)
                bundle.verify_elf(data, target)

    def test_rejects_dynamic_and_malformed_elf(self):
        wrong_class = elf()
        wrong_class[4] = 1
        no_headers = elf()
        struct.pack_into('<H', no_headers, 56, 0)
        no_load = elf()
        struct.pack_into('<I', no_load, 64, 4)
        out_of_bounds = elf()
        struct.pack_into('<Q', out_of_bounds, 96, len(out_of_bounds) + 1)
        cases = [b'', elf(183), wrong_class, no_headers, no_load, out_of_bounds,
                 elf(extra_type=3), elf(extra_type=2, dynamic_tag=1),
                 elf(extra_type=2, dynamic_tag=5)]
        self.assertGreaterEqual(len(cases), 9)
        for index, data in enumerate(cases):
            with self.subTest(index=index), self.assertRaises(ValueError):
                bundle.verify_elf(data, TARGET)

    def test_probe_requires_exact_identity(self):
        changes = dict(schemaVersion=True, product='other', binaryVersion='9.9.9',
                       protocolVersion=0, os='macos', arch='aarch64', extra='field')
        self.assertGreater(len(identity()), 0)
        self.assertEqual(set(changes), set(identity()) | {'extra'})
        for key, value in changes.items():
            probe = identity() | {key: value}
            with self.subTest(key=key), self.assertRaises(ValueError):
                bundle.read_probe(json.dumps(probe).encode(), TARGET, VERSION)
        self.assertEqual(bundle.read_probe(json.dumps(identity()).encode(), TARGET, VERSION), identity())

    def test_linux_export_contains_manifest_without_executing_target_binary(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory, binary, cargo, pins = linux_bundle_fixture(temporary)
            probe = Path(temporary) / 'probe.json'
            probe.write_text(json.dumps(identity() | {'arch': 'aarch64'}))
            arguments = ['daemon_bundle.py', str(directory), ARM64_TARGET, str(cargo),
                         '/native/verify_daemon_bundle', str(probe), str(pins)]
            with patch.object(bundle.sys, 'argv', arguments), patch.object(bundle, 'bounded_process', return_value=b'') as run:
                bundle.main()
            run.assert_called_once_with(['/native/verify_daemon_bundle', str(directory), ARM64_TARGET, VERSION])
            manifest = json.loads((directory / 'manifest.json').read_text())
            self.assertEqual(manifest['target'], ARM64_TARGET)
            self.assertEqual(manifest['sha256'], hashlib.sha256(binary.read_bytes()).hexdigest())
            entries = {path.name for path in directory.iterdir()}
            self.assertGreater(len(entries), 0)
            self.assertEqual(entries, {'gitvane-daemon', 'manifest.json'})

    def test_linux_probe_output_is_bounded_before_manifest_creation(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory, _, cargo, pins = linux_bundle_fixture(temporary)
            probe = Path(temporary) / 'probe.json'
            probe.write_bytes(b'x' * (bundle.MAX_PROCESS_BYTES + 1))
            arguments = ['daemon_bundle.py', str(directory), ARM64_TARGET, str(cargo),
                         '/native/verify_daemon_bundle', str(probe), str(pins)]
            with patch.object(bundle.sys, 'argv', arguments), patch.object(bundle, 'bounded_process') as run:
                with self.assertRaisesRegex(ValueError, 'probe output exceeded limit'):
                    bundle.main()
            run.assert_not_called()
            self.assertFalse((directory / 'manifest.json').exists())

    def test_linux_export_rejects_missing_or_mismatched_embedded_pins(self):
        expected_errors = {
            'missing-argument': 'requires expected guest pins',
            'mismatched': 'does not embed expected guest pins',
            'empty': 'empty or too large',
            'oversized': 'empty or too large',
            'trailing-overlay': 'does not embed expected guest pins',
            'non-load-segment': 'does not embed expected guest pins',
            'split-load-segments': 'does not embed expected guest pins',
            'unmapped-load-overlay': 'load segment exceeds mapped memory',
        }
        cases = tuple(expected_errors)
        self.assertGreater(len(cases), 0)
        rejected = 0
        for case in cases:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as temporary:
                directory, binary, cargo, pins = linux_bundle_fixture(temporary)
                probe = Path(temporary) / 'probe.json'
                probe.write_text(json.dumps(identity() | {'arch': 'aarch64'}))
                arguments = ['daemon_bundle.py', str(directory), ARM64_TARGET, str(cargo),
                             '/native/verify_daemon_bundle', str(probe)]
                if case != 'missing-argument':
                    arguments.append(str(pins))
                if case == 'mismatched':
                    pins.write_bytes(b'wrong guest pins')
                if case == 'empty':
                    pins.write_bytes(b'')
                if case == 'oversized':
                    pins.write_bytes(b'x' * (bundle.MAX_GUEST_PINS_BYTES + 1))
                if case == 'trailing-overlay':
                    binary.write_bytes(elf(machine=ARM64_ELF_MACHINE) + pins.read_bytes())
                if case == 'non-load-segment':
                    data = elf(machine=ARM64_ELF_MACHINE, extra_type=PT_NOTE)
                    struct.pack_into('<Q', data, bundle.ELF_HEADER_SIZE + bundle.PROGRAM_FILE_SIZE_OFFSET,
                                     len(data) - ELF_PADDING_BYTES)
                    struct.pack_into('<Q', data, SECOND_PROGRAM_HEADER + bundle.PROGRAM_FILE_SIZE_OFFSET,
                                     ELF_PADDING_BYTES)
                    data[-pins.stat().st_size:] = pins.read_bytes()
                    binary.write_bytes(data)
                if case == 'split-load-segments':
                    data = elf(machine=ARM64_ELF_MACHINE, extra_type=bundle.PT_LOAD)
                    boundary = len(data) - ELF_PADDING_BYTES
                    struct.pack_into('<Q', data, bundle.ELF_HEADER_SIZE + bundle.PROGRAM_FILE_SIZE_OFFSET,
                                     boundary)
                    struct.pack_into('<Q', data, SECOND_PROGRAM_HEADER + bundle.PROGRAM_FILE_OFFSET,
                                     boundary)
                    struct.pack_into('<Q', data, SECOND_PROGRAM_HEADER + bundle.PROGRAM_FILE_SIZE_OFFSET,
                                     ELF_PADDING_BYTES)
                    struct.pack_into('<Q', data, SECOND_PROGRAM_HEADER + bundle.PROGRAM_MEMORY_SIZE_OFFSET,
                                     ELF_PADDING_BYTES)
                    start = boundary - pins.stat().st_size // 2
                    data[start:start + pins.stat().st_size] = pins.read_bytes()
                    binary.write_bytes(data)
                if case == 'unmapped-load-overlay':
                    data = elf(machine=ARM64_ELF_MACHINE) + pins.read_bytes()
                    struct.pack_into('<Q', data, bundle.ELF_HEADER_SIZE + bundle.PROGRAM_FILE_SIZE_OFFSET,
                                     len(data))
                    binary.write_bytes(data)
                with patch.object(bundle.sys, 'argv', arguments), patch.object(bundle, 'bounded_process') as run:
                    with self.assertRaisesRegex(ValueError, expected_errors[case]):
                        bundle.main()
                run.assert_not_called()
                self.assertFalse((directory / 'manifest.json').exists())
                rejected += 1
        self.assertEqual(rejected, len(cases))

    def test_manifest_describes_final_copied_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            data = bytes(elf())
            binary.write_bytes(data)
            binary.chmod(0o755)
            with patch.object(bundle, 'read_probe', return_value=identity()):
                result = bundle.produce(temporary, TARGET, VERSION, b'')
            self.assertEqual(result, dict(schemaVersion=1, product='gitvane-daemon',
                binaryVersion=VERSION, protocolVersion=1, target=TARGET,
                byteLength=len(data), sha256=hashlib.sha256(data).hexdigest()))
            self.assertEqual(json.loads((Path(temporary) / 'manifest.json').read_text()), result)
            self.assertEqual({path.name for path in Path(temporary).iterdir()}, {'gitvane-daemon', 'manifest.json'})
            with self.assertRaises(ValueError):
                bundle.produce(temporary, TARGET, VERSION, b'')

    def test_rejects_symlink_empty_oversize_and_nonexecutable_files(self):
        for kind in ('symlink', 'empty', 'oversize', 'nonexecutable'):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as temporary:
                binary = Path(temporary) / 'gitvane-daemon'
                if kind == 'symlink':
                    binary.symlink_to('/missing')
                else:
                    binary.write_bytes(b'' if kind == 'empty' else elf())
                    if kind == 'oversize':
                        with binary.open('ab') as stream:
                            stream.truncate(bundle.MAX_BINARY_BYTES + 1)
                    binary.chmod(0o644 if kind == 'nonexecutable' else 0o755)
                with self.assertRaises(ValueError):
                    bundle.produce(temporary, TARGET, VERSION, b'')
                self.assertFalse((Path(temporary) / 'manifest.json').exists())

    def test_rejects_mutation_during_identity_validation(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            binary.write_bytes(elf())
            binary.chmod(0o755)
            def mutate(*_):
                binary.write_bytes(b'changed')
                return identity()
            with patch.object(bundle, 'read_probe', side_effect=mutate), self.assertRaises(ValueError):
                bundle.produce(temporary, TARGET, VERSION, b'')

    def test_growth_during_identity_validation_uses_a_capped_reread(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            binary.write_bytes(elf())
            binary.chmod(0o755)
            reads = []
            original_open = Path.open
            def bounded_open(path, *args, **kwargs):
                stream = original_open(path, *args, **kwargs)
                if args == ('rb',):
                    proxy = MagicMock(wraps=stream)
                    proxy.__enter__.return_value = proxy
                    proxy.__exit__.side_effect = lambda *_: stream.close()
                    def read(size=-1):
                        reads.append(size)
                        self.assertEqual(size, 257)
                        return stream.read(size)
                    proxy.read.side_effect = read
                    return proxy
                return stream
            def grow(*_):
                with original_open(binary, 'ab') as stream:
                    stream.truncate(1024 * 1024)
                return identity()
            with patch.object(bundle, 'MAX_BINARY_BYTES', 256), patch.object(Path, 'open', bounded_open), patch.object(bundle, 'read_probe', side_effect=grow), self.assertRaises(ValueError):
                bundle.produce(temporary, TARGET, VERSION, b'')
            self.assertEqual(reads, [257, 257])
            self.assertFalse((Path(temporary) / 'manifest.json').exists())

    def test_reaped_drained_process_is_not_signalled_again(self):
        for exit_code in (0, 1):
            with self.subTest(exit_code=exit_code), patch.object(bundle.os, 'killpg') as kill:
                if exit_code:
                    with self.assertRaises(ValueError):
                        bundle.bounded_process([sys.executable, '-c', 'raise SystemExit(1)'])
                else:
                    bundle.bounded_process([sys.executable, '-c', 'pass'])
                kill.assert_not_called()

    def test_cleanup_wait_has_a_five_second_deadline_and_closes_pipes(self):
        process = MagicMock()
        process.pid = 12345
        process.wait.side_effect = subprocess.TimeoutExpired('fixture', 5)
        with patch.object(bundle.subprocess, 'Popen', return_value=process), patch.object(bundle.os, 'set_blocking', side_effect=ValueError('fixture setup failure')), patch.object(bundle.os, 'killpg') as kill, self.assertRaisesRegex(ValueError, 'cleanup timed out'):
            bundle.bounded_process(['fixture'])
        kill.assert_called_once_with(process.pid, bundle.signal.SIGKILL)
        process.wait.assert_called_once_with(timeout=5)
        process.stdout.close.assert_called_once()
        process.stderr.close.assert_called_once()

    def test_process_output_failure_timeout_and_inherited_pipe_are_bounded(self):
        programs = ['import sys; sys.exit(1)', 'print("x" * 5000)',
                    'import sys; sys.stderr.write("x" * 5000)',
                    'import time; time.sleep(30)',
                    'import os,time; os.close(1); os.close(2); time.sleep(30)',
                    'import os,time; pid=os.fork(); time.sleep(30) if pid == 0 else os._exit(0)']
        self.assertEqual(len(programs), 6)
        for program in programs:
            with self.subTest(program=program), self.assertRaises(ValueError):
                bundle.bounded_process([sys.executable, '-c', program], timeout=0.3)

    def test_process_returns_bounded_output(self):
        self.assertEqual(bundle.bounded_process([sys.executable, '-c', 'print("ok")']), b'ok\n')


class DaemonBundleExport(unittest.TestCase):
    def test_macos_export_executes_dagger_lane_and_publishes_complete_bundle(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            binary = install_make_fixture(directory)
            sdk = directory / 'sdk'
            (sdk / 'usr/include').mkdir(parents=True)
            (sdk / 'usr/lib').mkdir(parents=True)
            (sdk / 'usr/include/stdio.h').write_bytes(b'fixture')
            (sdk / 'usr/lib/libSystem.tbd').write_bytes(b'fixture')
            exporter = directory / 'exporter'
            exporter.write_text("#!/usr/bin/env python3\nimport json,sys\nfrom pathlib import Path\nassert sys.argv[1:3] == ['-m', 'ci']\ndel sys.argv[1:3]\nPath('dagger-arguments.json').write_text(json.dumps(sys.argv[1:]))\noutput=Path(next(arg.split('=',1)[1] for arg in sys.argv if arg.startswith('--path=')))\noutput.mkdir()\n(output/'gitvane-daemon').write_bytes(b'macos fixture')\n(output/'manifest.json').write_bytes(b'fixture manifest')\n")
            exporter.chmod(0o700)
            install_dagger_fixture(binary, exporter)
            lock = fixture_gate_lock(directory, 'fixture')
            result = subprocess.run(['make', 'build-daemon', f'DAEMON_TARGET={MACOS_TARGET}',
                                     'DAGGER_ENGINE=fixture', f'MACOS_SDK={sdk}'],
                                    cwd=directory, env={**os.environ, 'DAGGER_ENGINE_SLOTS': '1',
                                    'PATH': str(binary) + os.pathsep + os.environ['PATH']},
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            arguments = json.loads((directory / 'dagger-arguments.json').read_text())
            self.assertGreaterEqual(len(arguments), 5)
            self.assertEqual(arguments[0], 'daemon-macos-build')
            self.assertIn(f'--macos-sdk={sdk}', arguments)
            output = directory / 'dist/daemon-bundles' / MACOS_TARGET
            self.assertEqual({path.name for path in output.iterdir()}, {'gitvane-daemon', 'manifest.json'})
            self.assertTrue(lock.is_file())

    def test_failed_export_preserves_previous_bundle_and_valid_export_replaces_it(self):
        for mode in ('failed', 'valid', 'missing-manifest'):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                destination = directory / 'dist' / 'daemon-bundles' / TARGET
                destination.mkdir(parents=True)
                (destination / 'gitvane-daemon').write_text('previous')
                (destination / 'manifest.json').write_text('previous manifest')
                binary = install_make_fixture(directory)
                exporter = directory / 'exporter'
                exporter.write_text("#!/usr/bin/env python3\nimport os,sys\nfrom pathlib import Path\noutput=Path(next(arg.split('=',1)[1] for arg in sys.argv if arg.startswith('--path=')))\noutput.mkdir()\n(output/'gitvane-daemon').write_text('new')\nmode=os.environ['EXPORT_MODE']\nPath('export-ran').write_text(mode)\nif mode=='failed': sys.exit(1)\nif mode=='valid': (output/'manifest.json').write_text('new manifest')\n")
                exporter.chmod(0o700)
                install_dagger_fixture(binary, exporter)
                lock = fixture_gate_lock(directory, 'fixture')
                result = subprocess.run(['make',
                    'build-daemon', f'DAEMON_TARGET={TARGET}', 'DAGGER_ENGINE=fixture'], cwd=directory,
                    env={**os.environ, 'DAGGER_ENGINE_SLOTS': '1', 'EXPORT_MODE': mode,
                         'PATH': str(binary) + os.pathsep + os.environ['PATH']},
                    capture_output=True, text=True)
                self.assertEqual((directory / 'export-ran').read_text(), mode, result.stderr)
                self.assertEqual(result.returncode == 0, mode == 'valid', result.stderr)
                self.assertTrue(lock.is_file(), result.stderr)
                self.assertEqual((destination / 'gitvane-daemon').read_text(), 'new' if mode == 'valid' else 'previous')
                self.assertEqual((destination / 'manifest.json').read_text(), 'new manifest' if mode == 'valid' else 'previous manifest')
                self.assertEqual({path.name for path in destination.parent.iterdir()}, {TARGET})

    def test_publication_failure_and_signal_restore_or_preserve_previous_bundle(self):
        modes = ('publish-failure', 'rollback-failure', 'interrupt')
        self.assertEqual(len(modes), 3)
        for mode in modes:
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                destination = directory / 'dist' / 'daemon-bundles' / TARGET
                destination.mkdir(parents=True)
                old_binary = b'positive last-good daemon fixture'
                old_manifest = b'positive last-good manifest fixture'
                self.assertGreater(len(old_binary), 0)
                self.assertGreater(len(old_manifest), 0)
                (destination / 'gitvane-daemon').write_bytes(old_binary)
                (destination / 'manifest.json').write_bytes(old_manifest)
                binary = install_make_fixture(directory)
                executables = directory / 'executables'
                executables.mkdir()
                exporter = executables / 'exporter'
                exporter.write_text("#!/usr/bin/env python3\nimport sys\nfrom pathlib import Path\noutput=Path(next(arg.split('=',1)[1] for arg in sys.argv if arg.startswith('--path=')))\noutput.mkdir()\n(output/'gitvane-daemon').write_text('new daemon')\n(output/'manifest.json').write_text('new manifest')\n")
                exporter.chmod(0o700)
                install_dagger_fixture(binary, exporter)
                mover = executables / 'mv'
                mover.write_text("#!/usr/bin/env python3\nimport os,shutil,signal,sys\nfrom pathlib import Path\nsource,destination=sys.argv[1:]\nmode=os.environ['PUBLISH_MODE']\nif Path(source).name=='bundle' and mode!='interrupt': sys.exit(1)\nif Path(source).name=='previous' and mode=='rollback-failure': sys.exit(1)\nshutil.move(source,destination)\nif Path(destination).name=='previous' and mode=='interrupt': os.kill(os.getppid(),signal.SIGTERM)\n")
                mover.chmod(0o700)
                lock = fixture_gate_lock(directory, 'fixture')
                result = subprocess.run(['make', 'build-daemon', f'DAEMON_TARGET={TARGET}',
                    'DAGGER_ENGINE=fixture'],
                    cwd=directory, env={**os.environ, 'DAGGER_ENGINE_SLOTS': '1', 'PUBLISH_MODE': mode,
                    'PATH': str(executables) + os.pathsep + str(binary) + os.pathsep + os.environ['PATH']},
                    capture_output=True, text=True, timeout=15)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertTrue(lock.is_file())
                if mode == 'rollback-failure':
                    self.assertFalse(destination.exists())
                    recoveries = list(destination.parent.glob('.export.*/previous'))
                    self.assertEqual(len(recoveries), 1)
                    restored = recoveries[0]
                    self.assertIn(str(restored.relative_to(directory)), result.stderr)
                    self.assertIn('restore it before retrying', result.stderr)
                else:
                    restored = destination
                    self.assertEqual({path.name for path in destination.parent.iterdir()}, {TARGET})
                self.assertEqual((restored / 'gitvane-daemon').read_bytes(), old_binary)
                self.assertEqual((restored / 'manifest.json').read_bytes(), old_manifest)

    def test_first_and_replacement_exports_require_success_and_both_populated_files(self):
        outcomes = []
        for existing in (False, True):
            for mode in ('complete-but-failed', 'empty-binary', 'missing-manifest', 'valid'):
                with self.subTest(existing=existing, mode=mode), tempfile.TemporaryDirectory() as temporary:
                    directory = Path(temporary)
                    destination = directory / 'dist' / 'daemon-bundles' / TARGET
                    if existing:
                        destination.mkdir(parents=True)
                        (destination / 'gitvane-daemon').write_bytes(b'last-good binary')
                        (destination / 'manifest.json').write_bytes(b'last-good manifest')
                        self.assertGreater((destination / 'gitvane-daemon').stat().st_size, 0)
                        self.assertGreater((destination / 'manifest.json').stat().st_size, 0)
                    binary = install_make_fixture(directory)
                    exporter = directory / 'exporter'
                    exporter.write_text("#!/usr/bin/env python3\nimport os,sys\nfrom pathlib import Path\noutput=Path(next(arg.split('=',1)[1] for arg in sys.argv if arg.startswith('--path=')))\noutput.mkdir()\nmode=os.environ['EXPORT_MODE']\n(output/'gitvane-daemon').write_bytes(b'' if mode=='empty-binary' else b'new binary')\nif mode!='missing-manifest': (output/'manifest.json').write_bytes(b'new manifest')\nPath('export-ran').write_text(mode)\nif mode=='complete-but-failed': sys.exit(41)\n")
                    exporter.chmod(0o700)
                    install_dagger_fixture(binary, exporter)
                    lock = fixture_gate_lock(directory, 'fixture')
                    result = subprocess.run(['make', 'build-daemon', f'DAEMON_TARGET={TARGET}',
                        'DAGGER_ENGINE=fixture'],
                        cwd=directory, env={**os.environ, 'DAGGER_ENGINE_SLOTS': '1', 'EXPORT_MODE': mode,
                        'PATH': str(binary) + os.pathsep + os.environ['PATH']},
                        capture_output=True, text=True, timeout=15)
                    self.assertEqual((directory / 'export-ran').read_text(), mode)
                    self.assertEqual(result.returncode == 0, mode == 'valid', result.stderr)
                    self.assertTrue(lock.is_file())
                    self.assertTrue(lock.is_file())
                    if mode == 'valid':
                        self.assertEqual((destination / 'gitvane-daemon').read_bytes(), b'new binary')
                        self.assertEqual((destination / 'manifest.json').read_bytes(), b'new manifest')
                    elif existing:
                        self.assertEqual((destination / 'gitvane-daemon').read_bytes(), b'last-good binary')
                        self.assertEqual((destination / 'manifest.json').read_bytes(), b'last-good manifest')
                    else:
                        self.assertFalse(destination.exists())
                    remaining = {path.name for path in destination.parent.iterdir()}
                    self.assertEqual(remaining, {TARGET} if existing or mode == 'valid' else set())
                    outcomes.append((existing, mode, result.returncode))
        self.assertEqual(len(outcomes), 8)
        self.assertEqual(sum(code == 0 for _, _, code in outcomes), 2)
