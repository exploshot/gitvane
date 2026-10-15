import re
import shlex
import unittest
from dataclasses import dataclass
from pathlib import Path


MAKEFILE = Path(__file__).resolve().parents[3] / 'Makefile'
TARGET = re.compile(r'^([A-Za-z0-9_.-]+):(?!=)')
ASSIGNMENT = re.compile(r'^[A-Za-z_][A-Za-z_0-9]*=')
KNOWN_SITES = (
    (64, 'build-cli', 'xcrun'),
    (110, 'capture-ipc-bindings-contract', 'git'),
    (466, 'build-daemon', 'xcrun'),
    (527, 'microvm-measurement-macos-testbin', 'xcrun'),
    (617, 'TAURI_MACOS_SCRIPT', 'xcrun'),
    (619, 'TAURI_MACOS_SCRIPT', 'git'),
    (661, 'tauri-bundle', 'xcrun'),
)
BUILTINS = {
    ':', '.', '[', 'break', 'cd', 'command', 'continue', 'echo', 'eval',
    'exit', 'export', 'false', 'kill', 'local', 'printf', 'pwd', 'read',
    'return', 'set', 'shift', 'test', 'trap', 'true', 'type', 'ulimit',
    'unset', 'wait', '[['
}
KEYWORDS = {
    'if', 'then', 'else', 'elif', 'fi', 'while', 'until', 'do', 'done',
    'for', 'in', 'case', 'esac', '!', 'function'
}
SUPERVISED = {'DAGGER_RUN', 'WATCH_DAGGER_CALL', 'GATE_DAGGER_RUN'}
RECIPE_MACROS = {'export-lockfile', 'TAURI_MACOS_SCRIPT'}
PUNCTUATION = set(';&|(){}')


@dataclass(frozen=True)
class Invocation:
    target: str
    line: int
    command: str
    wrapped: bool


def recipe_lines(source):
    current = None
    definition = None
    for number, line in enumerate(source.splitlines(), 1):
        if line.startswith('define ') or line.startswith('override define '):
            definition = line.rsplit(' ', 1)[1]
            current = definition
        elif line == 'endef':
            definition = None
            current = None
        elif definition is not None:
            yield definition, number, line.strip().lstrip('@').removesuffix('\\').strip()
        elif line.startswith('\t'):
            if current is not None:
                yield current, number, line.lstrip('\t@').removesuffix('\\').strip()
        elif definition is None:
            match = TARGET.match(line)
            current = match.group(1) if match else None


def closing(text, start):
    depth = 1
    quote = None
    index = start
    while index < len(text):
        char = text[index]
        if char == '\\':
            index += 2
            continue
        if quote:
            if char == quote:
                quote = None
        elif char in "'\"":
            quote = char
        elif char == '(':
            depth += 1
        elif char == ')':
            depth -= 1
            if depth == 0:
                return index
        index += 1
    raise ValueError(f'Unclosed substitution: {text}')


def make_words(script, target, line, invocations):
    rendered = []
    index = 0
    while index < len(script):
        if script.startswith('$$((', index):
            end = closing(script, index + 3)
            rendered.append('ARITHMETIC')
            index = end + 1
        elif script.startswith('$$(', index):
            end = closing(script, index + 3)
            scan_script(script[index + 3:end], target, line, invocations)
            rendered.append('SUBSTITUTION')
            index = end + 1
        elif script.startswith('$(', index):
            end = closing(script, index + 2)
            name = script[index + 2:end]
            if name in SUPERVISED | {'GATE_PRECOMMAND', 'MAKE'}:
                rendered.append(name)
            elif name in RECIPE_MACROS or name.startswith('call export-lockfile,'):
                rendered.append('RECIPE_MACRO')
            else:
                rendered.append('MAKE_VALUE')
            index = end + 1
        else:
            rendered.append(script[index])
            index += 1
    return ''.join(rendered)


def tokens_for(script):
    script = re.sub(r'(?:\d*)?>&\d|\d*>&(?:\d|/\S+)|\d*>/\S+',
                    ' REDIRECT ', script)
    lexer = shlex.shlex(script, posix=True, punctuation_chars=';&|(){}')
    lexer.whitespace_split = True
    result = []
    for token in lexer:
        if token and set(token) <= PUNCTUATION:
            result.extend(token)
        else:
            result.append(token)
    return result


