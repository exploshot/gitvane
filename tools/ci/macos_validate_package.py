import argparse
from pathlib import Path
import plistlib
import struct
import sys
import zipfile


TRAILER_SIZE = 512
SIGNATURE_OFFSET = 296
SUPERBLOB_MAGIC = 0xFADE0CC0
CODE_DIRECTORY_MAGIC = 0xFADE0C02
BLOB_WRAPPER_MAGIC = 0xFADE0B01
CODE_DIRECTORY_SLOT = 0
SIGNATURE_SLOT = 0x10000
TICKET_SLOT = 0x10002


def only_file(directory: Path, pattern: str) -> Path:
    paths = sorted(directory.glob(pattern))
    if len(paths) != 1 or not paths[0].is_file():
        raise ValueError(f'expected exactly one {pattern} in {directory}')
    return paths[0]


def check_zip(path: Path, signed: bool, notarized: bool) -> None:
    with zipfile.ZipFile(path) as archive:
        names = archive.namelist()
        if not names or len(names) != len(set(names)):
            raise ValueError('app archive is empty or has duplicate entries')
        if archive.testzip() is not None:
            raise ValueError('app archive checksum failed')
        roots = {name.split('/', 1)[0] for name in names}
        if len(roots) != 1 or not next(iter(roots)).endswith('.app'):
            raise ValueError('app archive has an invalid root')
        root = next(iter(roots))
        if any(name.startswith('/') or '..' in Path(name).parts for name in names):
            raise ValueError('app archive has an unsafe path')
        plist = plistlib.loads(archive.read(f'{root}/Contents/Info.plist'))
        executable = plist['CFBundleExecutable']
        required = (
            f'{root}/Contents/MacOS/{executable}',
            f'{root}/Contents/MacOS/gitvane-structural-helper',
            f'{root}/Contents/Resources/daemon-bundles/aarch64-apple-darwin/gitvane-daemon',
        )
        if any(name not in names or archive.getinfo(name).file_size == 0 for name in required):
            raise ValueError('app archive is missing a required executable')
        if signed:
            sealed = f'{root}/Contents/_CodeSignature/CodeResources'
            if sealed not in names or archive.getinfo(sealed).file_size == 0:
                raise ValueError('app signature seal is missing')
        if notarized:
            ticket = f'{root}/Contents/CodeResources'
            if ticket not in names or archive.getinfo(ticket).file_size == 0:
                raise ValueError('app stapled ticket is missing')


def signature_slots(path: Path) -> set[int]:
    size = path.stat().st_size
    if size < TRAILER_SIZE:
        raise ValueError('DMG trailer is missing')
    with path.open('rb') as image:
        image.seek(-TRAILER_SIZE, 2)
        trailer = image.read(TRAILER_SIZE)
        if trailer[:4] != b'koly':
            raise ValueError('DMG trailer is invalid')
        offset, length = struct.unpack_from('>QQ', trailer, SIGNATURE_OFFSET)
        if not offset or not length:
            return set()
        if offset + length != size - TRAILER_SIZE or length < 12:
            raise ValueError('DMG signature bounds are invalid')
        image.seek(offset)
        signature = image.read(length)
    magic, declared_length, count = struct.unpack_from('>III', signature)
    if magic != SUPERBLOB_MAGIC or declared_length != length or 12 + count * 8 > length:
        raise ValueError('DMG signature header is invalid')
    slots = set()
    for index in range(count):
        slot, location = struct.unpack_from('>II', signature, 12 + index * 8)
        if slot in slots or location < 12 + count * 8 or location + 8 > length:
            raise ValueError('DMG signature slot is invalid')
        blob_magic, blob_length = struct.unpack_from('>II', signature, location)
        if blob_length <= 8 or location + blob_length > length:
            raise ValueError('DMG signature blob is invalid')
        expected_magic = CODE_DIRECTORY_MAGIC if slot == CODE_DIRECTORY_SLOT else BLOB_WRAPPER_MAGIC
        if slot in {CODE_DIRECTORY_SLOT, SIGNATURE_SLOT, TICKET_SLOT} and blob_magic != expected_magic:
            raise ValueError('DMG signature blob type is invalid')
        slots.add(slot)
    return slots


def validate(directory: Path, require_notarized: bool) -> None:
    mode = (directory / 'signing.txt').read_text().strip()
    if mode not in {'unsigned', 'signed', 'notarized'}:
        raise ValueError('unexpected signing mode')
    if require_notarized and mode != 'notarized':
        raise ValueError('release requires notarized signing mode')
    zip_path = only_file(directory, '*.app.zip')
    dmg_path = only_file(directory, '*.dmg')
    check_zip(zip_path, mode != 'unsigned', mode == 'notarized')
    slots = signature_slots(dmg_path)
    if mode != 'unsigned' and not {CODE_DIRECTORY_SLOT, SIGNATURE_SLOT}.issubset(slots):
        raise ValueError('DMG code signature is missing')
    if mode == 'notarized' and TICKET_SLOT not in slots:
        raise ValueError('DMG stapled ticket is missing')


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument('directory', type=Path)
    parser.add_argument('--require-notarized', action='store_true')
    args = parser.parse_args()
    try:
        validate(args.directory, args.require_notarized)
    except (OSError, ValueError, KeyError, zipfile.BadZipFile) as error:
        print(f'macOS package validation failed: {error}', file=sys.stderr)
        raise SystemExit(1) from error


if __name__ == '__main__':
    main()
