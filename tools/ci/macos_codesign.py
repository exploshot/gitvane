import hashlib
from pathlib import Path, PurePosixPath
import plistlib
import stat
import struct
import subprocess
import tempfile
import zipfile


TRAILER_SIZE = 512
SIGNATURE_OFFSET = 296
SUPERBLOB_MAGIC = 0xFADE0CC0
CODE_DIRECTORY_MAGIC = 0xFADE0C02
BLOB_WRAPPER_MAGIC = 0xFADE0B01
CODE_DIRECTORY_SLOT = 0
SIGNATURE_SLOT = 0x10000
TICKET_SLOT = 0x10002
MACHO_ARM64_MAGIC = b'\xcf\xfa\xed\xfe'
CODE_SIGNATURE_COMMAND = 0x1D
SHA256_TYPE = 2
SHA256_SIZE = 32
PAGE_SIZE_LOG2_LIMIT = 20
DMG_REPRESENTATION_SLOT = 6
TICKET_MAGIC = b's8ch'
TICKET_VERSION = 1


def signature_blobs(signature: bytes) -> dict[int, bytes]:
    if len(signature) < 12:
        raise ValueError('code signature header is missing')
    magic, length, count = struct.unpack_from('>III', signature)
    if (magic != SUPERBLOB_MAGIC or length > len(signature)
            or any(signature[length:]) or 12 + count * 8 > length):
        raise ValueError('code signature header is invalid')
    signature = signature[:length]
    blobs = {}
    ranges = []
    for index in range(count):
        slot, offset = struct.unpack_from('>II', signature, 12 + index * 8)
        if slot in blobs or offset < 12 + count * 8 or offset + 8 > length:
            raise ValueError('code signature slot is invalid')
        blob_magic, blob_length = struct.unpack_from('>II', signature, offset)
        end = offset + blob_length
        if blob_length <= 8 or end > length:
            raise ValueError('code signature blob is invalid')
        if any(offset < right and end > left for left, right in ranges):
            raise ValueError('code signature blobs overlap')
        if slot == CODE_DIRECTORY_SLOT and blob_magic != CODE_DIRECTORY_MAGIC:
            raise ValueError('code directory blob is invalid')
        if slot in {SIGNATURE_SLOT, TICKET_SLOT} and blob_magic != BLOB_WRAPPER_MAGIC:
            raise ValueError('code signature blob type is invalid')
        blobs[slot] = signature[offset:end]
        ranges.append((offset, end))
    return blobs


def verify_cms(code_directory: bytes, signature: bytes) -> None:
    if len(signature) <= 8 or signature[:4] != struct.pack('>I', BLOB_WRAPPER_MAGIC):
        raise ValueError('CMS signature is missing')
    with tempfile.TemporaryDirectory() as temporary:
        directory = Path(temporary)
        cms = directory / 'signature.cms'
        content = directory / 'signed.CodeDirectory'
        verified = directory / 'CodeDirectory'
        cms.write_bytes(signature[8:])
        content.write_bytes(code_directory)
        result = subprocess.run(
            ['openssl', 'cms', '-verify', '-binary', '-inform', 'DER',
             '-in', str(cms), '-content', str(content), '-ignore_critical',
             '-purpose', 'any',
             '-out', str(verified)],
            capture_output=True,
            check=False,
        )
        authenticated = verified.read_bytes() if result.returncode == 0 else b''
    if result.returncode != 0 or authenticated != code_directory:
        raise ValueError('CMS signature verification failed')


