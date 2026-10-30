import argparse
import contextlib
import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile


BINARIES = ('gv', 'gitvane-structural-helper')
CLI_BINARY, HELPER_BINARY = BINARIES
RELEASES = '.gv-releases'
CURRENT = 'current'
PREVIOUS = 'previous'
LAUNCHER = 'launcher'
INSTALL_LOCK = '.install.lock'
LAUNCHER_LEASE_FD = 63
ACTIVE_LEGACY_EXECUTABLE = 'running legacy gv must exit before upgrade'
LAUNCHER_SCRIPT = f'''#!/usr/bin/env python3
import fcntl
import os
from pathlib import Path
import sys

releases = Path(__file__).resolve().parent
with (releases / '{INSTALL_LOCK}').open('rb') as guard:
    fcntl.flock(guard, fcntl.LOCK_EX)
    release = releases / os.readlink(releases / '{CURRENT}')
    descriptor = os.open(release, os.O_RDONLY | os.O_DIRECTORY)
    fcntl.flock(descriptor, fcntl.LOCK_SH)
    os.dup2(descriptor, {LAUNCHER_LEASE_FD}, inheritable=True)
    if descriptor != {LAUNCHER_LEASE_FD}:
        os.close(descriptor)
os.execv(release / '{CLI_BINARY}', [str(release / '{CLI_BINARY}'), *sys.argv[1:]])
'''
LEGACY_LAUNCHER_SCRIPT = f'''#!/usr/bin/env python3
import fcntl
import os
from pathlib import Path
import sys

releases = Path(__file__).resolve().parent
with (releases / '{INSTALL_LOCK}').open('rb') as guard:
    fcntl.flock(guard, fcntl.LOCK_EX)
    release = releases / os.readlink(releases / '{CURRENT}')
    descriptor = os.open(release, os.O_RDONLY | os.O_DIRECTORY)
    fcntl.flock(descriptor, fcntl.LOCK_SH)
    os.set_inheritable(descriptor, True)
os.execv(release / '{CLI_BINARY}', [str(release / '{CLI_BINARY}'), *sys.argv[1:]])
'''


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


def make_tree_writable(path: Path) -> None:
    for directory in [path, *(entry for entry in path.rglob('*') if entry.is_dir() and not entry.is_symlink())]:
        directory.chmod(directory.lstat().st_mode | stat.S_IRWXU)


def remove_tree(path: Path) -> None:
    make_tree_writable(path)
    shutil.rmtree(path)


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


def unleased_process_uses_release(directory: Path) -> bool:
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
        for process in Path('/proc').iterdir():
            if not process.name.isdecimal():
                continue
            try:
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
def retire_releases(releases: Path, keep: set[str | None]):
    retirement = Path(tempfile.mkdtemp(prefix='.retired-', dir=releases))
    moved = []
    committed = False
    with contextlib.ExitStack() as leases:
        try:
            for entry in sorted(releases.iterdir()):
                if entry.name in keep or entry.name in (CURRENT, PREVIOUS):
                    continue
                if entry.name == retirement.name:
                    continue
                if entry.is_symlink() or not entry.is_dir():
                    continue
                try:
                    idle = leases.enter_context(idle_release(entry))
                    if idle and not unleased_process_uses_release(entry):
                        make_tree_writable(entry)
                        retired = retirement / entry.name
                        os.replace(entry, retired)
                        moved.append((retired, entry))
                except OSError as error:
                    raise ValueError(f'cannot prune gv release {entry}: {error}') from error
            yield
            committed = True
        finally:
            if committed:
                try:
                    remove_tree(retirement)
                except OSError as error:
                    print(f'install_cli: cannot clean retired gv releases: {error}', file=sys.stderr)
            else:
                for retired, original in reversed(moved):
                    os.replace(retired, original)
                retirement.rmdir()


def ensure_launcher(releases: Path) -> None:
    launcher = releases / LAUNCHER
    if launcher.exists():
        if launcher.is_symlink() or not launcher.is_file():
            raise ValueError(f'{launcher} is not the gv launcher')
        contents = launcher.read_text()
        if contents == LAUNCHER_SCRIPT:
            return
        if contents != LEGACY_LAUNCHER_SCRIPT:
            raise ValueError(f'{launcher} is not the gv launcher')
    descriptor, name = tempfile.mkstemp(prefix='.launcher-', dir=releases)
    os.close(descriptor)
    staged = Path(name)
    try:
        staged.write_text(LAUNCHER_SCRIPT)
        staged.chmod(0o755)
        os.replace(staged, launcher)
    finally:
        staged.unlink(missing_ok=True)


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
    if current is None or Path(current).name != current:
        raise ValueError(f'{source} has no current gv release')
    return source / RELEASES / current


def install(source: Path, destination: Path) -> None:
    source = release_source(source)
    validate_pair(source)
    destination.mkdir(parents=True, exist_ok=True)
    releases = destination / RELEASES
    releases.mkdir(exist_ok=True)
    with installation_lock(releases):
        install_locked(source, destination, releases)


def install_locked(source: Path, destination: Path, releases: Path) -> None:
    legacy_executable = destination / CLI_BINARY
    if (legacy_executable.is_file() and not legacy_executable.is_symlink()
            and unleased_process_uses_release(destination)):
        raise ValueError(ACTIVE_LEGACY_EXECUTABLE)
    new = add_release(source, releases)
    ensure_launcher(releases)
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
    with tempfile.TemporaryDirectory(dir=destination) as temporary:
        backups = {}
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
        keep = {new, old if old != new else old_previous}
        try:
            if legacy_release is not None:
                for name, path in aliases.items():
                    os.replace(path, legacy_release / name)
                old = legacy_release.name
                keep.add(old)
            with retire_releases(releases, keep):
                if not managed:
                    replace_link(current, old if legacy else new)
                    for name, path in aliases.items():
                        replace_link(path, links[name])
                if link_target(current) != new:
                    replace_link(current, new)
                if old is not None and old != new:
                    replace_link(previous, old)
        except Exception:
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
