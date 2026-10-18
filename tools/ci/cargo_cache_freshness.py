#!/usr/bin/env python3
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import time


TARGET_ENV = 'NGG_CARGO_CACHE_TARGET'
ACTIVE_ENV = 'NGG_CARGO_CACHE_FRESHNESS_ACTIVE'
MANIFEST_VERSION = 3
MANIFEST = '.gitvane-cargo-content-v3.json'
LOCK = '.gitvane-cargo-content.lock'
EXCLUDED_DIRECTORIES = frozenset({
    '.git', '.direnv', '__pycache__', 'dist', 'node_modules', 'target',
})
GENERATED_DIRECTORY = Path('src-tauri/gen')
COMPILE_COMMANDS = frozenset({'bench', 'build', 'check', 'clippy', 'run', 'test', 'zigbuild'})
SHA256_LENGTH = hashlib.sha256().digest_size * 2
SHA256_DIGITS = frozenset('0123456789abcdef')
MAX_TIMESTAMP_NS = (1 << 63) - 1


def source_hashes(root):
    hashes = {}
    for directory, children, names in os.walk(root):
        children[:] = sorted(name for name in children
                             if name not in EXCLUDED_DIRECTORIES
                             and (Path(directory) / name).relative_to(root) != GENERATED_DIRECTORY)
        for name in children:
            if (Path(directory) / name).is_symlink():
                raise ValueError(f'Cargo source directory is a symlink: {Path(directory) / name}')
        for name in sorted(names):
            if name == '.DS_Store':
                continue
            path = Path(directory) / name
            if path.is_symlink():
                raise ValueError(f'Cargo source file is a symlink: {path}')
            relative = path.relative_to(root).as_posix()
            with path.open('rb') as source:
                hashes[relative] = hashlib.file_digest(source, 'sha256').hexdigest()
    return hashes


def read_manifest(path):
    if not path.exists():
        return {}
    if path.is_symlink() or not path.is_file():
        raise ValueError(f'Cargo content manifest is not a regular file: {path}')
    data = json.loads(path.read_text())
    if (not isinstance(data, dict) or data.get('version') != MANIFEST_VERSION
            or not isinstance(data.get('files'), dict)):
        raise ValueError('Cargo content manifest has an invalid layout')
    for name, entry in data['files'].items():
        if (not isinstance(name, str) or name != Path(name).as_posix()
                or not Path(name).parts or Path(name).is_absolute()
                or '..' in Path(name).parts
                or not isinstance(entry, dict) or set(entry) != {'digest', 'stamp'}
                or (entry['digest'] is not None
                    and (not isinstance(entry['digest'], str)
                         or len(entry['digest']) != SHA256_LENGTH
                         or any(digit not in SHA256_DIGITS for digit in entry['digest'])))
                or type(entry['stamp']) is not int
                or not 0 < entry['stamp'] <= MAX_TIMESTAMP_NS):
            raise ValueError('Cargo content manifest has an invalid entry')
    return data['files']


def write_manifest(path, entries):
    temporary = path.with_name(f'{path.name}.{os.getpid()}.tmp')
    try:
        with temporary.open('x') as output:
            json.dump({'version': MANIFEST_VERSION, 'files': entries}, output, sort_keys=True)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def restore_timestamp(path, stamp):
    if path.stat().st_mtime_ns != stamp:
        os.utime(path, ns=(stamp, stamp))


def refresh_sources(root, previous, current):
    latest = max((entry['stamp'] for entry in previous.values()), default=0)
    stamp = max(time.time_ns(), latest + 1)
    if stamp > MAX_TIMESTAMP_NS:
        raise ValueError('Cargo source timestamp exceeds supported range')
    refreshed = {}
    changed = set()
    required_stamps = {}
    for name, digest in current.items():
        entry = previous.get(name)
        if entry is None or entry['digest'] != digest:
            entry = {'digest': digest, 'stamp': stamp}
            changed.add(name)
        refreshed[name] = entry
        required_stamps[root / name] = entry['stamp']
    removed = set(previous) - set(current)
    for name in sorted(removed):
        entry = previous[name]
        if entry['digest'] is not None:
            entry = {'digest': None, 'stamp': stamp}
        refreshed[name] = entry
        if previous[name]['digest'] is not None:
            changed.add(name)
        parent = (root / name).parent
        while not parent.exists() and parent != root:
            parent = parent.parent
        required_stamps[parent] = max(required_stamps.get(parent, entry['stamp']),
                                      entry['stamp'])
        manifest = parent / 'Cargo.toml'
        while not manifest.is_file() and parent != root:
            parent = parent.parent
            manifest = parent / 'Cargo.toml'
        required_stamps[manifest] = max(required_stamps.get(manifest, entry['stamp']),
                                        entry['stamp'])
    for path, required_stamp in required_stamps.items():
        restore_timestamp(path, required_stamp)
    return refreshed, len(changed)


def run(real_cargo, arguments):
    if not arguments:
        raise ValueError('Cargo command is required')
    if os.environ.get(ACTIVE_ENV) == '1' or arguments[0] not in COMPILE_COMMANDS:
        return subprocess.run([real_cargo, *arguments], check=False).returncode
    target_value = os.environ.get(TARGET_ENV)
    if target_value is None:
        raise ValueError(f'{TARGET_ENV} is required')
    target = Path(target_value).resolve()
    root = target.parent
    if target.name != 'target' or not (root / 'Cargo.toml').is_file():
        raise ValueError('Cargo content cache requires a workspace target mount')
    target.mkdir(parents=True, exist_ok=True)
    with (target / LOCK).open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        manifest = target / MANIFEST
        previous = read_manifest(manifest)
        current = source_hashes(root)
        refreshed, changed = refresh_sources(root, previous, current)
        print(f'cargo content: checked={len(current)} changed={changed}', file=sys.stderr)
        manifest.unlink(missing_ok=True)
        environment = dict(os.environ, **{ACTIVE_ENV: '1'})
        status = subprocess.run([real_cargo, *arguments], env=environment,
                                check=False).returncode
        if status == 0:
            write_manifest(manifest, refreshed)
        return status


def install():
    cargo = shutil.which('cargo')
    if cargo is None:
        raise ValueError('cargo is unavailable')
    real_cargo = subprocess.check_output(['rustup', 'which', 'cargo'], text=True).strip()
    if not Path(real_cargo).is_file():
        raise ValueError('rustup did not identify a Cargo executable')
    shim = Path(cargo)
    temporary = shim.with_name(f'{shim.name}.{os.getpid()}.tmp')
    try:
        temporary.write_text(
            '#!/bin/sh\nexec python3 '
            + shlex.quote(str(Path(__file__).resolve())) + ' run '
            + shlex.quote(real_cargo) + ' "$@"\n'
        )
        temporary.chmod(0o755)
        os.replace(temporary, shim)
    finally:
        temporary.unlink(missing_ok=True)


if __name__ == '__main__':
    try:
        if sys.argv[1:] == ['install']:
            install()
        elif len(sys.argv) >= 4 and sys.argv[1] == 'run':
            sys.exit(run(sys.argv[2], sys.argv[3:]))
        else:
            raise ValueError('usage: cargo_cache_freshness.py install | run CARGO COMMAND...')
    except (OSError, ValueError, json.JSONDecodeError, subprocess.CalledProcessError) as error:
        print(f'cargo content: {error}', file=sys.stderr)
        sys.exit(1)
