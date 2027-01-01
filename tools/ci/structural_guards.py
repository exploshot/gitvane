#!/usr/bin/env python3
import collections
import json
import os
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sentence_constants import shown_constants

ROOT = Path(__file__).resolve().parents[2]
GPUI_SRC = 'crates/gitvane-gpui/src'
GPUI_ROOTS = ('crates/gitvane-gpui/src/', 'crates/gitvane-gpui/tests/')
REBIND_HELPER_PATH = 'crates/gitvane-gpui/src/shortcuts.rs'
REBIND_HELPER_NAME = 'rebind_keys'
CLEAR_BINDINGS_CALL = 'clear_key_bindings'
STORE_SRC = 'crates/store/src/'
LIST_LIMIT_CONSTANT = 'PULL_REQUEST_LIST_LIMIT'
LIST_PREFIX = 'list_'
SCROLL_ATOM_PATH = 'crates/gitvane-gpui/src/atoms/scroll_area.rs'
SCROLL_ATOM_FUNCTIONS = ('scroll_column', 'scrollbar_frame', 'scrollbar_frame_x', 'scroll_y', 'scroll_x', 'scroll_y_fit')
BARE_SCROLL_CALLS = ('overflow_y_scroll', 'overflow_x_scroll', 'overflow_scroll', 'track_scroll')
CAPPED_ALLOWLIST_PATH = Path(__file__).resolve().parent / 'capped_list_call_allowlist.json'
PAGE_SURFACE_ALLOWLIST_PATH = Path(__file__).resolve().parent / 'page_surface_allowlist.json'
PAGE_SURFACE_CALLS = ('absolute', 'panel_frame')
CONDITIONAL_ROW_ALLOWLIST_PATH = Path(__file__).resolve().parent / 'conditional_row_allowlist.json'
VIEWS_SRC = GPUI_SRC + '/views/'
COLUMN_START = re.compile(r'(?<![A-Za-z0-9_])(?:v_flex|flex_col)\(\)')
CHAIN_LINK = re.compile(r'\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?:::<[^()]*>)?\(')
CONDITIONAL_CHILD_CALLS = ('children', 'when', 'when_some')
EXPLANATION_ALLOWLIST_PATH = Path(__file__).resolve().parent / 'explanation_text_allowlist.json'
COPY_SRC = GPUI_SRC + '/copy/'
ENGLISH_FILES = ('crates/gitvane-gpui/locales/en/', 'crates/texts/locales/en/')
LANGUAGE_ITEM = re.compile(r'^([a-z][a-z0-9-]*) = ([^{\n]+)$', re.M)
CORE_SRC = 'crates/gitvane-core/src/'
EXPLANATION_LIMIT = 140
LANGUAGE_TEXT_ALLOWLIST_PATH = Path(__file__).resolve().parent / 'language_text_allowlist.json'
LANGUAGE_TEXT_LAYERS = tuple(f'{GPUI_SRC}/{layer}/' for layer in (
    'atoms', 'molecules', 'organisms', 'views', 'model', 'copy'))
LANGUAGE_TEXT_TOKEN = re.compile(
    r'//[^\n]*|/\*.*?\*/|b?r(?P<hashes>#*)"(?P<raw>.*?)"(?P=hashes)|(?P<byte>b?)"(?P<text>(?:[^"\\]|\\.)*)"'
    r"|'(?:\\.[^']*|[^\\'])'|(?P<open>[(\[{])|(?P<close>[)\]}])", re.S)
