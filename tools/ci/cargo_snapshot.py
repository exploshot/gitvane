#!/usr/bin/env python3
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tomllib

SOURCE_ROOTS = (
    'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'rustfmt.toml',
    'crates', 'src-tauri', 'vendor', 'tools/tauri-mcp/vendor', 'tools/ci', 'ci/src/index.ts',
)
EXCLUDED = {'target', 'node_modules', '.git', '__pycache__'}
# NGG-204
MARKER = '.gitvane-source-v2'
LEGACY_MARKER = '.gitvane-source-v1'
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



def cargo_configuration():
    root = Path.cwd()
    directories = [root, *root.parents]
    homes = [directory / '.cargo' for directory in directories]
    homes.append(Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo')))
    fingerprints = {}
    for home in homes:
        for name in ('config', 'config.toml'):
            path = home / name
            if not path.is_file():
                continue
            content = path.read_bytes()
            configuration = tomllib.loads(content.decode())
            if 'include' in configuration:
                raise ValueError('Cargo configuration includes are not supported')
            build = configuration.get('build', {})
            if 'target-dir' in build or 'build-dir' in build:
                raise ValueError('Cargo configuration cannot override the owned cache directories')
            fingerprints[str(path)] = hashlib.sha256(content).hexdigest()
    return fingerprints


def clean_selection(arguments):
    if arguments[0] not in ('build', 'check', 'test', 'bench', 'run', 'clippy'):
        raise ValueError('Cargo snapshot requires a supported compilation command')
    for name in ('CARGO_BUILD_TARGET_DIR', 'CARGO_BUILD_BUILD_DIR', 'CARGO_BUILD_DIR'):
        if name in os.environ:
            raise ValueError('Cargo environment cannot override the owned cache directories')
    targets = []
    profile = None
    index = 1
    while index < len(arguments):
        argument = arguments[index]
        if argument == '--':
            break
        if argument in ('--target', '--profile'):
            index += 1
            if index == len(arguments) or not arguments[index] or arguments[index].startswith('-'):
                raise ValueError(f'{argument} requires a value')
            value = arguments[index]
            if argument == '--target':
                targets.append(value)
            elif profile is None:
                profile = value
            else:
                raise ValueError('Cargo profile was selected more than once')
        elif argument.startswith('--target='):
            value = argument.removeprefix('--target=')
            if not value:
                raise ValueError('--target requires a value')
            targets.append(value)
        elif argument.startswith('--profile=') or argument in ('--release', '-r'):
            value = argument.removeprefix('--profile=') if argument.startswith('--profile=') else 'release'
            if not value or profile is not None:
                raise ValueError('Cargo profile is empty or selected more than once')
            profile = value
        elif argument == '--config' or argument.startswith('--config='):
            raise ValueError('Cargo command-line configuration overrides are not supported')
        elif argument == '--target-dir' or argument.startswith('--target-dir='):
            raise ValueError('Cargo target directory must use the explicitly owned cache mount')
        index += 1
    if profile is None:
        profile = 'release' if arguments[0] == 'bench' else 'dev'
    selectors = ['--profile', profile]
    for target in sorted(set(targets)):
        selectors.extend(['--target', target])
    scope = json.dumps({'selectors': selectors, 'environment_target': os.environ.get('CARGO_BUILD_TARGET'), 'configuration': cargo_configuration()}, sort_keys=True)
    return selectors, scope

def compile_snapshot(arguments):
    if not arguments:
        raise ValueError('cargo snapshot requires a Cargo command')
    selectors, scope = clean_selection(arguments)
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
        (target / LEGACY_MARKER).unlink(missing_ok=True)
        current = source_digest(root)
        marker = target / MARKER
        recorded = json.loads(marker.read_text()) if marker.exists() else {}
        scopes = recorded.get('scopes', {})
        previous = scopes.get(scope, {})
        marker.unlink(missing_ok=True)
        package_digests = previous.get('packages', {})
        if previous.get('source') != current:
            metadata = json.loads(subprocess.check_output([
                'cargo', 'metadata', '--locked', '--format-version', '1',
            ], text=True))
            workspace = set(metadata['workspace_members'])
            local = [package for package in metadata['packages'] if package['source'] is None]
            if not local:
                raise ValueError('cargo metadata contains no local packages to invalidate')
            package_digests = {}
            packages = []
            for package in local:
                spec = f"{package['name']}@{package['version']}"
                directory = Path(package['manifest_path']).parent
                content = source_digest(root, [directory.relative_to(root).as_posix()])
                package_digests[spec] = content
                if previous.get('packages', {}).get(spec) != content:
                    packages.append(spec)
            if not packages:
                packages = [
                    f"{package['name']}@{package['version']}"
                    for package in local if package['id'] in workspace
                ]
            packages.sort()
            if not packages:
                raise ValueError('cargo metadata contains no local packages to invalidate')
            clean = ['cargo', 'clean', '--target-dir', str(target), *selectors]
            for package in packages:
                clean.extend(['-p', package])
            subprocess.run(clean, check=True)
        subprocess.run(['cargo', *arguments], check=True)
        scopes = {key: value for key, value in scopes.items() if value.get('source') == current}
        scopes[scope] = {'source': current, 'packages': package_digests}
        marker.write_text(json.dumps({'scopes': scopes}))


if __name__ == '__main__':
    try:
        compile_snapshot(sys.argv[1:])
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f'cargo snapshot: {error}', file=sys.stderr)
        sys.exit(1)
