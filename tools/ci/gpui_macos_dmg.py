import hashlib
import os
import plistlib
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from dmg_read import (APP_NAME, APPLICATIONS, BLOCK_MAGIC, CHUNK_END, CHUNK_ZLIB, ROOT_MODE,
                      SECTOR_SIZE, TRAILER_MAGIC, TRAILER_SIZE, check)

VOLUME_NAME = 'GitVane'
CHUNK_SECTORS = 2048
COMPRESSION_LEVEL = 6
CHECKSUM_CRC32 = 2
CHECKSUM_BITS = 32
IMAGE_VARIANT_PARTITIONS = 2
SERIAL_DIGITS = 16


def checksum(value: int) -> bytes:
    return struct.pack('>III', CHECKSUM_CRC32, CHECKSUM_BITS, value) + bytes(124)


def chunk(kind: int, sector: int, count: int, offset: int, length: int) -> bytes:
    return struct.pack('>IIQQQQ', kind, 0, sector, count, offset, length)


def write_udif(raw: Path, dmg: Path) -> None:
    content = Path(raw).read_bytes()
    if not content or len(content) % SECTOR_SIZE:
        raise ValueError(f'{raw} is not a whole number of sectors')
    step = CHUNK_SECTORS * SECTOR_SIZE
    view = memoryview(content)
    pieces = [view[start:start + step] for start in range(0, len(content), step)]
    with ThreadPoolExecutor() as pool:
        packed = list(pool.map(lambda piece: zlib.compress(piece, COMPRESSION_LEVEL), pieces))
    chunks, offset, sector = [], 0, 0
    for piece, data in zip(pieces, packed):
        count = len(piece) // SECTOR_SIZE
        chunks.append(chunk(CHUNK_ZLIB, sector, count, offset, len(data)))
        offset, sector = offset + len(data), sector + count
    chunks.append(chunk(CHUNK_END, sector, 0, offset, 0))
    crc = zlib.crc32(content)
    table = (struct.pack('>4sIQQQII24x', BLOCK_MAGIC, 1, 0, sector, 0, CHUNK_SECTORS + 8, 0)
             + checksum(crc) + struct.pack('>I', len(chunks)) + b''.join(chunks))
    block = {'Attributes': '0x0050', 'CFName': 'whole disk', 'Data': table, 'ID': '0', 'Name': 'whole disk'}
    listing = plistlib.dumps({'resource-fork': {'blkx': [block]}})
    fork = b''.join(packed)
    trailer = (struct.pack('>4sIIIQQQQQII16x', TRAILER_MAGIC, 4, TRAILER_SIZE, 1, 0, 0, len(fork), 0, 0, 1, 1)
               + checksum(zlib.crc32(fork)) + struct.pack('>QQ', len(fork), len(listing)) + bytes(120)
               + checksum(zlib.crc32(struct.pack('>I', crc))) + struct.pack('>IQ12x', IMAGE_VARIANT_PARTITIONS, sector))
    if len(trailer) != TRAILER_SIZE:
        raise ValueError(f'disk image trailer has {len(trailer)} bytes')
    Path(dmg).write_bytes(fork + listing + trailer)


def build(app: Path, dmg: Path) -> int:
    revision = plistlib.loads((app / 'Contents/Info.plist').read_bytes())['GitVaneSourceRevision']
    if not os.environ.get('SOURCE_DATE_EPOCH', '').isdigit():
        raise ValueError('SOURCE_DATE_EPOCH must name the commit time in seconds')
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary) / 'root'
        shutil.copytree(app, root / APP_NAME, symlinks=True)
        (root / APPLICATIONS[0]).symlink_to(APPLICATIONS[1][1])
        root.chmod(ROOT_MODE)
        raw = Path(temporary) / 'volume.iso'
        subprocess.run(['xorrisofs', '-hfsplus', '-hfsplus-serial-no', revision[:SERIAL_DIGITS],
                        '-apm-block-size', str(SECTOR_SIZE), '-V', VOLUME_NAME, '-R',
                        '-uid', '0', '-gid', '0', '-o', str(raw), str(root)], check=True)
        write_udif(raw, dmg)
    return check(dmg, app)


if __name__ == '__main__':
    application, image = Path(sys.argv[1]), Path(sys.argv[2])
    compared = build(application, image)
    print(f'gpui-macos-dmg: {compared} files match, sha256 {hashlib.sha256(image.read_bytes()).hexdigest()}',
          file=sys.stderr)
