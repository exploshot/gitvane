#!/usr/bin/env python3
import argparse
import fcntl
import importlib.util
import json
import math
import os
import secrets
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from contextlib import contextmanager

import app_runner


MINIMUM_COMMITS = 1_000_000
SEEK_BUDGET_MS = 500
INDEX_TRACK_LIMIT_PX = 4_000_000
INDEXING_TIMEOUT_SECONDS = 300
INDEXING_POLL_SECONDS = 0.25
SUPPORTED_PROFILE = 'debug'
APP_STARTUP_TIMEOUT_SECONDS = 120
APP_STARTUP_POLL_SECONDS = 0.25
TOKEN_BYTES = 32
BRIDGE_PATH = Path(__file__).resolve().parents[1] / 'tauri-mcp' / 'headless_driver.py'
BENCHMARK_PATH = Path(__file__).resolve().parents[1] / 'benchmarks' / 'indexed_history_scale.js'
UI_LOCK_PATH = Path(tempfile.gettempdir()) / f'gitvane-scale-ui-{os.getuid()}.lock'


@contextmanager
def ui_stage_lock():
    descriptor = os.open(UI_LOCK_PATH, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        info = os.fstat(descriptor)
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                or stat.S_IMODE(info.st_mode) != 0o600):
            raise RuntimeError('scale UI lock is not an owned private file')
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        yield
    finally:
        os.close(descriptor)


def load_bridge():
    if not BRIDGE_PATH.is_file():
        raise RuntimeError('headless MCP driver is unavailable')
    spec = importlib.util.spec_from_file_location('headless_driver', BRIDGE_PATH)
    if spec is None or spec.loader is None:
        raise RuntimeError('headless MCP driver is unavailable')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def rotate_private_token():
    repository = Path(__file__).resolve().parents[2]
    path = Path(subprocess.check_output(
        ['git', 'rev-parse', '--path-format=absolute', '--git-path', 'gitvane-mcp.token'],
        cwd=repository, text=True,
    ).strip())
    token = secrets.token_hex(TOKEN_BYTES)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temporary:
        temporary_path = Path(temporary.name)
        try:
            os.chmod(temporary_path, 0o600)
            temporary.write(token.encode('ascii'))
        except BaseException:
            temporary_path.unlink()
            raise
    try:
        os.replace(temporary_path, path)
    except BaseException:
        temporary_path.unlink()
        raise
    return token


def wait_for_app_bridge(bridge, token, process):
    deadline = time.monotonic() + APP_STARTUP_TIMEOUT_SECONDS
    repository = Path(__file__).resolve().parents[2]
    while True:
        status = app_runner.app_exit_status(process)
        if status is not None:
            raise RuntimeError(f'QA app exited before MCP bridge readiness: {status}')
        try:
            connection = bridge.connect(token)
        except (ConnectionError, OSError):
            pass
        else:
            try:
                bridge.Driver(connection).verify_repository(repository)
                return
            finally:
                connection.close()
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise RuntimeError('QA app MCP bridge did not become ready')
        time.sleep(min(APP_STARTUP_POLL_SECONDS, remaining))


def run_started(repository_path, app_binary):
    repository_path = canonical_repository_path(repository_path)
    with ui_stage_lock():
        bridge = load_bridge()
        with app_runner.termination_cleanup() as termination:
            with app_runner.bridge_ownership(bridge):
                with app_runner.run_ownership() as run_token:
                    token = rotate_private_token()
                    environment = dict(os.environ, GITVANE_MCP_ENABLED='1', GITVANE_MCP_TOKEN=token,
                                       GITVANE_E2E_REPOSITORY_PATH=repository_path)
                    command = [str(app_binary)]
                    if sys.platform.startswith('linux'):
                        command = ['dbus-run-session', '--', 'xvfb-run', '-a', *command]
                    process = None
                    try:
                        with termination.deferred():
                            process = subprocess.Popen(command, cwd=Path(__file__).resolve().parents[2],
                                                       env=environment, stdin=subprocess.DEVNULL,
                                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                                       start_new_session=True)
                        termination.raise_if_pending()
                        wait_for_app_bridge(bridge, token, process)
                        run(repository_path, SUPPORTED_PROFILE)
                    finally:
                        if process is not None:
                            with termination.deferred():
                                app_runner.stop_app(process, process.pid, run_token)


