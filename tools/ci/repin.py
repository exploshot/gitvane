import argparse
import ast
import hashlib
import importlib.util
import tomllib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LANE_PATH = ROOT / 'tools/ci/lane_population.py'
CI_TARGETS_PATH = ROOT / 'ci/tests/test_consolidated_integration_targets.py'
LANE_TEST_PATH = ROOT / 'tools/ci/tests/test_lane_population.py'
AARCH64_AGENT_PACKAGE = 'agents'
AARCH64_LINUX_TRIPLE = 'aarch64-unknown-linux-gnu'
AARCH64_AGENT_COUNT_PIN = 'AARCH64_LINUX_AGENT_TEST_COUNT'
AARCH64_AGENT_DIGEST_PIN = 'AARCH64_LINUX_AGENT_NAME_DIGEST'
AARCH64_LANE_COUNT_PIN = 'AARCH64_LINUX_CONSOLIDATED_TESTS'
AARCH64_LANE_DIGEST_PIN = 'AARCH64_LINUX_NAME_DIGESTS'
TOKEN = re.compile(r'\s+|//[^\n]*|/\*|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\\n])\'|[A-Za-z_][A-Za-z_0-9]*|[0-9]+|.', re.S)
RAW_STRING_START = re.compile(r'(?:br|rb|r)(#*)"')
ATTRIBUTE_START = ('#', '[')
TEST_ATTRIBUTES = (('test',), ('tokio', ':', ':', 'test'), ('gpui', ':', ':', 'test'))
DEFAULT_PLATFORM = {'target_os': 'linux', 'target_env': 'gnu', 'target_arch': 'x86_64'}
UNIX_OPERATING_SYSTEMS = ('linux', 'macos')
TRIPLE_FIELDS = 4
APPLE_TRIPLE_FIELDS = 3
TRIPLE_ARCH = 0
TRIPLE_OS = 2
TRIPLE_ENV = 3
APPLE_OS = 'darwin'
platform = dict(DEFAULT_PLATFORM)
PIN_NAMES = ('CONSOLIDATED_TESTS', 'MACOS_CONSOLIDATED_TESTS', 'ADDITIONAL_TESTS', 'FEATURE_TESTS', 'MACOS_FEATURE_TESTS', 'EXPECTED_NAME_DIGESTS', 'MACOS_NAME_DIGESTS', 'FILTERED_TESTS', 'TOOLS_CI_TEST_COUNT', 'TOOLS_CI_TEST_DIGEST', 'RESTORED_COMMIT_ROW_TESTS')
REQUIRED_ADDITIONAL_TARGETS = (
    ('gitvane-core', 'review_analysis'),
    ('review-analysis', 'ordering'),
    ('agents', 'conflict_delivery'),
    ('store', 'owned_remote_data'),
    ('gitvane-gpui', 'pull_request_card'),
    ('gitvane-gpui', 'window_placement'),
    ('gitvane-gpui', 'no_inline_banners'),
    ('gitvane-gpui', 'splitter_paint'),
)


def tokens(source):
    result = []
    index = 0
    while index < len(source):
        raw = RAW_STRING_START.match(source, index)
        if raw is not None:
            closing = source.find('"' + raw.group(1), raw.end())
            if closing < 0:
                raise ValueError('unterminated Rust raw string')
            end = closing + 1 + len(raw.group(1))
            result.append(source[index:end])
            index = end
            continue
        match = TOKEN.match(source, index)
        if match is None:
            raise ValueError('invalid Rust token')
        value = match.group()
        index = match.end()
        if value == '/*':
            depth = 1
            while depth:
                opening = source.find('/*', index)
                closing = source.find('*/', index)
                if closing < 0:
                    raise ValueError('unterminated Rust comment')
                if 0 <= opening < closing:
                    depth += 1
                    index = opening + 2
                else:
                    depth -= 1
                    index = closing + 2
        elif not value.isspace() and not value.startswith('//'):
            result.append(value)
    return result


def balanced(items, start, opening, closing):
    if items[start] != opening:
        raise ValueError(f'expected {opening}')
    depth = 1
    index = start + 1
    while depth and index < len(items):
        if items[index] == opening:
            depth += 1
        elif items[index] == closing:
            depth -= 1
        index += 1
    if depth:
        raise ValueError(f'unclosed {opening}')
    return items[start + 1:index - 1], index


