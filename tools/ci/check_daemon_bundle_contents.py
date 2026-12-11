#!/usr/bin/env python3
import argparse
import sys
from pathlib import Path


RESOURCE_ROOT = Path('/usr/lib/GitVane/daemon-bundles')
TARGETS = ('x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl')
FILES = ('gitvane-daemon', 'manifest.json')


def expected_files() -> set[Path]:
    return {RESOURCE_ROOT / target / name for target in TARGETS for name in FILES}


def check_listing(lines: list[str], root: Path | None = None) -> None:
    listed = set()
    for line in lines:
        path = Path(line.strip())
        if root is not None:
            try:
                path = Path('/') / path.relative_to(root)
            except ValueError:
                continue
        listed.add(path)
    expected = expected_files()
    missing = expected - listed
    if missing:
        raise ValueError(f'missing daemon bundle files: {sorted(map(str, missing))}')


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument('--root', type=Path)
    arguments = parser.parse_args()
    try:
        check_listing(sys.stdin.readlines(), arguments.root)
    except ValueError as error:
        print(error, file=sys.stderr)
        return 1
    print(f'daemon bundle contents: {len(expected_files())} files present')
    return 0


if __name__ == '__main__':
    sys.exit(main())