LOG_MACRO = re.compile(r'\b(?:trace|debug|info|warn|error|log|(?:debug_)?assert(?:_eq|_ne)?)!\s*$')
TEXT_PLACEHOLDER = re.compile(r'\{[^{}]*\}|\\u\{\w+\}|\\x..|\\.')
TEXT_WORD = re.compile(r'[A-Za-z]{2,}')
INFO_LINE_NAME = re.compile(r'ABOUT_\w+_(?:WHAT|CHANGE|DEFAULT)')
LOSS_WARNING_NAME = re.compile(r'DISCARD_\w+|\w+_ABORT_WARNING')
COPY_ITEM = re.compile(r'\b(?:const(?:\s+fn)?|static|fn)\s+(\w+)\s*[:(<]|"((?:[^"\\]|\\.)*)"', re.S)
LFS_FILTER_PATH = 'crates/engine/git/src/external_filter.rs'
LFS_HOOK_PATH = 'crates/engine/git/src/pre_push_hook.rs'
LFS_HOOK_SEARCH = 'hooks::hook_mentions(repo, environment, HookName::PrePush, &LFS_CALLS)'
LFS_PROGRAM_NAMES = {LFS_FILTER_PATH: 1, LFS_HOOK_PATH: 2}
LFS_PROGRAM_LITERAL = re.compile(r'"(?:[^"\n]*/)?git[- ]lfs(?=["\s])')
LFS_PROGRAM_CONSTANT = 'LFS_PROGRAM'
LFS_PROGRAM_COMPARISON = 'ends_with(LFS_PROGRAM)'
GV_TEXT_CRATES = ('shared-errors', 'gitvane-core', 'gitvane-gpui', 'engine/git',
                  'engine/jujutsu', 'engine/shared')
GV_COMMAND_TEXT = re.compile(r'\bgv(?: [a-z]|: )')
GV_TEXTS_LEFT = {
    'crates/engine/git/src/ref_write.rs': 1,
    'crates/engine/git/src/sequence_state.rs': 1,
    'crates/gitvane-gpui/locales/en/agent_channels.ftl': 3,
    'crates/gitvane-gpui/locales/en/agent_runs.ftl': 1,
    'crates/gitvane-gpui/locales/en/jobs.ftl': 1,
    'crates/gitvane-gpui/locales/en/about.ftl': 2,
    'crates/shared-errors/src/lib.rs': 4,
    'crates/shared-errors/src/team_document.rs': 3,
}
GIT_NAME = r'(?:[^"\n]*/)?git(?:-lfs)?'
GIT_STARTERS = r'(?:\bcommand\(|\bCommand(?:Builder)?::new\(|\bprogram:)\s*(?:OsStr::new\(\s*)?'
GIT_LITERAL_START = re.compile(GIT_STARTERS + '"(' + GIT_NAME + ')[" ]')
GIT_SCRIPT_START = re.compile(r'(?m)(?:^|[;&|(!]|\bcommand -v\b|\b(?:exec|if|elif|while|then|else|do)\b'
                              r'|\benv\b(?:[ \t]+(?:-[uCS][ \t]+\S+|-\S+|\w+=\S*))*)'
                              r'[ \t]*(?:/usr/(?:local/)?bin/)?git(?:-lfs)?[ \t]+\S')
GIT_PATH_VALUE = re.compile(r'(?:/|\{[^}]*\}/)(?:[^"\s]*/)?git(?:-lfs)?')
GIT_FILE_VALUE = re.compile(r'(?:[^\s]*/)?git(?:-lfs)?')
GIT_SHELL_VALUE = re.compile(r'(?:^|[;&|({`]|\$\(|\\n|\bexec\b|\bcommand -v\b|\bthen\b|\bdo\b)'
                             r'\s*(?:[^\s"\';|&=]*/)?git(?:-lfs)?(?=[\s;|&)\\]|$)')
GIT_SHELL_LINE = re.compile(r'\b(?:ba|da|z)?sh\s+-l?c\s.*\bgit(?:-lfs)?\b')
RUST_STRING = r'"((?:[^"\\]|\\.)*)"'
RUST_NAME = r'(?:\w+::)*(\w+)'
RUST_LITERAL = re.compile(r'"((?:[^"\\\n]|\\.)*)"')
RUST_CONSTANT = re.compile(r'\b(?:const|static)\s+(\w+)\s*:\s*&(?:\'static\s+)?str\s*=\s*(?:r#*)?'
                           + RUST_STRING)
