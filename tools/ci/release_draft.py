import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
VERSION = re.compile(r'^version = "([^"]+)"', re.MULTILINE)
TAG = re.compile(r'v(\d+\.\d+\.\d+)(-(?:beta|rc)\.[1-9]\d*)?')
NOTARIZED = 'notarized'
SIGNING_STATES = ('adhoc', 'signed', NOTARIZED)
CHECKSUM_TEXT = '''Compare the download with `SHA256SUMS` before you open it:
`shasum -a 256 -c --ignore-missing SHA256SUMS` on macOS,
`grep <file name> SHA256SUMS | sha256sum -c -` on Linux.
'''
INSTALL_TEXT = 'On macOS: open `GitVane.dmg`, drag `GitVane.app` to Applications and start it.\n'
TEST_VERSION_TEXT = 'This is a test version. It can contain errors; please report them.\n'
OPEN_ANYWAY_TEXT = '''On macOS: this app does not have Apple's paid signature, so macOS 15 and later block the first start.
1. Open `GitVane.dmg` and drag `GitVane.app` to Applications.
2. Try to start it once and close the message.
3. Open System Settings > Privacy & Security and choose **Open Anyway**.
'''


def draft(tag: str, version: str, signing: str) -> tuple[str, str]:
    match = TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f'{tag} is not vX.Y.Z, vX.Y.Z-beta.N or vX.Y.Z-rc.N')
    if match[1] != version:
        raise ValueError(f'{tag} does not fit version {version} in Cargo.toml')
    if signing not in SIGNING_STATES:
        raise ValueError(f'unknown signing state {signing!r}')
    if match[2] is None:
        if signing != NOTARIZED:
            raise ValueError(f'{tag} needs a notarized macOS app, not {signing}')
        return '', f'{INSTALL_TEXT}\n{CHECKSUM_TEXT}'
    install = INSTALL_TEXT if signing == NOTARIZED else OPEN_ANYWAY_TEXT
    texts = [TEST_VERSION_TEXT, CHECKSUM_TEXT, install]
    return '--prerelease', '\n'.join(texts)


def main(tag: str, signing_file: str, linux_bundle: str, notes_file: str) -> None:
    found = VERSION.search((ROOT / 'Cargo.toml').read_text())
    if found is None:
        raise ValueError('Cargo.toml has no package version')
    version = found[1]
    package = Path(linux_bundle) / f'gitvane_{tag.removeprefix("v")}_amd64.deb'
    if not package.is_file():
        raise ValueError(f'{package} is missing')
    flags, notes = draft(tag, version, Path(signing_file).read_text().strip())
    Path(notes_file).write_text(notes)
    print(flags)


if __name__ == '__main__':
    main(*sys.argv[1:])
