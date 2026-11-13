import re
import shlex
import unittest
from dataclasses import dataclass
from pathlib import Path


MAKEFILE = Path(__file__).resolve().parents[3] / 'Makefile'
TARGET = re.compile(r'^([A-Za-z0-9_.-]+):(?!=)')
ASSIGNMENT = re.compile(r'^[A-Za-z_][A-Za-z_0-9]*=')
MAKE_ASSIGNMENT = re.compile(
    r'^(?:(?:override|export) )?([A-Za-z_][A-Za-z_0-9]*)\s*(?::=|\?=|\+=|=)\s*(.*)$')
KNOWN_SITES = (
    (138, 'build-cli', 'xcrun'),
    (184, 'capture-ipc-bindings-contract', 'git'),
    (346, 'make-variable', 'python3'),
    (365, 'guest-image-dev-publish', 'python3'),
    (368, 'guest-image-dev-install', 'python3'),
    (506, 'build-daemon', 'xcrun'),
    (567, 'microvm-measurement-macos-testbin', 'xcrun'),
    (664, 'TAURI_MACOS_SCRIPT', 'xcrun'),
    (666, 'TAURI_MACOS_SCRIPT', 'git'),
    (716, 'tauri-bundle', 'xcrun'),
    (793, 'GPUI_MACOS_PREPARE', 'xcrun'),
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
RECIPE_MACROS = {'export-lockfile', 'TAURI_MACOS_SCRIPT', 'GPUI_MACOS_PREPARE', 'GPUI_BINARY_BEGIN', 'GPUI_BINARY_END'}
PUNCTUATION = set(';&|(){}<>')
OPERATORS = (';;&', '&>>', '<<<', ';;', ';&', '&&', '||', '>>', '>|',
             '<<', '<>', '>&', '<&', '&>')
REDIRECTIONS = {'>', '>>', '>|', '<', '<<', '<<<', '<>', '>&', '<&', '&>', '&>>'}
MAKE_FUNCTIONS = {
    'addprefix', 'addsuffix', 'and', 'basename', 'call', 'dir', 'error',
    'eval', 'filter', 'filter-out', 'findstring', 'firstword', 'foreach',
    'if', 'join', 'lastword', 'notdir', 'or', 'origin', 'patsubst', 'shell',
    'sort', 'strip', 'subst', 'suffix', 'value', 'warning', 'wildcard', 'word',
    'words', 'wordlist'
}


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
            yield definition, number, line.strip().lstrip('@-+').removesuffix('\\').strip()
        elif line.startswith('\t'):
            if current is not None:
                yield current, number, line.lstrip('\t@-+').removesuffix('\\').strip()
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


def make_variables(source):
    variables = {}
    for line in source.splitlines():
        match = MAKE_ASSIGNMENT.match(line)
        if match:
            variables[match.group(1)] = match.group(2)
    return variables


def make_arguments(expression):
    arguments = []
    start = 0
    depth = 0
    for index, char in enumerate(expression):
        if char == '(':
            depth += 1
        elif char == ')':
            depth -= 1
        elif char == ',' and depth == 0:
            arguments.append(expression[start:index])
            start = index + 1
    arguments.append(expression[start:])
    return arguments


def combine(prefixes, suffixes):
    return [prefix + suffix for prefix in prefixes for suffix in suffixes]


def make_words(script, target, line, invocations, variables, active=()):
    rendered = ['']
    index = 0
    quote = None
    while index < len(script):
        if script.startswith('$$((', index):
            end = closing(script, index + 3)
            rendered = combine(rendered, ['ARITHMETIC'])
            index = end + 1
        elif script.startswith('$$(', index):
            end = closing(script, index + 3)
            scan_script(script[index + 3:end], target, line, invocations,
                        variables)
            rendered = combine(rendered, ['SUBSTITUTION'])
            index = end + 1
        elif script.startswith('$(', index):
            end = closing(script, index + 2)
            name = script[index + 2:end].strip()
            if name in SUPERVISED | {'GATE_PRECOMMAND', 'MAKE'}:
                values = [name]
            elif name in RECIPE_MACROS:
                values = ['RECIPE_MACRO']
            elif name.startswith('shell '):
                scan_script(name[len('shell '):], target, line, invocations,
                            variables)
                values = ['MAKE_VALUE']
            elif name.startswith('if '):
                condition, *branches = make_arguments(name[len('if '):])
                make_words(condition, target, line, invocations, variables,
                           active)
                values = []
                for branch in (branches + [''])[:2]:
                    values.extend(make_words(branch, target, line,
                                             invocations, variables, active))
            elif name in variables and name not in active:
                values = make_words(variables[name], target, line,
                                    invocations, variables, active + (name,))
            elif name.split(' ', 1)[0] in MAKE_FUNCTIONS:
                function, arguments = name.split(' ', 1)
                for argument in make_arguments(arguments):
                    make_words(argument, target, line, invocations, variables,
                               active)
                if function == 'call' and arguments.split(',', 1)[0] in RECIPE_MACROS:
                    values = ['RECIPE_MACRO']
                else:
                    values = ['MAKE_VALUE']
            elif ' ' in name:
                scan_script(name, target, line, invocations, variables)
                values = ['SUBSTITUTION']
            else:
                values = ['MAKE_VALUE']
            rendered = combine(rendered, values)
            index = end + 1
        elif script[index] == '`' and quote != "'":
            end = index + 1
            while end < len(script) and script[end] != '`':
                if script[end] == '\\':
                    end += 1
                end += 1
            if end == len(script):
                raise ValueError(f'Unclosed backtick: {script}')
            scan_script(script[index + 1:end], target, line, invocations,
                        variables)
            rendered = combine(rendered, ['SUBSTITUTION'])
            index = end + 1
        else:
            char = script[index]
            if char in "'\"":
                if quote == char:
                    quote = None
                elif quote is None:
                    quote = char
            rendered = combine(rendered, [char])
            index += 1
    return rendered


def tokens_for(script):
    script = shell_without_comments(script)
    script = shell_newlines(script)
    lexer = shlex.shlex(script, posix=True, punctuation_chars=';&|(){}<>')
    lexer.whitespace_split = True
    lexer.whitespace = ' \t\r'
    result = []
    for token in lexer:
        if token and set(token) <= PUNCTUATION:
            while token:
                operator = next((item for item in OPERATORS
                                 if token.startswith(item)), None)
                if operator is None:
                    operator = token[0]
                result.append(operator)
                token = token[len(operator):]
        else:
            result.append(token)
    commands = []
    position = 0
    while position < len(result):
        token = result[position]
        if token in REDIRECTIONS:
            if commands and commands[-1].isdigit():
                commands.pop()
            position += 2
            continue
        commands.append(token)
        position += 1
    return commands


def shell_newlines(script):
    rendered = []
    quote = None
    index = 0
    while index < len(script):
        char = script[index]
        if char == '\\' and index + 1 < len(script) and script[index + 1] == '\n' and quote != "'":
            index += 2
            continue
        if char == '\\' and quote != "'" and index + 1 < len(script):
            rendered.extend(script[index:index + 2])
            index += 2
            continue
        if char in "'\"":
            if quote == char:
                quote = None
            elif quote is None:
                quote = char
        rendered.append(' ; ' if char == '\n' and quote is None else char)
        index += 1
    return ''.join(rendered)


def shell_without_comments(script):
    quote = None
    escaped = False
    rendered = []
    comment = False
    for index, char in enumerate(script):
        if comment:
            if char == '\n':
                comment = False
                rendered.append(char)
            continue
        if escaped:
            escaped = False
        elif char == '\\' and quote != "'":
            escaped = True
        elif quote:
            if char == quote:
                quote = None
        elif char in "'\"":
            quote = char
        elif char == '#' and (index == 0 or script[index - 1].isspace()
                              or script[index - 1] in ';|&()'):
            comment = True
            continue
        rendered.append(char)
    return ''.join(rendered)


def scan_script(script, target, line, invocations, variables, inherited=False,
                case_patterns=()):
    for rendered in make_words(script, target, line, invocations, variables):
        case_patterns = scan_rendered(rendered, target, line, invocations,
                                      variables, inherited, case_patterns)
    return case_patterns


def scan_rendered(rendered, target, line, invocations, variables, inherited,
                  case_patterns):
    tokens = tokens_for(rendered)
    case_patterns = list(case_patterns)
    position = 0
    start = True
    wrapped = inherited
    while position < len(tokens):
        word = tokens[position]
        if word in (';', ';;', ';&', ';;&', '&&', '||', '&', '|', '}', '{', '(', ')', '\n'):
            if word in (';;', ';&', ';;&') and case_patterns:
                case_patterns[-1] = True
            start = True
            wrapped = inherited
            position += 1
            continue
        if start and case_patterns and case_patterns[-1]:
            end = position
            while end < len(tokens) and tokens[end] not in (';', ';;', ';&', ';;&', ')'):
                end += 1
            if end < len(tokens) and tokens[end] == ')':
                case_patterns[-1] = False
                position = end + 1
                continue
        if word in KEYWORDS and start:
            if word == 'case':
                while position < len(tokens) and tokens[position] != 'in':
                    position += 1
                case_patterns.append(True)
            elif word == 'for':
                while position < len(tokens) and tokens[position] != 'do':
                    position += 1
            elif word == 'esac' and case_patterns:
                case_patterns.pop()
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
                scan_script(tokens[position + 1], target, line, invocations,
                            variables)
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
                ['tools/ci/gate.py', 'verify'],
                ['tools/ci/gate.py', 'locked-shell'],
                ['$(GATE_SCRIPT)', 'locked-shell']):
            start = False
            position += 1
            continue
        if word not in BUILTINS:
            invocations.append(Invocation(target, line, word, wrapped))
            if word == 'bash' and '-c' in tokens[position + 1:]:
                command = tokens.index('-c', position + 1) + 1
                if command < len(tokens):
                    scan_script(tokens[command], target, line, invocations,
                                variables, wrapped)
        start = False
        position += 1
    return tuple(case_patterns)