def verify_code_directory(code_directory: bytes, data: bytes, signed_length: int,
                          dmg: bool = False) -> None:
    if len(code_directory) < 44:
        raise ValueError('code directory is truncated')
    magic, length, version, _, hash_offset, _, special_count, page_count, code_limit = struct.unpack_from(
        '>IIIIIIIII', code_directory)
    hash_size, hash_type, _, page_log2 = struct.unpack_from('>BBBB', code_directory, 36)
    if magic != CODE_DIRECTORY_MAGIC or length != len(code_directory):
        raise ValueError('code directory length is invalid')
    if hash_type != SHA256_TYPE or hash_size != SHA256_SIZE or page_log2 > PAGE_SIZE_LOG2_LIMIT:
        raise ValueError('code directory hash settings are invalid')
    if version >= 0x20300:
        if len(code_directory) < 64:
            raise ValueError('code directory is truncated')
        extended_limit = struct.unpack_from('>Q', code_directory, 56)[0]
        if extended_limit:
            code_limit = extended_limit
    if dmg:
        if (page_log2 != 0 or page_count != 1 or code_limit != signed_length
                or hash_offset < special_count * hash_size
                or hash_offset + hash_size > length):
            raise ValueError('DMG code directory bounds are invalid')
        expected = code_directory[hash_offset:hash_offset + hash_size]
        if hashlib.sha256(data[:signed_length]).digest() != expected:
            raise ValueError('signed data digest failed')
        return
    page_size = 1 << page_log2
    if (code_limit != signed_length or code_limit > len(data)
            or page_count != (code_limit + page_size - 1) // page_size
            or hash_offset < special_count * hash_size
            or hash_offset + page_count * hash_size > length):
        raise ValueError('code directory page bounds are invalid')
    for index in range(page_count):
        expected = code_directory[hash_offset + index * hash_size:hash_offset + (index + 1) * hash_size]
        actual = hashlib.sha256(data[index * page_size:min((index + 1) * page_size, code_limit)]).digest()
        if actual != expected:
            raise ValueError('signed data digest failed')


def verify_special_slot(code_directory: bytes, slot: int, data: bytes) -> None:
    hash_offset = struct.unpack_from('>I', code_directory, 16)[0]
    special_count = struct.unpack_from('>I', code_directory, 24)[0]
    if special_count < slot or hash_offset < slot * SHA256_SIZE:
        raise ValueError('app seal slot is missing')
    expected = code_directory[hash_offset - slot * SHA256_SIZE:hash_offset - (slot - 1) * SHA256_SIZE]
    if hashlib.sha256(data).digest() != expected:
        raise ValueError('app seal digest failed')


def verify_ticket(data: bytes) -> None:
    if (len(data) < 16 or data[:4] != TICKET_MAGIC
            or struct.unpack_from('<I', data, 4)[0] != TICKET_VERSION):
        raise ValueError('stapled ticket is invalid')


def verify_macho(data: bytes) -> bytes:
    if len(data) < 32 or data[:4] != MACHO_ARM64_MAGIC:
        raise ValueError('signed executable is not arm64 Mach-O')
    command_count, commands_size = struct.unpack_from('<II', data, 16)
    offset = 32
    end = offset + commands_size
    if end > len(data):
        raise ValueError('Mach-O load commands are truncated')
    signatures = []
    for _ in range(command_count):
        if offset + 8 > end:
            raise ValueError('Mach-O load command is truncated')
        command, size = struct.unpack_from('<II', data, offset)
        if size < 8 or offset + size > end:
            raise ValueError('Mach-O load command size is invalid')
        if command == CODE_SIGNATURE_COMMAND:
            if size < 16:
                raise ValueError('Mach-O code signature command is truncated')
            signatures.append(struct.unpack_from('<II', data, offset + 8))
        offset += size
    if offset != end or len(signatures) != 1:
        raise ValueError('Mach-O code signature command is missing or duplicated')
    signature_offset, signature_size = signatures[0]
    if signature_offset < end or signature_offset + signature_size > len(data):
        raise ValueError('Mach-O code signature bounds are invalid')
    blobs = signature_blobs(data[signature_offset:signature_offset + signature_size])
    if CODE_DIRECTORY_SLOT not in blobs or SIGNATURE_SLOT not in blobs:
        raise ValueError('Mach-O code signature is missing')
    code_directory = blobs[CODE_DIRECTORY_SLOT]
    verify_code_directory(code_directory, data, signature_offset)
    verify_cms(code_directory, blobs[SIGNATURE_SLOT])
    return code_directory


