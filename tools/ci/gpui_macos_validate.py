import plistlib
import sys
import tomllib
from pathlib import Path

from daemon_bundle import DAEMON_BUNDLES, MACOS_TARGET, TARGETS, verify_exported

REQUIRED_KEYS = (
    'CFBundleIdentifier',
    'CFBundleExecutable',
    'CFBundleIconFile',
    'CFBundleShortVersionString',
    'LSMinimumSystemVersion',
    'GitVaneSourceRevision',
)
COMMAND_LINE_TOOLS = ('gv', 'gitvane-structural-helper')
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
