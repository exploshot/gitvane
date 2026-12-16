import ast
from pathlib import Path

IMPORT_DIRECTORIES = ('', 'tools/ci', 'tools/e2e', 'tools/shims', 'tools/youtrack', '.claude/hooks', 'ci/src', 'ci/tests', 'tools/ci/tests')
MAX_LITERAL = 200


def referenced(root, module):
    found = set()
    pending = [module]
    visited = set()
    while pending:
        current = pending.pop()
        if current in visited:
            continue
        visited.add(current)
        for node in ast.walk(ast.parse(current.read_text())):
            if isinstance(node, ast.Constant) and isinstance(node.value, str):
                found.update(resolve(root, current, node.value))
            if isinstance(node, (ast.Import, ast.ImportFrom)):
                for path in imported(root, node):
                    found.add(path)
                    pending.append(root / path)
    return found


def imported(root, node):
    if isinstance(node, ast.Import):
        names = [alias.name for alias in node.names]
    else:
        names = [f'{node.module or ""}.{alias.name}' for alias in node.names] + [node.module or '']
    for name in names:
        parts = name.strip('.').split('.')
        for candidate in ('/'.join(parts), parts[-1]):
            for directory in IMPORT_DIRECTORIES:
                path = root / directory / f'{candidate}.py'
                if path.is_file():
                    yield path.relative_to(root).as_posix()


def resolve(root, module, literal):
    if not literal or '\n' in literal or len(literal) > MAX_LITERAL or literal.startswith(('/', './')) or '..' in literal or literal == '.git':
        return
    for base in (root, *module.parents):
        target = base / literal
        if target.exists() and root in target.parents and (target.is_dir() or '/' in literal or '.' in literal or literal[0].isupper()):
            relative = target.relative_to(root).as_posix()
            yield relative + '/**' if target.is_dir() else relative
            return


def inputs(root, module, extra):
    return referenced(root, module) | set(extra)
