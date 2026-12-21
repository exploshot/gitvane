from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
import os
import subprocess
import sys
import unittest


ACCEPTANCE_MODULE = 'cargo_snapshot_real'
ACCEPTANCE_WORKERS = 2
ACCEPTANCE_DIRECTORY = Path(__file__).resolve().parent
sys.path.insert(0, str(ACCEPTANCE_DIRECTORY))


def test_names():
    suite = unittest.defaultTestLoader.loadTestsFromModule(import_module(ACCEPTANCE_MODULE))

    def cases(group):
        for item in group:
            if isinstance(item, unittest.TestSuite):
                yield from cases(item)
            else:
                yield item

    names = [case.id() for case in cases(suite)]
    if not names or len(set(names)) != len(names):
        raise RuntimeError('Cargo snapshot acceptance requires distinct tests')
    return names


def run_names(names, invoke):
    if not names or len(set(names)) != len(names):
        raise ValueError('Cargo snapshot acceptance requires distinct tests')
    workers = min(ACCEPTANCE_WORKERS, int(os.environ.get('CARGO_BUILD_JOBS', str(ACCEPTANCE_WORKERS))))
    with ThreadPoolExecutor(max_workers=workers) as executor:
        return list(executor.map(invoke, names))


def invoke(name):
    return subprocess.run(
        [sys.executable, '-m', 'unittest', name],
        cwd=ACCEPTANCE_DIRECTORY,
        capture_output=True,
        text=True,
        check=False,
    )


def main():
    names = test_names()
    results = run_names(names, invoke)
    if len(results) != len(names):
        raise RuntimeError('Cargo snapshot acceptance lost a test result')
    for name, result in zip(names, results, strict=True):
        print(name)
        print(result.stdout, end='')
        print(result.stderr, end='', file=sys.stderr)
    return int(any(result.returncode != 0 for result in results))


if __name__ == '__main__':
    raise SystemExit(main())