def validate_result(kind, result, path):
    if not isinstance(result, dict) or result.get('kind') != kind:
        raise RuntimeError(f'{kind} benchmark did not return a result')
    if result.get('path') != path:
        raise RuntimeError(f'{kind} benchmark returned the wrong repository path')
    count = result.get('indexedCommits')
    if type(count) is not int or count < MINIMUM_COMMITS:
        raise RuntimeError(f'{kind} benchmark did not index one million commits')
    if kind == 'open':
        if (result.get('profile') != SUPPORTED_PROFILE
                or type(result.get('trackHeight')) not in (int, float)
                or not math.isfinite(result['trackHeight'])
                or result['trackHeight'] <= 0 or result['trackHeight'] > INDEX_TRACK_LIMIT_PX):
            raise RuntimeError('indexed history benchmark returned invalid open result')
    if kind == 'seek':
        duration = result.get('milliseconds')
        mounted = result.get('mounted')
        maximum = result.get('maximumMounted')
        target = result.get('target')
        if (type(duration) not in (int, float) or not math.isfinite(duration)
                or duration < 0 or duration >= SEEK_BUDGET_MS
                or type(mounted) is not int or type(maximum) is not int
                or mounted < 1 or mounted > maximum
                or type(target) is not int or target < 0 or target >= count
                or result.get('focused') is not True or result.get('visible') is not True):
            raise RuntimeError('deep seek exceeded its time or mounted row budget')
    return result


def execute(driver, script):
    return driver.request('execute_js', {'script': script, 'windowLabel': 'main'})


def canonical_repository_path(path):
    if not path:
        raise ValueError('repository path is required')
    return str(Path(path).resolve())


def wait_for_open(driver, path):
    deadline = time.monotonic() + INDEXING_TIMEOUT_SECONDS
    script = 'return window.gitvaneScaleBenchmark.openStatus()'
    while True:
        status = execute(driver, script)
        if not isinstance(status, dict):
            raise RuntimeError('indexed history benchmark returned invalid status')
        if status.get('kind') == 'open':
            return validate_result('open', status, path)
        if status.get('kind') == 'failed':
            raise RuntimeError(str(status.get('error')))
        if status.get('kind') != 'pending':
            raise RuntimeError('indexed history benchmark returned unknown status')
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise RuntimeError('History indexing did not complete before the benchmark timeout')
        time.sleep(min(INDEXING_POLL_SECONDS, remaining))


def run(repository_path, profile):
    if not repository_path or not profile:
        raise ValueError('repository path and profile are required')
    if profile != SUPPORTED_PROFILE:
        raise ValueError('scale UI probe requires a debug build')
    repository_path = canonical_repository_path(repository_path)
    if not BENCHMARK_PATH.is_file():
        raise RuntimeError('indexed history browser benchmark is unavailable')
    bridge = load_bridge()
    source = BENCHMARK_PATH.read_text(encoding='utf8').strip()
    connection = bridge.connect(bridge.read_token(Path(__file__).resolve().parents[2]))
    try:
        driver = bridge.Driver(connection)
        driver.verify_repository(Path(__file__).resolve().parents[2])
        ready = execute(driver, f'return await ({source})')
        if not isinstance(ready, dict) or ready.get('ready') is not True:
            raise RuntimeError('indexed history benchmark did not initialize')
        arguments = json.dumps([repository_path, profile])
        started = execute(driver, f'return window.gitvaneScaleBenchmark.startOpen(...{arguments})')
        if not isinstance(started, dict) or started.get('kind') not in ('pending', 'open'):
            raise RuntimeError('indexed history benchmark did not start')
        opened = wait_for_open(driver, repository_path)
        sought = execute(driver, f'return await window.gitvaneScaleBenchmark.seek({json.dumps(repository_path)})')
        validate_result('seek', sought, repository_path)
        print(json.dumps({'profile': profile, 'open': opened, 'seek': sought}, sort_keys=True))
    finally:
        connection.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--repository', default=os.environ.get('E2E_SCALE_REPOSITORY'))
    parser.add_argument('--profile', default=os.environ.get('E2E_SCALE_PROFILE'))
    parser.add_argument('--app-binary', type=Path, default=os.environ.get('E2E_APP_BINARY'))
    args = parser.parse_args()
    if args.app_binary is None:
        run(args.repository, args.profile)
    else:
        if args.profile != SUPPORTED_PROFILE:
            raise ValueError('QA app startup requires the debug profile')
        run_started(args.repository, args.app_binary)