def attributes(items, index):
    found = []
    while items[index:index + 2] == list(ATTRIBUTE_START):
        attribute, index = balanced(items, index + 1, '[', ']')
        found.append(attribute)
    return found, index


def attribute_arguments(items):
    parts = []
    start = 0
    depth = 0
    for index, item in enumerate(items):
        if item in ('(', '[', '{'):
            depth += 1
        elif item in (')', ']', '}'):
            depth -= 1
        elif item == ',' and depth == 0:
            parts.append(items[start:index])
            start = index + 1
    if start < len(items):
        parts.append(items[start:])
    return parts


def cfg_value(items, feature):
    if not items:
        raise ValueError('empty cfg expression')
    if items[0] in ('any', 'all', 'not') and len(items) > 1 and items[1] == '(':
        inner, end = balanced(items, 1, '(', ')')
        if end != len(items):
            raise ValueError('invalid cfg expression')
        values = [cfg_value(part, feature) for part in attribute_arguments(inner)]
        if items[0] == 'any':
            return any(values)
        if items[0] == 'all':
            return all(values)
        if len(values) != 1:
            raise ValueError('not cfg requires one expression')
        return not values[0]
    if items == ['test']:
        return True
    if items == ['unix']:
        return platform['target_os'] in UNIX_OPERATING_SYSTEMS
    if items == ['debug_assertions']:
        return True
    if items == ['windows']:
        return False
    if items[:2] == ['target_os', '='] and len(items) == 3:
        return ast.literal_eval(items[2]) == platform['target_os']
    if items[:2] == ['target_env', '='] and len(items) == 3:
        return ast.literal_eval(items[2]) == platform['target_env']
    if items[:2] == ['target_arch', '='] and len(items) == 3:
        return ast.literal_eval(items[2]) == platform['target_arch']
    if items[:2] == ['feature', '='] and len(items) == 3:
        return ast.literal_eval(items[2]) in (feature or ())
    raise ValueError(f'unsupported cfg expression: {items}')


def enabled(attributes_, feature):
    for attribute in attributes_:
        if attribute[:2] == ['cfg', '(']:
            inner, end = balanced(attribute, 1, '(', ')')
            if end != len(attribute) or not cfg_value(inner, feature):
                return False
    return True


def effective_attributes(attributes_, feature):
    result = []
    for attribute in attributes_:
        if attribute[:2] == ['cfg_attr', '(']:
            inner, end = balanced(attribute, 1, '(', ')')
            if end != len(attribute):
                raise ValueError('invalid cfg_attr expression')
            parts = attribute_arguments(inner)
            if len(parts) < 2:
                raise ValueError('cfg_attr requires a condition and attribute')
            if cfg_value(parts[0], feature):
                result.extend(effective_attributes(parts[1:], feature))
        else:
            result.append(attribute)
    return result


def test_attribute(attributes_):
    return any(tuple(attribute[:len(prefix)]) == prefix for attribute in attributes_ for prefix in TEST_ATTRIBUTES)


def triple_platform(triple):
    fields = triple.split('-')
    if len(fields) == APPLE_TRIPLE_FIELDS and fields[TRIPLE_OS] == APPLE_OS:
        return {'target_os': 'macos', 'target_env': '', 'target_arch': fields[TRIPLE_ARCH]}
    if len(fields) != TRIPLE_FIELDS:
        raise ValueError(f'unsupported target triple: {triple}')
    return {'target_os': fields[TRIPLE_OS], 'target_env': fields[TRIPLE_ENV], 'target_arch': fields[TRIPLE_ARCH]}


def target_tests(path, triple, feature=None):
    global platform
    previous = platform
    platform = triple_platform(triple)
    try:
        return source_tests(Path(path), feature)
    finally:
        platform = previous


def source_tests(path, feature=None, prefix='', visited=None):
    if visited is None:
        visited = set()
    identity = (path.resolve(), prefix)
    if identity in visited:
        raise ValueError(f'repeated test source: {path}')
    visited.add(identity)
    items = tokens(path.read_text())
    try:
        return parse_items(items, path, feature, prefix, visited)
    except ValueError as error:
        raise ValueError(f'{path}: {error}') from error


