import hashlib
import importlib.util
import io
import json
import os
from contextlib import redirect_stdout
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[1] / 'probe_guest_manifest.py'
SPEC = importlib.util.spec_from_file_location('probe_guest_manifest', SCRIPT)
sys.path.insert(0, str(SCRIPT.parent))
probe = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(probe)


class GuestManifestProbeTests(unittest.TestCase):
    def test_guest_manifest_requires_one_matching_read(self):
        outer = {
            'arch': 'x86_64-linux',
            'packages': [{'name': 'busybox'}],
            'rootfsSha256': 'a' * 64,
            'rootfsUncompressedBytes': 12,
            'rootfsShippedBytes': 10,
        }
        embedded = {'arch': outer['arch'], 'packages': outer['packages']}
        line = probe.MANIFEST_PREFIX + json.dumps(embedded)
        self.assertEqual(probe.guest_manifest(line + '\n', outer), embedded)
        for output in ('', line + '\n' + line + '\n', probe.MANIFEST_PREFIX + '{}\n'):
            with self.subTest(output=output), self.assertRaises(ValueError):
                probe.guest_manifest(output, outer)

    def test_sidecar_inventory_rejects_modified_binary(self):
        self.assertGreater(len(probe.SIDECAR_NAMES), 0)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            entries = []
            for name in probe.SIDECAR_NAMES:
                artifact = root / name
                artifact.write_bytes(name.encode())
                artifact.chmod(0o755)
                entries.append({
                    'name': name,
                    'byteLength': artifact.stat().st_size,
                    'sha256': hashlib.sha256(name.encode()).hexdigest(),
                })
            (root / 'manifest.json').write_text(json.dumps({
                'schemaVersion': probe.SIDECAR_SCHEMA,
                'arch': 'x86_64-linux',
                'binaries': entries,
            }))
            self.assertEqual(probe.validate_sidecars(root, 'x86_64-linux'), root / 'cloud-hypervisor')
            (root / 'cloud-hypervisor').write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, 'digest mismatch'):
                probe.validate_sidecars(root, 'x86_64-linux')

    def test_probe_runs_workspace_sidecar_and_records_manifest(self):
        self.assertGreater(len(probe.SIDECAR_NAMES), 0)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            base = root / 'dist/guest-images/x86_64-linux/base'
            sidecars = root / 'dist/sidecars/x86_64-linux'
            base.mkdir(parents=True)
            sidecars.mkdir(parents=True)
            embedded = {'arch': 'x86_64-linux', 'packages': [{'name': 'busybox'}],
                        'kernelSha256': 'b' * 64, 'kernelBytes': 7}
            outer = dict(embedded, rootfsSha256='c' * 64,
                         rootfsUncompressedBytes=12, rootfsShippedBytes=10)
            (base / 'manifest.json').write_text(json.dumps(outer))
            entries = []
            for name in probe.SIDECAR_NAMES:
                artifact = sidecars / name
                artifact.write_bytes(name.encode())
                artifact.chmod(0o755)
                entries.append({
                    'name': name,
                    'byteLength': artifact.stat().st_size,
                    'sha256': hashlib.sha256(name.encode()).hexdigest(),
                })
            (sidecars / 'manifest.json').write_text(json.dumps({
                'schemaVersion': probe.SIDECAR_SCHEMA,
                'arch': 'x86_64-linux',
                'binaries': entries,
            }))
            output = probe.MANIFEST_PREFIX + json.dumps(embedded) + '\n'
            process = SimpleNamespace(returncode=0, stdout=output, stderr='')
            environment = {'GITHUB_SHA': 'f' * 40}
            with patch.object(probe, '__file__', str(root / 'tools/ci/probe_guest_manifest.py')), patch.object(
                probe, 'require_host'
            ), patch.object(probe, 'validate') as validator, patch.object(
                probe.subprocess, 'run', return_value=process
            ) as runner, patch.dict(os.environ, environment, clear=True), redirect_stdout(io.StringIO()):
                probe.probe('x86_64-linux')
            validator.assert_called_once_with(root / 'dist/guest-images/x86_64-linux', 'x86_64-linux')
            command = runner.call_args.args[0]
            self.assertEqual(command[0], str(sidecars / 'cloud-hypervisor'))
            self.assertIn('init=/etc/gitvane/manifest-probe', command[command.index('--cmdline') + 1])
            self.assertIn('readonly=on', command[command.index('--disk') + 1])
            record = json.loads((root / 'dist/guest-probe/x86_64-linux.json').read_text())
            self.assertEqual(record['sourceRevision'], environment['GITHUB_SHA'])
            self.assertTrue(record['inGuestManifestRead'])
            self.assertEqual(record['kernelBytes'], 7)
            self.assertEqual(record['rootfsShippedBytes'], 10)


if __name__ == '__main__':
    unittest.main()
