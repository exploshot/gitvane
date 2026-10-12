from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'ci/src/index.ts'
PUBLIC_ENTRY_FLOOR = 40
REGISTRY_ENTRY_FLOOR = 40
PRIVATE_BODY_FLOOR = 40
LANE_MOUNT_FLOOR = 7
CARGO_COMMAND_FLOOR = 7
REGISTRY_MOUNT = '.withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME)'
METHOD_CALL = re.compile(r'this\.(\w+)\s*\(')
CARGO_COMMAND = re.compile(r"cargo(?:',\s*'|\s+)(fetch|install)")


def skip_string(source, index):
    quote = source[index]
    index += 1
    while index < len(source):
        if source[index] == '\\':
            index += 2
        elif source[index] == quote:
            return index + 1
        else:
            index += 1
    return index


def matching_brace(source, start):
    depth = 0
    index = start
    while index < len(source):
        if source[index] in "'\"`":
            index = skip_string(source, index)
        elif source.startswith('//', index):
            newline = source.find('\n', index)
            index = len(source) if newline < 0 else newline + 1
        elif source.startswith('/*', index):
            closing = source.find('*/', index + 2)
            index = len(source) if closing < 0 else closing + 2
        elif source[index] == '{':
            depth += 1
            index += 1
        elif source[index] == '}':
            depth -= 1
            if depth == 0:
                return index
            index += 1
        else:
            index += 1
    raise AssertionError('unclosed method body')


def class_methods(source):
    class_start = source.index('export class Ci {')
    class_open = source.index('{', class_start)
    class_end = matching_brace(source, class_open)
    class_source = source[class_start:class_end + 1]
    methods = {}
    pattern = re.compile(r'^  (?:(?:private|public)\s+)?(?:async\s+)?(\w+)\s*\(', re.M)
    for declaration in pattern.finditer(class_source):
        opening_paren = declaration.end() - 1
        depth = 1
        index = opening_paren + 1
        while index < len(class_source) and depth:
            if class_source[index] in "'\"`":
                index = skip_string(class_source, index)
            elif class_source[index] == '(':
                depth += 1
                index += 1
            elif class_source[index] == ')':
                depth -= 1
                index += 1
            else:
                index += 1
        while index < len(class_source) and class_source[index] != '{':
            index += 1
        body_end = matching_brace(class_source, index)
        methods[declaration.group(1)] = class_source[index + 1:body_end]
    return class_source, methods


def decorated_methods(class_source, methods):
    names = []
    for decorator in re.finditer(r'^  @func\(\)\s*$', class_source, re.M):
        declaration = re.search(
            r'^  (?:async\s+)?(\w+)\s*\(', class_source[decorator.end():], re.M
        )
        if declaration:
            names.append(declaration.group(1))
    return [name for name in names if name in methods]


def registry_paths(name, methods, fetch_count=0, visited=None):
    visited = set() if visited is None else visited
    if name in visited:
        raise AssertionError(f'cyclic method call: {name}')
    body = methods[name]
    events = [(match.start(), 'mount', None) for match in re.finditer(re.escape(REGISTRY_MOUNT), body) if name != 'fetchCargoRegistry']
    events.extend((match.start(), 'call', match.group(1)) for match in METHOD_CALL.finditer(body) if match.group(1) in methods)
    paths = []
    for _, kind, callee in sorted(events):
        if kind == 'mount':
            paths.append(fetch_count)
        elif callee == 'fetchCargoRegistry':
            fetch_count += 1
        else:
            paths.extend(registry_paths(callee, methods, fetch_count, visited | {name}))
    return paths


def command_segment(body, position):
    starts = [match.start() for match in re.finditer(r'^\s*(?:const|let)\s+\w+\s*=|^\s*await dag\.container\(|^\s*return\s+', body[:position], re.M)]
    return body[max(starts) if starts else 0:position]


