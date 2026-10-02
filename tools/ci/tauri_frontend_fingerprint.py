#!/usr/bin/env python3
import hashlib
import os
from pathlib import Path
import stat

MAX_FILES = 10000
MAX_BYTES = 256 * 1024 * 1024
CHUNK_BYTES = 64 * 1024
OUTPUT_NAME = '.gitvane-frontend.sha256'


def fingerprint_dist(root):
    if root.is_symlink() or not root.is_dir():
        raise ValueError('Tauri frontend must be a real directory')
    digest = hashlib.sha256()
    count = 0
    total = 0
    for directory, children, files in os.walk(root):
        children.sort()
        for name in children:
            if (Path(directory) / name).is_symlink():
                raise ValueError('Tauri frontend directories must not be symlinks')
        for name in sorted(files):
            path = Path(directory) / name
            if not stat.S_ISREG(path.lstat().st_mode):
                raise ValueError('Tauri frontend assets must be regular files')
            count += 1
            if count > MAX_FILES:
                raise ValueError('Tauri frontend asset count exceeds build limit')
            relative = path.relative_to(root).as_posix().encode('utf-8')
            digest.update(len(relative).to_bytes(8, 'big'))
            digest.update(relative)
            content_digest = hashlib.sha256()
            size = 0
            with path.open('rb') as content:
                while chunk := content.read(CHUNK_BYTES):
                    size += len(chunk)
                    total += len(chunk)
                    if total > MAX_BYTES:
                        raise ValueError('Tauri frontend bytes exceed build limit')
                    content_digest.update(chunk)
            digest.update(size.to_bytes(8, 'big'))
            digest.update(content_digest.digest())
    if count == 0 or not (root / 'index.html').is_file():
        raise ValueError('Tauri frontend must contain built index.html')
    return digest.hexdigest()


def write_fingerprint(workspace):
    digest = fingerprint_dist(workspace / 'dist')
    (workspace / 'src-tauri' / OUTPUT_NAME).write_text(digest + '\n', encoding='ascii')


if __name__ == '__main__':
    write_fingerprint(Path(__file__).resolve().parents[2])
