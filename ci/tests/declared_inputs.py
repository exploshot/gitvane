import ast
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TEST_DIRECTORIES = ('ci/tests', 'tools/ci/tests')
IMPORT_DIRECTORIES = ('tools/ci', 'tools/youtrack', '.claude/hooks', *TEST_DIRECTORIES)


def test_modules():
    return sorted(path for directory in TEST_DIRECTORIES for path in (ROOT / directory).glob('test_*.py'))


def declared(module):
    for node in ast.parse(module.read_text()).body:
        if isinstance(node, ast.Assign) and [target.id for target in node.targets if isinstance(target, ast.Name)] == ['INPUTS']:
            return ast.literal_eval(node.value)
    return None


def referenced(module):
    found = set()
    for node in ast.walk(ast.parse(module.read_text())):
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            found.update(resolve(module, node.value))
        if isinstance(node, (ast.Import, ast.ImportFrom)):
            found.update(imported(node))
    found = {path for path in found if not path.startswith(tuple(f'{directory}/' for directory in TEST_DIRECTORIES))}
    return found


def imported(node):
    if isinstance(node, ast.Import):
        names = [alias.name for alias in node.names]
    else:
        names = [f'{node.module or ""}.{alias.name}' for alias in node.names] + [node.module or '']
    for name in names:
        parts = name.strip('.').split('.')
        for candidate in ('/'.join(parts), parts[-1]):
            for directory in ('', *IMPORT_DIRECTORIES):
                path = ROOT / directory / f'{candidate}.py'
                if path.is_file():
                    yield path.relative_to(ROOT).as_posix()


def resolve(module, literal):
    if not literal or '\n' in literal or len(literal) > 200 or literal.startswith(('/', './')) or '..' in literal or literal == '.git':
        return
    for base in (ROOT, *module.parents):
        target = base / literal
        if target.exists() and ROOT in target.parents and (target.is_dir() or '/' in literal or '.' in literal or literal[0].isupper()):
            relative = target.relative_to(ROOT).as_posix()
            yield relative + '/**' if target.is_dir() else relative
            return
