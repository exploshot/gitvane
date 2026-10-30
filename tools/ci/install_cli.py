import argparse
import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import stat
import sys
import tempfile


BINARIES = ('gv', 'gitvane-structural-helper')
RELEASES = '.gv-releases'
CURRENT = 'current'
PREVIOUS = 'previous'
INSTALL_LOCK = '.gv-install.lock'


def validate_pair(directory: Path) -> None:
    for name in BINARIES:
        binary = directory / name
        if not binary.is_file() or binary.is_symlink() or binary.stat().st_size == 0 or not os.access(binary, os.X_OK):
            raise ValueError(f'{binary} must be a nonempty executable file')


def release_digest(directory: Path) -> str:
    digest = hashlib.sha256()
    for name in BINARIES:
        binary = directory / name
        digest.update(name.encode())
        digest.update(binary.stat().st_size.to_bytes(8, 'big'))
        with binary.open('rb') as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b''):
                digest.update(block)
    return digest.hexdigest()


def add_release(source: Path, releases: Path) -> str:
    digest = release_digest(source)
    target = releases / digest
    if target.exists():
        validate_pair(target)
        if release_digest(target) != digest:
            raise ValueError(f'{target} does not match its release digest')
        return digest
    staged = Path(tempfile.mkdtemp(prefix='.staged-', dir=releases))
    try:
        for name in BINARIES:
            shutil.copy2(source / name, staged / name)
        validate_pair(staged)
        if release_digest(staged) != digest:
            raise ValueError(f'{staged} does not match its source')
        os.replace(staged, target)
    finally:
        if staged.exists():
            shutil.rmtree(staged)
    return digest


def replace_link(path: Path, target: str) -> None:
    temporary = path.with_name(f'.{path.name}.{os.getpid()}.new')
    try:
        temporary.symlink_to(target)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def writable_directories(path: Path) -> None:
    pending = [path]
    while pending:
        directory = pending.pop()
        directory.chmod(directory.lstat().st_mode | stat.S_IRWXU)
        pending.extend(entry for entry in directory.iterdir() if not entry.is_symlink() and entry.is_dir())


def remove_tree(path: Path) -> None:
    writable_directories(path)
    shutil.rmtree(path)


def restore_tree(source: Path, target: Path) -> None:
    if target.is_symlink():
        target.unlink()
    elif target.exists():
        writable_directories(target)
    for path in sorted(source.rglob('*'), key=lambda entry: len(entry.relative_to(source).parts)):
        existing = target / path.relative_to(source)
        if existing.is_symlink():
            existing.unlink()
    shutil.copytree(source, target, symlinks=True, dirs_exist_ok=True)


def release_routes(path: Path) -> set[Path]:
    routes = set()
    pending = [path]
    visited = set()
    while pending:
        candidate = pending.pop()
        if candidate in visited:
            continue
        visited.add(candidate)
        for prefix in (candidate, *candidate.parents):
            routes.add(prefix.resolve())
            if prefix.is_symlink():
                pending.append(prefix.parent / os.readlink(prefix) / candidate.relative_to(prefix))
    return routes


def prune_releases(releases: Path, *retained: Path) -> None:
    paths = [path.parent / os.readlink(path) for path in (releases / CURRENT, releases / PREVIOUS)
             if path.is_symlink()]
    paths.extend(retained)
    try:
        linked = {path.resolve() for path in paths}
        routes = set().union(*(release_routes(path) for path in paths))
    except (OSError, RuntimeError) as error:
        raise ValueError(f'cannot inspect gv release links: {error}') from error

    def prune_entry(entry: Path) -> None:
        if entry.is_symlink() or not entry.is_dir():
            return
        resolved = entry.resolve()
        if resolved in linked:
            return
        try:
            if resolved in routes:
                entry.chmod(entry.lstat().st_mode | stat.S_IRWXU)
                for child in sorted(entry.iterdir()):
                    prune_entry(child)
                return
            remove_tree(entry)
        except OSError as error:
            raise ValueError(f'cannot prune gv release {entry}: {error}') from error
    for entry in sorted(releases.iterdir()):
        prune_entry(entry)


def link_target(path: Path) -> str | None:
    return os.readlink(path) if path.is_symlink() else None


