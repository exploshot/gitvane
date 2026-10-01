import argparse
from pathlib import Path
import subprocess


NAMES = ('LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', 'LIBGIT2_COPYING')


def check(paths: list[Path], expected: Path) -> None:
    if not paths:
        raise ValueError('bundle path population is empty')
    for name in NAMES:
        content = (expected / name).read_bytes()
        matches = [path for path in paths if path.name == name and path.is_file()
                   and path.read_bytes() == content]
        if not matches:
            raise ValueError(f'{name}: expected matching bundle resource, actual 0')


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument('expected', type=Path)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument('--package')
    group.add_argument('--directory', type=Path)
    arguments = parser.parse_args()
    if arguments.package is not None:
        paths = [Path(line) for line in subprocess.check_output(
            ['dpkg', '-L', arguments.package], text=True).splitlines()]
    else:
        paths = list(arguments.directory.rglob('*'))
    check(paths, arguments.expected)
    print(f'bundle notices: expected {len(NAMES)}, actual {len(NAMES)}')


if __name__ == '__main__':
    main()
