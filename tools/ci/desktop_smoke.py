#!/usr/bin/env python3
import argparse
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

STATE_FILE_NAME = 'state.sqlite3'
LOG_TAIL_BYTES = 4000
POLL_SECONDS = 0.25
TERMINATE_SECONDS = 15
DEFAULT_SETTLE_SECONDS = 10.0
DEFAULT_TIMEOUT_SECONDS = 120.0
DEFAULT_LAUNCHES = 2


class SmokeFailure(Exception):
    pass


def application_identifier(config: Path) -> str:
    identifier = json.loads(config.read_text()).get('identifier')
    if not isinstance(identifier, str) or not identifier:
        raise SmokeFailure(f'{config}: identifier is missing')
    return identifier


def isolated_environment(home: Path) -> dict[str, str]:
    runtime = home / 'runtime'
    runtime.mkdir(mode=0o700)
    environment = dict(os.environ)
    environment.update({
        'HOME': str(home),
        'XDG_DATA_HOME': str(home / 'data'),
        'XDG_CONFIG_HOME': str(home / 'config'),
        'XDG_CACHE_HOME': str(home / 'cache'),
        'XDG_STATE_HOME': str(home / 'state'),
        'XDG_RUNTIME_DIR': str(runtime),
        'TMPDIR': str(home / 'tmp'),
    })
    (home / 'tmp').mkdir()
    return environment


def state_file(environment: dict[str, str], identifier: str, platform: str) -> Path:
    if platform == 'darwin':
        return Path(environment['HOME']) / 'Library' / 'Application Support' / identifier / STATE_FILE_NAME
    if platform.startswith('linux'):
        return Path(environment['XDG_DATA_HOME']) / identifier / STATE_FILE_NAME
    raise SmokeFailure(f'unsupported platform {platform}')


def log_tail(log: Path) -> str:
    data = log.read_bytes()
    return data[-LOG_TAIL_BYTES:].decode('utf-8', 'replace')


def stop(process: subprocess.Popen) -> None:
    if process.poll() is not None:
        return
    os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(TERMINATE_SECONDS)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait()


def launch(command: list[str], environment: dict[str, str], expected: Path,
           log: Path, settle: float, timeout: float) -> None:
    with log.open('wb') as output:
        process = subprocess.Popen(command, env=environment, stdout=output,
                                   stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                   start_new_session=True)
    started = time.monotonic()
    try:
        while True:
            elapsed = time.monotonic() - started
            status = process.poll()
            if status is not None:
                raise SmokeFailure(f'{command[0]} exited with status {status} after '
                                   f'{elapsed:.1f}s\n{log_tail(log)}')
            if elapsed >= settle and expected.is_file():
                return
            if elapsed >= timeout:
                raise SmokeFailure(f'{command[0]} did not create {expected} within '
                                   f'{timeout:.0f}s\n{log_tail(log)}')
            time.sleep(POLL_SECONDS)
    finally:
        stop(process)


def run(arguments: argparse.Namespace) -> None:
    if not arguments.command:
        raise SmokeFailure('no executable given')
    if arguments.launches < 1:
        raise SmokeFailure('launches must be at least 1')
    identifier = application_identifier(arguments.config)
    with tempfile.TemporaryDirectory(prefix='gitvane-smoke-') as temporary:
        home = Path(temporary)
        environment = isolated_environment(home)
        expected = state_file(environment, identifier, sys.platform)
        for index in range(arguments.launches):
            log = home / f'launch-{index}.log'
            launch(arguments.command, environment, expected, log,
                   arguments.settle, arguments.timeout)
            print(f'desktop smoke: launch {index + 1}/{arguments.launches} of '
                  f'{arguments.command[0]} stayed up and wrote {expected.name}', flush=True)


def parse(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description='Launch a packaged GitVane build and assert it starts.')
    parser.add_argument('--config', type=Path, required=True)
    parser.add_argument('--settle', type=float, default=DEFAULT_SETTLE_SECONDS)
    parser.add_argument('--timeout', type=float, default=DEFAULT_TIMEOUT_SECONDS)
    parser.add_argument('--launches', type=int, default=DEFAULT_LAUNCHES)
    parser.add_argument('command', nargs=argparse.REMAINDER)
    arguments = parser.parse_args(argv)
    if arguments.command[:1] == ['--']:
        arguments.command = arguments.command[1:]
    return arguments


def main(argv: list[str]) -> int:
    try:
        run(parse(argv))
    except SmokeFailure as failure:
        print(f'desktop smoke: {failure}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
