#!/usr/bin/env python3
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GPUI_SRC = 'crates/gitvane-gpui/src'
GPUI_ROOTS = ('crates/gitvane-gpui/src/', 'crates/gitvane-gpui/tests/')
REBIND_HELPER_PATH = 'crates/gitvane-gpui/src/shortcuts.rs'
REBIND_HELPER_NAME = 'rebind_keys'
CLEAR_BINDINGS_CALL = 'clear_key_bindings'
STORE_SRC = 'crates/store/src/'
LIST_LIMIT_CONSTANT = 'PULL_REQUEST_LIST_LIMIT'
LIST_PREFIX = 'list_'
GUARDED_PATH_PATTERN = re.compile(r'(sync|outbox|replay)', re.IGNORECASE)
SCROLL_ATOM_PATH = 'crates/gitvane-gpui/src/atoms/scroll_area.rs'
SCROLL_ATOM_FUNCTIONS = ('scroll_column', 'scrollbar_frame')
BARE_SCROLL_CALL = 'overflow_y_scroll'
ALLOWLIST_PATH = Path(__file__).resolve().parent / 'bare_scroll_allowlist_ngg3932_followup.json'
IDENT = re.compile(r'[A-Za-z_][A-Za-z0-9_]*')


def mask(source):
    out = list(source)
    length = len(source)
    index = 0

    def blank(start, end):
        for position in range(start, end):
            if out[position] != '\n':
                out[position] = ' '

    while index < length:
        pair = source[index:index + 2]
        char = source[index]
        if pair == '//':
            end = source.find('\n', index)
            end = length if end == -1 else end
            blank(index, end)
            index = end
        elif pair == '/*':
            depth = 1
            end = index + 2
            while end < length and depth:
                if source[end:end + 2] == '/*':
                    depth += 1
                    end += 2
                elif source[end:end + 2] == '*/':
                    depth -= 1
                    end += 2
                else:
                    end += 1
            blank(index, end)
            index = end
        elif char == 'r' and re.match(r'r#*"', source[index:index + 12]) \
                and (index == 0 or not (source[index - 1].isalnum() or source[index - 1] == '_')):
            hashes = len(re.match(r'r(#*)"', source[index:index + 12]).group(1))
            opener = index + 1 + hashes + 1
            closer = '"' + '#' * hashes
            end = source.find(closer, opener)
            end = length if end == -1 else end + len(closer)
            blank(opener, end)
            index = end
        elif char == '"':
            end = index + 1
            while end < length and source[end] != '"':
                end += 2 if source[end] == '\\' else 1
            end = min(end + 1, length)
            blank(index + 1, end - 1)
            index = end
        elif char == "'":
            match = re.match(r"'(\\.[^']*|[^\\'])'", source[index:index + 12])
            if match:
                blank(index + 1, index + match.end() - 1)
                index += match.end()
            else:
                index += 1
        else:
            index += 1
    return ''.join(out)


def match_brace(text, open_index):
    depth = 0
    for position in range(open_index, len(text)):
        if text[position] == '{':
            depth += 1
        elif text[position] == '}':
            depth -= 1
            if depth == 0:
                return position
    return None


def functions(masked):
    found = []
    for match in re.finditer(r'\bfn\s+([A-Za-z_][A-Za-z0-9_]*)', masked):
        depth = 0
        position = match.end()
        body_open = None
        while position < len(masked):
            char = masked[position]
            if char in '([':
                depth += 1
            elif char in ')]':
                depth -= 1
            elif depth == 0 and char == ';':
                break
            elif depth == 0 and char == '{':
                body_open = position
                break
            position += 1
        if body_open is None:
            continue
        body_close = match_brace(masked, body_open)
        if body_close is None:
            continue
        found.append((match.group(1), match.start(), body_open, body_close))
    return found


def call_sites(masked, name):
    pattern = re.compile(r'(?<![A-Za-z0-9_])' + re.escape(name) + r'\s*(?:::<[^()]*>)?\s*\(')
    for match in pattern.finditer(masked):
        before = masked[:match.start()].rstrip()
        if re.search(r'\bfn$', before):
            continue
        yield match.start()


def enclosing(fns, position):
    containing = [fn for fn in fns if fn[2] < position < fn[3]]
    return min(containing, key=lambda fn: fn[3] - fn[2])[0] if containing else None


def rust_files(read, listing, prefixes):
    return [path for path in listing if path.endswith('.rs')
            and any(path.startswith(prefix) for prefix in prefixes)]


