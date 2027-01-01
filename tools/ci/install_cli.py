import argparse
import contextlib
import errno
import fcntl
import filecmp
import hashlib
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile


BINARIES = ('gv', 'gitvane-structural-helper')
CLI_BINARY, HELPER_BINARY = BINARIES
LORE_BINARY = 'gitvane-lore'
RELEASES = '.gv-releases'
CURRENT = 'current'
PREVIOUS = 'previous'
LAUNCHER = 'launcher'
INSTALL_LOCK = '.gv-install.lock'
STAGED_PREFIX = '.staged-'
RETIRED_PREFIX = '.retired-'
RETIREMENT_BACKUP_PREFIX = '.gv-retirement-backup-'
ACTIVE_LEGACY_EXECUTABLE = 'running legacy gv must exit before upgrade'
LAUNCHER_LINK = f'{CURRENT}/{CLI_BINARY}'
LEGACY_LAUNCHER_PREFIX = b'#!/usr/bin/env python3\n'
SCHEMA_FILE = 'schema'
SCHEMA_RECORD = re.compile(r'[0-9]+\n')
FIRST_START_SECONDS = 900
FIRST_START_NOTE = 'install_cli: starting the new gv once; on macOS the first start can take minutes'


class RetirementCleanupError(ValueError):
    pass


def validate_pair(directory: Path) -> None:
    for name in BINARIES:
        binary = directory / name
        if not binary.is_file() or binary.is_symlink() or binary.stat().st_size == 0 or not os.access(binary, os.X_OK):
            raise ValueError(f'{binary} must be a nonempty executable file')


def release_binaries(directory: Path) -> tuple[str, ...]:
    return (*BINARIES, LORE_BINARY) if (directory / LORE_BINARY).is_file() else BINARIES


def release_digest(directory: Path) -> str:
    digest = hashlib.sha256()
    for name in release_binaries(directory):
        binary = directory / name
        digest.update(name.encode())
        digest.update(binary.stat().st_size.to_bytes(8, 'big'))
        with binary.open('rb') as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b''):
                digest.update(block)
    return digest.hexdigest()


def binary_schema(directory: Path) -> int:
    recorded = directory / SCHEMA_FILE
    unknown = f'cannot determine database schema of {directory / CLI_BINARY}'
    try:
        text = recorded.read_text()
    except OSError as error:
        raise ValueError(f'{unknown}: {error}') from error
    if SCHEMA_RECORD.fullmatch(text) is None:
        raise ValueError(f'{unknown}: invalid {recorded}')
    return int(text)


def record_schema(release: Path, schema: int) -> None:
    with tempfile.NamedTemporaryFile('w', dir=release, prefix=STAGED_PREFIX, delete=False) as partial:
        try:
            partial.write(f'{schema}\n')
            partial.flush()
            os.replace(partial.name, release / SCHEMA_FILE)
        except BaseException:
            Path(partial.name).unlink(missing_ok=True)
            raise


def start_once(release: Path) -> None:
    print(FIRST_START_NOTE, file=sys.stderr, flush=True)
    refused = 'the new gv did not start, the installed gv is unchanged'
    try:
        started = subprocess.run([release / CLI_BINARY, '--version'], capture_output=True, text=True,
                                 check=False, timeout=FIRST_START_SECONDS)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise ValueError(f'{refused}: {error}') from error
    if started.returncode != 0:
        raise ValueError(f'{refused}: exit code {started.returncode}: {started.stderr.strip()}')


def add_release(source: Path, releases: Path, start: bool = False) -> str:
    digest = release_digest(source)
    target = releases / digest
    if target.exists():
        validate_pair(target)
        if release_digest(target) != digest:
            raise ValueError(f'{target} does not match its release digest')
        if not (target / SCHEMA_FILE).exists():
            record_schema(target, binary_schema(source))
        return digest
    staged = Path(tempfile.mkdtemp(prefix=STAGED_PREFIX, dir=releases))
    try:
        for name in release_binaries(source):
            shutil.copy2(source / name, staged / name)
        validate_pair(staged)
        if release_digest(staged) != digest:
            raise ValueError(f'{staged} does not match its source')
        record_schema(staged, binary_schema(source))
        if start:
            start_once(staged)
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