def invocations_in(source):
    invocations = []
    variables = make_variables(source)
    case_patterns = {}
    lines = list(recipe_lines(source))
    recipes = {line: (target, script) for target, line, script in lines}
    definitions = {name: [(line, script) for target, line, script in lines
                          if target == name] for name in RECIPE_MACROS}
    for line, script in enumerate(source.splitlines(), 1):
        if line in recipes:
            target, recipe = recipes[line]
            case_patterns[target] = scan_script(
                recipe, target, line, invocations, variables,
                case_patterns=case_patterns.get(target, ()))
            if target in RECIPE_MACROS:
                continue
            for macro, body in definitions.items():
                if f'$({macro})' in recipe or f'$(call {macro},' in recipe:
                    expanded_patterns = ()
                    for _, expanded in body:
                        expanded_patterns = scan_script(
                            expanded, target, line, invocations, variables,
                            case_patterns=expanded_patterns)
        elif '$(shell ' in script:
            make_words(script, 'make-variable', line, invocations, variables)
    return invocations


class MakefilePrecommandTests(unittest.TestCase):
    def test_every_external_recipe_command_is_bounded(self):
        source = MAKEFILE.read_text()
        wrapper = re.search(r'^override GATE_PRECOMMAND := (.+)$', source,
                            re.MULTILINE)
        self.assertIsNotNone(wrapper)
        self.assertIn('gate.py precommand', wrapper.group(1))
        self.assertIn('--silence-seconds $(call shell-quote,$(parse-silence))',
                      wrapper.group(1))
        sub_makes = [line for line in source.splitlines()
                     if '$(MAKE) --no-print-directory' in line]
        daemon_builds = [line for line in sub_makes if 'build-daemon DAEMON_TARGET=' in line]
        self.assertEqual(len(daemon_builds), 1)
        self.assertIn('DAEMON_TARGET="$(BUILD_DAEMON_TARGET)"', daemon_builds[0])
        dispatches = [line for line in sub_makes if line not in daemon_builds]
        self.assertEqual(len(dispatches), 1)
        self.assertIn('locked-shell --lock "$(GATE_LOCK)"', dispatches[0])
        self.assertIn('--evidence-lock "$(GATE_EVIDENCE_LOCK)"', dispatches[0])
        self.assertIn('$(MAKECMDGOALS)', dispatches[0])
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
        sub_make_calls = [call for call in invocations if call.command == 'MAKE']
        self.assertGreater(len(sub_make_calls), 0)
        self.assertEqual({call.target for call in sub_make_calls}, {'build'})
        unwrapped = [call for call in invocations
                     if not call.wrapped and call.command != 'MAKE']
        self.assertEqual(unwrapped, [])

    def test_parser_finds_unwrapped_commands_in_nested_shell_sites(self):
        cases = (
            ('target:\n\t@status=$$(git status --porcelain); test -z "$$status"', 'git'),
            ('target:\n\t@trap \'rm -f "$${temp}"\' EXIT; echo ready', 'rm'),
            ('target:\n\t@if [ -z "$$sdk" ]; then sdk=$$(xcrun --show-sdk-path); fi', 'xcrun'),
            ('target:\n\t@$(DAGGER_RUN) build; python3 helper.py', 'python3'),
            ('target:\n\t@curl https://example.invalid', 'curl'),
            ('target:\n\t@$(UNSAFE) command', 'MAKE_VALUE'),
            ('target:\n\t@echo `git rev-parse HEAD`', 'git'),
            ('target:\n\t@echo $(shell git rev-parse HEAD)', 'git'),
            ('target:\n\t@echo $$(git rev-parse HEAD)', 'git'),
            ('target:\n\t@$(if 1,$(GATE_PRECOMMAND),) git rev-parse HEAD', 'git'),
            ('UNSAFE := git rev-parse HEAD\ntarget:\n\t@$(UNSAFE)', 'git'),
        )
        self.assertGreaterEqual(len(cases), len(KNOWN_SITES) // 2)
        for source, command in cases:
            with self.subTest(source=source):
                calls = invocations_in(source)
                self.assertTrue(calls)
                self.assertTrue(any(call.command == command and not call.wrapped
                                    for call in calls))

    def test_makefile_mutations_expose_both_unwrapped_git_commands(self):
        source = MAKEFILE.read_text()
        marker = 'repin:\n\t$(GATE_PRECOMMAND) python3 tools/ci/repin.py'
        self.assertEqual(source.count(marker), 1)
        marker_line = source[:source.index(marker)].count('\n') + 1
        mutated = source.replace(
            marker,
            'repin:\n\t@echo $(shell git rev-parse HEAD)\n'
            '\t@git status --porcelain\n'
            '\t$(GATE_PRECOMMAND) python3 tools/ci/repin.py')
        baseline = invocations_in(source)
        changed = invocations_in(mutated)
        self.assertEqual(len(changed) - len(baseline), 2)
        injected = {
            marker_line + 1: 'git rev-parse HEAD',
            marker_line + 2: 'git status --porcelain',
        }
        caught = {
            call.line: injected[call.line]
            for call in changed if call.target == 'repin'
            and call.command == 'git' and not call.wrapped
            and call.line in injected
        }
        self.assertEqual(caught, injected)

    def test_export_lockfile_call_argument_exposes_unwrapped_git(self):
        source = MAKEFILE.read_text()
        marker = '$(call export-lockfile,pnpm-lock.yaml,lock)'
        self.assertEqual(source.count(marker), 1)
        line = source[:source.index(marker)].count('\n') + 1
        baseline = invocations_in(source)
        arguments = (
            '$(shell git status --porcelain)',
            '$(if 1,$(shell git status --porcelain),)',
            '$(subst x,$(shell git status --porcelain),y)',
        )
        self.assertGreaterEqual(len(arguments), 2)
        for argument in arguments:
            with self.subTest(argument=argument):
                changed = invocations_in(source.replace(
                    marker, f'$(call export-lockfile,pnpm-lock.yaml,{argument})'))
                self.assertEqual(len(changed) - len(baseline), 1)
                injected = [call for call in changed if call.target == 'generate-lockfile'
                            and call.line == line and call.command == 'git'
                            and not call.wrapped]
                self.assertEqual(len(injected), 1)

    def test_recipe_prefixes_before_closing_parens_remain_candidates(self):
        source = MAKEFILE.read_text()
        marker = 'repin:\n\t$(GATE_PRECOMMAND) python3 tools/ci/repin.py'
        self.assertEqual(source.count(marker), 1)
        baseline = invocations_in(source)
        prefixes = (
            '@git status --porcelain # )',
            '@git status --porcelain; echo ")"',
            '@git status --porcelain; ( : )',
        )
        self.assertEqual(len(prefixes), 3)
        for prefix in prefixes:
            with self.subTest(prefix=prefix):
                mutated = source.replace(
                    marker, 'repin:\n\t' + prefix + '\n'
                    '\t$(GATE_PRECOMMAND) python3 tools/ci/repin.py')
                changed = invocations_in(mutated)
                injected = [call for call in changed if call.target == 'repin'
                            and call.command == 'git' and not call.wrapped]
                self.assertEqual(len(injected), 1)
                self.assertGreater(len(changed), len(baseline))

    def test_redirect_mutations_expose_following_unwrapped_commands(self):
        source = MAKEFILE.read_text()
        marker = 'repin:\n\t$(GATE_PRECOMMAND) python3 tools/ci/repin.py'
        self.assertEqual(source.count(marker), 1)
        baseline = invocations_in(source)
        self.assertTrue(baseline)
        cases = (
            '$(GATE_PRECOMMAND) git status >/dev/null;git status',
            '$(GATE_PRECOMMAND) git status 2>/dev/null&&git status',
            '$(GATE_PRECOMMAND) git status >/dev/null||git status',
            '$(GATE_PRECOMMAND) git status >/dev/null|git status',
            '@echo $$($(GATE_PRECOMMAND) git status >/dev/null;git status)',
            '@( $(GATE_PRECOMMAND) git status >/dev/null;git status )',
            '@$(GATE_PRECOMMAND) git status >/dev/null; \\\n\tgit status',
            '@$(GATE_PRECOMMAND) git status >/dev/null;git status',
            '-$(GATE_PRECOMMAND) git status >/dev/null;git status',
            '+$(GATE_PRECOMMAND) git status >/dev/null;git status',
        )
        self.assertEqual(len(cases), 10)
        for recipe in cases:
            with self.subTest(recipe=recipe):
                changed = invocations_in(source.replace(marker, marker + '\n\t' + recipe))
                injected = [call for call in changed if call.target == 'repin'
                            and call.command == 'git' and not call.wrapped]
                self.assertEqual(len(injected), 1)

    def test_redirect_newline_starts_unwrapped_command(self):
        scripts = (
            'GATE_PRECOMMAND git status >/dev/null\ngit status',
            'GATE_PRECOMMAND git status >/dev/null; \\\ngit status',
            'GATE_PRECOMMAND git status >/dev/null # comment\ngit status',
        )
        self.assertEqual(len(scripts), 3)
        for script in scripts:
            with self.subTest(script=script):
                tokens = tokens_for(script)
                self.assertIn(';', tokens)
                invocations = []
                scan_script(script, 'fixture', 1, invocations, {})
                self.assertEqual([call.command for call in invocations if not call.wrapped], ['git'])