def check_key_bindings(read, listing):
    paths = rust_files(read, listing, GPUI_ROOTS)
    problems = []
    helpers = 0
    calls = 0
    for path in paths:
        masked = mask(read(path))
        fns = functions(masked)
        if path == REBIND_HELPER_PATH:
            helpers += sum(1 for fn in fns if fn[0] == REBIND_HELPER_NAME)
        for position in call_sites(masked, CLEAR_BINDINGS_CALL):
            calls += 1
            owner = enclosing(fns, position)
            if not (path == REBIND_HELPER_PATH and owner == REBIND_HELPER_NAME):
                problems.append(f'{path}: {CLEAR_BINDINGS_CALL} called in {owner}')
    if helpers != 1:
        problems.append(f'{REBIND_HELPER_PATH}: {REBIND_HELPER_NAME} defined {helpers} times, expected 1')
    if calls < 1:
        problems.append(f'no {CLEAR_BINDINGS_CALL} call found in {len(paths)} files')
    if not paths:
        problems.append('no gpui rust files scanned')
    return problems


def capped_list_functions(read, listing):
    paths = rust_files(read, listing, (STORE_SRC,))
    table = []
    for path in paths:
        masked = mask(read(path))
        for name, _, open_, close in functions(masked):
            if name.startswith(LIST_PREFIX):
                table.append((name, masked[open_:close]))
    capped = {name for name, body in table if LIST_LIMIT_CONSTANT in body}
    grew = True
    while grew:
        grew = False
        for name, body in table:
            if name not in capped and any(next(call_sites(body, other), None) is not None
                                          for other in capped):
                capped.add(name)
                grew = True
    return capped, len(paths)


def check_capped_lookups(read, listing):
    capped, store_files = capped_list_functions(read, listing)
    problems = []
    if store_files < 1:
        problems.append('no store source files scanned')
    if not capped:
        problems.append(f'no store list_* function applies {LIST_LIMIT_CONSTANT}')
    guarded = [path for path in rust_files(read, listing, ('crates/',))
               if '/src/' in path and GUARDED_PATH_PATTERN.search(path)]
    if not guarded:
        problems.append('no sync, outbox or replay modules found')
    for path in guarded:
        masked = mask(read(path))
        for name in sorted(capped):
            for position in call_sites(masked, name):
                line = masked.count('\n', 0, position) + 1
                problems.append(f'{path}:{line}: capped lookup {name}')
    return problems


def bare_scroll_counts(read, listing):
    counts = {}
    scanned = 0
    for path in rust_files(read, listing, (GPUI_SRC + '/',)):
        if path == SCROLL_ATOM_PATH:
            continue
        scanned += 1
        found = sum(1 for _ in call_sites(mask(read(path)), BARE_SCROLL_CALL))
        if found:
            counts[path] = found
    return counts, scanned


def check_scroll_atoms(read, listing, allowlist):
    problems = []
    counts, scanned = bare_scroll_counts(read, listing)
    if scanned < len(allowlist):
        problems.append(f'scanned {scanned} gpui files, fewer than {len(allowlist)} allowlisted')
    if SCROLL_ATOM_PATH not in listing:
        problems.append(f'{SCROLL_ATOM_PATH} is missing')
    else:
        defined = [fn[0] for fn in functions(mask(read(SCROLL_ATOM_PATH)))]
        for name in SCROLL_ATOM_FUNCTIONS:
            if defined.count(name) != 1:
                problems.append(f'{SCROLL_ATOM_PATH}: {name} defined {defined.count(name)} times')
    for path, count in sorted(counts.items()):
        allowed = allowlist.get(path, 0)
        if count > allowed:
            problems.append(f'{path}: {count} bare {BARE_SCROLL_CALL} sites, allowlist {allowed}')
    for path, allowed in sorted(allowlist.items()):
        actual = counts.get(path, 0)
        if actual < allowed:
            problems.append(f'{path}: allowlist {allowed} exceeds {actual} actual, shrink it')
    return problems


def load_allowlist():
    return json.loads(ALLOWLIST_PATH.read_text())


def tree_reader(root):
    def listing():
        result = subprocess.run(['git', '-C', str(root), 'ls-files', 'crates'],
                                capture_output=True, text=True, check=True)
        return result.stdout.splitlines()
    return (lambda path: (Path(root) / path).read_text()), listing()


def rev_reader(root, rev):
    def read(path):
        return subprocess.run(['git', '-C', str(root), 'show', f'{rev}:{path}'],
                              capture_output=True, text=True, check=True).stdout
    result = subprocess.run(['git', '-C', str(root), 'ls-tree', '-r', '--name-only', rev, 'crates'],
                            capture_output=True, text=True, check=True)
    return read, result.stdout.splitlines()


def run_all(read, listing):
    return (check_key_bindings(read, listing)
            + check_capped_lookups(read, listing)
            + check_scroll_atoms(read, listing, load_allowlist()))


def main(argv):
    rev = argv[1] if len(argv) > 1 else None
    read, listing = rev_reader(ROOT, rev) if rev else tree_reader(ROOT)
    problems = run_all(read, listing)
    print('\n'.join(problems))
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
