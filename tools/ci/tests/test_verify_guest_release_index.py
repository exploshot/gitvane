import importlib.util
import json
import sys
import unittest
from pathlib import Path

INPUTS = (
    'tools/ci/verify_guest_release_index.py',
)


TOOLS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(TOOLS))
SCRIPT = TOOLS / 'verify_guest_release_index.py'
SPEC = importlib.util.spec_from_file_location('verify_guest_release_index', SCRIPT)
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)


class GuestReleaseIndexTests(unittest.TestCase):
    def release_inputs(self):
        pins = []
        manifests = []
        for index, (arch, artifact) in enumerate(
            ((arch, artifact) for arch in release.ARCHITECTURES
             for artifact in release.ARTIFACTS), start=1
        ):
            digest = f'sha256:{index:064x}'
            pins.append(f'{arch} {artifact} ghcr.io/exploshot/gitvane-agent-guest@{digest} '
                        f'{index:064x} 42')
            manifests.append({
                'mediaType': release.OCI_MANIFEST_MEDIA_TYPE,
                'digest': digest,
                'size': 42,
            })
        return '\n'.join(pins) + '\n', {'schemaVersion': 2, 'manifests': manifests}

    def test_complete_index_matches_every_pinned_digest(self):
        pins, index = self.release_inputs()
        self.assertEqual(len(index['manifests']), len(release.ARCHITECTURES) * len(release.ARTIFACTS))
        release.verify(pins, json.dumps(index))

    def test_x86_index_matches_only_x86_pins(self):
        pins, index = self.release_inputs()
        architecture = 'x86_64-linux'
        selected_pins = ''.join(line for line in pins.splitlines(keepends=True)
                                if line.startswith(architecture + ' '))
        selected_manifests = index['manifests'][:len(release.ARTIFACTS)]
        self.assertEqual(len(selected_pins.splitlines()), len(release.ARTIFACTS))
        self.assertEqual(len(selected_manifests), len(release.ARTIFACTS))
        index['manifests'] = selected_manifests
        release.verify(selected_pins, json.dumps(index), (architecture,))
        with self.assertRaisesRegex(ValueError, 'missing architecture or artifact'):
            release.verify(selected_pins, json.dumps(index))
        index['manifests'].pop()
        with self.assertRaisesRegex(ValueError, 'population'):
            release.verify(selected_pins, json.dumps(index), (architecture,))

    def test_missing_or_substituted_manifest_fails(self):
        pins, index = self.release_inputs()
        index['manifests'].pop()
        with self.assertRaisesRegex(ValueError, 'population'):
            release.verify(pins, json.dumps(index))
        pins, index = self.release_inputs()
        index['manifests'][0]['digest'] = 'sha256:' + 'f' * 64
        with self.assertRaisesRegex(ValueError, 'does not match'):
            release.verify(pins, json.dumps(index))


if __name__ == '__main__':
    unittest.main()
