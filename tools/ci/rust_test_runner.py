import os
from pathlib import Path
import re
import resource
import sys


RESTORE_NOFILE = '--restore-nofile'
POSITIVE_INTEGER = re.compile(r'[1-9][0-9]*\Z')
SCRIPT = Path(__file__).resolve()
TEST_EXEC = SCRIPT.with_name('rust_test_exec.py')


def unprivileged_command(command, environment):
    if not command:
        raise ValueError('missing test executable')
    soft, _ = resource.getrlimit(resource.RLIMIT_NOFILE)
    if soft <= 0 or soft == resource.RLIM_INFINITY:
        raise ValueError('test runner requires a positive finite inherited NOFILE limit')
    return ['runuser', '-u', os.environ['RUST_TEST_USER'], '--', 'env',
            *(f'{name}={value}' for name, value in environment.items()),
            sys.executable, str(SCRIPT), RESTORE_NOFILE, str(soft), *command]


def restore_nofile(value):
    if POSITIVE_INTEGER.fullmatch(value) is None:
        raise ValueError('inherited NOFILE limit must be a positive finite integer')
    requested = int(value)
    if os.geteuid() == 0:
        raise ValueError('test runner requires an unprivileged user')
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if hard != resource.RLIM_INFINITY and requested > hard:
        raise ValueError('inherited NOFILE limit exceeds the unprivileged hard limit')
    resource.setrlimit(resource.RLIMIT_NOFILE, (requested, hard))
    if resource.getrlimit(resource.RLIMIT_NOFILE) != (requested, hard):
        raise ValueError('test runner did not restore the inherited NOFILE limit')
    print(f'rust-test-runner: nofile inherited={requested} '
          f'after-runuser={soft} effective={requested} hard={hard}', file=sys.stderr)


def main(arguments):
    if not arguments:
        raise ValueError('missing test executable')
    if arguments[0] == RESTORE_NOFILE:
        if len(arguments) < 3:
            raise ValueError('missing inherited limit or test executable')
        restore_nofile(arguments[1])
        command = [sys.executable, str(TEST_EXEC), *arguments[2:]]
    else:
        home = os.environ['RUST_TEST_HOME']
        command = unprivileged_command(arguments, {
            'HOME': home,
            'XDG_CONFIG_HOME': f'{home}/.config',
            'XDG_DATA_HOME': f'{home}/.local/share',
        })
    os.execvp(command[0], command)


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (KeyError, OSError, OverflowError, ValueError) as error:
        raise SystemExit(f'rust-test-runner: {error}') from error
