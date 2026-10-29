#!/usr/bin/env python3
import argparse
from pathlib import Path
import sys

from typescript_tokens import CLOSING, OPENING, arguments, tokenize


MODULE_SOURCE = Path('src/index.ts')
MODULE_OBJECT = 'Ci'
CACHE_SLOT_PARAMETER = 'cacheSlot'
PARAMETER_TERMINATORS = {':', '?', '='}
REFUSAL_STATUS = 1


class CacheSlotRefusal(ValueError):
    pass


def class_body(tokens, name):
    starts = [index for index in range(len(tokens) - 2)
              if tokens[index:index + 3] == ['export', 'class', name]]
    if len(starts) != 1:
        raise CacheSlotRefusal(f'module must export exactly one class {name}')
    opening = tokens.index('{', starts[0])
    depth = 0
    for index in range(opening, len(tokens)):
        if tokens[index] in OPENING:
            depth += 1
        elif tokens[index] in CLOSING:
            depth -= 1
            if depth == 0:
                return opening, index
    raise CacheSlotRefusal(f'class {name} has an unclosed body')


def parameter_name(parameter):
    depth = 0
    for index, token in enumerate(parameter):
        if token in OPENING:
            depth += 1
        elif token in CLOSING:
            depth -= 1
        elif depth == 0 and token in PARAMETER_TERMINATORS and index:
            return parameter[index - 1]
    return parameter[-1]


def constructor_parameters(tokens, name):
    opening, closing = class_body(tokens, name)
    depth = 0
    constructors = []
    for index in range(opening, closing):
        token = tokens[index]
        if token in OPENING:
            depth += 1
        elif token in CLOSING:
            depth -= 1
        elif depth == 1 and token == 'constructor' and tokens[index + 1] == '(':
            constructors.append(index + 1)
    if len(constructors) > 1:
        raise CacheSlotRefusal(f'class {name} declares more than one constructor')
    if not constructors:
        return []
    parameters, _ = arguments(tokens, constructors[0])
    return [parameter_name(parameter) for parameter in parameters]


def require_cache_slot(module):
    tokens, _ = tokenize((module / MODULE_SOURCE).read_text())
    if CACHE_SLOT_PARAMETER not in constructor_parameters(tokens, MODULE_OBJECT):
        raise CacheSlotRefusal(
            f'{module} does not declare the {CACHE_SLOT_PARAMETER} constructor argument; '
            'run with an empty DAGGER_CACHE_SLOT or a baseline that declares it (NGG-2113)')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('module', type=Path)
    args = parser.parse_args()
    try:
        require_cache_slot(args.module)
    except (OSError, ValueError) as error:
        print(f'module-cache-slot: {error}', file=sys.stderr)
        return REFUSAL_STATUS
    return 0


if __name__ == '__main__':
    sys.exit(main())
