from pathlib import Path
import re
import unittest

INPUTS = (
    'ci/src/**',
)


ROOT = Path(__file__).resolve().parents[2]
SOURCE_DIRECTORY = ROOT / 'ci/src'
LEXEMES = re.compile(
    r'\s+|//[^\n]*|/\*[\s\S]*?\*/|"(?:\\.|[^"\\])*"|'
    r"'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`|[A-Za-z_$][\w$]*|[^\s]"
)
FACTORY_TYPES = {'Container', 'Directory', 'File'}


def tokens(source):
    return [(match.group(), match.start()) for match in LEXEMES.finditer(source)
            if not match.group().isspace() and not match.group().startswith(('//', '/*'))]


def closing_parenthesis(items, opening):
    depth = 0
    for index in range(opening, len(items)):
        if items[index][0] == '(':
            depth += 1
        elif items[index][0] == ')':
            depth -= 1
            if depth == 0:
                return index
    raise ValueError('unclosed parenthesis')


def inspect_source(source, known_names=()):
    items = tokens(source)
    names = set()
    for index, (value, _) in enumerate(items):
        if value != 'async':
            continue
        name_index = index + 1
        if name_index < len(items) and items[name_index][0] == 'function':
            name_index += 1
        if name_index + 1 >= len(items) or items[name_index + 1][0] != '(':
            continue
        end = closing_parenthesis(items, name_index + 1)
        signature = [token for token, _ in items[end + 1:end + 7]]
        if len(signature) >= 5 and signature[:3] == [':', 'Promise', '<'] and signature[3] in FACTORY_TYPES and signature[4] == '>':
            names.add(items[name_index][0])

    offenders = []
    callable_names = names | set(known_names)
    for index, (value, offset) in enumerate(items):
        if value not in callable_names or index + 1 >= len(items) or items[index + 1][0] != '(':
            continue
        previous = items[index - 1][0] if index else ''
        if previous == '.' and (index < 2 or items[index - 2][0] != 'this'):
            continue
        end = closing_parenthesis(items, index + 1)
        next_tokens = [token for token, _ in items[end + 1:end + 4]]
        direct_access = next_tokens[:1] == ['.'] or next_tokens[:2] == ['?', '.']
        wrapped_access = next_tokens[:2] == [')', '.'] or next_tokens[:3] == [')', '?', '.']
        wrapped_start = index - 2 if previous == '.' else index
        wrapped = wrapped_start > 0 and items[wrapped_start - 1][0] == '('
        if direct_access or (wrapped_access and wrapped):
            offenders.append(source.count('\n', 0, offset) + 1)
    return names, offenders


def unawaited_calls(sources):
    factories = {path: inspect_source(text)[0] for path, text in sources.items()}
    factory_count = sum(len(names) for names in factories.values())
    if factory_count == 0:
        raise ValueError('no async container, directory, or file factories found')
    callable_names = set().union(*factories.values())
    offenders = []
    for path, text in sources.items():
        _, lines = inspect_source(text, callable_names)
        offenders.extend(f'{path}:{line}' for line in lines)
    return offenders


class AsyncContainerFactories(unittest.TestCase):
    def test_ci_sources_await_factories_before_member_access(self):
        sources = sorted(SOURCE_DIRECTORY.glob('*.ts'))
        self.assertGreater(len(sources), 0)
        source_text = {str(path.relative_to(ROOT)): path.read_text() for path in sources}
        self.assertEqual(unawaited_calls(source_text), [])

    def test_scanner_rejects_chained_calls_and_empty_population(self):
        good = 'private async build(): Promise<Container> { return dag.container() }\nconst ready = (await this.build()).withExec([])'
        bad = 'private async build(): Promise<Container> { return dag.container() }\nconst broken = await this.build()\n  .withExec([])'
        wrapped = 'private async build(): Promise<Container> { return dag.container() }\nconst broken = (this.build()).withExec([])'
        self.assertEqual(inspect_source(good), ({'build'}, []))
        self.assertEqual(inspect_source(bad), ({'build'}, [2]))
        self.assertEqual(inspect_source(wrapped), ({'build'}, [2]))
        with self.assertRaisesRegex(ValueError, 'no async container'):
            unawaited_calls({'empty.ts': 'const builder = dag.container()'})


if __name__ == '__main__':
    unittest.main()