def parse_items(items, path, feature, prefix, visited):
    names = []
    index = 0
    while index < len(items):
        if items[index:index + 3] == ['#', '!', '[']:
            inner, index = balanced(items, index + 2, '[', ']')
            if inner[:2] == ['cfg', '('] and not enabled([inner], feature):
                return []
            continue
        attrs, start = attributes(items, index)
        attrs = effective_attributes(attrs, feature)
        if not enabled(attrs, feature):
            index = skip_item(items, start)
            continue
        cursor = start
        if cursor < len(items) and items[cursor] == 'pub':
            cursor += 1
            if cursor < len(items) and items[cursor] == '(':
                _, cursor = balanced(items, cursor, '(', ')')
        while cursor < len(items) and items[cursor] in ('async', 'unsafe', 'extern', 'const'):
            cursor += 1
        if cursor + 1 < len(items) and items[cursor] == 'fn':
            if test_attribute(attrs):
                names.append(prefix + items[cursor + 1])
            index = skip_item(items, cursor)
            continue
        if cursor + 1 < len(items) and items[cursor] == 'mod':
            name = items[cursor + 1]
            after = cursor + 2
            if after < len(items) and items[after] == '{':
                body, index = balanced(items, after, '{', '}')
                names.extend(parse_items(body, path, feature, prefix + name + '::', visited))
                continue
            if after < len(items) and items[after] == ';':
                paths = [attribute[2] for attribute in attrs if attribute[:2] == ['path', '='] and len(attribute) == 3]
                relative = ast.literal_eval(paths[0]) if paths else f'{name}.rs'
                source = path.parent / relative
                if not paths and not source.is_file():
                    source = path.parent / name / 'mod.rs'
                if not source.is_file():
                    raise ValueError(f'module source missing: {source}')
                names.extend(source_tests(source, feature, prefix + name + '::', visited))
                index = after + 1
                continue
        if items[start:start + 2] == ['include', '!']:
            invocation, _ = balanced(items, start + 2, '(', ')')
            strings = [value for value in invocation if value.startswith('"')]
            relative = next((ast.literal_eval(value) for value in strings if value.startswith('"/tests/unit/')), None)
            if relative is not None:
                crate = next(parent for parent in path.parents if (parent / 'Cargo.toml').is_file())
                names.extend(source_tests(crate / relative.lstrip('/'), feature, prefix, visited))
            index = skip_item(items, start)
            continue
        index = skip_item(items, start)
    return names


def skip_item(items, index):
    while index < len(items):
        value = items[index]
        if value == ';':
            return index + 1
        if value == '{':
            _, end = balanced(items, index, '{', '}')
            return end
        if value == '(':
            _, index = balanced(items, index, '(', ')')
        elif value == '[':
            _, index = balanced(items, index, '[', ']')
        else:
            index += 1
    return index


def digest(names, package, added=()):
    added = set(added)
    baseline = (
        name for name in names
        if name not in added
        and (package != 'git-engine' or not name.startswith('commit_row_actions::'))
    )
    basenames = sorted(name.rsplit('::', 1)[-1] for name in baseline)
    if not basenames:
        raise ValueError(f'{package}: empty digest population')
    return hashlib.sha256('\n'.join(basenames).encode()).hexdigest()


def dev_features(crate):
    manifest = tomllib.loads((crate / 'Cargo.toml').read_text())
    package = manifest['package']['name']
    dependency = manifest.get('dev-dependencies', {}).get(package, {})
    return set(dependency.get('features', ()))


def consolidated_inputs(package, target):
    if package == 'gitvane-cli':
        crate = ROOT / 'crates/cli'
    else:
        crate = ROOT / 'crates' / package
    if package in ('gitvane-core', 'shared-errors'):
        source = crate / 'tests' / (f'{target}.rs' if package == 'gitvane-core' else 'main.rs')
    else:
        directory = {'gitvane-cli': 'cli', 'agent-mcp': 'agent-mcp'}.get(package, package)
        source = crate / 'tests' / directory / 'main.rs'
    return source, dev_features(crate)


