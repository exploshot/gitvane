import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('vendor_pins', ROOT / 'tools/ci/vendor_pins.py')
pins = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pins)

CRATE = 'demo'
VERSION = '1.0.0'
ARCHIVED = {'Cargo.toml': b'[package]\n', 'src/lib.rs': b'pub fn a() {}\n', 'Cargo.toml.orig': b'[package]\n'}
PATCHED_SOURCE = b'pub fn b() {}\n'


def crate_archive(files):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode='w:gz') as archive:
        for path, content in files.items():
            member = tarfile.TarInfo(f'{CRATE}-{VERSION}/{path}')
            member.size = len(content)
            archive.addfile(member, io.BytesIO(content))
    return buffer.getvalue()


class Fixture:
    def __init__(self, patched=False, declare=''):
        self.directory = tempfile.TemporaryDirectory()
        root = Path(self.directory.name)
        self.archives = root / 'archives'
        self.archives.mkdir()
        self.vendor = root / 'vendor'
        (self.vendor / CRATE / 'src').mkdir(parents=True)
        archive = crate_archive(ARCHIVED)
        (self.archives / f'{CRATE}-{VERSION}.crate').write_bytes(archive)
        for path in ('Cargo.toml', 'src/lib.rs'):
            (self.vendor / CRATE / path).write_bytes(ARCHIVED[path])
        self.pins = root / 'PINS.toml'
        self.write_pins(pins.sha256(archive), declare)
        if patched:
            (self.vendor / CRATE / 'src/lib.rs').write_bytes(PATCHED_SOURCE)

    def write_pins(self, digest, declare):
        self.pins.write_text(f'[[crate]]\nname = "{CRATE}"\nversion = "{VERSION}"\nregistry_sha256 = "{digest}"\n{declare}')

    def run(self):
        return pins.check(self.pins, self.vendor, self.archives, False)


def patch_declaration():
    return ('local_patch = "lib changed"\n[crate.patched_files]\n'
            f'"src/lib.rs" = "{pins.sha256(PATCHED_SOURCE)}"\n')


class VendorPinTests(unittest.TestCase):
    def test_patched_files_match_their_declared_hashes(self):
        declared = {f"{crate['name']}/{path}": value for crate in pins.load_pins(pins.PINS_PATH)
                    for path, value in crate.get('patched_files', {}).items()}
        self.assertGreater(len(declared), 0)
        actual = {path: pins.sha256((pins.VENDOR_ROOT / path).read_bytes()) for path in declared}
        self.assertEqual({}, {path: value for path, value in actual.items() if value != declared[path]})

    def test_empty_pin_set_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'PINS.toml'
            path.write_text('')
            with self.assertRaisesRegex(ValueError, 'pins no crates'):
                pins.load_pins(path)

    def test_pristine_tree_passes(self):
        fixture = Fixture()
        count, files, findings = fixture.run()
        self.assertEqual((count, files, findings), (1, 2, []))

    def test_undeclared_edit_fails(self):
        fixture = Fixture(patched=True)
        self.assertEqual(len(fixture.run()[2]), 1)

    def test_extra_and_missing_files_fail(self):
        fixture = Fixture()
        (fixture.vendor / CRATE / 'extra.rs').write_bytes(b'')
        (fixture.vendor / CRATE / 'Cargo.toml').unlink()
        self.assertEqual(len(fixture.run()[2]), 2)

    def test_declared_patch_passes(self):
        fixture = Fixture(patched=True, declare=patch_declaration())
        self.assertEqual(fixture.run()[2], [])

    def test_drift_inside_declared_patch_fails(self):
        fixture = Fixture(patched=True, declare=patch_declaration())
        (fixture.vendor / CRATE / 'src/lib.rs').write_bytes(b'pub fn c() {}\n')
        self.assertEqual(len(fixture.run()[2]), 1)

    def test_stale_declaration_fails(self):
        declaration = ('local_patch = "none"\n[crate.patched_files]\n'
                       f'"src/lib.rs" = "{pins.sha256(ARCHIVED["src/lib.rs"])}"\n')
        self.assertIn('equals the archive', '\n'.join(Fixture(declare=declaration).run()[2]))

    def test_declared_removal_passes_and_must_be_absent_and_archived(self):
        removed = {'tests/t.rs': b'fn t() {}\n'}
        declare = 'removed_dirs = ["tests/"]\n'
        fixture = Fixture()
        archive = crate_archive(ARCHIVED | removed)
        (fixture.archives / f'{CRATE}-{VERSION}.crate').write_bytes(archive)
        fixture.write_pins(pins.sha256(archive), declare)
        self.assertEqual(fixture.run()[2], [])
        (fixture.vendor / CRATE / 'tests').mkdir()
        (fixture.vendor / CRATE / 'tests/t.rs').write_bytes(removed['tests/t.rs'])
        self.assertIn('declared removed but present', '\n'.join(fixture.run()[2]))
        self.assertIn('not in the archive', '\n'.join(Fixture(declare=declare).run()[2]))

    def test_unpinned_vendor_directory_fails(self):
        fixture = Fixture()
        (fixture.vendor / 'gpui-extra').mkdir()
        self.assertIn('gpui-extra: vendored directory has no pin', fixture.run()[2])

    def test_removed_dir_without_trailing_slash_fails(self):
        fixture = Fixture(declare='removed_dirs = ["src"]\n')
        self.assertIn('must end in /', '\n'.join(fixture.run()[2]))

    def test_vendored_symlink_fails(self):
        fixture = Fixture()
        (fixture.vendor / CRATE / 'link.rs').symlink_to('Cargo.toml')
        with self.assertRaisesRegex(ValueError, 'contains links'):
            fixture.run()

    def test_vendored_hard_link_fails(self):
        fixture = Fixture()
        self.assertEqual(fixture.run(), (1, 2, []))
        source = fixture.vendor / CRATE / 'src/lib.rs'
        external = fixture.vendor.parent / 'external.rs'
        external.hardlink_to(source)
        with self.assertRaisesRegex(ValueError, 'contains links'):
            fixture.run()

    def test_archive_symlink_fails(self):
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode='w:gz') as archive:
            member = tarfile.TarInfo(f'{CRATE}-{VERSION}/link.rs')
            member.type = tarfile.SYMTYPE
            member.linkname = 'Cargo.toml'
            archive.addfile(member)
        with self.assertRaisesRegex(ValueError, 'is a link'):
            pins.archive_hashes(buffer.getvalue(), {'name': CRATE, 'version': VERSION})

    def test_archive_hash_mismatch_fails(self):
        fixture = Fixture()
        fixture.write_pins('0' * 64, '')
        with self.assertRaisesRegex(ValueError, 'registry_sha256'):
            fixture.run()

    def test_missing_archive_fails_without_fetch(self):
        fixture = Fixture()
        (fixture.archives / f'{CRATE}-{VERSION}.crate').unlink()
        with self.assertRaises(FileNotFoundError):
            fixture.run()


if __name__ == '__main__':
    unittest.main()