RUST_BINDING = re.compile(r'\blet\s+(?:mut\s+)?(\w+)\s*(?::\s*&(?:\'static\s+)?str\s*)?=\s*'
                          + RUST_STRING + r'\s*;')
JOINED_ARGUMENT = re.compile(r'\.(?:join|push)\(\s*(?:' + RUST_STRING + '|' + RUST_NAME + r')\s*\)')
SHELL_FLAGS = ('-c', '-lc')
SHELL_ARGUMENT = r'\s*\)?\s*(?:,|\.arg\()\s*&?\s*(?:' + RUST_STRING + '|' + RUST_NAME + ')'
FORMER_NAMES_PATH = 'crates/providers/src/former_names.rs'
FORMER_NAME_PREFIX = 'com.gitvane'
PRIVATE_ID = re.compile(r'(?<![\w-])(?:NGG|ngg|GIT|CL)-(?:A-)?\d+')
PRIVATE_ID_ALLOWED = {('crates/engine/git/src/rebase.rs', 'NGG-' '50')}
PRIVATE_ID_SKIPPED = {'vendor', 'target', 'dist', 'node_modules', '__pycache__'}
GIT_START_EXEMPT = 'crates/test-support/'
GIT_START_ALLOWED = {
    ('crates/daemon/src/worker_catalog.rs', '/bin/git'):
        'the git of the guest image; it runs inside the agent microVM, never on the host',
}
PHONE_CATALOGUES = tuple(f'companion/ios/Shared/Texts/{name}.xcstrings'
                         for name in ('Localizable', 'InfoPlist'))
PHONE_PROJECT = 'companion/ios/GitVaneCompanion.xcodeproj/project.pbxproj'
PHONE_PERMISSION = re.compile(r'INFOPLIST_KEY_(\w+UsageDescription) = "((?:[^"\\]|\\.)*)";')
PHONE_LANGUAGES = ('en', 'de')
FORMAT_ARGUMENT = re.compile(r'%(?:\d+\$)?(?:lld|@|d)')
RAW_OPEN = re.compile(r'(?:br|cr|r)(#*)"')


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
        elif char in 'bcr' and RAW_OPEN.match(source, index) \
                and (index == 0 or not (source[index - 1].isalnum() or source[index - 1] == '_')):
            raw = RAW_OPEN.match(source, index)
            hashes = len(raw.group(1))
            opener = raw.end()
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


def rust_files(listing, prefixes):
    return [path for path in listing if path.endswith('.rs')
            and any(path.startswith(prefix) for prefix in prefixes)]


def check_key_bindings(read, listing):
    paths = rust_files(listing, GPUI_ROOTS)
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
    paths = rust_files(listing, (STORE_SRC,))
    table = []
    for path in paths:
        masked = mask(read(path))
        for name, _, open_, close in functions(masked):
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
    return {name for name in capped if name.startswith(LIST_PREFIX)}, len(paths)


def capped_call_counts(read, listing, capped):
    counts = {}
    for path in rust_files(listing, ('crates/',)):
        if path.startswith(STORE_SRC) or '/src/' not in path:
            continue
        masked = mask(read(path))
        found = sum(1 for name in capped for _ in call_sites(masked, name))
        if found:
            counts[path] = found
    return counts


def check_capped_lookups(read, listing, allowlist):
    capped, store_files = capped_list_functions(read, listing)
    problems = []
    if store_files < 1:
        problems.append('no store source files scanned')
    if not capped:
        problems.append(f'no store list_* function reaches {LIST_LIMIT_CONSTANT}')
    problems += ratchet(capped_call_counts(read, listing, capped), allowlist, 'capped list call')
    return problems


def ratchet(counts, allowlist, label):
    problems = []
    for path, count in sorted(counts.items()):
        allowed = allowlist.get(path, 0)
        if count > allowed:
            problems.append(f'{path}: {count} {label} sites, allowlist {allowed}')
    for path, allowed in sorted(allowlist.items()):
        actual = counts.get(path, 0)
        if actual < allowed:
            problems.append(f'{path}: allowlist {allowed} exceeds {actual} actual, shrink it')
    return problems