def populate(lane):
    consolidated = {}
    macos_consolidated = {}
    additional = []
    digests = {}
    macos_digests = {}
    all_names = {}
    for package, (target, _) in lane.CONSOLIDATED_TESTS.items():
        source, features = consolidated_inputs(package, target)
        names = source_tests(source, features)
        if not names:
            raise ValueError(f'{package}: empty population')
        if len(set(names)) != len(names):
            raise ValueError(f'{package}: duplicate test names')
        consolidated[package] = (target, len(names))
        digests[package] = digest(names, package, lane.ADDED_TEST_NAMES.get(package, ()))
        all_names[package] = names
        macos_names = target_tests(source, 'aarch64-apple-darwin', features)
        if not macos_names or len(set(macos_names)) != len(macos_names):
            raise ValueError(f'{package}/macos: empty or duplicate test names')
        if sorted(macos_names) != sorted(names):
            macos_consolidated[package] = len(macos_names)
            macos_digests[package] = digest(
                macos_names, package, lane.ADDED_TEST_NAMES.get(package, ()))
    for package, target, _ in lane.ADDITIONAL_TESTS:
        names = source_tests(additional_source(package, target))
        if not names:
            raise ValueError(f'{package}/{target}: empty population')
        if len(set(names)) != len(names):
            raise ValueError(f'{package}/{target}: duplicate test names')
        additional.append((package, target, len(names)))
        digests[f'{package}/{target}'] = digest(names, package)
    package, target, feature, _ = lane.FEATURE_TESTS
    feature_crate = ROOT / 'crates/workspace-runtime'
    feature_names = source_tests(feature_crate / 'tests/workspace-runtime/main.rs', dev_features(feature_crate) | {feature})
    if not feature_names:
        raise ValueError(f'{package}+{feature}: empty population')
    if len(set(feature_names)) != len(feature_names):
        raise ValueError(f'{package}+{feature}: duplicate test names')
    feature_tests = (package, target, feature, len(feature_names))
    digests[f'{package}+{feature}'] = digest(
        feature_names, package, lane.ADDED_TEST_NAMES.get(package, ()))
    macos_feature_names = target_tests(
        feature_crate / 'tests/workspace-runtime/main.rs', 'aarch64-apple-darwin',
        dev_features(feature_crate) | {feature})
    if not macos_feature_names or len(set(macos_feature_names)) != len(macos_feature_names):
        raise ValueError(f'{package}+{feature}/macos: empty or duplicate test names')
    macos_feature_tests = {(package, feature): len(macos_feature_names)}
    macos_digests[f'{package}+{feature}'] = digest(
        macos_feature_names, package, lane.ADDED_TEST_NAMES.get(package, ()))
    filtered = {}
    for package, (skip, _) in lane.FILTERED_TESTS.items():
        names = [name for name in all_names[package] if skip not in name]
        if not names or len(names) == len(all_names[package]):
            raise ValueError(f'{package}: empty or ineffective filter')
        filtered[package] = (skip, len(names))
    restored = tuple(sorted(name.rsplit('::', 1)[-1] for name in all_names['git-engine'] if name.startswith('commit_row_actions::')))
    if not restored:
        raise ValueError('git-engine: empty restored commit row population')
    paths = sorted((ROOT / 'tools/ci/tests').glob('test_*.py'))
    python_names = sorted(node.name for path in paths for node in ast.walk(ast.parse(path.read_text())) if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name.startswith('test_'))
    if not python_names:
        raise ValueError('tools/ci/tests: empty population')
    return consolidated, macos_consolidated, tuple(additional), feature_tests, macos_feature_tests, digests, macos_digests, filtered, len(python_names), hashlib.sha256('\n'.join(python_names).encode()).hexdigest(), restored


def replace_assignment(source, name, value):
    tree = ast.parse(source)
    matches = [node for node in tree.body if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name) and node.targets[0].id == name]
    if len(matches) != 1:
        raise ValueError(f'{name}: expected one assignment')
    lines = source.splitlines(keepends=True)
    starts = [0]
    for line in lines:
        starts.append(starts[-1] + len(line))
    replacements = []

    def visit(node, expected):
        if isinstance(node, ast.Dict) and isinstance(expected, dict):
            keys = [ast.literal_eval(key) for key in node.keys]
            if set(keys) != set(expected):
                raise ValueError(f'{name}: target identities changed')
            for key, child in zip(keys, node.values):
                visit(child, expected[key])
        elif isinstance(node, (ast.Tuple, ast.List)) and isinstance(expected, (tuple, list)):
            if len(node.elts) != len(expected):
                raise ValueError(f'{name}: target count changed')
            for child, item in zip(node.elts, expected):
                visit(child, item)
        elif isinstance(node, ast.Constant):
            if node.value != expected:
                start = starts[node.lineno - 1] + node.col_offset
                end = starts[node.end_lineno - 1] + node.end_col_offset
                replacements.append((start, end, repr(expected)))
        else:
            raise ValueError(f'{name}: unsupported pin layout')

    visit(matches[0].value, value)
    for start, end, replacement in reversed(replacements):
        source = source[:start] + replacement + source[end:]
    return source


