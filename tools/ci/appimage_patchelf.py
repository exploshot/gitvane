#!/usr/bin/env python3
import hashlib
import json
import os
from pathlib import Path
import stat
import sys

from daemon_bundle import MAX_BINARY_BYTES, MAX_MANIFEST_BYTES, TARGETS, verify_elf


APPDIR_VARIABLE = 'GITVANE_APPIMAGE_APPDIR'
SOURCE_BUNDLES = Path('/src/src-tauri/resources/daemon-bundles')
RESOURCE_BUNDLES = Path('usr/lib/GitVane/daemon-bundles')
SYSTEM_PATCHELF = '/usr/bin/patchelf'
BINARY_NAME = 'gitvane-daemon'
MANIFEST_NAME = 'manifest.json'
SET_RPATH = '--set-rpath'
SET_RPATH_ARGUMENT_COUNT = 3


def read_regular(path, maximum):
    metadata = path.lstat()
    if (not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1
            or not 0 < metadata.st_size <= maximum):
        raise ValueError(f'invalid daemon resource: {path}')
    with path.open('rb') as stream:
        data = stream.read(maximum + 1)
    if len(data) != metadata.st_size:
        raise ValueError(f'daemon resource changed: {path}')
    return data


def preserve_daemon(arguments, appdir, source_bundles):
    if len(arguments) != SET_RPATH_ARGUMENT_COUNT or arguments[0] != SET_RPATH:
        return False
    binary = Path(arguments[-1])
    bundles = appdir.resolve(strict=True) / RESOURCE_BUNDLES
    targets = {bundles / target / BINARY_NAME: target for target in TARGETS}
    if binary not in targets:
        return False
    target = targets[binary]
    expected = read_regular(source_bundles / target / MANIFEST_NAME, MAX_MANIFEST_BYTES)
    shipped = read_regular(binary.parent / MANIFEST_NAME, MAX_MANIFEST_BYTES)
    if shipped != expected:
        raise ValueError(f'daemon manifest changed during packaging: {target}')
    manifest = json.loads(expected)
    data = read_regular(binary, MAX_BINARY_BYTES)
    if (manifest['target'] != target or manifest['product'] != BINARY_NAME
            or manifest['byteLength'] != len(data)
            or manifest['sha256'] != hashlib.sha256(data).hexdigest()):
        raise ValueError(f'daemon binary changed during packaging: {target}')
    verify_elf(data, target)
    return True


def main():
    arguments = sys.argv[1:]
    appdir = Path(os.environ[APPDIR_VARIABLE])
    if not preserve_daemon(arguments, appdir, SOURCE_BUNDLES):
        os.execv(SYSTEM_PATCHELF, [SYSTEM_PATCHELF, *arguments])


if __name__ == '__main__':
    main()
