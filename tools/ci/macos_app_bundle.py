#!/usr/bin/env python3
import argparse
import json
import plistlib
import re
import shutil
import sys
from pathlib import Path

ICON_FILE_NAME = 'icon.icns'
RESOURCE_NAMES = ('LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', 'LIBGIT2_COPYING')
GUEST_IMAGE_NAMES = ('kernel', 'rootfs.img.gz', 'manifest.json')
SIDECAR_NAME = 'gitvane-structural-helper'
EXECUTABLE_MODE = 0o755
PACKAGE_TYPE = 'APPL'
PACKAGE_SIGNATURE = '????'
INFO_DICTIONARY_VERSION = '6.0'
DEVELOPMENT_REGION = 'en'
VERSION_PATTERN = re.compile(r'^[0-9]+\.[0-9]+\.[0-9]+$')
PRODUCT_NAME_PATTERN = re.compile(r'^[A-Za-z0-9](?:[A-Za-z0-9 _.-]*[A-Za-z0-9])?$')
IDENTIFIER_PATTERN = re.compile(r'^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$')
SYSTEM_VERSION_PATTERN = re.compile(r'^[0-9]+\.[0-9]+(\.[0-9]+)?$')


class BundleFailure(Exception):
    pass


def required(config: dict, key: str, pattern: re.Pattern | None = None) -> str:
    value = config.get(key)
    if not isinstance(value, str) or not value:
        raise BundleFailure(f'tauri config: {key} is missing')
    if pattern is not None and not pattern.fullmatch(value):
        raise BundleFailure(f'tauri config: {key} {value!r} is malformed')
    return value


def url_schemes(config: dict) -> list[str]:
    schemes = config.get('plugins', {}).get('deep-link', {}).get('desktop', {}).get('schemes', [])
    if not isinstance(schemes, list) or not all(isinstance(scheme, str) and scheme for scheme in schemes):
        raise BundleFailure('tauri config: plugins.deep-link.desktop.schemes is malformed')
    return schemes


def icon(config: dict, icons: Path) -> Path:
    declared = [Path(entry).name for entry in config.get('bundle', {}).get('icon', [])]
    if ICON_FILE_NAME not in declared:
        raise BundleFailure(f'tauri config: bundle.icon does not declare {ICON_FILE_NAME}')
    path = icons / ICON_FILE_NAME
    if not path.is_file():
        raise BundleFailure(f'{path} is missing')
    return path


def information(config: dict, executable: str, minimum_system_version: str) -> dict:
    name = required(config, 'productName', PRODUCT_NAME_PATTERN)
    identifier = required(config, 'identifier', IDENTIFIER_PATTERN)
    version = required(config, 'version', VERSION_PATTERN)
    plist = {
        'CFBundleDevelopmentRegion': DEVELOPMENT_REGION,
        'CFBundleDisplayName': name,
        'CFBundleExecutable': executable,
        'CFBundleIconFile': ICON_FILE_NAME,
        'CFBundleIdentifier': identifier,
        'CFBundleInfoDictionaryVersion': INFO_DICTIONARY_VERSION,
        'CFBundleName': name,
        'CFBundlePackageType': PACKAGE_TYPE,
        'CFBundleShortVersionString': version,
        'CFBundleVersion': version,
        'LSMinimumSystemVersion': minimum_system_version,
        'NSHighResolutionCapable': True,
    }
    schemes = url_schemes(config)
    if schemes:
        plist['CFBundleURLTypes'] = [{'CFBundleURLName': identifier, 'CFBundleURLSchemes': schemes}]
    return plist


def assemble(config_path: Path, executable: Path, sidecar: Path, icons: Path, resources: Path,
             guest_image: Path,
             minimum_system_version: str, output: Path) -> Path:
    if not SYSTEM_VERSION_PATTERN.fullmatch(minimum_system_version):
        raise BundleFailure(f'minimum system version {minimum_system_version!r} is malformed')
    if not executable.is_file() or executable.stat().st_size == 0:
        raise BundleFailure(f'{executable} is not a nonempty file')
    if not sidecar.is_file() or sidecar.stat().st_size == 0:
        raise BundleFailure(f'{sidecar} is not a nonempty file')
    for name in RESOURCE_NAMES:
        path = resources / name
        if not path.is_file() or path.stat().st_size == 0:
            raise BundleFailure(f'{path} is not a nonempty file')
    for name in GUEST_IMAGE_NAMES:
        path = guest_image / name
        if not path.is_file() or path.stat().st_size == 0:
            raise BundleFailure(f'{path} is not a nonempty file')
    if output.exists():
        raise BundleFailure(f'{output} already exists')
    config = json.loads(config_path.read_text())
    if f'binaries/{SIDECAR_NAME}' not in config.get('bundle', {}).get('externalBin', []):
        raise BundleFailure(f'tauri config: bundle.externalBin does not declare {SIDECAR_NAME}')
    plist = information(config, executable.name, minimum_system_version)
    icon_path = icon(config, icons)
    contents = output / f'{plist["CFBundleName"]}.app' / 'Contents'
    (contents / 'MacOS').mkdir(parents=True)
    (contents / 'Resources').mkdir()
    binary = contents / 'MacOS' / executable.name
    shutil.copyfile(executable, binary)
    binary.chmod(EXECUTABLE_MODE)
    packaged_sidecar = contents / 'MacOS' / SIDECAR_NAME
    shutil.copyfile(sidecar, packaged_sidecar)
    packaged_sidecar.chmod(EXECUTABLE_MODE)
    shutil.copyfile(icon_path, contents / 'Resources' / ICON_FILE_NAME)
    for name in RESOURCE_NAMES:
        shutil.copyfile(resources / name, contents / 'Resources' / name)
    packaged_guest = contents / 'Resources' / 'guest-image'
    packaged_guest.mkdir()
    for name in GUEST_IMAGE_NAMES:
        shutil.copyfile(guest_image / name, packaged_guest / name)
    with (contents / 'Info.plist').open('wb') as handle:
        plistlib.dump(plist, handle, fmt=plistlib.FMT_XML, sort_keys=True)
    (contents / 'PkgInfo').write_text(f'{PACKAGE_TYPE}{PACKAGE_SIGNATURE}')
    return contents.parent


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description='Assemble an unsigned GitVane.app from a Mach-O executable.')
    parser.add_argument('--config', type=Path, required=True)
    parser.add_argument('--executable', type=Path, required=True)
    parser.add_argument('--sidecar', type=Path, required=True)
    parser.add_argument('--icons', type=Path, required=True)
    parser.add_argument('--resources', type=Path, required=True)
    parser.add_argument('--guest-image', type=Path, required=True)
    parser.add_argument('--minimum-system-version', required=True)
    parser.add_argument('--output', type=Path, required=True)
    arguments = parser.parse_args(argv)
    try:
        bundle = assemble(arguments.config, arguments.executable, arguments.sidecar, arguments.icons,
                          arguments.resources,
                          arguments.guest_image,
                          arguments.minimum_system_version, arguments.output)
    except BundleFailure as failure:
        print(f'macos app bundle: {failure}', file=sys.stderr)
        return 1
    print(f'macos app bundle: assembled {bundle}')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
