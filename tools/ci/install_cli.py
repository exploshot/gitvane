import argparse
import os
from pathlib import Path
import shutil
import tempfile


BINARIES = ('gv', 'gitvane-structural-helper')


def install(source: Path, destination: Path) -> None:
    for name in BINARIES:
        binary = source / name
        if not binary.is_file() or binary.is_symlink() or binary.stat().st_size == 0 or not os.access(binary, os.X_OK):
            raise ValueError(f'{binary} must be a nonempty executable file')
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination) as temporary:
        staged = Path(temporary)
        for name in BINARIES:
            shutil.copy2(source / name, staged / name)
        for name in BINARIES:
            os.replace(staged / name, destination / name)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument('source', type=Path)
    parser.add_argument('destination', type=Path)
    arguments = parser.parse_args()
    install(arguments.source, arguments.destination)


if __name__ == '__main__':
    main()
