import os
import re
import subprocess
import sys
from pathlib import Path

INVALID = '__INVALID_DAGGER_VAR__'
GIT_TIMEOUT = '__DAGGER_GIT_TIMEOUT__'
MISSING_MAIN_WORKTREE = '__MISSING_DAGGER_MAIN_WORKTREE__'
GIT_SECONDS = 5
SETTINGS_FLAG = '--settings'
FILES_SEPARATOR = '--'
NAME = re.compile(r'[A-Za-z_][A-Za-z0-9_]*\Z')


def env_files(files):
    try:
        result = subprocess.run(
            ['git', 'rev-parse', '--path-format=absolute', '--git-common-dir'],
            capture_output=True, text=True, check=False, timeout=GIT_SECONDS)
    except subprocess.TimeoutExpired:
        return [GIT_TIMEOUT]
    except (OSError, UnicodeError):
        return [INVALID]
    if result.returncode != 0:
        return files if not Path('.git').exists() else [INVALID]
    common_dir = Path(result.stdout.strip())
    if not common_dir.is_absolute() or not common_dir.is_dir():
        return [INVALID]
    try:
        worktrees = subprocess.run(
            ['git', '-C', str(common_dir), 'worktree', 'list', '--porcelain', '-z'],
            capture_output=True, check=False, timeout=GIT_SECONDS)
    except subprocess.TimeoutExpired:
        return [GIT_TIMEOUT]
    except OSError:
        return [INVALID]
    if worktrees.returncode != 0:
        return [INVALID]
    first_record = worktrees.stdout.split(b'\0\0', 1)[0].split(b'\0')
    if not first_record[0].startswith(b'worktree '):
        return [INVALID]
    if b'bare' in first_record:
        return [MISSING_MAIN_WORKTREE]
    main = Path(os.fsdecode(first_record[0][len(b'worktree '):]))
    if main == common_dir:
        try:
            configured = subprocess.run(
                ['git', '-C', str(common_dir), 'config', '--get', 'core.worktree'],
                capture_output=True, text=True, check=False, timeout=GIT_SECONDS)
        except subprocess.TimeoutExpired:
            return [GIT_TIMEOUT]
        except (OSError, UnicodeError):
            return [INVALID]
        if configured.returncode != 0:
            return [MISSING_MAIN_WORKTREE]
        main = Path(configured.stdout.strip())
    if not main.is_absolute():
        return [INVALID]
    if not main.is_dir():
        return [MISSING_MAIN_WORKTREE]
    return [main / file for file in files] + files


def tracked(path):
    listing = subprocess.run(['git', '-C', str(path.parent), 'ls-files', '--', f':(icase){path.name}'],
                             capture_output=True, check=False, timeout=GIT_SECONDS)
    return bool(listing.stdout)


def read_variable(name, files):
    if NAME.fullmatch(name) is None:
        return INVALID
    assignment = re.compile(rf'^\s*(?:export\s+)?{re.escape(name)}\s*=\s*(.*?)\s*$')
    mention = re.compile(rf'^\s*(?:export\s+)?{re.escape(name)}\b')
    value = ''
    for filename in files:
        path = Path(filename)
        if not path.is_file():
            continue
        try:
            lines = path.read_text().splitlines()
        except (OSError, UnicodeError):
            return INVALID
        for line in lines:
            match = assignment.fullmatch(line)
            if match is None:
                if mention.match(line):
                    return INVALID
                continue
            candidate = match.group(1)
            if candidate.count("'") % 2 or candidate.count('"') % 2:
                return INVALID
            if len(candidate) >= 2 and candidate[0] == candidate[-1] and candidate[0] in "'\"":
                candidate = candidate[1:-1]
            if not candidate or any(character.isspace() for character in candidate):
                return INVALID
            if name in {'GATE_CARGO_JOBS', 'GATE_LANES', 'GATE_VERIFY_MINUTES'} and re.fullmatch(r'[1-9][0-9]*', candidate) is None:
                return INVALID
            value = candidate
    return value


def read_settings(names, files):
    return ' '.join(f'{name}={read_variable(name, files)}' for name in names)


def main(arguments):
    if arguments[:1] == [SETTINGS_FLAG] and FILES_SEPARATOR in arguments:
        separator = arguments.index(FILES_SEPARATOR)
        names, requested = arguments[1:separator], arguments[separator + 1:]
    else:
        names, requested = None, arguments[1:]
    files = env_files(requested)
    if files in ([INVALID], [MISSING_MAIN_WORKTREE], [GIT_TIMEOUT]):
        return files[0]
    try:
        refused = [str(path) for path in map(Path, files) if path.is_file() and tracked(path)]
    except (OSError, subprocess.TimeoutExpired):
        return INVALID
    if refused:
        print(f'refusing settings files that git tracks: {", ".join(refused)}', file=sys.stderr)
        return INVALID
    if names is None:
        return read_variable(arguments[0], files)
    return read_settings(names, files)


if __name__ == '__main__':
    print(main(sys.argv[1:]))
