#!/usr/bin/env python3
import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

RESULT_FIELDS = ('run', 'failures', 'errors', 'skipped', 'unexpected_successes')
CLASS_FIXTURES = ('setUpClass', 'tearDownClass')
MODULE_FIXTURES = ('setUpModule', 'tearDownModule')


def flatten(suite):
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from flatten(item)
        else:
            yield item


def unit_key(test):
    module = sys.modules[type(test).__module__]
    if any(hasattr(module, name) for name in MODULE_FIXTURES):
        return type(test).__module__
    if any(getattr(type(test), name).__func__ is not getattr(unittest.TestCase, name).__func__
           for name in CLASS_FIXTURES):
        return f'{type(test).__module__}.{type(test).__qualname__}'
    return test.id()


def plan(start, pattern):
    loader = unittest.TestLoader()
    tests = list(flatten(loader.discover(start, pattern=pattern)))
    if loader.errors:
        raise SystemExit('\n'.join(['parallel unittest: discovery failed', *loader.errors]))
    if not tests:
        raise SystemExit(f'parallel unittest: no tests discovered under {start}')
    units = defaultdict(list)
    for test in tests:
        units[unit_key(test)].append(test.id())
    return len(tests), sorted(units.values(), key=len, reverse=True)


def run_unit(start, names):
    with tempfile.NamedTemporaryFile(suffix='.json') as summary:
        started = time.monotonic()
        completed = subprocess.run(
            [sys.executable, str(Path(__file__).resolve()), 'unit', '--start', start,
             '--summary', summary.name, *names],
            capture_output=True, text=True, check=False)
        elapsed = time.monotonic() - started
        recorded = Path(summary.name).read_text()
    result = json.loads(recorded) if recorded else None
    return names, completed, elapsed, result


def run(start, pattern, jobs, fail_on_skip):
    started = time.monotonic()
    discovered, units = plan(start, pattern)
    totals = dict.fromkeys(RESULT_FIELDS, 0)
    module_elapsed = defaultdict(float)
    failed = []
    with ThreadPoolExecutor(jobs) as pool:
        for names, completed, elapsed, result in pool.map(lambda names: run_unit(start, names), units):
            module_elapsed[names[0].split('.', 1)[0]] += elapsed
            if result is None or completed.returncode != 0:
                failed.append(names[0])
                sys.stdout.write(completed.stdout)
                sys.stderr.write(completed.stderr)
            if result is not None:
                for field in RESULT_FIELDS:
                    totals[field] += result[field]
    for module, elapsed in sorted(module_elapsed.items(), key=lambda item: item[1], reverse=True):
        print(f'parallel unittest: module {module} elapsed_s={elapsed:.1f}')
    print(f'parallel unittest: units={len(units)} jobs={jobs} discovered={discovered} '
          + ' '.join(f'{field}={totals[field]}' for field in RESULT_FIELDS))
    print(f'Ran {totals["run"]} tests in {time.monotonic() - started:.3f}s')
    if totals['run'] != discovered:
        failed.append(f'ran {totals["run"]} of {discovered} discovered tests')
    if fail_on_skip and totals['skipped']:
        failed.append(f'{totals["skipped"]} skipped tests')
    if failed:
        print('FAILED: ' + ', '.join(failed))
        return 1
    print('OK')
    return 0


def run_names(start, summary, names):
    sys.path[0:1] = [str(Path(start).resolve()), os.getcwd()]
    suite = unittest.TestLoader().loadTestsFromNames(names)
    result = unittest.TextTestRunner(verbosity=1).run(suite)
    Path(summary).write_text(json.dumps({
        'run': result.testsRun, 'failures': len(result.failures), 'errors': len(result.errors),
        'skipped': len(result.skipped), 'unexpected_successes': len(result.unexpectedSuccesses),
    }))
    return 0 if result.wasSuccessful() else 1


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest='command', required=True)
    discover = commands.add_parser('run')
    discover.add_argument('--start', required=True)
    discover.add_argument('--pattern', default='test*.py')
    discover.add_argument('--jobs', type=int, required=True)
    discover.add_argument('--fail-on-skip', action='store_true')
    unit = commands.add_parser('unit')
    unit.add_argument('--start', required=True)
    unit.add_argument('--summary', required=True)
    unit.add_argument('names', nargs='+')
    arguments = parser.parse_args()
    sys.path.insert(0, os.getcwd())
    if arguments.command == 'run':
        if arguments.jobs < 1:
            raise SystemExit('parallel unittest: --jobs must be positive')
        return run(arguments.start, arguments.pattern, arguments.jobs, arguments.fail_on_skip)
    return run_names(arguments.start, arguments.summary, arguments.names)


if __name__ == '__main__':
    sys.exit(main())
