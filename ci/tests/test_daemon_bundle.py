import hashlib
import importlib.util
import json
import os
import subprocess
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('daemon_bundle', ROOT / 'tools/ci/daemon_bundle.py')
bundle = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(bundle)
TARGET = 'x86_64-unknown-linux-musl'
VERSION = '0.1.0'


def elf(machine=62, extra_type=None, dynamic_tag=0):
    count = 1 if extra_type is None else 2
    data = bytearray(64 + 56 * count + 32)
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


class DaemonBundle(unittest.TestCase):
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
        self.assertEqual(len(changes), 7)
        for key, value in changes.items():
            probe = identity() | {key: value}
            with self.subTest(key=key), patch.object(bundle, 'bounded_process', return_value=json.dumps(probe).encode()), self.assertRaises(ValueError):
                bundle.read_probe('/unused', TARGET, VERSION)
        with patch.object(bundle, 'bounded_process', return_value=json.dumps(identity()).encode()):
            self.assertEqual(bundle.read_probe('/unused', TARGET, VERSION), identity())

    def test_manifest_describes_final_copied_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            data = bytes(elf())
            binary.write_bytes(data)
            binary.chmod(0o755)
            with patch.object(bundle, 'read_probe', return_value=identity()):
                result = bundle.produce(temporary, TARGET, VERSION)
            self.assertEqual(result, dict(schemaVersion=1, product='gitvane-daemon',
                binaryVersion=VERSION, protocolVersion=1, target=TARGET,
                byteLength=len(data), sha256=hashlib.sha256(data).hexdigest()))
            self.assertEqual(json.loads((Path(temporary) / 'manifest.json').read_text()), result)
            self.assertEqual({path.name for path in Path(temporary).iterdir()}, {'gitvane-daemon', 'manifest.json'})
            with self.assertRaises(ValueError):
                bundle.produce(temporary, TARGET, VERSION)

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
                    bundle.produce(temporary, TARGET, VERSION)
                self.assertFalse((Path(temporary) / 'manifest.json').exists())

    def test_rejects_mutation_during_probe(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / 'gitvane-daemon'
            binary.write_bytes(elf())
            binary.chmod(0o755)
            def mutate(*_):
                binary.write_bytes(b'changed')
                return identity()
            with patch.object(bundle, 'read_probe', side_effect=mutate), self.assertRaises(ValueError):
                bundle.produce(temporary, TARGET, VERSION)

    def test_growth_during_probe_uses_a_capped_reread(self):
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
                bundle.produce(temporary, TARGET, VERSION)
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
        self.assertEqual(bundle.bounded_process([sys.executable, '-c', 'print("ok")']), b'ok\n')


class DaemonBundleExport(unittest.TestCase):
    def test_failed_export_preserves_previous_bundle_and_valid_export_replaces_it(self):
        for mode in ('failed', 'valid', 'missing-manifest'):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                destination = directory / 'dist' / 'daemon-bundles' / TARGET
                destination.mkdir(parents=True)
                (destination / 'gitvane-daemon').write_text('previous')
                (destination / 'manifest.json').write_text('previous manifest')
                (directory / 'Makefile').write_text((ROOT / 'Makefile').read_text())
                gate = directory / 'tools/ci/gate.py'
                gate.parent.mkdir(parents=True)
                gate.write_text((ROOT / 'tools/ci/gate.py').read_text())
                exporter = directory / 'exporter'
                exporter.write_text("#!/usr/bin/env python3\nimport os,sys\nfrom pathlib import Path\noutput=Path(next(arg.split('=',1)[1] for arg in sys.argv if arg.startswith('--path=')))\noutput.mkdir()\n(output/'gitvane-daemon').write_text('new')\nmode=os.environ['EXPORT_MODE']\nPath('export-ran').write_text(mode)\nif mode=='failed': sys.exit(1)\nif mode=='valid': (output/'manifest.json').write_text('new manifest')\n")
                exporter.chmod(0o700)
                binary = directory / 'bin'
                binary.mkdir()
                nix = binary / 'nix'
                nix.write_text('#!/bin/sh\nexit 99\n')
                nix.chmod(0o700)
                lock = directory / 'gate.lock'
                result = subprocess.run(['make',
                    'daemon-bundle', f'DAEMON_TARGET={TARGET}', f'DAGGER_RUN={exporter}',
                    f'GATE_LOCK={lock}', 'GATE_RAW_LOG=unused'], cwd=directory,
                    env={**os.environ, 'EXPORT_MODE': mode,
                         'PATH': str(binary) + os.pathsep + os.environ['PATH']},
                    capture_output=True, text=True)
                self.assertEqual((directory / 'export-ran').read_text(), mode, result.stderr)
                self.assertEqual(result.returncode == 0, mode == 'valid', result.stderr)
                self.assertFalse(lock.exists(), result.stderr)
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
                overrides = '\ngate-lock-acquire:\n\t@mkdir "$(GATE_LOCK)"\ngate-lock-release:\n\t@rmdir "$(GATE_LOCK)"\n\t@touch gate-released\n'
                (directory / 'Makefile').write_text((ROOT / 'Makefile').read_text() + overrides)
                executables = directory / 'executables'
                executables.mkdir()
                exporter = executables / 'exporter'
                exporter.write_text("#!/usr/bin/env python3\nimport sys\nfrom pathlib import Path\noutput=Path(next(arg.split('=',1)[1] for arg in sys.argv if arg.startswith('--path=')))\noutput.mkdir()\n(output/'gitvane-daemon').write_text('new daemon')\n(output/'manifest.json').write_text('new manifest')\n")
                exporter.chmod(0o700)
                mover = executables / 'mv'
                mover.write_text("#!/usr/bin/env python3\nimport os,shutil,signal,sys\nfrom pathlib import Path\nsource,destination=sys.argv[1:]\nmode=os.environ['PUBLISH_MODE']\nif Path(source).name=='bundle' and mode!='interrupt': sys.exit(1)\nif Path(source).name=='previous' and mode=='rollback-failure': sys.exit(1)\nshutil.move(source,destination)\nif Path(destination).name=='previous' and mode=='interrupt': os.kill(os.getppid(),signal.SIGTERM)\n")
                mover.chmod(0o700)
                lock = directory / 'gate-lock'
                result = subprocess.run(['make', 'daemon-bundle', f'DAEMON_TARGET={TARGET}',
                    f'DAGGER_RUN={exporter}', f'GATE_LOCK={lock}', 'GATE_RAW_LOG=unused'],
                    cwd=directory, env={**os.environ, 'PUBLISH_MODE': mode,
                    'PATH': str(executables) + os.pathsep + os.environ['PATH']},
                    capture_output=True, text=True, timeout=15)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertFalse(lock.exists())
                self.assertTrue((directory / 'gate-released').is_file())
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
                    overrides = '\ngate-lock-acquire:\n\t@mkdir "$(GATE_LOCK)"\ngate-lock-release:\n\t@rmdir "$(GATE_LOCK)"\n\t@touch gate-released\n'
                    (directory / 'Makefile').write_text((ROOT / 'Makefile').read_text() + overrides)
                    exporter = directory / 'exporter'
                    exporter.write_text("#!/usr/bin/env python3\nimport os,sys\nfrom pathlib import Path\noutput=Path(next(arg.split('=',1)[1] for arg in sys.argv if arg.startswith('--path=')))\noutput.mkdir()\nmode=os.environ['EXPORT_MODE']\n(output/'gitvane-daemon').write_bytes(b'' if mode=='empty-binary' else b'new binary')\nif mode!='missing-manifest': (output/'manifest.json').write_bytes(b'new manifest')\nPath('export-ran').write_text(mode)\nif mode=='complete-but-failed': sys.exit(41)\n")
                    exporter.chmod(0o700)
                    lock = directory / 'gate-lock'
                    result = subprocess.run(['make', 'daemon-bundle', f'DAEMON_TARGET={TARGET}',
                        f'DAGGER_RUN={exporter}', f'GATE_LOCK={lock}', 'GATE_RAW_LOG=unused'],
                        cwd=directory, env={**os.environ, 'EXPORT_MODE': mode},
                        capture_output=True, text=True, timeout=15)
                    self.assertEqual((directory / 'export-ran').read_text(), mode)
                    self.assertEqual(result.returncode == 0, mode == 'valid', result.stderr)
                    self.assertFalse(lock.exists())
                    self.assertTrue((directory / 'gate-released').is_file())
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
