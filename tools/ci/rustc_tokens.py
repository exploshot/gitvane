#!/usr/bin/env python3
import fcntl
import os
from pathlib import Path
import sys
import time

DIRECTORY_VARIABLE = 'NGG_RUSTC_TOKEN_DIRECTORY'
COUNT_VARIABLE = 'NGG_RUSTC_TOKENS'
PACKAGE_VARIABLE = 'CARGO_PKG_NAME'
CRATE_NAME_ARGUMENT = '--crate-name'
CARGO_PROBE_CRATE = '___'
# Peaks above the 2 GiB of one job: gpui 3.9 GiB, shared-types 2.5 GiB
HEAVY_PACKAGE_TOKENS = {'gitvane-gpui': 2, 'shared-types': 2}
LONE_PACKAGE = 'gitvane-gpui'
HEAVY_LOCK = 'heavy'
TURNSTILE_LOCK = 'turnstile'
TOKEN_FILE = 'token-{index}'
POLL_SECONDS = 0.05


def lock(path, flags=fcntl.LOCK_EX):
    descriptor = os.open(path, os.O_RDWR | os.O_CREAT, 0o600)
    try:
        fcntl.flock(descriptor, flags)
    except BlockingIOError:
        os.close(descriptor)
        return None
    return descriptor


def acquire(directory, count, package):
    needed = HEAVY_PACKAGE_TOKENS.get(package, 1)
    if not 0 < needed <= count:
        raise ValueError(f'{package} needs {needed} rustc tokens of {count}')
    held = [lock(directory / HEAVY_LOCK)] if package == LONE_PACKAGE else []
    wanted = needed + len(held)
    turnstile = lock(directory / TURNSTILE_LOCK)
    free = set(range(count))
    while len(held) < wanted:
        for index in sorted(free):
            token = lock(directory / TOKEN_FILE.format(index=index), fcntl.LOCK_EX | fcntl.LOCK_NB)
            if token is not None:
                held.append(token)
                free.remove(index)
                if len(held) == wanted:
                    break
        else:
            time.sleep(POLL_SECONDS)
    os.close(turnstile)
    return held


def compiles(arguments):
    if CRATE_NAME_ARGUMENT not in arguments:
        return False
    return arguments[arguments.index(CRATE_NAME_ARGUMENT) + 1] != CARGO_PROBE_CRATE


def main(command):
    if compiles(command):
        # The locks stay with the file descriptors that rustc and its linker inherit.
        for descriptor in acquire(Path(os.environ[DIRECTORY_VARIABLE]), int(os.environ[COUNT_VARIABLE]),
                                  os.environ.get(PACKAGE_VARIABLE)):
            os.set_inheritable(descriptor, True)
    os.execvp(command[0], command)


if __name__ == '__main__':
    main(sys.argv[1:])
