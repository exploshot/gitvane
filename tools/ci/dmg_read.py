import hashlib
import plistlib
import stat
import struct
import unicodedata
import zlib
from pathlib import Path

SECTOR_SIZE = 512
TRAILER_SIZE = 512
TRAILER_MAGIC = b'koly'
BLOCK_MAGIC = b'mish'
BLOCK_HEADER_SIZE = 204
CHUNK_SIZE = 40
CHUNK_ZLIB = 0x80000005
CHUNK_END = 0xffffffff
FORK_CRC = 88
MASTER_CRC = 360
BLOCK_CRC = 72
HFS_PARTITION = b'Apple_HFS'
HFS_SIGNATURES = (b'H+', b'HX')
VOLUME_HEADER = 1024
CATALOG_FORK = 272
ROOT_FOLDER = 2
FOLDER_RECORD = 1
FILE_RECORD = 2
FINDER_INFO = slice(48, 80)
LINK_FINDER_INFO = b'slnkrhap' + bytes(24)
LEAF_NODE = -1
MODE_BITS = 0o7777
APP_NAME = 'GitVane.app'
APPLICATIONS = ('Applications', ('link', '/Applications'))
ROOT_MODE = 0o755
OPEN_BITS = 0o555


def verify_crc(dmg: Path, what: str, stored: bytes, offset: int, content) -> None:
    if struct.unpack_from('>I', stored, offset)[0] != zlib.crc32(content):
        raise ValueError(f'{dmg} has a wrong {what} checksum')


def udif_bytes(dmg: Path) -> bytearray:
    data = Path(dmg).read_bytes()
    trailer = data[-TRAILER_SIZE:]
    if trailer[:4] != TRAILER_MAGIC:
        raise ValueError(f'{dmg} is not a disk image')
    fork_offset, fork_length = struct.unpack_from('>QQ', trailer, 24)
    verify_crc(dmg, 'data fork', trailer, FORK_CRC, data[fork_offset:fork_offset + fork_length])
    xml_offset, xml_length = struct.unpack_from('>QQ', trailer, 216)
    sectors = struct.unpack_from('>Q', trailer, 492)[0]
    image = bytearray(sectors * SECTOR_SIZE)
    block_checksums = bytearray()
    for block in plistlib.loads(data[xml_offset:xml_offset + xml_length])['resource-fork']['blkx']:
        table = block['Data']
        if table[:4] != BLOCK_MAGIC:
            raise ValueError(f'{dmg} has a damaged block table')
        first = struct.unpack_from('>Q', table, 8)[0]
        unpacked = 0
        for index in range(struct.unpack_from('>I', table, BLOCK_HEADER_SIZE - 4)[0]):
            kind, _, sector, count, offset, length = struct.unpack_from(
                '>IIQQQQ', table, BLOCK_HEADER_SIZE + index * CHUNK_SIZE)
            if kind == CHUNK_END:
                break
            if kind != CHUNK_ZLIB:
                raise ValueError(f'{dmg} has an unexpected chunk type {kind:#x}')
            content = zlib.decompress(data[offset:offset + length])
            if len(content) != count * SECTOR_SIZE:
                raise ValueError(f'{dmg} has a short chunk')
            start = (first + sector) * SECTOR_SIZE
            image[start:start + len(content)] = content
            unpacked = zlib.crc32(content, unpacked)
        if struct.unpack_from('>I', table, BLOCK_CRC)[0] != unpacked:
            raise ValueError(f'{dmg} has a wrong block table checksum')
        block_checksums += table[BLOCK_CRC:BLOCK_CRC + 4]
    verify_crc(dmg, 'master', trailer, MASTER_CRC, block_checksums)
    return image


def hfs_partition(image: bytes) -> int:
    if image[VOLUME_HEADER:VOLUME_HEADER + 2] in HFS_SIGNATURES:
        return 0
    for block in (SECTOR_SIZE, 2048, 4096):
        entry, count = 1, 1
        while entry <= count and image[entry * block:entry * block + 2] == b'PM':
            count, start = struct.unpack_from('>II', image, entry * block + 4)
            if image[entry * block + 48:entry * block + 80].rstrip(b'\0') == HFS_PARTITION:
                return start * block
            entry += 1
    raise ValueError('image has no HFS+ partition')