class CargoRegistryCache(unittest.TestCase):
    def test_registry_paths_fetch_once(self):
        source = SOURCE.read_text()
        class_source, methods = class_methods(source)
        public = decorated_methods(class_source, methods)
        bodies = [name for name in methods if name.endswith('Body')]
        entries = [(name, registry_paths(name, methods)) for name in public]
        entries = [(name, paths) for name, paths in entries if paths]
        mounts = [(name, body) for name, body in methods.items() if name != 'fetchCargoRegistry' and REGISTRY_MOUNT in body]
        self.assertGreaterEqual(len(public), PUBLIC_ENTRY_FLOOR)
        self.assertGreaterEqual(len(bodies), PRIVATE_BODY_FLOOR)
        self.assertGreaterEqual(len(entries), REGISTRY_ENTRY_FLOOR)
        self.assertGreaterEqual(len(mounts), LANE_MOUNT_FLOOR)
        for name, paths in entries:
            self.assertGreaterEqual(len(paths), 1, name)
            self.assertTrue(all(count == 1 for count in paths), (name, paths))
        for name in bodies:
            self.assertNotIn('this.fetchCargoRegistry(', methods[name], name)
        for name in public:
            if name in dict(entries):
                self.assertEqual(methods[name].count('this.fetchCargoRegistry(source)'), 1, name)
                declaration = re.search(rf'^  async {name}\((.*?)\): Promise<[^>]+> \{{', class_source, re.M | re.S)
                self.assertIsNotNone(declaration, name)
                signature = re.sub(r'@argument\(\{.*?\}\)\s*', '', declaration.group(1))
                parameters = re.findall(r'\b(\w+)\??\s*:', signature)
                calls = re.findall(rf'return this\.{name}Body\(([^)]*)\)', methods[name])
                self.assertEqual(len(calls), 1, name)
                self.assertEqual([value.strip() for value in calls[0].split(',')], parameters, name)

    def test_shared_registry_writes_are_locked(self):
        source = SOURCE.read_text()
        _, methods = class_methods(source)
        commands = [(name, match.group(1), command_segment(body, match.start()))
                    for name, body in methods.items() for match in CARGO_COMMAND.finditer(body)]
        fetches = [(name, segment) for name, command, segment in commands if command == 'fetch']
        installs = [(name, segment) for name, command, segment in commands if command == 'install']
        self.assertGreaterEqual(len(commands), CARGO_COMMAND_FLOOR)
        self.assertGreaterEqual(len(fetches), 2)
        self.assertGreaterEqual(len(installs), 1)
        locked_mount = f'{REGISTRY_MOUNT}, {{ sharing: CacheSharingMode.Locked }})'
        self.assertIn(locked_mount, methods['fetchCargoRegistry'])
        self.assertIn(".withExec(['cargo', 'fetch', '--locked'])", methods['fetchCargoRegistry'])
        self.assertIn(".withExec(['cargo', 'fetch', '--locked', '--target', target])", methods['fetchCargoRegistry'])
        self.assertIn('for (const target of CARGO_FETCH_TARGETS)', methods['fetchCargoRegistry'])
        self.assertIn('MUSL_TARGET_AARCH64, MUSL_TARGET_X86_64, ...Object.keys(TAURI_MACOS_ARCHITECTURES)', source)
        for name, _ in fetches:
            self.assertEqual(name, 'fetchCargoRegistry')
        for name, segment in installs:
            calls = [match.group(1) for match in METHOD_CALL.finditer(segment) if match.group(1) in methods]
            shared = REGISTRY_MOUNT in segment or any(registry_paths(callee, methods) for callee in calls)
            isolated = ('CARGO_DENY_HOME_VOLUME' in segment
                        and "sharing: CacheSharingMode.Locked" in segment
                        and ".withEnvVariable('CARGO_HOME', CARGO_DENY_HOME_PATH)" in segment)
            self.assertTrue(not shared or locked_mount in segment, name)
            if name == 'licenseAuditBody':
                self.assertTrue(isolated, name)
        self.assertNotIn(".withExec(['cargo', 'fetch', '--locked', '--target', target])", methods['muslContainer'])


if __name__ == '__main__':
    unittest.main()
