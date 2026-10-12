from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'ci/src/index.ts'
EXPECTED_LANE_MOUNTS = 7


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


def reaches_registry(name, methods, registry_methods, visited=None):
    visited = set() if visited is None else visited
    if name in visited:
        return False
    visited.add(name)
    if name in registry_methods:
        return True
    body = methods.get(name, '')
    return any(
        reaches_registry(called, methods, registry_methods, visited)
        for called in re.findall(r'this\.(\w+)\s*\(', body)
    )


class CargoRegistryCache(unittest.TestCase):
    def test_registry_mounts_depend_on_one_locked_fetch(self):
        source = SOURCE.read_text()
        registry_mount = r"\.withMountedCache\(CARGO_REGISTRY_PATH, dag\.cacheVolume\(CARGO_REGISTRY_VOLUME\)"
        mounts = list(re.finditer(registry_mount, source))
        self.assertGreater(len(mounts), 0)
        self.assertEqual(len(mounts) - 1, EXPECTED_LANE_MOUNTS)
        self.assertEqual(source.count('sharing: CacheSharingMode.Locked'), 1)
        self.assertIn(".withExec(['cargo', 'fetch', '--locked'])", source)
        self.assertIn(".withExec(['cargo', 'fetch', '--locked'])\n      .sync()", source)
        verify = source[source.index('async verify('):source.index('async licenseAudit(')]
        self.assertEqual(verify.count('await this.fetchCargoRegistry(source)'), 1)
        fetch = verify.index('await this.fetchCargoRegistry(source)')
        rust_container = verify.index('let rust =')
        self.assertLess(fetch, rust_container)

    def test_registry_entry_points_fetch_before_building_lanes(self):
        source = SOURCE.read_text()
        class_source, methods = class_methods(source)
        public_methods = decorated_methods(class_source, methods)
        registry_methods = {
            name for name, body in methods.items()
            if name != 'fetchCargoRegistry' and 'CARGO_REGISTRY_VOLUME' in body
        }
        entries = [
            name for name in public_methods
            if reaches_registry(name, methods, registry_methods)
        ]
        lane_methods = {
            name for name in methods
            if reaches_registry(name, methods, registry_methods)
        }
        self.assertGreater(len(public_methods), 0)
        self.assertGreater(len(entries), 0)
        for name in entries:
            body = methods[name]
            fetches = [match.start() for match in re.finditer(
                r'await this\.fetchCargoRegistry\(source\)', body
            )]
            self.assertEqual(len(fetches), 1, name)
            lane_positions = [
                match.start() for method_name in lane_methods
                for match in re.finditer(
                    rf'this\.{re.escape(method_name)}\s*\(', body
                )
            ]
            lane_positions.extend(
                match.start() for match in re.finditer(
                    r'\.withMountedCache\(CARGO_REGISTRY_PATH, '
                    r'dag\.cacheVolume\(CARGO_REGISTRY_VOLUME\)', body
                )
            )
            self.assertGreater(len(lane_positions), 0, name)
            self.assertLess(fetches[0], min(lane_positions), name)


if __name__ == '__main__':
    unittest.main()
