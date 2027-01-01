#!/usr/bin/env python3
import fcntl
import os
from pathlib import Path
import sys
import time

DIRECTORY_VARIABLE = 'NGG_RUSTC_TOKEN_DIRECTORY'
COUNT_VARIABLE = 'NGG_RUSTC_TOKENS'
YIELD_VARIABLE = 'NGG_RUSTC_TOKENS_YIELD'
PACKAGE_VARIABLE = 'CARGO_PKG_NAME'
CRATE_NAME_ARGUMENT = '--crate-name'
CARGO_PROBE_CRATE = '___'
# Peaks above the 2 GiB of one job: gpui 3.9 GiB, shared-types 2.5 GiB
HEAVY_PACKAGE_TOKENS = {'gitvane-gpui': 2, 'shared-types': 2}
LONE_PACKAGE = 'gitvane-gpui'
HEAVY_LOCK = 'heavy'
TURNSTILE_LOCK = 'turnstile'
WANTED_LOCK = 'wanted'
TOKEN_FILE = 'token-{index}'
POLL_SECONDS = 0.05
REPORTED_WAIT_SECONDS = 1.0


def lock(path, flags=fcntl.LOCK_EX):
    descriptor = os.open(path, os.O_RDWR | os.O_CREAT, 0o600)
    try:
        fcntl.flock(descriptor, flags)
    except BlockingIOError:
        os.close(descriptor)
        return None
    return descriptor


def first_class_waits(directory):
    probe = lock(directory / WANTED_LOCK, fcntl.LOCK_EX | fcntl.LOCK_NB)
    if probe is None:
        return True
    os.close(probe)
    return False


def collect(directory, count, package, needed, abandoned):
    alone = package == LONE_PACKAGE
    wanted = needed + alone
    held = []
    heavy = None
    free = set(range(count))
    while len(held) < wanted:
        if abandoned():
            for descriptor in held:
                os.close(descriptor)
            return None
        if alone and heavy is None:
            heavy = lock(directory / HEAVY_LOCK, fcntl.LOCK_EX | fcntl.LOCK_NB)
            if heavy is not None:
                held.append(heavy)
        for index in sorted(free):
            if len(held) - (heavy is not None) == needed:
                break
            token = lock(directory / TOKEN_FILE.format(index=index), fcntl.LOCK_EX | fcntl.LOCK_NB)
            if token is not None:
                held.append(token)
                free.remove(index)
        if len(held) < wanted:
            time.sleep(POLL_SECONDS)
    return held


def acquire(directory, count, package):
    needed = HEAVY_PACKAGE_TOKENS.get(package, 1)
    if not 0 < needed <= count:
        raise ValueError(f'{package} needs {needed} rustc tokens of {count}')
    held = [lock(directory / HEAVY_LOCK)] if package == LONE_PACKAGE else []
    waiting = lock(directory / WANTED_LOCK, fcntl.LOCK_SH)
    turnstile = lock(directory / TURNSTILE_LOCK)
    free = set(range(count))
    wanted = needed + len(held)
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
    os.close(waiting)
    return held


def acquire_yielding(directory, count, package):
    needed = HEAVY_PACKAGE_TOKENS.get(package, 1)
    if not 0 < needed <= count:
        raise ValueError(f'{package} needs {needed} rustc tokens of {count}')
    while True:
        if not first_class_waits(directory):
            turnstile = lock(directory / TURNSTILE_LOCK, fcntl.LOCK_EX | fcntl.LOCK_NB)
            if turnstile is not None:
                held = collect(directory, count, package, needed, lambda: first_class_waits(directory))
                os.close(turnstile)
                if held is not None:
                    return held
        time.sleep(POLL_SECONDS)


def report_wait(command, package, seconds, yields):
    if seconds < REPORTED_WAIT_SECONDS:
        return
    crate = command[command.index(CRATE_NAME_ARGUMENT) + 1]
    turn = 'yielding' if yields else 'first class'
    # cargo replays a compiler's stderr for fresh units, the clock tells them apart
    finished = time.strftime('%H:%M:%SZ', time.gmtime())
    print(f'rustc tokens: {package} {crate} waited {seconds:.1f} s, {turn}, at {finished}', file=sys.stderr, flush=True)


def compiles(arguments):
    if CRATE_NAME_ARGUMENT not in arguments:
        return False
    return arguments[arguments.index(CRATE_NAME_ARGUMENT) + 1] != CARGO_PROBE_CRATE


def main(command):
    if compiles(command):
        yields = bool(os.environ.get(YIELD_VARIABLE))
        take = acquire_yielding if yields else acquire
        package = os.environ.get(PACKAGE_VARIABLE)
        started = time.monotonic()
        descriptors = take(Path(os.environ[DIRECTORY_VARIABLE]), int(os.environ[COUNT_VARIABLE]), package)
        report_wait(command, package, time.monotonic() - started, yields)
        # The locks stay with the file descriptors that rustc and its linker inherit.
        for descriptor in descriptors:
            os.set_inheritable(descriptor, True)
    os.execvp(command[0], command)


if __name__ == '__main__':
    main(sys.argv[1:])