def scroll_sites(read, listing):
    bare = {}
    wrapped = 0
    referencing = 0
    scanned = 0
    for path in rust_files(listing, (GPUI_SRC + '/',)):
        if path == SCROLL_ATOM_PATH:
            continue
        scanned += 1
        masked = mask(read(path))
        found = sum(1 for call in BARE_SCROLL_CALLS for _ in call_sites(masked, call))
        if found:
            bare[path] = found
        sites = sum(1 for call in SCROLL_ATOM_FUNCTIONS for _ in call_sites(masked, call))
        wrapped += sites
        if any(re.search(r'(?<![A-Za-z0-9_])' + name + r'(?![A-Za-z0-9_])', masked)
               for name in SCROLL_ATOM_FUNCTIONS + ('ScrollRegion',)):
            referencing += 1
    return bare, wrapped, referencing, scanned


def check_scroll_atoms(read, listing):
    problems = []
    bare, wrapped, referencing, scanned = scroll_sites(read, listing)
    if SCROLL_ATOM_PATH not in listing:
        problems.append(f'{SCROLL_ATOM_PATH} is missing')
    else:
        defined = [fn[0] for fn in functions(mask(read(SCROLL_ATOM_PATH)))]
        for name in SCROLL_ATOM_FUNCTIONS:
            if defined.count(name) != 1:
                problems.append(f'{SCROLL_ATOM_PATH}: {name} defined {defined.count(name)} times')
    for path, count in sorted(bare.items()):
        problems.append(f'{path}: {count} bare scroll sites, route them through {SCROLL_ATOM_PATH}')
    if referencing == 0 or wrapped < referencing:
        problems.append(f'{wrapped} wrapped scroll sites in {referencing} files of {scanned} scanned, expected at least one per referencing file')
    return problems


def page_surface_counts(read, listing):
    counts = {}
    for path in rust_files(listing, (GPUI_SRC + '/',)):
        masked = mask(read(path))
        found = sum(1 for call in PAGE_SURFACE_CALLS for _ in call_sites(masked, call))
        if found:
            counts[path] = found
    return counts


def check_page_surfaces(read, listing, allowlist):
    counts = page_surface_counts(read, listing)
    problems = [] if counts else ['no positioned surface found, the scan sees nothing']
    hint = 'positioned or panel surface (use a modal or a reserved place)'
    return problems + ratchet(counts, allowlist, hint)


def chain_calls(masked, position):
    calls = []
    while link := CHAIN_LINK.match(masked, position):
        depth, position = 1, link.end()
        while depth and position < len(masked):
            depth += {'(': 1, ')': -1}.get(masked[position], 0)
            position += 1
        calls.append(link.group(1))
    return calls


def conditional_row_counts(read, listing):
    counts, columns = {}, 0
    for path in rust_files(listing, (VIEWS_SRC,)):
        masked = mask(read(path))
        found = 0
        for start in COLUMN_START.finditer(masked):
            columns += 1
            calls = chain_calls(masked, start.end())
            last = max((index for index, name in enumerate(calls) if name == 'child'), default=0)
            found += sum(1 for name in calls[:last] if name in CONDITIONAL_CHILD_CALLS)
        if found:
            counts[path] = found
    return counts, columns


def check_conditional_rows(read, listing, allowlist):
    counts, columns = conditional_row_counts(read, listing)
    problems = [] if columns else ['no view column found, the scan sees nothing']
    hint = 'conditional row above view content (reserve its place or use a modal)'
    return problems + ratchet(counts, allowlist, hint)


