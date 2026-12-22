import importlib.util
import unittest
from pathlib import Path


MODULE_PATH = Path(__file__).resolve().parents[1] / 'guest_image_pins.py'
SPEC = importlib.util.spec_from_file_location('guest_image_pins', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
pins = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pins)
DIGEST = 'a' * pins.SHA256_HEX_LENGTH
REFERENCE = f'{pins.OCI_REPOSITORY}@sha256:{DIGEST}'
MANIFEST_BYTES = '128'
VALID = ''.join(f'{arch} {artifact} {REFERENCE} {DIGEST} {MANIFEST_BYTES}\n'
                for arch in pins.ARCHITECTURES for artifact in pins.ARTIFACTS)


class GuestImagePinsTests(unittest.TestCase):
    def test_converts_every_architecture_and_artifact(self):
        self.assertGreater(len(pins.ARCHITECTURES), 0)
        self.assertGreater(len(pins.ARTIFACTS), 0)
        expected = ''.join(f'{arch}/{artifact}={REFERENCE} {DIGEST} {MANIFEST_BYTES}\n'
                           for arch in pins.ARCHITECTURES for artifact in pins.ARTIFACTS)
        self.assertEqual(pins.convert(VALID), expected)

    def test_explicit_x86_selection_requires_every_x86_artifact(self):
        architecture = 'x86_64-linux'
        source = ''.join(line for line in VALID.splitlines(keepends=True)
                         if line.startswith(architecture + ' '))
        expected = ''.join(f'{architecture}/{artifact}={REFERENCE} {DIGEST} {MANIFEST_BYTES}\n'
                           for artifact in pins.ARTIFACTS)
        self.assertGreater(len(pins.ARTIFACTS), 0)
        self.assertEqual(pins.convert(source, (architecture,)), expected)
        with self.assertRaisesRegex(ValueError, 'missing architecture or artifact'):
            pins.convert(source.splitlines(keepends=True)[0], (architecture,))
        with self.assertRaisesRegex(ValueError, 'missing architecture or artifact'):
            pins.convert(VALID, (architecture,))

    def test_refuses_missing_artifact(self):
        with self.assertRaisesRegex(ValueError, 'missing architecture or artifact'):
            pins.convert(''.join(VALID.splitlines(keepends=True)[1:]))

    def test_refuses_duplicate_artifact(self):
        with self.assertRaisesRegex(ValueError, 'duplicate artifact'):
            pins.convert(VALID + VALID.splitlines(keepends=True)[0])

    def test_refuses_wrong_repository(self):
        with self.assertRaisesRegex(ValueError, 'malformed OCI reference'):
            pins.convert(VALID.replace(pins.OCI_REPOSITORY, 'ghcr.io/other/guest'))


if __name__ == '__main__':
    unittest.main()