def scan_script(script, target, line, invocations, inherited=False):
    stripped = script.strip()
    if re.match(r'^[^;()]+\)', stripped) and not stripped.startswith('case '):
        script = stripped.split(')', 1)[1]
    rendered = make_words(script, target, line, invocations)
    tokens = tokens_for(rendered)
    position = 0
    start = True
    wrapped = inherited
    while position < len(tokens):
        word = tokens[position]
        if word in (';', '&', '|', '}', '{', '(', ')'):
            start = True
            wrapped = inherited
            position += 1
            continue
        if word in KEYWORDS and start:
            if word == 'case':
                while position < len(tokens) and tokens[position] != 'in':
                    position += 1
                while position < len(tokens) and tokens[position] != ')':
                    position += 1
            elif word == 'for':
                while position < len(tokens) and tokens[position] != 'do':
                    position += 1
            start = True
            position += 1
            continue
        if not start:
            position += 1
            continue
        if ASSIGNMENT.match(word) or word in ('\\', ';;', 'REDIRECT'):
            position += 1
            continue
        if word == 'RECIPE_MACRO':
            start = False
            position += 1
            continue
        if position + 1 < len(tokens) and tokens[position + 1] == ')':
            position += 2
            continue
        if position + 2 < len(tokens) and tokens[position + 1:position + 3] == ['(', ')']:
            position += 3
            continue
        if word == 'GATE_PRECOMMAND':
            wrapped = True
            position += 1
            continue
        if word in SUPERVISED:
            start = False
            position += 1
            continue
        if word == 'trap':
            if position + 1 < len(tokens) and ' ' in tokens[position + 1]:
                scan_script(tokens[position + 1], target, line, invocations)
            start = False
            position += 1
            continue
        if word == 'python3' and tokens[position + 1:position + 3] == ['tools/ci/gate.py', 'precommand']:
            try:
                child = tokens.index('--', position + 3) + 1
            except ValueError:
                raise AssertionError(f'{target}:{line}: precommand has no child')
            if child < len(tokens):
                invocations.append(Invocation(target, line, tokens[child], True))
            start = False
            position += 1
            continue
        if word == 'python3' and tokens[position + 1:position + 3] in (
                ['tools/ci/gate.py', 'lane'], ['tools/ci/gate.py', 'run'],
                ['tools/ci/gate.py', 'verify']):
            start = False
            position += 1
            continue
        if word not in BUILTINS:
            invocations.append(Invocation(target, line, word, wrapped))
            if word == 'bash' and '-c' in tokens[position + 1:]:
                command = tokens.index('-c', position + 1) + 1
                if command < len(tokens):
                    scan_script(tokens[command], target, line, invocations, wrapped)
        start = False
        position += 1


def invocations_in(source):
    invocations = []
    lines = list(recipe_lines(source))
    definitions = {name: [(line, script) for target, line, script in lines
                          if target == name] for name in RECIPE_MACROS}
    for target, line, script in lines:
        scan_script(script, target, line, invocations)
        if target in RECIPE_MACROS:
            continue
        for macro, body in definitions.items():
            if f'$({macro})' in script or f'$(call {macro},' in script:
                for _, expanded in body:
                    scan_script(expanded, target, line, invocations)
    for line, script in enumerate(source.splitlines(), 1):
        if script.startswith('\t'):
            continue
        index = script.find('$(shell ')
        while index >= 0:
            end = closing(script, index + 2)
            scan_script(script[index + len('$(shell '):end],
                        'make-variable', line, invocations)
            index = script.find('$(shell ', end + 1)
    return invocations


class MakefilePrecommandTests(unittest.TestCase):
    def test_every_external_recipe_command_is_bounded(self):
        source = MAKEFILE.read_text()
        wrapper = re.search(r'^override GATE_PRECOMMAND := (.+)$', source,
                            re.MULTILINE)
        self.assertIsNotNone(wrapper)
        self.assertIn('gate.py precommand', wrapper.group(1))
        self.assertIn('--silence-seconds "$(GATE_SILENCE_SECONDS)"',
                      wrapper.group(1))
        self.assertNotIn('$(MAKE) --no-print-directory', source)
        for macro in RECIPE_MACROS:
            self.assertIn(f'override define {macro}\n', source)
        self.assertIn('$(TAURI_MACOS_SCRIPT)', source)
        invocations = invocations_in(source)
        self.assertGreaterEqual(len(invocations), len(KNOWN_SITES))
        self.assertTrue(invocations)
        for original_line, target, command in KNOWN_SITES:
            matches = [call for call in invocations
                       if call.target == target and call.command == command
                       and abs(call.line - original_line) < len(KNOWN_SITES) * 3]
            self.assertTrue(matches, f'{target}:{original_line} {command}')
        unwrapped = [call for call in invocations if not call.wrapped]
        self.assertEqual(unwrapped, [])

    def test_parser_finds_unwrapped_commands_in_nested_shell_sites(self):
        cases = (
            'target:\n\t@status=$$(git status --porcelain); test -z "$$status"',
            'target:\n\t@trap \'rm -f "$${temp}"\' EXIT; echo ready',
            'target:\n\t@if [ -z "$$sdk" ]; then sdk=$$(xcrun --show-sdk-path); fi',
            'target:\n\t@$(DAGGER_RUN) build; python3 helper.py',
            'target:\n\t@curl https://example.invalid',
            'target:\n\t@$(UNSAFE) command',
        )
        self.assertGreaterEqual(len(cases), len(KNOWN_SITES) // 2)
        for source in cases:
            with self.subTest(source=source):
                calls = invocations_in(source)
                self.assertTrue(calls)
                self.assertTrue(any(not call.wrapped for call in calls))