def check_lfs_program(read, listing):
    paths = [path for path in rust_files(listing, ('crates/',)) if '/src/' in path]
    problems = []
    for path in paths:
        expected = LFS_PROGRAM_NAMES.get(path, 0)
        found = len(LFS_PROGRAM_LITERAL.findall(read(path)))
        if found != expected:
            problems.append(f'{path}: names the git-lfs program {found} times, expected {expected}')
    if LFS_HOOK_PATH in paths:
        source = read(LFS_HOOK_PATH)
        if source.count('LFS_CALLS') != 2 or source.count(LFS_HOOK_SEARCH) != 1:
            problems.append(f'{LFS_HOOK_PATH}: LFS_CALLS may only be searched for in the text of a hook')
    if LFS_FILTER_PATH not in paths:
        problems.append(f'{LFS_FILTER_PATH} is missing')
    else:
        source = read(LFS_FILTER_PATH)
        uses = source.count(LFS_PROGRAM_CONSTANT)
        if uses != 2 or source.count(LFS_PROGRAM_COMPARISON) != 1:
            problems.append(f'{LFS_FILTER_PATH}: {LFS_PROGRAM_CONSTANT} may only be compared with a configured command')
    return problems


def check_gv_texts(read, listing):
    problems, counts = [], {}
    for name in GV_TEXT_CRATES:
        paths = rust_files(listing, (f'crates/{name}/src/',))
        if not paths:
            problems.append(f'{name}: no source files to check for gv command texts')
        counts.update({path: len(GV_COMMAND_TEXT.findall(read(path))) for path in paths})
    counts.update({path: len(GV_COMMAND_TEXT.findall(read(path))) for path in english_files(listing)})
    for path in sorted(counts.keys() | GV_TEXTS_LEFT.keys()):
        count, expected = counts.get(path, 0), GV_TEXTS_LEFT.get(path, 0)
        if count != expected:
            problems.append(f'{path}: {count} texts name a gv command, expected {expected}; '
                            'the error carries the reason and gv adds its command')
    return problems


def english_files(listing):
    return [path for path in listing if path.startswith(ENGLISH_FILES) and path.endswith('.ftl')]


def named_texts(read, paths):
    for path in paths:
        if path.endswith('.ftl'):
            for key, text in LANGUAGE_ITEM.findall(read(path)):
                yield key.upper().replace('-', '_'), text
            continue
        name = None
        for match in COPY_ITEM.finditer(read(path)):
            if match.group(1):
                name = match.group(1)
            else:
                yield name or '', re.sub(r'\\\n\s*', '', match.group(2))


SETTING_TEXTS = COPY_SRC + 'about.rs'
UNEXPLAINED_ROW = re.compile(r'\b(labeled_input|select_row|radio_row|action_row)\(')
SETTING_BUILDER = re.compile(r'\b(setting_row_frame|settings_row_frame|settings_group|settings_page)\(')
SETTING_LAYERS = tuple(f'{GPUI_SRC}/{layer}/' for layer in ('organisms', 'views'))
SETTING_SHAPES = tuple(f'{GPUI_SRC}/{path}.rs' for path in (
    'molecules/settings_row_frame', 'molecules/settings_group', 'organisms/settings_shell'))
ROW_SENTENCE = re.compile(r'\b(help|description)\b')


CORE_SENTENCES = ('crates/texts/locales/core/en/core.ftl', 'crates/texts/locales/core/en/common.ftl')


def check_explanation_texts(read, listing, allowlist):
    app = '\n'.join(read(path) for path in rust_files(listing, (GPUI_SRC + '/',)))
    used = set(re.findall(r'\b[A-Z][A-Z0-9_]+\b', app))
    shown = [path for path in rust_files(listing, (COPY_SRC,)) if path != SETTING_TEXTS]
    shown += english_files(listing)
    own = list(named_texts(read, shown))
    core = [(name, text) for name, text in named_texts(read, rust_files(listing, (CORE_SRC,)) + [p for p in listing if p in CORE_SENTENCES])
            if name in used]
    if not own or not core:
        return ['explanation texts: none found in the app copy or in gitvane-core']
    long_texts = {name: len(text) for name, text in own + core
                  if len(text) > EXPLANATION_LIMIT and not LOSS_WARNING_NAME.fullmatch(name)
                  and not INFO_LINE_NAME.fullmatch(name)}
    problems = [f'{name}: a text of {length} characters stands permanently; shorten it or move '
                f'it behind an info hint ({EXPLANATION_LIMIT} at most)'
                for name, length in sorted(long_texts.items()) if name not in allowlist]
    return problems + [f'{name}: allowed as a long text but none is; remove the entry'
                       for name in sorted(allowlist.keys() - long_texts.keys())]