def set_assignment(source, name, value):
    matches = [node for node in ast.parse(source).body if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name) and node.targets[0].id == name]
    if len(matches) != 1:
        raise ValueError(f'{name}: expected one assignment')
    lines = source.splitlines(keepends=True)
    entries = ''.join(f'    {key!r}: {entry!r},\n' for key, entry in value.items())
    lines[matches[0].lineno - 1:matches[0].end_lineno] = [f'{name} = {{\n{entries}}}\n']
    return ''.join(lines)


def normalize_pin_assignments(source):
    tree = ast.parse(source)
    assignments = {}
    for node in tree.body:
        if not isinstance(node, ast.Assign) or len(node.targets) != 1 or not isinstance(node.targets[0], ast.Name):
            continue
        name = node.targets[0].id
        if name in PIN_NAMES:
            assignments.setdefault(name, []).append(node)
    removed_lines = set()
    for nodes in assignments.values():
        for node in nodes[:-1]:
            removed_lines.update(range(node.lineno, node.end_lineno + 1))
        value = nodes[-1].value
        if not isinstance(value, ast.Dict):
            continue
        seen = set()
        for key, entry in reversed(list(zip(value.keys, value.values))):
            name = ast.literal_eval(key)
            if name in seen:
                if key.lineno != entry.end_lineno:
                    raise ValueError('duplicate pin must occupy one line')
                removed_lines.add(key.lineno)
            seen.add(name)
    return ''.join(line for number, line in enumerate(source.splitlines(keepends=True), 1) if number not in removed_lines)


def assignment_value(source, name):
    tree = ast.parse(source)
    matches = [node.value for node in tree.body if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name) and node.targets[0].id == name]
    if len(matches) != 1:
        raise ValueError(f'{name}: expected one assignment')
    return ast.literal_eval(matches[0])


def add_missing_additional_targets(source):
    existing = assignment_value(source, 'ADDITIONAL_TESTS')
    identities = {(package, target) for package, target, _ in existing}
    missing = [target for target in REQUIRED_ADDITIONAL_TARGETS if target not in identities]
    if not missing:
        return source
    tree = ast.parse(source)
    lines = source.splitlines(keepends=True)
    starts = [0]
    for line in lines:
        starts.append(starts[-1] + len(line))
    additions = {
        'ADDITIONAL_TESTS': ''.join(f"    {(*target, 0)!r},\n" for target in missing),
        'EXPECTED_NAME_DIGESTS': ''.join(f"    {f'{package}/{target}'!r}: '',\n" for package, target in missing),
    }
    replacements = []
    for node in tree.body:
        if not isinstance(node, ast.Assign) or len(node.targets) != 1 or not isinstance(node.targets[0], ast.Name):
            continue
        name = node.targets[0].id
        if name not in additions:
            continue
        index = starts[node.value.end_lineno - 1] + node.value.end_col_offset - 1
        closing = ')' if name == 'ADDITIONAL_TESTS' else '}'
        if source[index] != closing:
            raise ValueError(f'{name}: closing delimiter is missing')
        replacements.append((index, additions[name]))
    if len(replacements) != len(additions):
        raise ValueError('additional target pin assignments are missing')
    for index, addition in sorted(replacements, reverse=True):
        source = source[:index] + addition + source[index:]
    return source


def ci_target_pins(source):
    modules = assignment_value(source, 'EXPECTED_MODULES')
    if not modules:
        raise ValueError('EXPECTED_MODULES: empty population')
    updated = {}
    for crate, (directory, _) in modules.items():
        tests = ROOT / crate / 'tests'
        count = len(list(tests.glob('*.rs')))
        if not count:
            raise ValueError(f'{crate}: empty module population')
        updated[crate] = (directory, count)
    source = replace_assignment(source, 'EXPECTED_MODULES', updated)
    agents_tests = ROOT / 'crates/agents/tests'
    agent_root_count = len(list(agents_tests.glob('*.rs')))
    if not agent_root_count:
        raise ValueError('agents: empty module population')
    source = replace_assignment(source, 'EXPECTED_AGENT_ROOT_FILES', agent_root_count)
    account_pool = len(source_tests(agents_tests / 'account_pool.rs'))
    if not account_pool:
        raise ValueError('agents/account_pool: empty population')
    return replace_assignment(source, 'ACCOUNT_POOL_TEST_COUNT', account_pool)