def verify_app_archive(archive: zipfile.ZipFile, root: str, executable: str) -> None:
    contents = f'{root}/Contents/'
    names = set(archive.namelist())
    seal_name = f'{contents}_CodeSignature/CodeResources'
    seal = archive.read(seal_name)
    plist = archive.read(f'{contents}Info.plist')
    main = verify_macho(archive.read(f'{contents}MacOS/{executable}'))
    verify_special_slot(main, 1, plist)
    verify_special_slot(main, 3, seal)
    files = plistlib.loads(seal).get('files2')
    if not isinstance(files, dict) or not files:
        raise ValueError('app resource seal is empty')
    sealed = set()
    for relative, record in files.items():
        if not isinstance(relative, str) or not isinstance(record, dict):
            raise ValueError('app resource seal entry is invalid')
        parts = PurePosixPath(relative).parts
        if not parts or any(part in {'', '.', '..'} for part in parts) or relative.startswith('/'):
            raise ValueError('app resource seal path is unsafe')
        name = contents + relative
        if name not in names:
            if record.get('optional') is True:
                continue
            raise ValueError('app sealed resource is missing')
        data = archive.read(name)
        if 'hash2' in record:
            if not isinstance(record['hash2'], bytes) or hashlib.sha256(data).digest() != record['hash2']:
                raise ValueError('app sealed resource digest failed')
        elif 'symlink' in record:
            info = archive.getinfo(name)
            if not stat.S_ISLNK(info.external_attr >> 16) or data.decode() != record['symlink']:
                raise ValueError('app sealed symlink is invalid')
        elif 'cdhash' in record:
            directory = verify_macho(data)
            if not isinstance(record['cdhash'], bytes) or hashlib.sha256(directory).digest()[:20] != record['cdhash']:
                raise ValueError('app sealed code digest failed')
        else:
            raise ValueError('app resource seal entry has no digest')
        sealed.add(name)
    resources = {name for name in names if name.startswith(f'{contents}Resources/') and not name.endswith('/')}
    if not resources or not resources.issubset(sealed):
        raise ValueError('app resources are not fully sealed')
    for relative in ('MacOS/gitvane-structural-helper',
                     'Resources/daemon-bundles/aarch64-apple-darwin/gitvane-daemon'):
        verify_macho(archive.read(contents + relative))


def verify_dmg(path: Path, require_ticket: bool) -> set[int]:
    data = path.read_bytes()
    if len(data) < TRAILER_SIZE or data[-TRAILER_SIZE:-TRAILER_SIZE + 4] != b'koly':
        raise ValueError('DMG trailer is missing or invalid')
    offset, length = struct.unpack_from('>QQ', data, len(data) - TRAILER_SIZE + SIGNATURE_OFFSET)
    if not offset or not length or offset + length != len(data) - TRAILER_SIZE:
        raise ValueError('DMG signature bounds are invalid')
    blobs = signature_blobs(data[offset:offset + length])
    if CODE_DIRECTORY_SLOT not in blobs or SIGNATURE_SLOT not in blobs:
        raise ValueError('DMG code signature is missing')
    if require_ticket and TICKET_SLOT not in blobs:
        raise ValueError('DMG stapled ticket is missing')
    if require_ticket:
        verify_ticket(blobs[TICKET_SLOT][8:])
    trailer = bytearray(data[-TRAILER_SIZE:])
    plist_offset, plist_length = struct.unpack_from('>QQ', trailer, 216)
    if plist_offset + plist_length != offset:
        raise ValueError('DMG plist bounds are invalid')
    struct.pack_into('>Q', trailer, SIGNATURE_OFFSET + 8, 0)
    verify_code_directory(blobs[CODE_DIRECTORY_SLOT], data, offset, dmg=True)
    verify_special_slot(blobs[CODE_DIRECTORY_SLOT], DMG_REPRESENTATION_SLOT, trailer)
    verify_cms(blobs[CODE_DIRECTORY_SLOT], blobs[SIGNATURE_SLOT])
    return set(blobs)
