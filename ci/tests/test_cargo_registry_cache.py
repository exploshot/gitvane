from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'ci/src/index.ts'
PUBLIC_ENTRY_FLOOR = 40
REGISTRY_ENTRY_FLOOR = 40
PRIVATE_BODY_FLOOR = 40
LANE_MOUNT_FLOOR = 7
CARGO_COMMAND_FLOOR = 9
REGISTRY_MOUNT = '.withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME)'
OFFLINE_ENV = '.withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)'
METHOD_CALL = re.compile(r'this\.(\w+)\s*\(')
CARGO_COMMAND = re.compile(r"cargo(?:',\s*'|\s+)(fetch|install|generate-lockfile|update|metadata)")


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
        entries = [(name, paths) for name, paths in entries if paths and name != 'cargoLock']
        lane_mounts = [(name, body) for name, body in methods.items()
                       if f'{REGISTRY_MOUNT})' in body]
        self.assertGreaterEqual(len(public), PUBLIC_ENTRY_FLOOR)
        self.assertGreaterEqual(len(bodies), PRIVATE_BODY_FLOOR)
        self.assertGreaterEqual(len(entries), REGISTRY_ENTRY_FLOOR)
        self.assertGreaterEqual(len(lane_mounts), LANE_MOUNT_FLOOR)
        self.assertNotIn('registrySeed', source)
        self.assertNotIn('.directory(CARGO_REGISTRY_PATH)', source)
        self.assertNotIn('.withDirectory(CARGO_REGISTRY_PATH', source)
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
                if name == 'reviewScaleTests':
                    self.assertEqual(len(calls), 0, name)
                    self.assertIn('return this.withLaneRunId(', methods[name])
                elif name == 'soak':
                    self.assertEqual(len(calls), 0, name)
                    self.assertIn('return container', methods[name])
                elif name == 'tauriMacosReleaseBundle':
                    self.assertEqual(len(calls), 0, name)
                    self.assertIn('this.tauriMacosBundleBody(source, macosSdk, target, sourceRevision)', methods[name])
                    self.assertIn("return packager.directory('/package')", methods[name])
                else:
                    self.assertEqual(len(calls), 1, name)
                    self.assertEqual([value.strip() for value in calls[0].split(',')], parameters, name)
        self.assertEqual(methods['cargoLock'].count('this.fetchCargoRegistry('), 0)
        self.assertIn('return this.cargoLockBody(source)', methods['cargoLock'])

    def test_registry_mounts_are_offline_or_locked(self):
        source = SOURCE.read_text()
        _, methods = class_methods(source)
        commands = [(name, match.group(1), body[:match.start()], command_segment(body, match.start()))
                    for name, body in methods.items() for match in CARGO_COMMAND.finditer(body)]
        self.assertGreaterEqual(len(commands), CARGO_COMMAND_FLOOR)
        for verb in ('fetch', 'install', 'generate-lockfile', 'update', 'metadata'):
            self.assertGreaterEqual(sum(command == verb for _, command, _, _ in commands), 1, verb)
        registry_mounts = [(name, body, match.start()) for name, body in methods.items()
                           for match in re.finditer(re.escape(REGISTRY_MOUNT), body)]
        self.assertGreaterEqual(len(registry_mounts), LANE_MOUNT_FLOOR + 1)
        for name, body, position in registry_mounts:
            self.assertTrue(body.startswith(f'{REGISTRY_MOUNT})', position), name)
            if name != 'fetchCargoRegistry':
                self.assertIn(OFFLINE_ENV, body, name)
        for name, body in methods.items():
            if name.endswith('Body') and name != 'cargoLockBody' and OFFLINE_ENV not in body:
                self.assertNotIn(REGISTRY_MOUNT, body, name)
        self.assertNotIn(REGISTRY_MOUNT, methods['cargoLockBody'])
        self.assertIn('CARGO_REGISTRY_FETCHES.get(digest)', methods['fetchCargoRegistry'])
        self.assertIn('CARGO_REGISTRY_FETCHES.set(digest, fetched)', methods['fetchCargoRegistry'])
        self.assertNotIn(OFFLINE_ENV, methods['fetchCargoRegistry'])
        self.assertIn('.withoutEnvVariable(CARGO_NET_OFFLINE)', methods['cargoLockBody'])
        self.assertLess(methods['cargoLockBody'].index('.withoutEnvVariable(CARGO_NET_OFFLINE)'),
                        methods['cargoLockBody'].index(".withExec(['cargo', 'generate-lockfile'])"))
        self.assertIn(".withExec(['cargo', 'fetch', '--locked'])", methods['fetchCargoRegistry'])
        self.assertIn(".withExec(['cargo', 'fetch', '--locked', '--target', target])", methods['fetchCargoRegistry'])
        self.assertIn('for (const target of CARGO_FETCH_TARGETS)', methods['fetchCargoRegistry'])
        self.assertIn('MUSL_TARGET_AARCH64, MUSL_TARGET_X86_64, ...Object.keys(TAURI_MACOS_ARCHITECTURES)', source)
        for name, command, prefix, segment in commands:
            if REGISTRY_MOUNT in prefix and command != 'fetch':
                self.assertIn(OFFLINE_ENV, prefix, name)
            if command == 'fetch':
                self.assertEqual(name, 'fetchCargoRegistry')
            if command == 'install':
                self.assertNotIn(OFFLINE_ENV, prefix, name)
            if command == 'install' and name == 'licenseAuditBody':
                self.assertIn('CARGO_DENY_HOME_VOLUME', segment)
                self.assertIn("sharing: CacheSharingMode.Locked", segment)
                self.assertIn(".withEnvVariable('CARGO_HOME', CARGO_DENY_HOME_PATH)", segment)
        self.assertIn(f'{REGISTRY_MOUNT})', methods['rustToolchainContainer'])
        self.assertIn(f'{REGISTRY_MOUNT})', methods['muslContainer'])
        self.assertIn(OFFLINE_ENV, methods['rustToolchainContainer'])
        self.assertIn(OFFLINE_ENV, methods['muslContainer'])
        self.assertNotIn(".withExec(['cargo', 'fetch', '--locked', '--target', target])", methods['muslContainer'])


if __name__ == '__main__':
    unittest.main()
