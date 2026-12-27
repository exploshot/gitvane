import argparse
import datetime
from pathlib import Path
import re
import tomllib

REASON = re.compile(r'until (\d{4}-\d{2}-\d{2}): \S.*')
FRONT_MATTER = re.compile(r'```toml\n(.*?)\n```', re.DOTALL)
COMPARATOR = re.compile(r'\s*(>=|<=|>|<|=|\^)?\s*(\d[0-9A-Za-z.+-]*)\s*')


def ignored_until(config):
    until = {}
    for entry in config.get('advisories', {}).get('ignore', []):
        reason = REASON.fullmatch(entry.get('reason', '')) if isinstance(entry, dict) else None
        if reason is None:
            raise ValueError(f'ignore entry needs an id and a reason "until YYYY-MM-DD: why": {entry}')
        until[entry['id']] = datetime.date.fromisoformat(reason[1])
    return until


def expired(until, today):
    return sorted(identifier for identifier, end in until.items() if today > end)


def version_key(version):
    core, _, pre = version.split('+')[0].partition('-')
    numbers = [int(part) for part in core.split('.')]
    numbers += [0] * (3 - len(numbers))
    identifiers = tuple((0, int(part), '') if part.isdigit() else (1, 0, part) for part in pre.split('.') if part)
    return tuple(numbers), not identifiers, identifiers


def caret_limit(version):
    numbers = [int(part) for part in version.split('+')[0].split('-')[0].split('.')]
    position = next((index for index, number in enumerate(numbers) if number), len(numbers) - 1)
    return '.'.join(map(str, numbers[:position] + [numbers[position] + 1])) + '-0'


def satisfies(version, requirement):
    actual = version_key(version)
    for part in requirement.split(','):
        comparator = COMPARATOR.fullmatch(part)
        if comparator is None:
            raise ValueError(f'unsupported version requirement: {requirement}')
        operator, bound = comparator[1] or '^', comparator[2]
        limit = version_key(bound)
        matched = {
            '>=': lambda: actual >= limit,
            '<=': lambda: actual <= limit,
            '>': lambda: actual > limit,
            '<': lambda: actual < limit,
            '=': lambda: actual == limit,
            '^': lambda: limit <= actual < version_key(caret_limit(bound)),
        }[operator]()
        if not matched:
            return False
    return True


def backported(crate):
    entries = crate.get('backported_advisories', {})
    if entries and not crate.get('patched_files'):
        raise ValueError(f"{crate['name']}: backported_advisories needs patched_files")
    moved = sorted(identifier for identifier, version in entries.items() if version != crate['version'])
    if moved:
        raise ValueError(f"{crate['name']} {crate['version']}: {moved} backported for another version")
    return entries


def vendored_findings(crates, databases, ignored):
    if not any(databases.glob('*/crates/*/RUSTSEC-*.md')):
        raise ValueError(f'{databases} holds no advisories')
    findings = []
    for crate in crates:
        fixed = backported(crate)
        for path in sorted(databases.glob(f"*/crates/{crate['name']}/RUSTSEC-*.md")):
            front = FRONT_MATTER.match(path.read_text())
            if front is None:
                raise ValueError(f'{path} has no front matter')
            data = tomllib.loads(front[1])
            identifier = data['advisory']['id']
            versions = data.get('versions', {})
            safe = versions.get('patched', []) + versions.get('unaffected', [])
            if 'withdrawn' in data['advisory'] or identifier in ignored or identifier in fixed:
                continue
            if not any(satisfies(crate['version'], requirement) for requirement in safe):
                findings.append(f"{crate['name']} {crate['version']}: {identifier}")
    return findings


def main():
    parser = argparse.ArgumentParser(description='advisory checks cargo-deny does not do')
    parser.add_argument('config', type=Path)
    parser.add_argument('pins', type=Path)
    parser.add_argument('databases', type=Path)
    arguments = parser.parse_args()
    until = ignored_until(tomllib.loads(arguments.config.read_text()))
    crates = tomllib.loads(arguments.pins.read_text())['crate']
    if not crates:
        raise ValueError(f'{arguments.pins} pins no crates')
    problems = [f'accepted advisory is past its end date: {identifier}'
                for identifier in expired(until, datetime.date.today())]
    problems += vendored_findings(crates, arguments.databases, until)
    if problems:
        raise SystemExit('\n'.join(problems))
    print(f'vendored advisories: {len(crates)} crates checked, no finding')


if __name__ == '__main__':
    main()
