OPENING = {'(': ')', '[': ']', '{': '}'}
CLOSING = {value: key for key, value in OPENING.items()}


def quoted_end(source, start, quote):
    index = start + 1
    while index < len(source):
        if source[index] == '\\':
            index += 2
        elif source[index] == quote:
            return index + 1
        else:
            index += 1
    raise ValueError('unterminated string')


def template_end(source, start):
    index = start + 1
    while index < len(source):
        if source[index] == '\\':
            index += 2
        elif source[index] == '`':
            return index + 1
        elif source.startswith('${', index):
            index = interpolation_end(source, index + 2)
        else:
            index += 1
    raise ValueError('unterminated template')


def interpolation_end(source, start):
    depth = 1
    index = start
    while index < len(source):
        character = source[index]
        if character in "\"'":
            index = quoted_end(source, index, character)
        elif character == '`':
            index = template_end(source, index)
        elif character == '{':
            depth += 1
            index += 1
        elif character == '}':
            depth -= 1
            index += 1
            if depth == 0:
                return index
        else:
            index += 1
    raise ValueError('unterminated interpolation')


def regex_end(source, start):
    index = start + 1
    in_class = False
    while index < len(source):
        character = source[index]
        if character == '\\':
            index += 2
        elif character == '[':
            in_class = True
            index += 1
        elif character == ']':
            in_class = False
            index += 1
        elif character == '/' and not in_class:
            index += 1
            while index < len(source) and source[index].isalpha():
                index += 1
            return index
        else:
            index += 1
    raise ValueError('unterminated regex')


def tokenize(source):
    tokens = []
    lines = []
    index = 0
    line = 1
    while index < len(source):
        character = source[index]
        if character.isspace():
            end = index + 1
            while end < len(source) and source[end].isspace():
                end += 1
        elif source.startswith('//', index):
            end = source.find('\n', index)
            if end < 0:
                end = len(source)
        elif source.startswith('/*', index):
            end = source.find('*/', index + 2)
            if end < 0:
                raise ValueError('unterminated comment')
            end += 2
        else:
            if character in "\"'":
                end = quoted_end(source, index, character)
            elif character == '`':
                end = template_end(source, index)
            elif character == '/' and tokens and tokens[-1] in {'=', '[', ','}:
                end = regex_end(source, index)
            elif character.isalpha() or character in '_$':
                end = index + 1
                while end < len(source) and (source[end].isalnum() or source[end] in '_$'):
                    end += 1
            else:
                end = index + 1
            tokens.append(source[index:end])
            lines.append(line)
        line += source[index:end].count('\n')
        index = end
    return tokens, lines


def arguments(tokens, opening):
    stack = ['(']
    parts = []
    start = opening + 1
    index = start
    while index < len(tokens):
        token = tokens[index]
        if token in OPENING:
            stack.append(token)
        elif token in CLOSING:
            if not stack or stack.pop() != CLOSING[token]:
                raise ValueError('unbalanced call')
            if not stack:
                if index > start:
                    parts.append(tokens[start:index])
                return parts, index + 1
        elif token == ',' and len(stack) == 1:
            parts.append(tokens[start:index])
            start = index + 1
        index += 1
    raise ValueError('unclosed call')