def release_directories(path: Path):
    pending = [path]
    while pending:
        directory = pending.pop()
        yield directory
        pending.extend(entry for entry in directory.iterdir() if not entry.is_symlink() and entry.is_dir())


def remove_tree(path: Path) -> None:
    writable_directories(path)
    shutil.rmtree(path)


def copy_or_link(source: str, destination: str) -> str:
    try:
        os.link(source, destination)
    except OSError:
        shutil.copy2(source, destination)
    return destination


def replace_across_volumes(source: Path, destination: Path) -> None:
    try:
        os.replace(source, destination)
    except OSError as error:
        if error.errno != errno.EXDEV:
            raise
        with tempfile.TemporaryDirectory(prefix=STAGED_PREFIX, dir=destination.parent) as temporary:
            staged = Path(temporary) / destination.name
            shutil.copy2(source, staged)
            os.replace(staged, destination)
        source.unlink()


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


@contextlib.contextmanager
def idle_release(directory: Path):
    descriptor = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
    try:
        try:
            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
            idle = True
        except BlockingIOError:
            idle = False
        yield idle
    finally:
        os.close(descriptor)


def idle_release_tree(directory: Path, leases: contextlib.ExitStack) -> bool:
    writable_directories(directory)
    for candidate in release_directories(directory):
        if not leases.enter_context(idle_release(candidate)):
            return False
        if unleased_process_uses_release(candidate):
            return False
    return True


def unleased_process_uses_tree(directory: Path) -> bool:
    return any(unleased_process_uses_release(candidate)
               for candidate in release_directories(directory))


def unleased_process_uses_release(directory: Path, process_root: Path = Path('/proc')) -> bool:
    binary = directory / CLI_BINARY
    if not binary.is_file():
        return False
    if sys.platform == 'darwin':
        result = subprocess.run(['/usr/sbin/lsof', '-t', '--', str(binary)],
                                capture_output=True, text=True, check=False)
        if result.returncode == 0:
            return True
        if result.returncode == 1:
            return False
        raise ValueError(f'cannot inspect active gv processes for {directory}: {result.stderr}')
    if sys.platform == 'linux':
        identity = binary.stat()
        for process in process_root.iterdir():
            if not process.name.isdecimal():
                continue
            try:
                if (process / 'comm').read_bytes().strip() != CLI_BINARY.encode():
                    continue
                executable = (process / 'exe').stat()
            except (FileNotFoundError, ProcessLookupError):
                continue
            except PermissionError as error:
                raise ValueError(f'cannot inspect active gv processes for {directory}: {error}') from error
            if (executable.st_dev, executable.st_ino) == (identity.st_dev, identity.st_ino):
                return True
        return False
    raise ValueError(f'cannot inspect active gv processes on {sys.platform}')


@contextlib.contextmanager
def installation_lock(releases: Path):
    with (releases / INSTALL_LOCK).open('a+b') as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        yield


