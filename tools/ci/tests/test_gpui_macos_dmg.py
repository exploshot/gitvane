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
from dmg_read import check

BLOCK = 512
NODE = 4096


def fork(offset, size):
    blocks = (size + BLOCK - 1) // BLOCK
    return struct.pack('>QIIII', size, 0, blocks, offset // BLOCK, blocks) + bytes(56)


def hfs_volume(root: Path) -> bytes:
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
    struct.pack_into('>I', volume, 1064, BLOCK)
    volume[1296:1376] = fork(2048, 2 * NODE)
    return bytes(volume + header + leaf + contents)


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

    def build(self):
        def xorrisofs(command, check):
            Path(command[command.index('-o') + 1]).write_bytes(hfs_volume(Path(command[-1])))

        with patch.object(gpui_macos_dmg.subprocess, 'run', xorrisofs), \
                patch.dict(os.environ, {'SOURCE_DATE_EPOCH': '1'}):
            return gpui_macos_dmg.build(self.app, self.dmg)

    def test_the_image_holds_the_app_and_is_repeatable(self):
        self.assertEqual(self.build(), 2)
        first = self.dmg.read_bytes()
        self.build()
        self.assertEqual(self.dmg.read_bytes(), first)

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
