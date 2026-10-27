import hashlib
from pathlib import Path
import plistlib
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import macos_codesign as codesign
import macos_validate_package as validator


TICKET = b's8ch' + struct.pack('<I', codesign.TICKET_VERSION) + b'12345678'


def dmg(slots):
    count = len(slots)
    if not count:
        trailer = bytearray(codesign.TRAILER_SIZE)
        trailer[:4] = b'koly'
        return b'disk-image-bytes' + trailer
    header = bytearray(struct.pack('>III', codesign.SUPERBLOB_MAGIC, 0, count))
    blobs = bytearray()
    for slot in slots:
        header.extend(struct.pack('>II', slot, 12 + count * 8 + len(blobs)))
        magic = codesign.CODE_DIRECTORY_MAGIC if slot == codesign.CODE_DIRECTORY_SLOT else codesign.BLOB_WRAPPER_MAGIC
        blobs.extend(struct.pack('>II', magic, 9) + b'x')
    signature = header + blobs
    struct.pack_into('>I', signature, 4, len(signature))
    trailer = bytearray(codesign.TRAILER_SIZE)
    trailer[:4] = b'koly'
    struct.pack_into('>QQ', trailer, codesign.SIGNATURE_OFFSET, 16, len(signature))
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
            archive.writestr(f'{root}/CodeResources', ticket if isinstance(ticket, bytes) else TICKET)


def code_directory(data, resources=b'resources', info=None):
    page_size = 16
    count = (len(data) + page_size - 1) // page_size
    special_count = 3
    hash_offset = 64 + special_count * codesign.SHA256_SIZE
    result = bytearray(hash_offset + count * codesign.SHA256_SIZE)
    struct.pack_into('>IIIIIIIII', result, 0, codesign.CODE_DIRECTORY_MAGIC,
                     len(result), 0x20200, 0, hash_offset, 0, special_count, count, len(data))
    struct.pack_into('>BBBB', result, 36, codesign.SHA256_SIZE, codesign.SHA256_TYPE, 0, 4)
    start = hash_offset - 3 * codesign.SHA256_SIZE
    result[start:start + codesign.SHA256_SIZE] = hashlib.sha256(resources).digest()
    if info is not None:
        start = hash_offset - codesign.SHA256_SIZE
        result[start:start + codesign.SHA256_SIZE] = hashlib.sha256(info).digest()
    for index in range(count):
        start = index * page_size
        offset = hash_offset + index * codesign.SHA256_SIZE
        result[offset:offset + codesign.SHA256_SIZE] = hashlib.sha256(data[start:start + page_size]).digest()
    return bytes(result)


def signed_dmg():
    content = b'actual disk image bytes'
    trailer = bytearray(codesign.TRAILER_SIZE)
    trailer[:4] = b'koly'
    struct.pack_into('>QQ', trailer, 216, 0, len(content))
    struct.pack_into('>Q', trailer, codesign.SIGNATURE_OFFSET, len(content))
    special_count = codesign.DMG_REPRESENTATION_SLOT
    hash_offset = 64 + special_count * codesign.SHA256_SIZE
    directory = bytearray(hash_offset + codesign.SHA256_SIZE)
    struct.pack_into('>IIIIIIIII', directory, 0, codesign.CODE_DIRECTORY_MAGIC,
                     len(directory), 0x20100, 0, hash_offset, 0, special_count, 1, len(content))
    struct.pack_into('>BBBB', directory, 36, codesign.SHA256_SIZE, codesign.SHA256_TYPE, 0, 0)
    start = hash_offset - special_count * codesign.SHA256_SIZE
    directory[start:start + codesign.SHA256_SIZE] = hashlib.sha256(trailer).digest()
    directory[hash_offset:hash_offset + codesign.SHA256_SIZE] = hashlib.sha256(content).digest()
    blobs = [bytes(directory), struct.pack('>II', codesign.BLOB_WRAPPER_MAGIC, 9) + b'x',
             struct.pack('>II', codesign.BLOB_WRAPPER_MAGIC, 8 + len(TICKET)) + TICKET]
    slots = [codesign.CODE_DIRECTORY_SLOT, codesign.SIGNATURE_SLOT, codesign.TICKET_SLOT]
    signature = bytearray(struct.pack('>III', codesign.SUPERBLOB_MAGIC, 0, len(blobs)))
    offset = 12 + len(blobs) * 8
    for slot, blob in zip(slots, blobs):
        signature.extend(struct.pack('>II', slot, offset))
        offset += len(blob)
    for blob in blobs:
        signature.extend(blob)
    struct.pack_into('>I', signature, 4, len(signature))
    struct.pack_into('>QQ', trailer, codesign.SIGNATURE_OFFSET, len(content), len(signature))
    return content + signature + trailer