@contextlib.contextmanager
def prune_releases(releases: Path, *retained: Path):
    try:
        linked = {path.resolve() for path in retained}
        routes = set().union(*(release_routes(path) for path in retained))
    except (OSError, RuntimeError) as error:
        raise ValueError(f'cannot inspect gv release links: {error}') from error
    retirement = releases / Path(tempfile.mkdtemp(prefix=RETIRED_PREFIX, dir=releases)).name
    moved = []
    with contextlib.ExitStack() as leases:

        def retire(entry: Path) -> None:
            if entry == retirement or entry.is_symlink() or not entry.is_dir():
                return
            try:
                resolved = entry.resolve()
                if resolved in linked:
                    return
                entry.chmod(entry.lstat().st_mode | stat.S_IRWXU)
                if resolved in routes:
                    for child in sorted(entry.iterdir()):
                        retire(child)
                    return
                if idle_release_tree(entry, leases):
                    retired = retirement / str(len(moved))
                    os.replace(entry, retired)
                    moved.append((retired, entry))
                    if unleased_process_uses_tree(retired):
                        os.replace(retired, entry)
                        moved.pop()
            except OSError as error:
                raise ValueError(f'cannot prune gv release {entry}: {error}') from error

        try:
            for entry in sorted(releases.iterdir()):
                retire(entry)
            yield
        except Exception:
            for retired, original in reversed(moved):
                os.replace(retired, original)
            retirement.rmdir()
            raise
        else:
            if not moved:
                retirement.rmdir()
                return
            with tempfile.TemporaryDirectory(prefix=RETIREMENT_BACKUP_PREFIX, dir=releases.resolve()) as temporary:
                snapshot = Path(temporary) / 'retired'
                try:
                    shutil.copytree(retirement, snapshot, symlinks=True, copy_function=copy_or_link)
                except OSError as error:
                    for retired, original in reversed(moved):
                        os.replace(retired, original)
                    retirement.rmdir()
                    raise RetirementCleanupError(f'cannot prepare gv release cleanup: {error}') from error
                try:
                    remove_tree(retirement)
                except OSError as error:
                    for retired, original in reversed(moved):
                        os.replace(snapshot / retired.name, original)
                    if retirement.exists():
                        try:
                            shutil.rmtree(retirement)
                        except OSError as remaining:
                            raise RetirementCleanupError(
                                f'cannot clean retired gv releases: {error}; {remaining}') from error
                    raise RetirementCleanupError(f'cannot clean retired gv releases: {error}') from error


def validate_launcher(releases: Path) -> None:
    launcher = releases / LAUNCHER
    if not os.path.lexists(launcher) or link_target(launcher) == LAUNCHER_LINK:
        return
    if launcher.is_symlink() or not launcher.is_file():
        raise ValueError(f'{launcher} is not the gv launcher')
    candidates = [entry for entry in releases.iterdir() if entry.is_dir() and not entry.is_symlink()]
    if (releases / CURRENT).is_dir():
        candidates.append(releases / CURRENT)
    native = any(
        (entry / CLI_BINARY).is_file()
        and filecmp.cmp(launcher, entry / CLI_BINARY, shallow=False)
        for entry in candidates
    )
    if not native and not launcher.read_bytes().startswith(LEGACY_LAUNCHER_PREFIX):
        raise ValueError(f'{launcher} is not the gv launcher')


def link_launcher(launcher: Path, backup: Path) -> None:
    if link_target(launcher) == LAUNCHER_LINK:
        return
    if os.path.lexists(launcher):
        os.link(launcher, backup)
    replace_link(launcher, LAUNCHER_LINK)


def restore_launcher(launcher: Path, backup: Path, existed: bool) -> None:
    if os.path.lexists(backup):
        os.replace(backup, launcher)
    elif not existed:
        launcher.unlink(missing_ok=True)


def link_target(path: Path) -> str | None:
    return os.readlink(path) if path.is_symlink() else None


def release_source(source: Path) -> Path:
    links = {CLI_BINARY: f'{RELEASES}/{LAUNCHER}',
             HELPER_BINARY: f'{RELEASES}/{CURRENT}/{HELPER_BINARY}'}
    old_links = {name: f'{RELEASES}/{CURRENT}/{name}' for name in BINARIES}
    if not any(all(link_target(source / name) == targets[name] for name in BINARIES)
               for targets in (links, old_links)):
        return source
    current = link_target(source / RELEASES / CURRENT)
    if current is None or not safe_release_target(current, source / RELEASES):
        raise ValueError(f'{source} has no current gv release')
    return source / RELEASES / current


def safe_release_target(target: str, releases: Path) -> bool:
    path = Path(target)
    if path.is_absolute() or not path.parts or '..' in path.parts:
        return False
    try:
        root = releases.resolve(strict=True)
        resolved = (releases / path).resolve(strict=True)
    except OSError:
        return False
    return resolved != root and resolved.is_relative_to(root)


