#!/usr/bin/env python3
import fcntl
import json
import os
import sys

THREADS_VARIABLE = 'NGG_HEAVY_RUSTC_THREADS'
LOCK_VARIABLE = 'NGG_HEAVY_RUSTC_LOCK'
PACKAGE_VARIABLE = 'CARGO_PKG_NAME'
JOBSERVER_VARIABLE = 'CARGO_MAKEFLAGS'
CRATE_NAME_ARGUMENT = '--crate-name'
CRATE_TYPE_ARGUMENT = '--crate-type'
PROGRAM_CRATE_TYPE = 'bin'
CARGO_PROBE_CRATE = '___'


def heavy(arguments, package, budgets):
    if package not in budgets or CRATE_NAME_ARGUMENT not in arguments:
        return False
    return arguments[arguments.index(CRATE_NAME_ARGUMENT) + 1] != CARGO_PROBE_CRATE


def budget_name(arguments, package, budgets):
    program = f'{package}/{PROGRAM_CRATE_TYPE}'
    if program in budgets and CRATE_TYPE_ARGUMENT in arguments:
        if arguments[arguments.index(CRATE_TYPE_ARGUMENT) + 1] == PROGRAM_CRATE_TYPE:
            return program
    return package


def own_jobserver(threads):
    if threads < 1:
        raise ValueError(f'{THREADS_VARIABLE} must be at least 1, not {threads}')
    read_end, write_end = os.pipe()
    os.write(write_end, b'+' * (threads - 1))
    os.set_inheritable(read_end, True)
    os.set_inheritable(write_end, True)
    return f'-j --jobserver-fds={read_end},{write_end} --jobserver-auth={read_end},{write_end}'


def main(command):
    package = os.environ.get(PACKAGE_VARIABLE)
    threads = json.loads(os.environ[THREADS_VARIABLE])
    if heavy(command, package, threads):
        descriptor = os.open(os.environ[LOCK_VARIABLE], os.O_RDWR | os.O_CREAT, 0o600)
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        # The lock stays with the descriptor that rustc and its linker inherit.
        os.set_inheritable(descriptor, True)
        os.environ[JOBSERVER_VARIABLE] = own_jobserver(threads[budget_name(command, package, threads)])
    os.execvp(command[0], command)


if __name__ == '__main__':
    main(sys.argv[1:])
