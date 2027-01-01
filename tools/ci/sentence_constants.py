import collections
import re

CONSTANT = re.compile(r'^([ \t]*)(pub(?:\([^)]*\))? )?const ([A-Z0-9_]+): &(?:\'static )?str =\s*'
                      r'"((?:[^"\\]|\\.)*)";\n', re.M)
SENTENCE = re.compile(r'[A-Z]?[a-z]+[ ,]')
SHORTEST_SENTENCE = 9
MODEL_NAME = re.compile(r'PROMPT|INSTRUCTION|GUIDANCE|SYSTEM_|_TOOL_DESCRIPTION|PR_BODY|COMMIT_MESSAGE|_TRAILER')
HELP_NAME = re.compile(r'_(?:ABOUT|HELP|LONG_ABOUT)\b|_(?:ABOUT|HELP)_|^HELP_|^ABOUT_')
HELP_ARGUMENT = re.compile(r'\b(?:about|help|long_about)\s*[=(]\s*([A-Z0-9_]+)\b')
BARE_FIELD = (r'(?:Validation|ReviewHeadChanged|ProviderResponseOversized|HistoryPurgeRefused)\s*\{\s*reason'
              r'|(?:RemoteConnection|RemoteCall|RemoteTransport)\s*\{[^{}]*?message|RecordNotFound\s*\{[^{}]*?detail')
FUNCTION = re.compile(r'\bfn (\w+)(?:<[^>]*>)?\(([^)]*)\)\s*(?:->\s*[\w:<>, ()\'&]+)?\s*'
                      r'\{([^{}]*(?:\{[^{}]*(?:\{[^{}]*\})?[^{}]*\}[^{}]*)?)\}')
def value_of(literal):
    text = re.sub(r'\\\n\s*', '', literal)
    text = re.sub(r'\\u\{([0-9a-fA-F]+)\}', lambda found: chr(int(found.group(1), 16)), text)
    escapes = {'n': '\n', 't': '\t', 'r': '\r', '0': '\0'}
    return re.sub(r'\\(.)', lambda found: escapes.get(found.group(1), found.group(1)), text)


def crate_of(path):
    return path.split('/src/')[0]


def sources(read, listing):
    crates = collections.defaultdict(dict)
    for path in listing:
        if path.endswith('.rs') and path.startswith('crates/') and '/src/' in path and '/tests/' not in path:
            crates[crate_of(path)][path] = read(path)
    return crates


def sentences(files):
    for path, text in files.items():
        for found in CONSTANT.finditer(text):
            value = value_of(found.group(4))
            if ' ' in value.strip() and SENTENCE.match(value) and len(value) >= SHORTEST_SENTENCE:
                yield path, found, value


def bare_helpers(files):
    helpers = set()
    for text in files.values():
        if not re.search(BARE_FIELD, text):
            continue
        for name, parameters, body in FUNCTION.findall(text):
            made = re.search(r'(?:%s)\b\s*(?::\s*([^,}]*))?' % BARE_FIELD, body)
            if not made:
                continue
            value = (made.group(1) or 'reason').strip()
            for parameter in re.findall(r'(\w+)\s*:', parameters):
                if (re.match(r'%s\b(\.(into|to_owned|to_string)\(\))?$' % parameter, value)
                        or re.search(r'(to_owned|to_string|from|into)\(%s\)' % parameter, value)):
                    helpers.add(name)
    return helpers


def shown_names(crate, files, names):
    text = '\n'.join(files.values())
    alternatives = '|'.join(sorted(names, key=len, reverse=True))
    shown = set(re.findall(r'(?:%s)\b\s*:\s*(?:String::from\()?\s*(?:[a-z_]+::)*(?<!copy::)(%s)\b'
                           % (BARE_FIELD, alternatives), text))
    helpers = bare_helpers(files)
    if helpers:
        shown |= set(re.findall(r'\b(?:%s)\(\s*(?:[a-z_]+::)*(?<!copy::)(%s)\b'
                                % ('|'.join(sorted(helpers, key=len, reverse=True)), alternatives), text))
    shown = {name for name in shown if not MODEL_NAME.search(name)}
    if crate.endswith('/cli'):
        clap = set(HELP_ARGUMENT.findall(text))
        shown = {name for name in shown if not (HELP_NAME.search(name) or name in clap)}
    if crate.endswith('/agent-mcp'):
        shown = {name for name in shown if 'DESCRIPTION' not in name}
    return shown


def shown_constants(read, listing):
    for crate, files in sorted(sources(read, listing).items()):
        found = list(sentences(files))
        if not found:
            continue
        shown = shown_names(crate, files, {match.group(3) for _, match, _ in found})
        yield from ((crate, path, match, value) for path, match, value in found if match.group(3) in shown)
