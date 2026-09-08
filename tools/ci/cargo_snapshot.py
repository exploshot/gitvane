#!/usr/bin/env python3
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

SOURCE_ROOTS = (
    'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'rustfmt.toml',
    'crates', 'src-tauri', 'vendor', 'tools/tauri-mcp/vendor', 'tools/ci', 'ci/src/index.ts',
)
EXCLUDED = {'target', 'node_modules', '.git', '__pycache__'}
# NGG-204
MARKER = '.gitvane-source-v1'
LOCK = '.gitvane-source.lock'
OWNED_TARGET_ENV = 'NGG_CARGO_CACHE_TARGET'
CACHE_TAG = 'CACHEDIR.TAG'
CACHE_SIGNATURE = b'Signature: 8a477f597d28d172789f06886806bc55'


def source_digest(root, names=SOURCE_ROOTS):
    digest = hashlib.sha256()
    files = []
    for name in names:
        path = root / name
        if path.is_file():
            files.append(path)
        elif path.is_dir():
            for directory, children, names in os.walk(path):
                children[:] = sorted(
                    child for child in children if child not in EXCLUDED
                    and (Path(directory) / child).relative_to(root).as_posix() != 'src-tauri/gen'
                )
                files.extend(Path(directory) / name for name in names)
    if not (root / 'Cargo.toml').is_file():
        raise ValueError('cargo snapshot requires a workspace Cargo.toml')
    for path in sorted(files):
        relative = path.relative_to(root).as_posix().encode()
        digest.update(len(relative).to_bytes(8, 'big'))
        digest.update(relative)
        content = path.read_bytes()
        digest.update(len(content).to_bytes(8, 'big'))
        digest.update(content)
    return digest.hexdigest()


def validate_owned_target(root, target):
    owned = os.environ.get(OWNED_TARGET_ENV)
    if owned is None or Path(owned) != target or target != root / 'target':
        raise ValueError('Cargo cache is not the explicitly owned workspace mount')


def initialize_cache_tag(target):
    tag = target / CACHE_TAG
    if tag.is_symlink():
        raise ValueError('Cargo cache tag must not be a symlink')
    if tag.exists():
        if not tag.is_file() or not tag.read_bytes().startswith(CACHE_SIGNATURE):
            raise ValueError('Cargo cache tag is invalid; refusing to overwrite it')
        return
    with tag.open('xb') as output:
        output.write(CACHE_SIGNATURE + b'\n')


def compile_snapshot(arguments):
    if not arguments:
        raise ValueError('cargo snapshot requires a Cargo command')
    root = Path.cwd()
    requested = Path(os.environ.get('CARGO_TARGET_DIR', root / 'target'))
    if requested.is_symlink():
        raise ValueError('Cargo target must not be a symlink')
    target = requested.resolve()
    validate_owned_target(root, target)
    target.mkdir(parents=True, exist_ok=True)
    with (target / LOCK).open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        initialize_cache_tag(target)
        current = source_digest(root)
        marker = target / MARKER
        previous = json.loads(marker.read_text()) if marker.exists() else {}
        marker.unlink(missing_ok=True)
        package_digests = previous.get('packages', {})
        if previous.get('source') != current:
            metadata = json.loads(subprocess.check_output([
                'cargo', 'metadata', '--locked', '--format-version', '1',
            ], text=True))
            workspace = set(metadata['workspace_members'])
            local = [package for package in metadata['packages'] if package['source'] is None]
            package_digests = {}
            packages = []
            for package in local:
                spec = f"{package['name']}@{package['version']}"
                directory = Path(package['manifest_path']).parent
                content = source_digest(root, [directory.relative_to(root).as_posix()])
                package_digests[spec] = content
                if package['id'] in workspace or previous.get('packages', {}).get(spec) != content:
                    packages.append(spec)
            packages.sort()
            if not packages:
                raise ValueError('cargo metadata contains no local packages to invalidate')
            clean = ['cargo', 'clean', '--target-dir', str(target)]
            for package in packages:
                clean.extend(['-p', package])
            subprocess.run(clean, check=True)
        subprocess.run(['cargo', *arguments], check=True)
        marker.write_text(json.dumps({'source': current, 'packages': package_digests}))


if __name__ == '__main__':
    try:
        compile_snapshot(sys.argv[1:])
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f'cargo snapshot: {error}', file=sys.stderr)
        sys.exit(1)