def check_setting_info(read, listing):
    sources = {path: read(path) for path in rust_files(listing, SETTING_LAYERS)}
    present = {path: text for path, text in sources.items()
               if SETTING_BUILDER.search(text) or f'{GPUI_SRC}/views/settings' in path}
    if not present:
        return ['setting info: no settings source found']
    problems = [f'{path}: {match} builds a setting without an info text; use the explained row'
                for path, text in present.items() for match in UNEXPLAINED_ROW.findall(text)]
    shapes = [path for path in SETTING_SHAPES if path in listing]
    if len(shapes) != len(SETTING_SHAPES):
        problems.append('setting info: a shared settings row source is missing')
    problems += [f'{path}: a settings row renders no sentence; put it into its info text'
                 for path in shapes if ROW_SENTENCE.search(read(path))]
    texts = read(SETTING_TEXTS)
    return problems + ([f'{SETTING_TEXTS}: an empty info text'] if '""' in texts else [])


SETTING_SURFACES = tuple(f'{GPUI_SRC}/{path}' for path in (
    'views/settings', 'organisms/account_connect.rs', 'organisms/ai_help.rs',
    'organisms/app_update.rs', 'organisms/automatic_review_settings.rs',
    'organisms/gitvane_account.rs', 'organisms/repository_access.rs',
    'organisms/repository_rules.rs', 'organisms/repository_servers.rs',
    'organisms/repository_settings.rs', 'organisms/setting_row.rs',
    'organisms/settings_', 'organisms/space_settings.rs', 'model/companion.rs',
    'model/engine.rs', 'model/managed.rs', 'model/repository_settings.rs',
    'molecules/derivation_editor.rs', 'molecules/device_code_panel.rs',
    'molecules/ecosystem_editor.rs', 'molecules/managed_row.rs', 'molecules/radio_row.rs',
    'molecules/settings_', 'molecules/shortcut_editor.rs',
    'molecules/syntax_colors_editor.rs'))
SENTENCE = re.compile(r'[\w)}]\.$')
DIALOG_OR_ERROR = re.compile(r'\w+_(?:ABOUT|WARNING|FAILED)|UPDATE_(?:BLOCKED|HOW)_\w+')
SENTENCES_SHOWN = frozenset((
    'ACCOUNT_INVITE_ONLY', 'COMPANION_CONFIRM_HINT', 'COMPANION_SCAN_HINT',
    'REPO_SETTINGS_TARGET_VANISHED', 'RULE_PLACEHOLDER', 'UPDATE_UNSIGNED_NOTE',
    'ai_help_search_lines', 'settings_kept_as', 'space_step'))


def check_setting_sentences(read, listing):
    copies = [path for path in rust_files(listing, (COPY_SRC,)) if path != SETTING_TEXTS]
    copies += english_files(listing)
    sentences = {name for name, text in named_texts(read, copies) if SENTENCE.search(text)}
    surfaces = rust_files(listing, SETTING_SURFACES)
    if not sentences or not surfaces:
        return ['setting sentences: no copy sentence or settings source found']
    shown = {(path, name) for path in surfaces
             for name in re.findall(r'\bcopy::(\w+)', read(path))}
    return [f'{path}: copy::{name} draws a sentence on a settings page; show a short state '
            'and put the sentence into the info text'
            for path, name in sorted(shown)
            if name in sentences and name not in SENTENCES_SHOWN
            and not DIALOG_OR_ERROR.fullmatch(name)]


