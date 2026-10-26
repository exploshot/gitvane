import re
import sys
from pathlib import Path


NAME = 'GUEST_IMAGE_DEV_REGISTRY'
ASSIGNMENT = re.compile(rf'^(?:export\s+)?{NAME}\s*=\s*(.*?)\s*$')


def read(path):
    if not path.is_file():
        return ''
    values = []
    for line in path.read_text().splitlines():
        match = ASSIGNMENT.fullmatch(line.strip())
        if match:
            value = match.group(1)
            if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
                value = value[1:-1]
            if not value or any(character.isspace() for character in value):
                raise ValueError('invalid GUEST_IMAGE_DEV_REGISTRY assignment')
            values.append(value)
        elif line.lstrip().startswith(NAME):
            raise ValueError('invalid GUEST_IMAGE_DEV_REGISTRY assignment')
    if len(values) > 1:
        raise ValueError('duplicate GUEST_IMAGE_DEV_REGISTRY assignment')
    return values[0] if values else ''


if __name__ == '__main__':
    try:
        print(read(Path(sys.argv[1])))
    except (OSError, ValueError) as error:
        raise SystemExit(f'guest registry settings: {error}') from error
