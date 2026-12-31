import argparse
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess


REVISION_PATTERN = re.compile(r'[0-9a-f]{40}')
NAME_PATTERN = re.compile(r'[a-z][a-z0-9-]*')
ATTRIBUTE_PATTERN = re.compile(r'[a-zA-Z_][a-zA-Z0-9_.-]*')
FLAKE_PREFIX = 'nixpkgs#'
NIXPKGS_SOURCE_ENV = 'GITVANE_NIXPKGS_SOURCE'
NIXPKGS_REVISION_ENV = 'GITVANE_NIXPKGS_REVISION'
BUILDAH_ENV = 'GITVANE_BUILDAH'
GUEST_STORE = pathlib.Path('/nix/store')
OUTPUT_DIRECTORY = pathlib.Path('/worktree')
BUILD_DIRECTORY = pathlib.Path('/scratch/layer-build')
MOUNT_POINT = '/run/gitvane/layers/user'
DEVICE = '/dev/vdg'
IMAGE_NAME = 'layer.squashfs'
MANIFEST_NAME = 'manifest.json'
SQUASHFS_TIME = '1'
IMAGE_PATTERN = re.compile(r'[A-Za-z0-9][A-Za-z0-9_.-]{0,62}')
# first owner inside every service, unmapped everywhere else in the guest
SERVICE_OWNER_OFFSET = '100000'
PACKAGE_OPTIONS = ('-comp', 'xz', '-all-root')
SERVICE_OPTIONS = ('-comp', 'zstd', '-uid-gid-offset', SERVICE_OWNER_OFFSET)


def parse_arguments():
    parser = argparse.ArgumentParser()
    parser.add_argument('--name', required=True)
    parser.add_argument('--nixpkgs-revision', required=True)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument('--packages')
    source.add_argument('--flake-ref')
    source.add_argument('--images')
    arguments = parser.parse_args()
    if NAME_PATTERN.fullmatch(arguments.name) is None:
        parser.error('invalid layer name')
    if REVISION_PATTERN.fullmatch(arguments.nixpkgs_revision) is None:
        parser.error('invalid nixpkgs revision')
    if arguments.nixpkgs_revision != os.environ.get(NIXPKGS_REVISION_ENV):
        parser.error('nixpkgs revision does not match the base image')
    if arguments.images is not None:
        images = arguments.images.split(',')
        if len(set(images)) != len(images) \
                or any(IMAGE_PATTERN.fullmatch(value) is None for value in images):
            parser.error('invalid image name')
    elif arguments.packages is not None:
        packages = arguments.packages.split(',')
        if not packages or any(ATTRIBUTE_PATTERN.fullmatch(value) is None for value in packages):
            parser.error('invalid package attribute')
    elif not arguments.flake_ref.startswith(FLAKE_PREFIX) or ATTRIBUTE_PATTERN.fullmatch(
            arguments.flake_ref[len(FLAKE_PREFIX):]) is None:
        parser.error('flake ref must be nixpkgs#<attribute>')
    return arguments


def run(*command):
    return subprocess.run(command, check=True, text=True, stdout=subprocess.PIPE).stdout


def reset_build_directory():
    if BUILD_DIRECTORY.exists():
        shutil.rmtree(BUILD_DIRECTORY)


def unpack_images(images):
    reset_build_directory()
    storage = BUILD_DIRECTORY / 'storage'
    storage.mkdir(parents=True)
    policy = BUILD_DIRECTORY / 'policy.json'
    policy.write_text(json.dumps({'default': [{'type': 'insecureAcceptAnything'}]}))
    os.environ['TMPDIR'] = str(storage)
    buildah = (os.environ[BUILDAH_ENV], '--storage-driver', 'overlay',
               '--root', str(storage / 'root'), '--runroot', str(storage / 'run'))
    for name in images:
        container = run(*buildah, 'from', '--signature-policy', str(policy),
                        f'oci:{OUTPUT_DIRECTORY}/images/{name}').strip()
        target = BUILD_DIRECTORY / 'root/services' / name / 'rootfs'
        target.mkdir(parents=True)
        run('mount', '--bind', run(*buildah, 'mount', container).strip(), str(target))


