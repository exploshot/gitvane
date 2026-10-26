import importlib.util
from pathlib import Path
import plistlib
import struct
import tempfile
import unittest
import zipfile


MODULE = Path(__file__).resolve().parents[1] / 'macos_validate_package.py'
SPEC = importlib.util.spec_from_file_location('macos_validate_package', MODULE)
validator = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(validator)


def dmg(slots):
    count = len(slots)
    if not count:
        trailer = bytearray(validator.TRAILER_SIZE)
        trailer[:4] = b'koly'
        return b'disk-image-bytes' + trailer
    header = bytearray(struct.pack('>III', validator.SUPERBLOB_MAGIC, 0, count))
    blobs = bytearray()
    for slot in slots:
        header.extend(struct.pack('>II', slot, 12 + count * 8 + len(blobs)))
        magic = validator.CODE_DIRECTORY_MAGIC if slot == validator.CODE_DIRECTORY_SLOT else validator.BLOB_WRAPPER_MAGIC
        blobs.extend(struct.pack('>II', magic, 9) + b'x')
    signature = header + blobs
    struct.pack_into('>I', signature, 4, len(signature))
    trailer = bytearray(validator.TRAILER_SIZE)
    trailer[:4] = b'koly'
    struct.pack_into('>QQ', trailer, validator.SIGNATURE_OFFSET, 16, len(signature))
    return b'disk-image-bytes' + signature + trailer


def package(directory, mode, slots, ticket=True):
    directory.mkdir()
    (directory / 'signing.txt').write_text(mode + '\n')
    (directory / 'GitVane.dmg').write_bytes(dmg(slots))
    root = 'GitVane.app/Contents'
    plist = plistlib.dumps({'CFBundleExecutable': 'ngg'})
    with zipfile.ZipFile(directory / 'GitVane.app.zip', 'w') as archive:
        archive.writestr(f'{root}/Info.plist', plist)
        for name in ('MacOS/ngg', 'MacOS/gitvane-structural-helper',
                     'Resources/daemon-bundles/aarch64-apple-darwin/gitvane-daemon',
                     '_CodeSignature/CodeResources'):
            archive.writestr(f'{root}/{name}', b'content')
        if ticket:
            archive.writestr(f'{root}/CodeResources', b'ticket')


class PackageValidationTests(unittest.TestCase):
    def test_notarized_package_with_both_tickets_passes(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'notarized', [validator.CODE_DIRECTORY_SLOT, validator.SIGNATURE_SLOT, validator.TICKET_SLOT])
            validator.validate(directory, True)

    def test_missing_dmg_ticket_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'notarized', [validator.CODE_DIRECTORY_SLOT, validator.SIGNATURE_SLOT])
            with self.assertRaisesRegex(ValueError, 'DMG stapled ticket is missing'):
                validator.validate(directory, True)

    def test_missing_dmg_code_directory_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'notarized', [validator.SIGNATURE_SLOT, validator.TICKET_SLOT])
            with self.assertRaisesRegex(ValueError, 'DMG code signature is missing'):
                validator.validate(directory, True)

    def test_missing_app_ticket_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'notarized', [validator.CODE_DIRECTORY_SLOT, validator.SIGNATURE_SLOT, validator.TICKET_SLOT], False)
            with self.assertRaisesRegex(ValueError, 'stapled ticket is missing'):
                validator.validate(directory, True)

    def test_unsigned_package_cannot_pass_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'unsigned', [])
            with self.assertRaisesRegex(ValueError, 'release requires notarized'):
                validator.validate(directory, True)

    def test_corrupt_dmg_signature_bounds_fail(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'notarized', [validator.CODE_DIRECTORY_SLOT, validator.SIGNATURE_SLOT, validator.TICKET_SLOT])
            image = bytearray((directory / 'GitVane.dmg').read_bytes())
            struct.pack_into('>Q', image, len(image) - validator.TRAILER_SIZE + validator.SIGNATURE_OFFSET, 4096)
            (directory / 'GitVane.dmg').write_bytes(image)
            with self.assertRaisesRegex(ValueError, 'DMG signature bounds are invalid'):
                validator.validate(directory, True)


if __name__ == '__main__':
    unittest.main()
