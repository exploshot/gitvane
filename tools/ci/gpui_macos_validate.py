import plistlib
import sys
from pathlib import Path

REQUIRED_KEYS = (
    'CFBundleIdentifier',
    'CFBundleExecutable',
    'CFBundleIconFile',
    'CFBundleShortVersionString',
    'LSMinimumSystemVersion',
    'GitVaneSourceRevision',
)
DAEMON_TARGETS = ('aarch64-apple-darwin', 'x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl')
DAEMON_FILES = ('gitvane-daemon', 'manifest.json')
DAEMON_BUNDLES = 'Contents/Resources/daemon-bundles'
SEAL = 'Contents/_CodeSignature/CodeResources'


def validate(app: Path) -> None:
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
    missing_daemon_files = [
        f'{target}/{name}'
        for target in DAEMON_TARGETS
        for name in DAEMON_FILES
        if not (app / DAEMON_BUNDLES / target / name).is_file()
    ]
    if missing_daemon_files:
        raise ValueError(f'daemon bundle files are missing: {missing_daemon_files}')
    seal = app / SEAL
    if not seal.is_file() or seal.stat().st_size == 0:
        raise ValueError('bundle signature seal is missing')


if __name__ == '__main__':
    validate(Path(sys.argv[1]))
