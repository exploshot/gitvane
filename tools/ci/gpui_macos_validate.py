import plistlib
import struct
import sys
import tomllib
from pathlib import Path

from daemon_bundle import (DAEMON_BUNDLES, MACHO_HEADER_SIZE, MACHO_MAGIC, MACOS_TARGET, TARGETS,
                           verify_exported)

REQUIRED_KEYS = (
    'CFBundleIdentifier',
    'CFBundleExecutable',
    'CFBundleIconFile',
    'CFBundleShortVersionString',
    'LSMinimumSystemVersion',
    'GitVaneSourceRevision',
    'NSLocalNetworkUsageDescription',
)
MACHO_BUILD_VERSION = 0x32
MACHO_BUILD_VERSION_SIZE = 24
COMMAND_LINE_TOOLS = ('gv', 'gitvane-structural-helper', 'gitvane-lore')
SEAL = 'Contents/_CodeSignature/CodeResources'


def minimum_system_version(data: bytes) -> str:
    if len(data) < MACHO_HEADER_SIZE or data[:4] != MACHO_MAGIC:
        raise ValueError('bundle executable is not a Mach-O 64 file')
    offset = MACHO_HEADER_SIZE
    for _ in range(struct.unpack_from('<I', data, 16)[0]):
        if offset + 8 > len(data):
            break
        kind, size = struct.unpack_from('<II', data, offset)
        if size < 8 or offset + size > len(data):
            break
        if kind == MACHO_BUILD_VERSION and size >= MACHO_BUILD_VERSION_SIZE:
            packed = struct.unpack_from('<I', data, offset + 12)[0]
            return f'{packed >> 16}.{packed >> 8 & 0xff}'
        offset += size
    raise ValueError('bundle executable names no minimum system version')


def validate(app: Path, cargo_manifest: Path) -> None:
    version = tomllib.loads(cargo_manifest.read_text())['workspace']['package']['version']
    info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
    missing = [key for key in REQUIRED_KEYS if not info.get(key)]
    if missing:
        raise ValueError(f'Info.plist is missing {missing}')
    executable = app / 'Contents/MacOS' / info['CFBundleExecutable']
    if not executable.is_file() or executable.stat().st_size == 0:
        raise ValueError('bundle executable is missing')
    built_for = minimum_system_version(executable.read_bytes())
    if info['LSMinimumSystemVersion'] != built_for:
        raise ValueError(f'LSMinimumSystemVersion is not the {built_for} the executable is built for')
    for name in COMMAND_LINE_TOOLS:
        tool = app / 'Contents/MacOS' / name
        if not tool.is_file() or tool.stat().st_size == 0:
            raise ValueError(f'bundle command line tool {name} is missing')
    icon = app / 'Contents/Resources' / info['CFBundleIconFile']
    if not icon.is_file() or icon.stat().st_size == 0:
        raise ValueError('bundle icon is missing')
    for target in (MACOS_TARGET, *TARGETS):
        verify_exported(app / DAEMON_BUNDLES / target, version, target)
    seal = app / SEAL
    if not seal.is_file() or seal.stat().st_size == 0:
        raise ValueError('bundle signature seal is missing')


if __name__ == '__main__':
    validate(Path(sys.argv[1]), Path(sys.argv[2]))