class Volume:
    def __init__(self, image: bytes):
        self.image = image
        self.start = hfs_partition(image)
        self.header = self.start + VOLUME_HEADER
        if image[self.header:self.header + 2] not in HFS_SIGNATURES:
            raise ValueError('partition is not HFS+')
        self.block_size = struct.unpack_from('>I', image, self.header + 40)[0]

    def extents(self, data: bytes, offset: int):
        for extent in range(8):
            start, count = struct.unpack_from('>II', data, offset + 16 + extent * 8)
            if count:
                yield self.start + start * self.block_size, count * self.block_size

    def fork(self, data: bytes, offset: int) -> bytes:
        size = struct.unpack_from('>Q', data, offset)[0]
        content = b''.join(self.image[begin:begin + length] for begin, length in self.extents(data, offset))
        if len(content) < size:
            raise ValueError('file needs the extents overflow file or is truncated')
        return content[:size]

    def records(self):
        areas = list(self.extents(self.image, self.header + CATALOG_FORK))
        if len(areas) != 1:
            raise ValueError('catalog is not one contiguous extent')
        catalog = self.fork(self.image, self.header + CATALOG_FORK)
        node = struct.unpack_from('>I', catalog, 24)[0]
        node_size = struct.unpack_from('>H', catalog, 32)[0]
        while node:
            page = catalog[node * node_size:(node + 1) * node_size]
            forward, _, kind, _, count = struct.unpack_from('>IIbBH', page)
            if kind != LEAF_NODE:
                raise ValueError('catalog leaf chain is damaged')
            for index in range(count):
                offset = struct.unpack_from('>H', page, node_size - 2 * (index + 1))[0]
                key_length, parent, name_length = struct.unpack_from('>HIH', page, offset)
                name = page[offset + 8:offset + 8 + 2 * name_length].decode('utf-16-be')
                data = offset + 2 + key_length
                yield parent, unicodedata.normalize('NFC', name), page[data:], areas[0][0] + node * node_size + data
            node = forward

    def entries(self) -> dict:
        folders, children, root_mode = {ROOT_FOLDER: ''}, [], None
        for parent, name, record, _ in self.records():
            kind = struct.unpack_from('>h', record)[0]
            if kind not in (FOLDER_RECORD, FILE_RECORD):
                continue
            identifier = struct.unpack_from('>I', record, 8)[0]
            link = kind == FILE_RECORD and stat.S_ISLNK(struct.unpack_from('>H', record, 42)[0])
            if record[FINDER_INFO] != (LINK_FINDER_INFO if link else bytes(32)):
                raise ValueError(f'{name or "volume root"} carries Finder information: {record[FINDER_INFO].hex()}')
            if identifier == ROOT_FOLDER:
                root_mode = struct.unpack_from('>H', record, 42)[0] & MODE_BITS
                continue
            children.append((identifier, parent, name, record))
            if kind == FOLDER_RECORD:
                folders[identifier] = (parent, name)
        if root_mode is None or root_mode & OPEN_BITS != OPEN_BITS:
            raise ValueError(f'volume root mode {root_mode} does not let every user open it')

        def path(parent):
            if parent == ROOT_FOLDER:
                return ''
            above, name = folders[parent]
            return f'{path(above)}{name}/'

        result = {}
        for _, parent, name, record in children:
            mode = struct.unpack_from('>H', record, 42)[0]
            if struct.unpack_from('>h', record)[0] == FOLDER_RECORD:
                value = ('dir', mode & MODE_BITS)
            elif stat.S_ISLNK(mode):
                value = ('link', self.fork(record, 88).decode())
            elif stat.S_ISREG(mode):
                value = ('file', mode & MODE_BITS, hashlib.sha256(self.fork(record, 88)).hexdigest())
            else:
                raise ValueError(f'{name} has unexpected mode {mode:o}')
            result[path(parent) + name] = value
        return result


def app_entries(app: Path) -> dict:
    result = {}
    for path in (app, *sorted(app.rglob('*'))):
        name = unicodedata.normalize('NFC', (Path(APP_NAME) / path.relative_to(app)).as_posix())
        if path.is_symlink():
            result[name] = ('link', str(path.readlink()))
        elif path.is_dir():
            result[name] = ('dir', stat.S_IMODE(path.stat().st_mode))
        else:
            with path.open('rb') as content:
                digest = hashlib.file_digest(content, 'sha256').hexdigest()
            result[name] = ('file', stat.S_IMODE(path.stat().st_mode), digest)
    return result


def check(dmg: Path, app: Path) -> int:
    expected = app_entries(Path(app))
    files = sum(value[0] == 'file' for value in expected.values())
    if not files:
        raise ValueError(f'{app} has no files to compare')
    expected[APPLICATIONS[0]] = APPLICATIONS[1]
    volume = Volume(udif_bytes(dmg))
    if volume.start:
        raise ValueError('disk image holds more than the HFS+ volume')
    found = volume.entries()
    differences = sorted(name for name in expected.keys() | found.keys()
                         if expected.get(name) != found.get(name))
    if differences:
        lines = (f'{name}: app {expected.get(name)}, image {found.get(name)}' for name in differences)
        raise ValueError('disk image differs from the app folder\n' + '\n'.join(lines))
    return files
