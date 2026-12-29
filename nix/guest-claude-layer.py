#!/usr/bin/env python3
import hashlib
import json
import os
import pathlib
import shutil
import subprocess
import sys

NAME = 'claude-code'
DEVICE = '/dev/vdd'
PROGRAM_VERSION = '2.1.352'
PROGRAM_BYTES = {'x86_64-linux': 319918768, 'aarch64-linux': 343139912}
PROGRAM_DEVICE = '/dev/vdi'
LAUNCHER = """#!/bin/sh
set -eu
directory=/nix/var/gitvane/claude-code
if [ ! -b {device} ]; then
  echo 'gitvane: Claude Code is not attached to this guest' >&2
  exit 127
fi
mkdir -p "$directory"
head -c {size} {device} > "$directory/claude.$$"
chmod 0500 "$directory/claude.$$"
mv -f "$directory/claude.$$" "$directory/claude"
export DISABLE_AUTOUPDATER=1 DISABLE_INSTALLATION_CHECKS=1
exec "$directory/claude" "$@"
"""


def build(architecture, directory, epoch, notices):
    root = directory / 'root'
    (root / 'bin').mkdir(parents=True)
    launcher = root / 'bin' / 'claude'
    launcher.write_text(LAUNCHER.format(device=PROGRAM_DEVICE, size=PROGRAM_BYTES[architecture]))
    launcher.chmod(0o555)
    (root / 'etc' / 'gitvane').mkdir(parents=True)
    licences = root / 'etc' / 'gitvane' / 'LICENSES.md'
    shutil.copyfile(notices, licences)
    licences.chmod(0o444)
    image = directory / 'layer.squashfs'
    environment = {key: value for key, value in os.environ.items() if key != 'SOURCE_DATE_EPOCH'}
    subprocess.run(['mksquashfs', str(root), str(image), '-noappend', '-comp', 'xz', '-all-root',
                    '-no-xattrs', '-all-time', str(epoch), '-mkfs-time', str(epoch), '-quiet'],
                   check=True, env=environment)
    manifest = {'name': NAME, 'version': f'{PROGRAM_VERSION}+host',
                'sha256': hashlib.sha256(image.read_bytes()).hexdigest(),
                'uncompressedBytes': launcher.stat().st_size + licences.stat().st_size, 'shippedBytes': image.stat().st_size,
                'mountPoint': f'/run/gitvane/layers/{NAME}', 'device': DEVICE,
                'format': 'squashfs', 'packages': [str(pathlib.Path(__file__))]}
    (directory / 'manifest.json').write_text(
        json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n')


if __name__ == '__main__':
    build(sys.argv[1], pathlib.Path(sys.argv[2]), int(sys.argv[3]), pathlib.Path(sys.argv[4]))
