import importlib.util
import json
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SOURCE = ROOT / 'ci/src/index.ts'
TOKENS_SPEC = importlib.util.spec_from_file_location(
    'typescript_tokens', ROOT / 'tools/ci/typescript_tokens.py')
typescript_tokens = importlib.util.module_from_spec(TOKENS_SPEC)
TOKENS_SPEC.loader.exec_module(typescript_tokens)
OPENING = typescript_tokens.OPENING
CLOSING = typescript_tokens.CLOSING
tokenize = typescript_tokens.tokenize
arguments = typescript_tokens.arguments
CACHE_ARGUMENTS = {'withCargoTargetCache': 1, 'rustToolchainContainer': 2, 'muslContainer': 2}
CARGO_TARGET_PREFIXES = {'CARGO_CACHE_PREFIX', 'DAEMON_CACHE_PREFIX'}


def scopes(tokens):
    active = []
    result = []
    for index, token in enumerate(tokens):
        result.append(tuple(active))
        if token == '{':
            active.append(index)
        elif token == '}':
            if not active:
                raise ValueError('unmatched closing brace')
            active.pop()
    if active:
        raise ValueError('unclosed brace')
    return result


def declarations(tokens, lines, locations):
    result = []
    for index in range(len(tokens) - 3):
        if tokens[index] != 'const' or not tokens[index + 1].isidentifier() or tokens[index + 2] != '=':
            continue
        end = index + 3
        stack = []
        while end < len(tokens):
            token = tokens[end]
            if not stack and (lines[end] > lines[end - 1] or token == ';'):
                break
            if token in OPENING:
                stack.append(token)
            elif token in CLOSING:
                if not stack or stack.pop() != CLOSING[token]:
                    raise ValueError('unbalanced declaration')
            end += 1
        result.append((tokens[index + 1], tokens[index + 3:end], locations[index], index))
    return result


def template_identifiers(template):
    identifiers = []
    index = 0
    while True:
        opening = template.find('${', index)
        if opening < 0:
            return identifiers
        closing = template.find('}', opening + 2)
        if closing < 0:
            raise ValueError('unterminated template identifier')
        value = template[opening + 2:closing]
        if value.isidentifier():
            identifiers.append(value)
        index = closing + 1


def method_body(tokens, name):
    starts = [index for index in range(len(tokens) - 2)
              if tokens[index:index + 3] == ['private', name, '(']]
    if len(starts) != 1:
        raise ValueError(f'{name} must have one private method body')
    _, index = arguments(tokens, starts[0] + 2)
    while index < len(tokens) and tokens[index] != '{':
        index += 1
    if index == len(tokens):
        raise ValueError(f'{name} has no method body')
    opening = index
    depth = 1
    index += 1
    while index < len(tokens) and depth:
        if tokens[index] == '{':
            depth += 1
        elif tokens[index] == '}':
            depth -= 1
        index += 1
    if depth:
        raise ValueError(f'{name} has an unclosed method body')
    return opening, index


def cargo_volume_templates(source):
    tokens, lines = tokenize(source)
    locations = scopes(tokens)
    bindings = declarations(tokens, lines, locations)
    templates = set()
    mounts = []
    helper_body = method_body(tokens, 'withCargoTargetCache')
    callers = {name: method_body(tokens, name)
               for name in ('rustToolchainContainer', 'muslContainer')}
    cache_calls = []

    def resolve(name, position):
        if name == 'CARGO_CACHE_PREFIX':
            return
        scope = locations[position]
        candidates = [binding for binding in bindings
                      if binding[0] == name and binding[3] < position
                      and scope[:len(binding[2])] == binding[2]]
        if candidates:
            binding = max(candidates, key=lambda item: item[3])
            inspect(binding[1], binding[3])

    def inspect(expression, position):
        for token in expression:
            if token.startswith('`'):
                identifiers = template_identifiers(token)
                if CARGO_TARGET_PREFIXES.intersection(identifiers):
                    templates.add(token)
                for name in identifiers:
                    resolve(name, position)
            elif token.isidentifier():
                resolve(token, position)

    for index in range(len(tokens) - 4):
        if tokens[index:index + 2] != ['this', '.']:
            continue
        method = tokens[index + 2]
        if tokens[index + 3] != '(' or method not in CACHE_ARGUMENTS:
            continue
        cache_calls.append((method, index))
        args, _ = arguments(tokens, index + 3)
        argument = CACHE_ARGUMENTS[method]
        if argument < len(args):
            inspect(args[argument], index)
        elif method == 'rustToolchainContainer':
            resolve('CARGO_TARGET_VOLUME', index)
        else:
            raise ValueError(f'{method} has no cache volume argument')

    for index in range(len(tokens) - 2):
        if tokens[index:index + 2] != ['.', 'withMountedCache'] or tokens[index + 2] != '(':
            continue
        args, _ = arguments(tokens, index + 2)
        if args and args[0] == ['CARGO_TARGET_PATH']:
            mounts.append((index, args))
    expected_mount = ['dag', '.', 'cacheVolume', '(', 'this', '.', 'cargoTargetVolume', '(', 'cacheVolume', ')', ')']
    if len(mounts) != 1 or not helper_body[0] < mounts[0][0] < helper_body[1] \
            or len(mounts[0][1]) < 2 or mounts[0][1][1] != expected_mount:
        raise ValueError('cargo target mount must use the slot helper exactly once')
    for name, body in callers.items():
        if not any(method == 'withCargoTargetCache' and body[0] < index < body[1]
                   for method, index in cache_calls):
            raise ValueError(f'{name} must reach the cargo target mount')
    return sorted(templates), len(mounts)


if __name__ == '__main__':
    print(json.dumps(cargo_volume_templates(SOURCE.read_text())))