class PackageValidationTests(unittest.TestCase):
    def test_unsigned_package_passes_nonrelease_validation(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'unsigned', [])
            validator.validate(directory, False)

    def test_fake_signature_and_ticket_cannot_pass_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'notarized', [codesign.CODE_DIRECTORY_SLOT,
                                            codesign.SIGNATURE_SLOT, codesign.TICKET_SLOT])
            with self.assertRaisesRegex(ValueError, 'signed executable is not arm64 Mach-O'):
                validator.validate(directory, True)

    def test_missing_app_ticket_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'notarized', [codesign.CODE_DIRECTORY_SLOT,
                                            codesign.SIGNATURE_SLOT, codesign.TICKET_SLOT], False)
            with self.assertRaisesRegex(ValueError, 'app stapled ticket is missing'):
                validator.validate(directory, True)

    def test_invalid_app_ticket_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'notarized', [codesign.CODE_DIRECTORY_SLOT,
                                            codesign.SIGNATURE_SLOT, codesign.TICKET_SLOT], b'ticket')
            with self.assertRaisesRegex(ValueError, 'stapled ticket is invalid'):
                validator.validate(directory, True)

    def test_unsigned_package_cannot_pass_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / 'package'
            package(directory, 'unsigned', [])
            with self.assertRaisesRegex(ValueError, 'release requires notarized'):
                validator.validate(directory, True)

    def test_missing_dmg_ticket_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'GitVane.dmg'
            path.write_bytes(dmg([codesign.CODE_DIRECTORY_SLOT, codesign.SIGNATURE_SLOT]))
            with self.assertRaisesRegex(ValueError, 'DMG stapled ticket is missing'):
                codesign.verify_dmg(path, True)

    def test_missing_dmg_code_directory_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'GitVane.dmg'
            path.write_bytes(dmg([codesign.SIGNATURE_SLOT, codesign.TICKET_SLOT]))
            with self.assertRaisesRegex(ValueError, 'DMG code signature is missing'):
                codesign.verify_dmg(path, True)

    def test_invalid_dmg_ticket_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'GitVane.dmg'
            path.write_bytes(dmg([codesign.CODE_DIRECTORY_SLOT, codesign.SIGNATURE_SLOT,
                                  codesign.TICKET_SLOT]))
            with self.assertRaisesRegex(ValueError, 'stapled ticket is invalid'):
                codesign.verify_dmg(path, True)

    def test_corrupt_dmg_signature_bounds_fail(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'GitVane.dmg'
            image = bytearray(dmg([codesign.CODE_DIRECTORY_SLOT, codesign.SIGNATURE_SLOT,
                                   codesign.TICKET_SLOT]))
            struct.pack_into('>Q', image, len(image) - codesign.TRAILER_SIZE + codesign.SIGNATURE_OFFSET, 4096)
            path.write_bytes(image)
            with self.assertRaisesRegex(ValueError, 'DMG signature bounds are invalid'):
                codesign.verify_dmg(path, True)

    def test_code_directory_detects_data_tampering(self):
        data = b'actual disk image bytes'
        directory = code_directory(data)
        codesign.verify_code_directory(directory, data, len(data))
        with self.assertRaisesRegex(ValueError, 'signed data digest failed'):
            codesign.verify_code_directory(directory, b'altered disk image bytes', len(data))

    def test_macho_signature_padding_must_be_zero(self):
        directory = code_directory(b'content')
        signature = bytearray(struct.pack('>III', codesign.SUPERBLOB_MAGIC, 20 + len(directory), 1))
        signature.extend(struct.pack('>II', codesign.CODE_DIRECTORY_SLOT, 20))
        signature.extend(directory)
        self.assertEqual(len(codesign.signature_blobs(signature + b'\x00\x00')), 1)
        with self.assertRaisesRegex(ValueError, 'code signature header is invalid'):
            codesign.signature_blobs(signature + b'\x00\x01')

    def test_code_directory_detects_seal_tampering(self):
        directory = code_directory(b'image')
        codesign.verify_special_slot(directory, 3, b'resources')
        with self.assertRaisesRegex(ValueError, 'app seal digest failed'):
            codesign.verify_special_slot(directory, 3, b'changed')

    def test_archive_detects_sealed_resource_tampering(self):
        root = 'GitVane.app'
        contents = f'{root}/Contents/'
        info = plistlib.dumps({'CFBundleExecutable': 'ngg'})
        resource = b'icon bytes'
        seal = plistlib.dumps({'files2': {
            'Resources/icon.icns': {'hash2': hashlib.sha256(resource).digest()},
            'Resources/daemon-bundles/aarch64-apple-darwin/gitvane-daemon': {
                'hash2': hashlib.sha256(b'executable').digest()},
        }})
        directory = code_directory(b'executable', seal, info)
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'GitVane.app.zip'
            for icon in (resource, b'tampered'):
                with zipfile.ZipFile(path, 'w') as archive:
                    for name, data in {
                        'Info.plist': info,
                        '_CodeSignature/CodeResources': seal,
                        'MacOS/ngg': b'executable',
                        'MacOS/gitvane-structural-helper': b'executable',
                        'Resources/icon.icns': icon,
                        'Resources/daemon-bundles/aarch64-apple-darwin/gitvane-daemon': b'executable',
                    }.items():
                        archive.writestr(contents + name, data)
                with zipfile.ZipFile(path) as archive, patch.object(codesign, 'verify_macho', return_value=directory):
                    if icon == resource:
                        codesign.verify_app_archive(archive, root, 'ngg')
                    else:
                        with self.assertRaisesRegex(ValueError, 'app sealed resource digest failed'):
                            codesign.verify_app_archive(archive, root, 'ngg')

    def test_dmg_detects_payload_and_trailer_tampering(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'GitVane.dmg'
            image = signed_dmg()
            path.write_bytes(image)
            with patch.object(codesign, 'verify_cms'):
                self.assertEqual(len(codesign.verify_dmg(path, True)), 3)
                altered = bytearray(image)
                altered[1] ^= 1
                path.write_bytes(altered)
                with self.assertRaisesRegex(ValueError, 'signed data digest failed'):
                    codesign.verify_dmg(path, True)
                altered = bytearray(image)
                altered[-codesign.TRAILER_SIZE + 16] ^= 1
                path.write_bytes(altered)
                with self.assertRaisesRegex(ValueError, 'app seal digest failed'):
                    codesign.verify_dmg(path, True)

    def test_cms_verification_failure_rejects_signature(self):
        failure = type('Result', (), {'returncode': 1})()
        blob = struct.pack('>II', codesign.BLOB_WRAPPER_MAGIC, 9) + b'x'
        with patch.object(codesign.subprocess, 'run', return_value=failure) as run:
            with self.assertRaisesRegex(ValueError, 'CMS signature verification failed'):
                codesign.verify_cms(b'directory', blob)
        self.assertIn('-verify', run.call_args.args[0])
        self.assertIn('-content', run.call_args.args[0])
        self.assertIn('-ignore_critical', run.call_args.args[0])
        self.assertNotIn('-noverify', run.call_args.args[0])


if __name__ == '__main__':
    unittest.main()