def install(source: Path, destination: Path, start: bool = False) -> None:
    validate_pair(release_source(source))
    destination.mkdir(parents=True, exist_ok=True)
    releases = destination / RELEASES
    releases.mkdir(exist_ok=True)
    if start:
        add_release(release_source(source), releases, start)
    with installation_lock(releases):
        install_locked(source, destination, releases)


def install_locked(source: Path, destination: Path, releases: Path) -> None:
    source = release_source(source)
    validate_pair(source)
    legacy_executable = destination / CLI_BINARY
    if (legacy_executable.is_file() and not legacy_executable.is_symlink()
            and unleased_process_uses_release(destination)):
        raise ValueError(ACTIVE_LEGACY_EXECUTABLE)
    digest = release_digest(source)
    existed = (releases / digest).exists()
    new = add_release(source, releases)
    try:
        install_added(source, destination, releases, new)
    except Exception:
        if not existed and link_target(releases / CURRENT) != new and link_target(releases / PREVIOUS) != new:
            release = releases / new
            if release.is_dir():
                with idle_release(release) as idle:
                    if idle and not unleased_process_uses_release(release):
                        remove_tree(release)
        raise


def install_added(source: Path, destination: Path, releases: Path, new: str) -> None:
    validate_launcher(releases)
    launcher = releases / LAUNCHER
    launcher_existed = os.path.lexists(launcher)
    current = releases / CURRENT
    previous = releases / PREVIOUS
    aliases = {name: destination / name for name in BINARIES}
    links = {CLI_BINARY: f'{RELEASES}/{LAUNCHER}',
             HELPER_BINARY: f'{RELEASES}/{CURRENT}/{HELPER_BINARY}'}
    managed = all(link_target(path) == links[name] for name, path in aliases.items())
    old_managed = all(link_target(path) == f'{RELEASES}/{CURRENT}/{name}'
                      for name, path in aliases.items())
    if current.is_symlink() and not (managed or old_managed):
        raise ValueError('incomplete gv release links')
    old = link_target(current)
    if old is not None and not (releases / old).is_dir():
        raise ValueError('current gv release is unavailable')
    original_current = old
    old_previous = link_target(previous)
    with (tempfile.TemporaryDirectory(prefix=STAGED_PREFIX, dir=releases.resolve()) as temporary,
          tempfile.TemporaryDirectory(dir=destination) as alias_temporary):
        launcher_backup = Path(temporary) / f'{LAUNCHER}.backup'
        backups = {}
        if not managed:
            for name, path in aliases.items():
                if path.exists() or path.is_symlink():
                    backup = Path(alias_temporary) / name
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
                    replace_across_volumes(path, legacy_release / name)
                old = legacy_release.name
            successor = old if old is not None and old != new else old_previous
            retained = [releases / target for target in (new, successor) if target is not None]
            retained.append(Path(temporary))
            with prune_releases(releases, *retained):
                if link_target(current) != new:
                    replace_link(current, new)
                if old is not None and old != new:
                    replace_link(previous, old)
                link_launcher(launcher, launcher_backup)
                if not managed:
                    for name, path in aliases.items():
                        replace_link(path, links[name])
        except Exception:
            if original_current is None:
                current.unlink(missing_ok=True)
            elif link_target(current) != original_current:
                replace_link(current, original_current)
            if old_previous is None:
                previous.unlink(missing_ok=True)
            elif link_target(previous) != old_previous:
                replace_link(previous, old_previous)
            restore_launcher(launcher, launcher_backup, launcher_existed)
            if legacy_release is not None:
                for name, path in aliases.items():
                    moved = legacy_release / name
                    if moved.exists():
                        replace_across_volumes(moved, path)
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
    parser.add_argument('--start', action='store_true')
    arguments = parser.parse_args()
    try:
        install(arguments.source, arguments.destination, arguments.start)
    except ValueError as error:
        print(f'install_cli: {error}', file=sys.stderr)
        sys.exit(1)


if __name__ == '__main__':
    main()
