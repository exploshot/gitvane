import importlib.util
import unittest
from pathlib import Path


MODULE_PATH = Path(__file__).resolve().parents[1] / 'guest_image_pins.py'
SPEC = importlib.util.spec_from_file_location('guest_image_pins', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
pins = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pins)
X86_REFERENCE = f'{pins.OCI_REPOSITORY}@sha256:{"a" * 64}'
ARM_REFERENCE = f'{pins.OCI_REPOSITORY}@sha256:{"b" * 64}'
X86_MANIFEST = 'c' * 64
ARM_MANIFEST = 'd' * 64
VALID = (f'x86_64-linux {X86_REFERENCE} {X86_MANIFEST}\n'
         f'aarch64-linux {ARM_REFERENCE} {ARM_MANIFEST}\n')


class GuestImagePinsTests(unittest.TestCase):
    def test_converts_both_architectures_to_runtime_format(self):
        self.assertEqual(pins.convert(VALID),
                         f'x86_64-linux={X86_MANIFEST}\naarch64-linux={ARM_MANIFEST}\n')

    def test_refuses_missing_architecture(self):
        with self.assertRaisesRegex(ValueError, 'missing architecture'):
            pins.convert(VALID.splitlines(keepends=True)[0])

    def test_refuses_duplicate_architecture(self):
        with self.assertRaisesRegex(ValueError, 'duplicate architecture'):
            pins.convert(VALID + VALID.splitlines(keepends=True)[0])

    def test_refuses_malformed_manifest_digest(self):
        with self.assertRaisesRegex(ValueError, 'malformed manifest digest'):
            pins.convert(VALID.replace(X86_MANIFEST, 'not-a-digest'))

    def test_refuses_malformed_oci_digest(self):
        with self.assertRaisesRegex(ValueError, 'malformed OCI reference'):
            pins.convert(VALID.replace(X86_REFERENCE, X86_REFERENCE[:-1]))

    def test_refuses_wrong_repository(self):
        with self.assertRaisesRegex(ValueError, 'malformed OCI reference'):
            pins.convert(VALID.replace(pins.OCI_REPOSITORY, 'ghcr.io/other/guest'))

    def test_refuses_extra_architecture(self):
        with self.assertRaisesRegex(ValueError, 'unsupported architecture'):
            pins.convert(VALID + f'other-linux {ARM_REFERENCE} {ARM_MANIFEST}\n')

    def test_refuses_empty_artifact(self):
        with self.assertRaisesRegex(ValueError, 'empty'):
            pins.convert('')


if __name__ == '__main__':
    unittest.main()
