import plistlib
import sys
import tomllib
from pathlib import Path

from daemon_bundle import BUNDLE_FILES, MACOS_TARGET, MAX_BINARY_BYTES, TARGETS, verify_elf, verify_exported_macos

REQUIRED_KEYS = (
    'CFBundleIdentifier',
    'CFBundleExecutable',
    'CFBundleIconFile',
    'CFBundleShortVersionString',
    'LSMinimumSystemVersion',
    'GitVaneSourceRevision',
)
DAEMON_BUNDLES = 'Contents/Resources/daemon-bundles'
SEAL = 'Contents/_CodeSignature/CodeResources'


def validate(app: Path, cargo_manifest: Path) -> None:
    version = tomllib.loads(cargo_manifest.read_text())['workspace']['package']['version']
    info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
    missing = [key for key in REQUIRED_KEYS if not info.get(key)]
    if missing:
        raise ValueError(f'Info.plist is missing {missing}')
    executable = app / 'Contents/MacOS' / info['CFBundleExecutable']
    if not executable.is_file() or executable.stat().st_size == 0:
        raise ValueError('bundle executable is missing')
    icon = app / 'Contents/Resources' / info['CFBundleIconFile']
    if not icon.is_file() or icon.stat().st_size == 0:
        raise ValueError('bundle icon is missing')
    for target in (MACOS_TARGET, *TARGETS):
        directory = app / DAEMON_BUNDLES / target
        if not directory.is_dir() or {path.name for path in directory.iterdir()} != set(BUNDLE_FILES):
            raise ValueError(f'daemon bundle {target} is missing or has unexpected entries')
        if target in TARGETS:
            with (directory / 'gitvane-daemon').open('rb') as stream:
                verify_elf(stream.read(MAX_BINARY_BYTES + 1), target)
    verify_exported_macos(app / DAEMON_BUNDLES / MACOS_TARGET, version)
    seal = app / SEAL
    if not seal.is_file() or seal.stat().st_size == 0:
        raise ValueError('bundle signature seal is missing')


if __name__ == '__main__':
    validate(Path(sys.argv[1]), Path(sys.argv[2]))