def word_literals(source):
    logged, count = [], 0
    for match in LANGUAGE_TEXT_TOKEN.finditer(source):
        quiet = bool(logged and logged[-1])
        if match['open']:
            start = max(match.start() - 24, 0)
            logged.append(quiet or bool(LOG_MACRO.search(source[start:match.start()])))
        elif match['close']:
            if logged:
                logged.pop()
        elif not quiet and not match['byte']:
            text = match['raw'] if match['raw'] is not None else match['text']
            count += bool(text and TEXT_WORD.search(TEXT_PLACEHOLDER.sub(' ', text)))
    return count


def check_language_texts(read, listing, allowlist):
    paths = rust_files(listing, LANGUAGE_TEXT_LAYERS)
    if not paths:
        return ['language texts: no sources found']
    counts = {path: word_literals(read(path)) for path in paths}
    return [f'{path}: {counts.get(path, 0)} word literals, {allowlist.get(path, 0)} allowed; a text '
            'for people goes into the language files, and the list only gets shorter'
            for path in sorted(counts.keys() | allowlist.keys())
            if counts.get(path, 0) != allowlist.get(path, 0)]


def phone_units(localization):
    cases = localization.get('variations', {}).get('plural', {'': localization})
    return {case: unit.get('stringUnit', {}) for case, unit in cases.items()}


def check_phone_texts(read):
    problems = []
    english = {}
    for path in PHONE_CATALOGUES:
        strings = json.loads(read(path))['strings']
        if not strings:
            problems.append(f'{path}: no texts found')
        for key, entry in strings.items():
            units = {language: phone_units(entry['localizations'].get(language, {}))
                     for language in PHONE_LANGUAGES}
            arguments = {language: {case: sorted(FORMAT_ARGUMENT.findall(unit.get('value', '')))
                                    for case, unit in cases.items()}
                         for language, cases in units.items()}
            missing = [language for language, cases in units.items()
                       if any(unit.get('state') != 'translated' or not unit.get('value')
                              for unit in cases.values())]
            problems += [f'{path}: {key} has no {language} text' for language in missing]
            if not missing and arguments['de'] != arguments['en']:
                problems.append(f'{path}: {key} differs in plural cases or arguments')
            english[key] = units['en'].get('', {}).get('value')
    permissions = PHONE_PERMISSION.findall(read(PHONE_PROJECT))
    if not permissions:
        problems.append(f'{PHONE_PROJECT}: no permission sentences found')
    return problems + sorted({f'{key}: the permission sentence differs from InfoPlist.xcstrings'
                              for key, text in permissions if english.get(key) != text})


def load_allowlist(path):
    return json.loads(path.read_text())


def tree_reader(root):
    root = Path(root)
    listing = sorted(path.relative_to(root).as_posix() for suffix in ('*.rs', '*.sh', '*.ftl')
                     for path in (root / 'crates').rglob(suffix))
    return (lambda path: (root / path).read_text()), listing


def text_reader(root):
    listing = [Path(folder, name).relative_to(root).as_posix() for folder, folders, names in os.walk(root)
               if not folders.__setitem__(slice(None), [f for f in folders if f == '.github' or f[0] != '.' and f not in PRIVATE_ID_SKIPPED])
               for name in names if name[0] != '.' and not Path(folder, name).is_symlink()]
    return (lambda path: (root / path).read_text(errors='replace')), listing


def check_private_ids(read, listing):
    return ([] if listing else ['no files to check for private ids']) + [
        f'{path}: {found} is a private id (say the reason in plain words)' for path in listing
        for found in PRIVATE_ID.findall(read(path)) if (path, found) not in PRIVATE_ID_ALLOWED]


def git_starts_in_rust(source, constants):
    found = GIT_LITERAL_START.findall(source)
    for name, value in constants.items():
        if GIT_FILE_VALUE.fullmatch(value):
            found += [value for _ in re.finditer(GIT_STARTERS + r'&?(?:\w+::)*' + name + r'\b', source)]
    for value in RUST_LITERAL.findall(source):
        if GIT_PATH_VALUE.fullmatch(value) or GIT_SHELL_LINE.search(value):
            found.append(value)
    for literal, name in JOINED_ARGUMENT.findall(source):
        value = constants.get(name, '') if name else literal
        if GIT_FILE_VALUE.fullmatch(value):
            found.append(value)
    flags = ['"' + flag + '"' for flag in SHELL_FLAGS]
    flags += [r'\b' + name + r'\b' for name, value in constants.items() if value in SHELL_FLAGS]
    for flag in flags:
        for literal, name in re.findall('(?:' + flag + ')' + SHELL_ARGUMENT, source):
            value = constants.get(name, '') if name else literal
            if GIT_SHELL_VALUE.search(value):
                found.append(value)
    return found