def aarch64_names(source, features):
    names = target_tests(source, AARCH64_LINUX_TRIPLE, features)
    if not names:
        raise ValueError(f'{source}: empty aarch64 linux population')
    if len(set(names)) != len(names):
        raise ValueError(f'{source}: duplicate aarch64 linux test names')
    return names


def additional_source(package, target):
    crate = {'gitvane-daemon': 'daemon'}.get(package, package)
    return ROOT / 'crates' / crate / 'tests' / f'{target}.rs'


def aarch64_runs(lane):
    for package, (target, _) in lane.CONSOLIDATED_TESTS.items():
        source, features = consolidated_inputs(package, target)
        yield (package, target, None, None), source, features
    for package, target, _ in lane.ADDITIONAL_TESTS:
        yield (package, target, None, None), additional_source(package, target), None
    package, target, feature, _ = lane.FEATURE_TESTS
    crate = ROOT / 'crates' / package
    yield (package, target, feature, None), crate / 'tests/workspace-runtime/main.rs', dev_features(crate) | {feature}


def aarch64_agent_key(lane):
    return (AARCH64_AGENT_PACKAGE, lane.CONSOLIDATED_TESTS[AARCH64_AGENT_PACKAGE][0], None, None)


def aarch64_populations(lane):
    populations = {}
    for key, source, features in aarch64_runs(lane):
        names = aarch64_names(source, features)
        if key == aarch64_agent_key(lane) or sorted(names) != sorted(source_tests(source, features)):
            populations[key] = names
    for package, (skip, _) in lane.FILTERED_TESTS.items():
        key = (package, lane.CONSOLIDATED_TESTS[package][0], None, None)
        if key in populations:
            populations[(*key[:3], skip)] = [name for name in populations[key] if skip not in name]
    return populations


def run_inventory(lane, package, target):
    return package if lane.CONSOLIDATED_TESTS.get(package, (None,))[0] == target else f'{package}/{target}'


def aarch64_lane_pins(source, lane, populations):
    counts = {key: len(names) for key, names in populations.items()}
    digests = {}
    for (package, target, features, skip), names in populations.items():
        if skip is None:
            inventory = run_inventory(lane, package, target)
            added = lane.ADDED_TEST_NAMES.get(package, ()) if inventory == package else ()
            digests[inventory if features is None else f'{inventory}+{features}'] = digest(names, package, added)
    source = set_assignment(source, AARCH64_LANE_COUNT_PIN, counts)
    return set_assignment(source, AARCH64_LANE_DIGEST_PIN, digests)


def aarch64_agent_pins(source, names):
    source = replace_assignment(source, AARCH64_AGENT_COUNT_PIN, len(names))
    return replace_assignment(source, AARCH64_AGENT_DIGEST_PIN, digest(names, AARCH64_AGENT_PACKAGE))


def updated_files(lane):
    source = normalize_pin_assignments(LANE_PATH.read_text())
    source = add_missing_additional_targets(source)
    lane.ADDITIONAL_TESTS = assignment_value(source, 'ADDITIONAL_TESTS')
    values = populate(lane)
    for name, value in zip(PIN_NAMES, values):
        source = replace_assignment(source, name, value)
    populations = aarch64_populations(lane)
    source = aarch64_lane_pins(source, lane, populations)
    return {
        LANE_PATH: source,
        CI_TARGETS_PATH: ci_target_pins(CI_TARGETS_PATH.read_text()),
        LANE_TEST_PATH: aarch64_agent_pins(LANE_TEST_PATH.read_text(), populations[aarch64_agent_key(lane)]),
    }


def main(argv=None):
    parser = argparse.ArgumentParser()
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args(argv)
    spec = importlib.util.spec_from_file_location('lane_population', LANE_PATH)
    lane = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(lane)
    updates = updated_files(lane)
    changed = [path for path, content in updates.items() if path.read_text() != content]
    for path in changed:
        print(path.relative_to(ROOT))
        if not args.check:
            path.write_text(updates[path])
    return 1 if args.check and changed else 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (OSError, ValueError, SyntaxError) as error:
        print(f'repin: {error}', file=sys.stderr)
        sys.exit(1)
