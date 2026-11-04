import os
from pathlib import Path
import resource
import sys


SCRIPT = Path(__file__).resolve()


def runuser_command(user, arguments):
    if not user or not arguments:
        raise ValueError('run-user requires a user and executable')
    soft, _ = resource.getrlimit(resource.RLIMIT_NOFILE)
    return ['runuser', '-u', user, '--', sys.executable, str(SCRIPT),
            'restore', str(soft), *arguments]


def restore_nofile(required_soft):
    if required_soft < 0 and required_soft != resource.RLIM_INFINITY:
        raise ValueError(f'invalid RLIMIT_NOFILE soft limit: {required_soft}')
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if hard != resource.RLIM_INFINITY and (
            required_soft == resource.RLIM_INFINITY or required_soft > hard):
        raise ValueError(f'RLIMIT_NOFILE hard limit {hard} cannot restore soft limit {required_soft}')
    expected = (required_soft, hard)
    if soft != required_soft:
        resource.setrlimit(resource.RLIMIT_NOFILE, expected)
    actual = resource.getrlimit(resource.RLIMIT_NOFILE)
    if actual != expected:
        raise ValueError(f'RLIMIT_NOFILE expected {expected}, observed {actual}')
    return actual


def main(arguments):
    if len(arguments) >= 3 and arguments[0] == 'run-user':
        command = runuser_command(arguments[1], arguments[2:])
    elif len(arguments) >= 3 and arguments[0] == 'restore':
        soft, hard = restore_nofile(int(arguments[1]))
        print(f'rust test resources: nofile soft={soft} hard={hard}',
              file=sys.stderr, flush=True)
        command = arguments[2:]
    else:
        raise ValueError('usage: rust_test_exec.py run-user USER EXECUTABLE [ARGUMENT ...] | restore SOFT EXECUTABLE [ARGUMENT ...]')
    os.execvp(command[0], command)


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as error:
        raise SystemExit(f'rust test exec: {error}') from error
