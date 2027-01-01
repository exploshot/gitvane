#!/usr/bin/env python3
import fcntl
import os
import sys

THREADS_VARIABLE = 'NGG_HEAVY_RUSTC_THREADS'
LOCK_VARIABLE = 'NGG_HEAVY_RUSTC_LOCK'
PACKAGE_VARIABLE = 'CARGO_PKG_NAME'
JOBSERVER_VARIABLE = 'CARGO_MAKEFLAGS'
CRATE_NAME_ARGUMENT = '--crate-name'
CARGO_PROBE_CRATE = '___'
HEAVY_PACKAGES = ('gitvane-gpui', 'gitvane-cli', 'gitvane-daemon')


def heavy(arguments, package):
    if package not in HEAVY_PACKAGES or CRATE_NAME_ARGUMENT not in arguments:
        return False
    return arguments[arguments.index(CRATE_NAME_ARGUMENT) + 1] != CARGO_PROBE_CRATE


def own_jobserver(threads):
    if threads < 1:
        raise ValueError(f'{THREADS_VARIABLE} must be at least 1, not {threads}')
    read_end, write_end = os.pipe()
    os.write(write_end, b'+' * (threads - 1))
    os.set_inheritable(read_end, True)
    os.set_inheritable(write_end, True)
    return f'-j --jobserver-fds={read_end},{write_end} --jobserver-auth={read_end},{write_end}'


def main(command):
    if heavy(command, os.environ.get(PACKAGE_VARIABLE)):
        descriptor = os.open(os.environ[LOCK_VARIABLE], os.O_RDWR | os.O_CREAT, 0o600)
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        # The lock stays with the descriptor that rustc and its linker inherit.
        os.set_inheritable(descriptor, True)
        os.environ[JOBSERVER_VARIABLE] = own_jobserver(int(os.environ[THREADS_VARIABLE]))
    os.execvp(command[0], command)


if __name__ == '__main__':
    main(sys.argv[1:])
