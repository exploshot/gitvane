import re
import sys
from pathlib import Path

INVALID = '__INVALID_DAGGER_VAR__'
NAME = re.compile(r'[A-Za-z_][A-Za-z0-9_]*\Z')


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
            if name in {'GATE_CARGO_JOBS', 'GATE_LANES'} and re.fullmatch(r'[1-9][0-9]*', candidate) is None:
                return INVALID
            value = candidate
    return value


if __name__ == '__main__':
    print(read_variable(sys.argv[1], sys.argv[2:]))
