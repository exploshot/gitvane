import collections
from collections.abc import Iterable
from pathlib import PurePosixPath
import sys


BIN_DIRECTORY = PurePosixPath('/usr/bin')


def mismatched_binaries(paths: Iterable[str], expected: list[str]) -> list[str]:
    actual = [path.strip() for path in paths
              if PurePosixPath(path.strip()).parent == BIN_DIRECTORY]
    actual_count = collections.Counter(actual)
    expected_count = collections.Counter(expected)
    return sorted((actual_count - expected_count).elements()) + sorted(
        (expected_count - actual_count).elements())


def main(arguments: list[str]) -> int:
    mismatches = mismatched_binaries(sys.stdin, arguments)
    if mismatches:
        print(f'desktop bundle binaries differ from {arguments}: {mismatches}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
