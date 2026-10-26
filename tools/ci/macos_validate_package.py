import argparse
from pathlib import Path
import plistlib
import struct
import sys
import zipfile

import macos_codesign


TRAILER_SIZE = macos_codesign.TRAILER_SIZE
SIGNATURE_OFFSET = macos_codesign.SIGNATURE_OFFSET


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
            macos_codesign.verify_ticket(archive.read(ticket))
        if signed:
            macos_codesign.verify_app_archive(archive, root, executable)


def check_unsigned_dmg(path: Path) -> None:
    size = path.stat().st_size
    if size < TRAILER_SIZE:
        raise ValueError('DMG trailer is missing')
    with path.open('rb') as image:
        image.seek(-TRAILER_SIZE, 2)
        trailer = image.read(TRAILER_SIZE)
        if trailer[:4] != b'koly':
            raise ValueError('DMG trailer is invalid')
        offset, length = struct.unpack_from('>QQ', trailer, SIGNATURE_OFFSET)
        if offset or length:
            raise ValueError('unsigned DMG contains a signature')


def validate(directory: Path, require_notarized: bool) -> None:
    mode = (directory / 'signing.txt').read_text().strip()
    if mode not in {'unsigned', 'signed', 'notarized'}:
        raise ValueError('unexpected signing mode')
    if require_notarized and mode != 'notarized':
        raise ValueError('release requires notarized signing mode')
    zip_path = only_file(directory, '*.app.zip')
    dmg_path = only_file(directory, '*.dmg')
    check_zip(zip_path, mode != 'unsigned', mode == 'notarized')
    if mode == 'unsigned':
        check_unsigned_dmg(dmg_path)
    else:
        macos_codesign.verify_dmg(dmg_path, mode == 'notarized')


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
