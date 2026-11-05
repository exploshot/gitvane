import os
import resource
import sys


def run(command):
    if not command:
        raise ValueError('Rust test executable is required')
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if soft != hard:
        resource.setrlimit(resource.RLIMIT_NOFILE, (hard, hard))
    actual = resource.getrlimit(resource.RLIMIT_NOFILE)
    if actual != (hard, hard):
        raise ValueError(f'Rust test file descriptor limits differ: {actual}, expected {(hard, hard)}')
    print(f'ci_rust_test_nofile inherited_soft={soft} soft={actual[0]} hard={actual[1]}',
          file=sys.stderr, flush=True)
    os.execvp(command[0], command)


if __name__ == '__main__':
    try:
        run(sys.argv[1:])
    except (OSError, ValueError) as error:
        raise SystemExit(f'Rust test launch: {error}') from error