def release_source(source: Path) -> Path:
    if not all(link_target(source / name) == f'{RELEASES}/{CURRENT}/{name}' for name in BINARIES):
        return source
    current = link_target(source / RELEASES / CURRENT)
    if current is None or Path(current).name != current:
        raise ValueError(f'{source} has no current gv release')
    return source / RELEASES / current


def install(source: Path, destination: Path) -> None:
    validate_pair(release_source(source))
    destination.mkdir(parents=True, exist_ok=True)
    releases = destination / RELEASES
    releases.mkdir(exist_ok=True)
    with (releases / INSTALL_LOCK).open('a+b') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        install_locked(source, destination, releases)


def install_locked(source: Path, destination: Path, releases: Path) -> None:
    source = release_source(source)
    validate_pair(source)
    new = add_release(source, releases)
    current = releases / CURRENT
    previous = releases / PREVIOUS
    aliases = {name: destination / name for name in BINARIES}
    managed = all(link_target(path) == f'{RELEASES}/{CURRENT}/{name}'
                  for name, path in aliases.items())
    if current.is_symlink() and not managed:
        raise ValueError('incomplete gv release links')
    old = link_target(current)
    if old is not None and not (releases / old).is_dir():
        raise ValueError('current gv release is unavailable')
    original_current = old
    old_previous = link_target(previous)
    retained = (releases / old_previous,) if old_previous is not None else ()
    with tempfile.TemporaryDirectory(dir=destination) as temporary:
        backups = {}
        saved_releases = {}
        if not managed:
            for name, path in aliases.items():
                if path.exists() or path.is_symlink():
                    backup = Path(temporary) / name
                    shutil.copy2(path, backup, follow_symlinks=False)
                    backups[name] = backup
        legacy = len(backups) == len(BINARIES) and all(
            path.is_file() and not path.is_symlink() for path in aliases.values()
        )
        legacy_release = None
        if legacy:
            validate_pair(destination)
            legacy_release = Path(tempfile.mkdtemp(prefix='.legacy-', dir=releases))
        try:
            if legacy_release is not None:
                for name, path in aliases.items():
                    os.replace(path, legacy_release / name)
                old = legacy_release.name
            if not managed:
                replace_link(current, old if legacy else new)
                for name, path in aliases.items():
                    replace_link(path, f'{RELEASES}/{CURRENT}/{name}')
            if link_target(current) != new:
                replace_link(current, new)
            if old is not None and old != new:
                replace_link(previous, old)
            prune_releases(releases, *retained)
            if old_previous is not None:
                root = releases.resolve()
                for route in release_routes(releases / old_previous):
                    if not route.is_relative_to(root) or route == root:
                        continue
                    entry = releases / route.relative_to(root).parts[0]
                    if entry in saved_releases or not entry.is_dir() or entry.is_symlink():
                        continue
                    backup = Path(temporary) / RELEASES / entry.name
                    shutil.copytree(entry, backup, symlinks=True)
                    writable_directories(backup)
                    saved_releases[entry] = backup
            prune_releases(releases)
        except Exception:
            for entry, backup in saved_releases.items():
                restore_tree(backup, entry)
            if original_current is None:
                current.unlink(missing_ok=True)
            elif link_target(current) != original_current:
                replace_link(current, original_current)
            if old_previous is None:
                previous.unlink(missing_ok=True)
            elif link_target(previous) != old_previous:
                replace_link(previous, old_previous)
            if legacy_release is not None:
                for name, path in aliases.items():
                    moved = legacy_release / name
                    if moved.exists():
                        os.replace(moved, path)
                legacy_release.rmdir()
            else:
                for name, backup in backups.items():
                    os.replace(backup, aliases[name])
                if not managed:
                    for name, path in aliases.items():
                        if name not in backups:
                            path.unlink(missing_ok=True)
            raise


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument('source', type=Path)
    parser.add_argument('destination', type=Path)
    arguments = parser.parse_args()
    try:
        install(arguments.source, arguments.destination)
    except ValueError as error:
        print(f'install_cli: {error}', file=sys.stderr)
        sys.exit(1)


if __name__ == '__main__':
    main()
