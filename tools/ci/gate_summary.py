"""NGG-104: bounded evidence for an unsuccessful gate invocation."""

import argparse
from collections import OrderedDict
import io
from pathlib import Path
import re


MAX_LINE = 16384
MAX_DIAGNOSTIC = 1200
MAX_FAILURES = 32
MAX_LANES = 128
ANSI = re.compile(r'\x1b\[[0-?]*[ -/]*[@-~]')
DAGGER_PREFIX = re.compile(r'^\s*(\d+)\s*:\s*[┆│]\s*(?:\[[^\]]*\]\s*\|\s*)?')
NAMED_FAILURES = (
    re.compile(r'^test\s+\S.*\s+\.\.\.\s+FAILED\b'),
    re.compile(r'^(?:FAIL|ERROR):\s+\S+\s+\(.+\)'),
    re.compile(r'^FAIL\s+\S+\.(?:[cm]?[jt]sx?|vue)(?:\s|$)'),
    re.compile(r'^FAILED\s+\S+::\S+'),
    re.compile(r'^(?:\[\d+-\d+\]\s*)?(?:✖|×)\s+\S.*'),
    re.compile(r'^(?:\[\d+-\d+\]\s*)?\d+\)\s+\S.*'),
    re.compile(r'^error\[E\d+\]:'),
    re.compile(r'^\S.*(?:\(\d+,\d+\)|:\d+:\d+)\s*:\s*error\s+TS\d+:'),
    re.compile(r'^Diff in\s+.+\.rs:\d+'),
)
SOURCE_LOCATION = re.compile(r'^-->\s+\S.*:\d+:\d+')
LINT_DIAGNOSTIC = re.compile(r'^\d+:\d+\s+error\s+\S')
SOURCE_PATH = re.compile(r'^(?:/|\.?\.?/)?\S+\.(?:[cm]?[jt]sx?|vue)$')
FORMAT_PATH = re.compile(r'^\[warn\]\s+\S+\.(?:[cm]?[jt]sx?|vue|json|css|md|yaml|yml)$')
ENGINE_SPAN_ERROR = re.compile(r'^\w+\.\w+ ERROR\b')
ENGINE_CACHE_MISS = re.compile(r'^! ([a-z0-9]{25}): not found$')
ENGINE_STALE_REFERENCE = re.compile(r'^engine stale reference: ([a-z0-9]{25})$')
ENGINE_IDENTITY = re.compile(r'\bconnected (?:name=(\S+) )?client-version=\S+ server-version=(\S+)')
ENGINE_CACHE_SLOT = re.compile(r'\bci\(cacheSlot: "([a-z0-9]{1,8})"\)')
ENGINE_CACHE_RECOVERY = ('if it recurs on a rerun, drain every slot on that engine and '
                         'prune its local cache; see NGG-2096')
STEP = re.compile(r'^(?:withExec\b|Container\.withExec\b|\$\s+|RUN\s+|(?:cargo|python3?|make|npx)\s+)')


def _lines(stream):
    overlap = ''
    while True:
        fragment = stream.readline(MAX_LINE)
        if not fragment:
            return
        yield overlap + fragment
        overlap = '' if fragment.endswith(('\n', '\r')) else fragment[-MAX_DIAGNOSTIC:]


