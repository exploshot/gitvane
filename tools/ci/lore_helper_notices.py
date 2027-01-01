import json
from pathlib import Path
import re
import sys


LICENSE_FILE = re.compile(r'^(licen[cs]e|copying|notice|copyright|unlicense)', re.IGNORECASE)
GIT_SOURCE = 'git+'
REGISTRY_SOURCE = 'registry+'
CHECKOUT_MARKER = '.cargo-ok'
RULE = '-' * 78


def license_files(folder: Path) -> list[Path]:
    return sorted(entry for entry in folder.iterdir() if LICENSE_FILE.match(entry.name) and entry.is_file())


def texts_of(package: dict) -> list[Path]:
    folder = Path(package['manifest_path']).parent
    found = license_files(folder)
    while not found and package['source'].startswith(GIT_SOURCE) and not (folder / CHECKOUT_MARKER).exists():
        if folder == folder.parent:
            break
        folder = folder.parent
        found = license_files(folder)
    return found


def notices(metadata: dict, written_by_hand: str) -> tuple[str, int, int]:
    linked = {node['id'] for node in metadata['resolve']['nodes']}
    packages = [package for package in metadata['packages'] if package['id'] in linked and package['source']]
    if not any(package['source'].startswith(GIT_SOURCE) for package in packages) or \
            not any(package['source'].startswith(REGISTRY_SOURCE) for package in packages):
        raise ValueError('the helper metadata names no Lore or no registry packages')
    shared: dict[str, list[str]] = {}
    without = []
    for package in sorted(packages, key=lambda package: (package['name'], package['version'])):
        title = f"{package['name']} {package['version']} ({package['license']})"
        files = texts_of(package)
        if not files and package['source'].startswith(GIT_SOURCE):
            raise ValueError(f'{title} has no licence text')
        if not files and f"{package['name']} {package['version']} (" not in written_by_hand:
            without.append(title)
        for file in files:
            titles = shared.setdefault(file.read_text(errors='replace').strip(), [])
            if title not in titles:
                titles.append(title)
    parts = [written_by_hand.rstrip()]
    parts.extend('\n'.join([RULE, *titles, RULE, '', text]) for text, titles in shared.items())
    if without:
        parts.append('\n'.join([RULE, 'Packages that ship no licence text, with the licence they declare', RULE, '', *without]))
    return '\n\n'.join(parts) + '\n', len(packages), len(without)


def main() -> None:
    written_by_hand, output = (Path(argument) for argument in sys.argv[1:3])
    text, packages, without = notices(json.load(sys.stdin), written_by_hand.read_text())
    output.write_text(text)
    print(f'lore_helper notices packages={packages} without_text={without}')


if __name__ == '__main__':
    main()
