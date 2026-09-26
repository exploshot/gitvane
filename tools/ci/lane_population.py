#!/usr/bin/env python3
import json
import re
import subprocess
import sys
from pathlib import Path

SNAPSHOT = 'tools/ci/cargo_test_targets.py'
HEADERS = 'headers'
GATED = 'gated'
LIB_SELECTOR = '--lib'
NAMED_SELECTORS = ('--test', '--bin', '--bench', '--example')
AMBIGUOUS_SELECTORS = ('--tests', '--bins', '--benches', '--examples', '--all-targets')
HARNESS_HEADER = re.compile(r'^\s*Running (.+)$')
POPULATION_HEADER = re.compile(r'^running (\d+) tests?$', re.MULTILINE)
DECLARED_TEST = re.compile(r'^\s*#\[(?:[a-z_][\w:]*::)?test(?:\([^)]*\))?\]\s*$', re.MULTILINE)
COMPILER_ARTIFACT = 'compiler-artifact'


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
    reported = []
    harness_name = None
    for line in cargo(arguments, launcher).splitlines():
        header = HARNESS_HEADER.fullmatch(line)
        if header:
            harness_name = header.group(1)
        population = POPULATION_HEADER.fullmatch(line)
        if population:
            label = harness_name if harness_name is not None else f'harness #{len(reported) + 1} (target header unavailable)'
            reported.append((label, int(population.group(1))))
            harness_name = None
    counts = [count for _, count in reported]
    if len(counts) != len(names):
        raise ValueError(
            f'{len(counts)} test binaries reported a population, {len(names)} were selected'
        )
    empty = [name for name, count in reported if count == 0]
    if empty:
        raise ValueError(f'selected test binaries reported an empty population: {", ".join(empty)}')
    print(f'lane population: {sum(counts)} tests across {len(names)} selected binaries')


def clippy_compiler_artifact_paths(arguments, launcher=None):
    command = [sys.executable, SNAPSHOT, 'clippy', *arguments]
    process = (launcher or subprocess.Popen)(
        command, stdout=subprocess.PIPE, stderr=None, text=True,
    )
    paths = []
    for line in process.stdout:
        line = line.strip()
        if not line:
            continue
        message = json.loads(line)
        if message.get('reason') == COMPILER_ARTIFACT:
            paths.append(message['target']['src_path'])
    process.stdout.close()
    status = process.wait()
    if status != 0:
        raise ValueError(f'cargo clippy exited {status}')
    return paths


def gated(source, arguments, launcher=None):
    declared = len(DECLARED_TEST.findall(Path(source).read_text()))
    if declared == 0:
        raise ValueError(f'{source} declares no test attributes for this lane to compile')
    target = Path(source).as_posix()
    compiled = [path for path in clippy_compiler_artifact_paths(arguments, launcher) if path.endswith(target)]
    if not compiled:
        raise ValueError(
            f'{source} declares {declared} tests but no clippy compiler-artifact named it: the target never compiled'
        )
    print(f'lane population: {declared} declared tests compiled from {source} ({compiled[0]})')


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
