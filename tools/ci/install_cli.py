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
        staged = Path(temporary) / 'staged'
        previous = Path(temporary) / 'previous'
        staged.mkdir()
        previous.mkdir()
        for name in BINARIES:
            shutil.copy2(source / name, staged / name)
        backed_up = []
        installed = []
        try:
            for name in BINARIES:
                target = destination / name
                if target.exists() or target.is_symlink():
                    os.replace(target, previous / name)
                    backed_up.append(name)
            for name in BINARIES:
                os.replace(staged / name, destination / name)
                installed.append(name)
        except Exception:
            for name in backed_up:
                os.replace(previous / name, destination / name)
            for name in installed:
                if name not in backed_up:
                    (destination / name).unlink()
            raise


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument('source', type=Path)
    parser.add_argument('destination', type=Path)
    arguments = parser.parse_args()
    install(arguments.source, arguments.destination)


if __name__ == '__main__':
    main()