def build(arguments):
    if arguments.images is not None:
        images = arguments.images.split(',')
        unpack_images(images)
        publish(arguments, images, SERVICE_OPTIONS)
        return
    attrs = arguments.packages.split(',') if arguments.packages is not None else [
        arguments.flake_ref[len(FLAKE_PREFIX):]]
    source_value = os.environ.get(NIXPKGS_SOURCE_ENV)
    if source_value is None:
        raise ValueError('pinned nixpkgs source unavailable')
    source = pathlib.Path(source_value)
    if not source.is_dir() or not str(source).startswith(str(GUEST_STORE) + '/'):
        raise ValueError('pinned nixpkgs source unavailable')
    roots = []
    for attr in attrs:
        parts = '[ ' + ' '.join(json.dumps(part) for part in attr.split('.')) + ' ]'
        expression = (f'let pkgs = import {source} {{ }}; '
                      f'in builtins.foldl\' (set: name: builtins.getAttr name set) pkgs {parts}')
        result = run('/bin/nix', 'build', '--impure', '--no-link', '--print-out-paths',
                     '--expr', expression)
        paths = result.splitlines()
        if not paths or any(not value.startswith(str(GUEST_STORE) + '/') for value in paths):
            raise ValueError('invalid nix build output')
        roots.extend(paths)
    closure = run('/bin/nix-store', '--query', '--requisites', *roots).splitlines()
    if not closure or any(not value.startswith(str(GUEST_STORE) + '/') for value in closure):
        raise ValueError('invalid nix closure')
    reset_build_directory()
    store = BUILD_DIRECTORY / 'root/nix/store'
    commands = BUILD_DIRECTORY / 'root/bin'
    store.mkdir(parents=True)
    commands.mkdir(parents=True)
    for value in closure:
        source_path = pathlib.Path(value)
        if source_path.is_symlink():
            raise ValueError('invalid store path')
        destination = store / source_path.name
        if source_path.is_dir():
            shutil.copytree(source_path, destination, symlinks=True)
        elif source_path.is_file():
            shutil.copy2(source_path, destination)
        else:
            raise ValueError('invalid store path')
    for value in roots:
        binary_directory = pathlib.Path(value) / 'bin'
        if not binary_directory.is_dir():
            continue
        for binary in binary_directory.iterdir():
            destination = commands / binary.name
            if binary.name in ('.', '..') or '/' in binary.name or destination.exists():
                continue
            if binary.is_file() or binary.is_symlink():
                destination.symlink_to(binary)
    publish(arguments, roots, PACKAGE_OPTIONS)


def publish(arguments, contents, options):
    if OUTPUT_DIRECTORY.is_symlink():
        raise ValueError('output directory is a symbolic link')
    OUTPUT_DIRECTORY.mkdir(parents=True, exist_ok=True)
    temporary_image = OUTPUT_DIRECTORY / (IMAGE_NAME + '.tmp')
    for name in (IMAGE_NAME, IMAGE_NAME + '.tmp', MANIFEST_NAME, MANIFEST_NAME + '.tmp'):
        candidate = OUTPUT_DIRECTORY / name
        if candidate.exists() or candidate.is_symlink():
            raise ValueError('output artifact already exists')
    run('/bin/mksquashfs', str(BUILD_DIRECTORY / 'root'), str(temporary_image),
        '-noappend', *options, '-no-xattrs', '-all-time', SQUASHFS_TIME,
        '-mkfs-time', SQUASHFS_TIME, '-quiet')
    image = OUTPUT_DIRECTORY / IMAGE_NAME
    temporary_image.replace(image)
    with image.open('rb') as artifact:
        digest = hashlib.file_digest(artifact, 'sha256').hexdigest()
    manifest = {
        'name': arguments.name,
        'nixpkgsRevision': arguments.nixpkgs_revision,
        'sha256': digest,
        'shippedBytes': image.stat().st_size,
        'uncompressedBytes': sum(path.stat().st_size for path in (BUILD_DIRECTORY / 'root').rglob('*')
                                 if path.is_file() and not path.is_symlink()),
        'packages': contents,
        'format': 'squashfs',
        'device': DEVICE,
        'mountPoint': MOUNT_POINT,
        'verified': False,
    }
    temporary_manifest = OUTPUT_DIRECTORY / (MANIFEST_NAME + '.tmp')
    temporary_manifest.write_text(json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n')
    temporary_manifest.replace(OUTPUT_DIRECTORY / MANIFEST_NAME)
    print(json.dumps({'sha256': digest, 'shippedBytes': manifest['shippedBytes']}))


def main():
    try:
        build(parse_arguments())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f'guest layer build failed: {error}') from error


if __name__ == '__main__':
    main()
