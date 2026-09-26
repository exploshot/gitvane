#!/usr/bin/env python3
import argparse
import importlib.util
import json
import os
import time
from pathlib import Path


MINIMUM_COMMITS = 1_000_000
SEEK_BUDGET_MS = 500
INDEXING_TIMEOUT_SECONDS = 300
INDEXING_POLL_SECONDS = 0.25
SUPPORTED_PROFILE = 'debug'
BRIDGE_PATH = Path(__file__).resolve().parents[1] / 'tauri-mcp' / 'headless_driver.py'
BENCHMARK_PATH = Path(__file__).resolve().parents[1] / 'benchmarks' / 'indexed_history_scale.js'


def load_bridge():
    if not BRIDGE_PATH.is_file():
        raise RuntimeError('headless MCP driver is unavailable')
    spec = importlib.util.spec_from_file_location('headless_driver', BRIDGE_PATH)
    if spec is None or spec.loader is None:
        raise RuntimeError('headless MCP driver is unavailable')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def validate_result(kind, result):
    if not isinstance(result, dict) or result.get('kind') != kind:
        raise RuntimeError(f'{kind} benchmark did not return a result')
    count = result.get('indexedCommits')
    if type(count) is not int or count < MINIMUM_COMMITS:
        raise RuntimeError(f'{kind} benchmark did not index one million commits')
    if kind == 'seek':
        duration = result.get('milliseconds')
        mounted = result.get('mounted')
        maximum = result.get('maximumMounted')
        if (type(duration) not in (int, float) or duration < 0 or duration >= SEEK_BUDGET_MS
                or type(mounted) is not int or type(maximum) is not int
                or mounted < 1 or mounted > maximum
                or result.get('focused') is not True or result.get('visible') is not True):
            raise RuntimeError('deep seek exceeded its time or mounted row budget')
    return result


def execute(driver, script):
    return driver.request('execute_js', {'script': script, 'windowLabel': 'main'})


def wait_for_open(driver):
    deadline = time.monotonic() + INDEXING_TIMEOUT_SECONDS
    script = 'return window.gitvaneScaleBenchmark.openStatus()'
    while True:
        status = execute(driver, script)
        if not isinstance(status, dict):
            raise RuntimeError('indexed history benchmark returned invalid status')
        if status.get('kind') == 'open':
            return validate_result('open', status)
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
        opened = wait_for_open(driver)
        sought = execute(driver, f'return await window.gitvaneScaleBenchmark.seek({json.dumps(repository_path)})')
        validate_result('seek', sought)
        print(json.dumps({'profile': profile, 'open': opened, 'seek': sought}, sort_keys=True))
    finally:
        connection.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--repository', default=os.environ.get('E2E_SCALE_REPOSITORY'))
    parser.add_argument('--profile', default=os.environ.get('E2E_SCALE_PROFILE'))
    args = parser.parse_args()
    run(args.repository, args.profile)
