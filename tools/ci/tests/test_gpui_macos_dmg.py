import os
import plistlib
import stat
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import gpui_macos_dmg
from dmg_read import BLOCK_CRC, FORK_CRC, MASTER_CRC, TRAILER_SIZE, check, udif_bytes

BLOCK = 512
NODE = 4096


def fork(offset, size):
    blocks = (size + BLOCK - 1) // BLOCK
    return struct.pack('>QIIII', size, 0, blocks, offset // BLOCK, blocks) + bytes(56)


def hfs_volume(root: Path, record_date: int = 1) -> bytes:
    identifiers = {root: 2}
    paths = sorted(root.rglob('*'))
    contents = bytearray()
    records = []
    start = 2048 + 2 * NODE
    for number, path in enumerate((root, *paths), 16):
        identifier = identifiers.setdefault(path, number)
        mode = path.lstat().st_mode
        folder = stat.S_ISDIR(mode)
        record = bytearray(248)
        record[48:56] = b'slnkrhap' if stat.S_ISLNK(mode) else bytes(8) if folder else b'????????'
        struct.pack_into('>I', record, 16, record_date)
        struct.pack_into('>h', record, 0, 1 if folder else 2)
        struct.pack_into('>I', record, 8, identifier)
        struct.pack_into('>H', record, 42, mode)
        if not folder:
            data = os.readlink(path).encode() if path.is_symlink() else path.read_bytes()
            record[88:168] = fork(start + len(contents), len(data))
            contents += data + bytes(-len(data) % BLOCK)
        name = path.name.encode('utf-16-be')
        parent = identifiers[path.parent] if path != root else 1
        key = struct.pack('>IH', parent, len(name) // 2) + name
        records.append(struct.pack('>H', len(key)) + key + record)
    bitmap = start + len(contents)
    contents += bytes(BLOCK)
    header = bytearray(NODE)
    struct.pack_into('>I', header, 24, 1)
    struct.pack_into('>H', header, 32, NODE)
    leaf = bytearray(NODE)
    struct.pack_into('>IIbBH', leaf, 0, 0, 0, -1, 1, len(records))
    offset = 14
    for index, record in enumerate(records):
        leaf[offset:offset + len(record)] = record
        struct.pack_into('>H', leaf, NODE - 2 * (index + 1), offset)
        offset += len(record)
    volume = bytearray(2048)
    volume[1024:1026] = b'H+'
    struct.pack_into('>I', volume, 1068, (2048 + 2 * NODE + len(contents)) // BLOCK + 2)
    struct.pack_into('>I', volume, 1064, BLOCK)
    volume[1136:1216] = fork(bitmap, BLOCK)
    volume[1296:1376] = fork(2048, 2 * NODE)
    return bytes(volume + header + leaf + contents + bytes(2 * BLOCK))


class DiskImageTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.app = Path(temporary.name) / 'GitVane.app'
        self.dmg = Path(temporary.name) / 'GitVane.dmg'
        (self.app / 'Contents/MacOS').mkdir(parents=True)
        (self.app / 'Contents/Info.plist').write_bytes(plistlib.dumps({'GitVaneSourceRevision': 'a' * 40}))
        self.binary = self.app / 'Contents/MacOS/gv'
        self.binary.write_bytes(os.urandom(3 * BLOCK + 1))
        self.binary.chmod(0o755)
        (self.app / 'Contents/MacOS/link').symlink_to('gv')

    def build(self, volume=hfs_volume):
        def xorrisofs(command, check):
            Path(command[command.index('-o') + 1]).write_bytes(volume(Path(command[-1])))

        with patch.object(gpui_macos_dmg.subprocess, 'run', xorrisofs), \
                patch.dict(os.environ, {'SOURCE_DATE_EPOCH': '1'}):
            return gpui_macos_dmg.build(self.app, self.dmg)

    def test_the_image_holds_the_app_and_is_repeatable(self):
        self.assertEqual(self.build(), 2)
        first = self.dmg.read_bytes()
        self.build()
        self.assertEqual(self.dmg.read_bytes(), first)

    def test_an_image_too_large_to_be_downloaded_as_an_update_is_refused(self):
        with patch.object(gpui_macos_dmg, 'UPDATE_LIMIT', 1), \
                self.assertRaisesRegex(ValueError, 'larger than installed apps'):
            self.build()

    def test_an_image_with_finder_information_is_refused(self):
        with patch.object(gpui_macos_dmg, 'volume_only', lambda image, epoch: image), \
                self.assertRaisesRegex(ValueError, 'Finder information'):
            self.build()

    def test_stray_bytes_and_record_dates_do_not_reach_the_image(self):
        def noisy(root):
            image = bytearray(hfs_volume(root, record_date=2))
            image[-2 * BLOCK:-2 * BLOCK] = b'x' * BLOCK
            struct.pack_into('>I', image, 1068, len(image) // BLOCK)
            return bytes(image)

        def padded(root):
            image = bytearray(hfs_volume(root))
            image[-2 * BLOCK:-2 * BLOCK] = bytes(BLOCK)
            struct.pack_into('>I', image, 1068, len(image) // BLOCK)
            return bytes(image)

        self.build(padded)
        first = self.dmg.read_bytes()
        self.build(noisy)
        self.assertEqual(self.dmg.read_bytes(), first)

    def test_every_changed_checksum_is_refused(self):
        self.build()
        data = self.dmg.read_bytes()
        listing, length = struct.unpack_from('>QQ', data, len(data) - TRAILER_SIZE + 216)
        blocks = plistlib.loads(data[listing:listing + length])
        table = bytearray(blocks['resource-fork']['blkx'][0]['Data'])
        table[BLOCK_CRC] ^= 1
        blocks['resource-fork']['blkx'][0]['Data'] = bytes(table)
        changed_listing = plistlib.dumps(blocks)
        self.assertEqual(len(changed_listing), length)
        damaged = [('block table', data[:listing] + changed_listing + data[listing + length:])]
        for name, offset in (('data fork', FORK_CRC), ('master', MASTER_CRC)):
            changed = bytearray(data)
            changed[len(data) - TRAILER_SIZE + offset] ^= 1
            damaged.append((name, bytes(changed)))
        for name, content in damaged:
            self.dmg.write_bytes(content)
            with self.subTest(name), self.assertRaisesRegex(ValueError, f'wrong {name} checksum'):
                udif_bytes(self.dmg)

    def test_every_difference_from_the_app_folder_is_refused(self):
        self.build()
        link = self.app / 'Contents/MacOS/link'
        changes = (
            lambda: self.binary.write_bytes(b'changed'),
            lambda: self.binary.chmod(0o644),
            lambda: (link.unlink(), link.symlink_to('elsewhere')),
            lambda: (self.app / 'Contents/extra').write_bytes(b'extra'),
        )
        for change in changes:
            self.build()
            change()
            with self.assertRaises(ValueError):
                check(self.dmg, self.app)

    def test_an_app_folder_without_files_is_refused(self):
        self.build()
        empty = self.app.parent / 'Empty.app'
        empty.mkdir()
        with self.assertRaisesRegex(ValueError, 'no files'):
            check(self.dmg, empty)


if __name__ == '__main__':
    unittest.main()