def check_former_names(read, listing):
    paths = [path for path in listing if path.endswith(('.rs', '.sh'))]
    problems = [] if paths else ['no sources to check for former names']
    return problems + [f'{path}: {FORMER_NAME_PREFIX} belongs in {FORMER_NAMES_PATH} only'
                       for path in paths
                       if path != FORMER_NAMES_PATH and FORMER_NAME_PREFIX in read(path)]


def check_git_starts(read, listing):
    paths = [path for path in listing if '/src/' in path and path.endswith(('.rs', '.sh'))
             and not path.startswith(GIT_START_EXEMPT)]
    problems = [] if paths else ['no sources to check for started git programs']
    sources = {path: read(path) for path in paths}
    constants = {}
    for path, source in sources.items():
        if path.endswith('.rs'):
            constants.setdefault(path.split('/src/')[0], {}).update(RUST_CONSTANT.findall(source))
    for path, source in sources.items():
        if path.endswith('.sh'):
            found = [match.group(0).strip() for match in GIT_SCRIPT_START.finditer(source)]
        else:
            names = constants.get(path.split('/src/')[0], {}) | dict(RUST_BINDING.findall(source))
            found = git_starts_in_rust(source, names)
        allowed = {text for allowed_path, text in GIT_START_ALLOWED if allowed_path == path}
        problems += [f'{path}: starts git or git-lfs ({text}); GitVane uses its own libraries'
                     for text in sorted(set(found) - allowed)]
        problems += [f'{path}: the allowed git start {text} is gone; drop it from the list'
                     for text in sorted(allowed - set(found))]
    return problems


def rev_reader(root, rev):
    def read(path):
        return subprocess.run(['git', '-C', str(root), 'show', f'{rev}:{path}'],
                              capture_output=True, text=True, check=True).stdout
    result = subprocess.run(['git', '-C', str(root), 'ls-tree', '-r', '--name-only', rev, 'crates'],
                            capture_output=True, text=True, check=True)
    return read, result.stdout.splitlines()


def check_sentence_constants(read, listing):
    return [f'{path}: {match.group(3)} is a sentence a person reads; it belongs into the language files'
            for _, path, match, _ in shown_constants(read, listing)]


def run_all(read, listing):
    return (check_key_bindings(read, listing)
            + check_former_names(read, listing)
            + check_phone_texts(read)
            + check_capped_lookups(read, listing, load_allowlist(CAPPED_ALLOWLIST_PATH))
            + check_scroll_atoms(read, listing)
            + check_page_surfaces(read, listing, load_allowlist(PAGE_SURFACE_ALLOWLIST_PATH))
            + check_conditional_rows(read, listing, load_allowlist(CONDITIONAL_ROW_ALLOWLIST_PATH))
            + check_lfs_program(read, listing)
            + check_git_starts(read, listing)
            + check_gv_texts(read, listing)
            + check_sentence_constants(read, listing)
            + check_setting_info(read, listing)
            + check_setting_sentences(read, listing)
            + check_explanation_texts(read, listing, load_allowlist(EXPLANATION_ALLOWLIST_PATH))
            + check_language_texts(read, listing, load_allowlist(LANGUAGE_TEXT_ALLOWLIST_PATH)))


def main(argv):
    rev = argv[1] if len(argv) > 1 else None
    read, listing = rev_reader(ROOT, rev) if rev else tree_reader(ROOT)
    problems = run_all(read, listing) + ([] if rev else check_private_ids(*text_reader(ROOT)))
    print('\n'.join(problems))
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