class _Evidence:
    def __init__(self):
        self.failures = []
        self.last_step = None
        self.read_errors = []
        self.engine = None
        self.cache_slot = None
        self.missing_records = []
        self.span_error = False

    def add_failure(self, line):
        diagnostic = line[:MAX_DIAGNOSTIC]
        if diagnostic not in self.failures and len(self.failures) < MAX_FAILURES:
            self.failures.append(diagnostic)

    def consume(self, stream):
        contexts = OrderedDict()
        for raw in _lines(stream):
            clean = ANSI.sub('', raw)
            prefix = DAGGER_PREFIX.match(clean)
            lane = prefix.group(1) if prefix else None
            line = clean[prefix.end():].strip() if prefix else clean.strip()
            if lane not in contexts:
                if len(contexts) == MAX_LANES:
                    contexts.popitem(last=False)
                contexts[lane] = {'compiler_error': None, 'source_path': None, 'format_paths': []}
            contexts.move_to_end(lane)
            context = contexts[lane]
            self.observe_engine(line)
            self.observe_cache_miss(line)
            if STEP.match(line) and not line.startswith('Container.withExec'):
                self.last_step = line[:MAX_DIAGNOSTIC]
            if any(pattern.search(line) for pattern in NAMED_FAILURES):
                self.add_failure(line)
            if FORMAT_PATH.match(line):
                if len(context['format_paths']) < MAX_FAILURES:
                    context['format_paths'].append(line[:MAX_DIAGNOSTIC])
            elif line.startswith('[warn] Code style issues found'):
                for path in context['format_paths']:
                    self.add_failure(path)
            if line.startswith('error:'):
                context['compiler_error'] = line[:MAX_DIAGNOSTIC]
            elif context['compiler_error'] and SOURCE_LOCATION.match(line):
                self.add_failure(f"{line} {context['compiler_error']}")
                context['compiler_error'] = None
            elif line and not line.startswith(('|', '=', '^')):
                context['compiler_error'] = None
            if SOURCE_PATH.match(line):
                context['source_path'] = line[:MAX_DIAGNOSTIC]
            elif context['source_path'] and LINT_DIAGNOSTIC.match(line):
                self.add_failure(f"{context['source_path']}: {line}")

    def observe_engine(self, line):
        identity = ENGINE_IDENTITY.search(line)
        if identity:
            self.engine = ' '.join(filter(None, identity.groups()))
        slot = ENGINE_CACHE_SLOT.search(line)
        if slot:
            self.cache_slot = slot.group(1)

    def observe_cache_miss(self, line):
        miss = ENGINE_STALE_REFERENCE.match(line)
        if miss is None and self.span_error:
            miss = ENGINE_CACHE_MISS.match(line)
        record = miss.group(1) if miss else None
        if record and record not in self.missing_records and len(self.missing_records) < MAX_FAILURES:
            self.missing_records.append(record)
        self.span_error = bool(ENGINE_SPAN_ERROR.match(line))

    def result(self):
        result = {
            'failure_class': 'gate_red' if self.failures else 'gate_unavailable',
            'failures': self.failures,
            'last_step': self.last_step,
        }
        if self.read_errors:
            result['read_errors'] = self.read_errors
        if self.missing_records and not self.failures:
            result['engine_cache'] = {
                'engine': self.engine,
                'cache_slot': self.cache_slot,
                'missing_records': self.missing_records,
            }
        return result


def engine_cache_message(result, runner=None):
    cache = result.get('engine_cache')
    if cache is None:
        return None
    fields = [f"lost cache records {', '.join(cache['missing_records'])}"]
    if cache['engine'] is not None:
        fields.append(f"on Dagger engine {cache['engine']}")
    if runner:
        fields.append(f'via runner {runner}')
    if cache['cache_slot'] is not None:
        fields.append(f"cache slot {cache['cache_slot']}")
    return f"engine cache: {' '.join(fields)}; {ENGINE_CACHE_RECOVERY}"


def classify_failure(log_text, output_text=''):
    evidence = _Evidence()
    evidence.consume(io.StringIO(log_text))
    evidence.consume(io.StringIO(output_text))
    return evidence.result()


def classify_files(log_path, output_path=None):
    evidence = _Evidence()
    paths = [log_path] if output_path is None else [log_path, output_path]
    for path in paths:
        try:
            with Path(path).open(encoding='utf-8', errors='replace') as stream:
                evidence.consume(stream)
        except OSError as error:
            evidence.read_errors.append(f'{path}: {error}'[:MAX_DIAGNOSTIC])
    return evidence.result()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['summary', 'engine-cache'])
    parser.add_argument('log_path')
    parser.add_argument('--engine')
    args = parser.parse_args(argv)
    result = classify_files(args.log_path)
    message = engine_cache_message(result, args.engine)
    if args.command == 'engine-cache':
        if message:
            print(message)
        return
    print('GATE RED')
    print(f"failure class: {result['failure_class']}")
    if result['failures']:
        print('failing tests or source checks:')
        for failure in result['failures']:
            print(f'  {failure}')
    else:
        print('gate did not produce a test/code verdict')
    if message:
        print(message)
    print(f"last executed step: {result['last_step'] or '(not recorded)'}")
    for error in result.get('read_errors', []):
        print(f'log read error: {error}')


if __name__ == '__main__':
    main()
