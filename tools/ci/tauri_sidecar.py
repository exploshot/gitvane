import os
import pathlib
import sys


HELPER_NAME = 'gitvane-structural-helper'
EXECUTABLE_MODE = 0o755
SUPPORTED_TARGETS = {
    'aarch64-apple-darwin',
    'x86_64-apple-darwin',
    'aarch64-unknown-linux-gnu',
    'x86_64-unknown-linux-gnu',
}


def main() -> int:
    if sys.argv[1:] != ['dev']:
        raise SystemExit('usage: tauri_sidecar.py dev')
    target = os.environ.get('TAURI_ENV_TARGET_TRIPLE')
    if target not in SUPPORTED_TARGETS:
        raise SystemExit(f'unsupported Tauri target: {target}')
    root = pathlib.Path(__file__).resolve().parents[2]
    sidecar = root / 'src-tauri' / 'binaries' / f'{HELPER_NAME}-{target}'
    sidecar.parent.mkdir(parents=True, exist_ok=True)
    sidecar.write_text('#!/bin/sh\nexec "${0%/*}/ngg" --gitvane-structural-helper\n')
    sidecar.chmod(EXECUTABLE_MODE)
    return 0


if __name__ == '__main__':
    sys.exit(main())
