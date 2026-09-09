#!/usr/bin/env python3
import re
import subprocess
import sys
from pathlib import Path

SNAPSHOT = 'tools/ci/cargo_snapshot.py'
HEADERS = 'headers'
GATED = 'gated'
LIST_ARGUMENTS = ('--', '--list')
LIB_SELECTOR = '--lib'
NAMED_SELECTORS = ('--test', '--bin', '--bench', '--example')
AMBIGUOUS_SELECTORS = ('--tests', '--bins', '--benches', '--examples', '--all-targets')
POPULATION_HEADER = re.compile(r'^running (\d+) tests?$', re.MULTILINE)
LISTED_TEST = re.compile(r'^[\w:]+: test$', re.MULTILINE)
DECLARED_TEST = re.compile(r'^\s*#\[(?:[a-z_][\w:]*::)?test(?:\([^)]*\))?\]\s*$', re.MULTILINE)


def selected_unit_names(arguments):
    names = []
    index = 0
    while index < len(arguments):
        argument = arguments[index]
        if argument == '--':
            break
        if argument in AMBIGUOUS_SELECTORS:
            raise ValueError(f'{argument} selects an unpredictable number of test binaries')
        if argument == LIB_SELECTOR:
            names.append(argument)
        elif argument in NAMED_SELECTORS:
            index += 1
            if index == len(arguments) or arguments[index].startswith('-'):
                raise ValueError(f'{argument} requires a value')
            names.append(f'{argument} {arguments[index]}')
        index += 1
    if not names:
        raise ValueError('lane population requires an explicit test binary selection')
    return names


def selected_units(arguments):
    return len(selected_unit_names(arguments))


def cargo(arguments, launcher=None):
    command = [sys.executable, SNAPSHOT, 'test', *arguments]
    process = (launcher or subprocess.Popen)(
        command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    collected = []
    for line in process.stdout:
        sys.stdout.write(line)
        sys.stdout.flush()
        collected.append(line)
    process.stdout.close()
    status = process.wait()
    if status != 0:
        raise ValueError(f'cargo test exited {status}')
    return ''.join(collected)


def headers(arguments, launcher=None):
    names = selected_unit_names(arguments)
    counts = [int(value) for value in POPULATION_HEADER.findall(cargo(arguments, launcher))]
    if len(counts) != len(names):
        raise ValueError(
            f'{len(counts)} test binaries reported a population, {len(names)} were selected'
        )
    empty = [name for name, count in zip(names, counts) if count == 0]
    if empty:
        raise ValueError(f'selected test binaries reported an empty population: {", ".join(empty)}')
    print(f'lane population: {sum(counts)} tests across {len(names)} selected binaries')


def gated(source, arguments, launcher=None):
    declared = len(DECLARED_TEST.findall(Path(source).read_text()))
    if declared == 0:
        raise ValueError(f'{source} declares no test attributes for this lane to compile')
    listed = len(LISTED_TEST.findall(cargo([*arguments, *LIST_ARGUMENTS], launcher)))
    if listed != declared:
        raise ValueError(f'{source} declares {declared} tests, the target compiled {listed}')
    print(f'lane population: {listed} of {declared} declared tests compiled from {source}')


def main(argv, launcher=None):
    if not argv:
        raise ValueError('lane population requires a mode')
    mode, rest = argv[0], argv[1:]
    if mode == HEADERS:
        headers(rest, launcher)
    elif mode == GATED:
        if not rest:
            raise ValueError('gated mode requires the cfg-gated source path')
        gated(rest[0], rest[1:], launcher)
    else:
        raise ValueError(f'unknown lane population mode: {mode}')


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as error:
        print(f'lane population: {error}', file=sys.stderr)
        sys.exit(1)
