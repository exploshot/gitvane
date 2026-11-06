import ctypes
import hashlib
import json
import os
from pathlib import Path
import sys


COPY_BYTES = 64 * 1024
CGROUP_ROOT = Path('/sys/fs/cgroup')
CGROUP_MEMBERSHIP = Path('/proc/self/cgroup')
CGROUP_PREFIX = 'gitvane-task-'
MEMORY_FIELDS = ('anon', 'file', 'shmem')
STREAM = 'stream'
RETAIN_ANON = 'retain-anon'
RETAIN_MEMFD = 'retain-memfd'
INSTALL = 'install'
CLI_DIRECTORY = Path('/scratch/bundle-memory-cli')
MOUNT_NODEV_NOSUID = 2 | 4
DIRECTORY_MODE = 0o700


def task_group(membership=CGROUP_MEMBERSHIP, root=CGROUP_ROOT):
    lines = membership.read_text().splitlines()
    if len(lines) != 1:
        raise ValueError('expected one cgroup v2 membership')
    hierarchy, separator, group = lines[0].partition('::')
    path = Path(group)
    if hierarchy != '0' or separator != '::' or not path.is_absolute():
        raise ValueError('invalid cgroup v2 membership')
    if len(path.parts) != 2 or not path.name.startswith(CGROUP_PREFIX):
        raise ValueError('bundle probe must run in its task cgroup')
    return root / path.name


def memory_snapshot(group):
    current = int((group / 'memory.current').read_text())
    peak = int((group / 'memory.peak').read_text())
    values = {}
    for line in (group / 'memory.stat').read_text().splitlines():
        key, value = line.split()
        if key in values:
            raise ValueError('duplicate memory statistic')
        values[key] = int(value)
    if peak <= 0 or current <= 0 or peak < current:
        raise ValueError('invalid kernel memory accounting')
    fields = {name: values[name] for name in MEMORY_FIELDS}
    if fields['anon'] <= 0 or any(value < 0 for value in fields.values()):
        raise ValueError('invalid kernel memory population')
    return {'peak_bytes': peak, 'current_bytes': current, **fields}


def install_cli():
    upper = CLI_DIRECTORY / 'upper'
    work = CLI_DIRECTORY / 'work'
    upper.mkdir(parents=True, mode=DIRECTORY_MODE)
    work.mkdir(mode=DIRECTORY_MODE)
    (upper / 'codex').symlink_to('/bin/python3')
    libc = ctypes.CDLL(None, use_errno=True)
    libc.mount.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p,
                          ctypes.c_ulong, ctypes.c_char_p]
    libc.mount.restype = ctypes.c_int
    options = f'lowerdir=/bin,upperdir={upper},workdir={work}'.encode()
    if libc.mount(b'overlay', b'/bin', b'overlay', MOUNT_NODEV_NOSUID, options) != 0:
        raise OSError(ctypes.get_errno(), 'install bundle probe CLI')


def measure_bundle(mode, descriptor):
    if mode not in (STREAM, RETAIN_ANON, RETAIN_MEMFD):
        raise ValueError('unknown bundle memory probe')
    group = task_group()
    before = memory_snapshot(group)
    digest = hashlib.sha256()
    copied = 0
    retained = bytearray()
    snapshot = os.memfd_create(RETAIN_MEMFD, os.MFD_CLOEXEC) if mode == RETAIN_MEMFD else None
    try:
        with Path(descriptor['path']).open('rb', buffering=0) as source:
            while block := source.read(COPY_BYTES):
                digest.update(block)
                copied += len(block)
                if mode == RETAIN_ANON:
                    retained.extend(block)
                if snapshot is not None:
                    offset = 0
                    while offset < len(block):
                        written = os.write(snapshot, block[offset:])
                        if written <= 0:
                            raise OSError('memfd control write made no progress')
                        offset += written
                    os.posix_fadvise(snapshot, 0, 0, os.POSIX_FADV_DONTNEED)
                os.posix_fadvise(source.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
        after = memory_snapshot(group)
        if copied != descriptor['bytes'] or digest.hexdigest() != descriptor['sha256']:
            raise ValueError('protected bundle digest mismatch')
        return {
            'mode': mode,
            'bytes': copied,
            'sha256': digest.hexdigest(),
            'verification': before,
            'completed': after,
            'retained_anon_bytes': len(retained),
            'retained_file_bytes': os.fstat(snapshot).st_size if snapshot is not None else 0,
        }
    finally:
        if snapshot is not None:
            os.close(snapshot)


if __name__ == '__main__':
    mode = sys.argv[1]
    if mode == INSTALL:
        install_cli()
    else:
        reference = json.load(sys.stdin)['conflictBundleFile']
        print(json.dumps(measure_bundle(mode, reference), sort_keys=True))
