#!/usr/bin/env python3
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path


SNAPSHOT = Path(__file__).with_name('cargo_snapshot.py')
PACKAGES = {
    'agent-mcp': ('crates/agent-mcp', 'agent-mcp', 'agent_mcp_integration'),
    'engine-git': ('crates/engine/git', 'engine-git', 'engine_git_integration'),
    'store': ('crates/store', 'store', 'store_integration'),
    'providers': ('crates/providers', 'providers', 'providers_integration'),
    'shared-types': ('crates/shared-types', 'shared-types', 'shared_types_integration'),
    'workspace-runtime': ('crates/workspace-runtime', 'workspace-runtime', 'workspace_runtime_integration'),
    'gitvane-cli': ('crates/cli', 'cli', 'gitvane_cli_integration'),
    'gitvane-gpui': ('crates/gitvane-gpui', 'gitvane-gpui', 'gitvane_gpui_integration'),
    'gitvane-core': ('crates/gitvane-core', 'gitvane-core', 'gitvane_core_integration'),
    'providers-remote': ('crates/providers/remote', 'providers-remote', 'providers_remote_integration'),
}
UNBUILT_FEATURE_GATED_TEST_TARGETS = {('gitvane-gpui', 'qa_bridge_protocol'),
                                      ('store', 'multiwriter_soak')}


def selected_targets(arguments):
    package = None
    selected = []
    before = []
    after = []
    separator = False
    index = 0
    while index < len(arguments):
        argument = arguments[index]
        if separator:
            after.append(argument)
        elif argument == '--':
            separator = True
        elif argument in ('-p', '--package', '--test'):
            index += 1
            if index >= len(arguments):
                raise ValueError(f'{argument} requires a value')
            value = arguments[index]
            if argument == '--test':
                selected.append(value)
            else:
                if package is not None and package != value:
                    return None
                package = value
                before.extend((argument, value))
        elif argument == '--lib':
            selected.append('--lib')
        else:
            before.append(argument)
        index += 1
    if package not in PACKAGES or not selected:
        return None
    return package, before, selected, after


def declared_test_targets(package):
    root, _, _ = PACKAGES[package]
    manifest = tomllib.loads((Path(root) / 'Cargo.toml').read_text())
    return {entry['name']: entry.get('required-features', [])
            for entry in manifest.get('test', [])}


CONSOLIDATED_MODULE = re.compile(r'^mod (\w+);$')
PATH_ATTRIBUTE = re.compile(r'^#\[path = "([^"]+)"\]$')
TEST_ATTRIBUTE = re.compile(r'#\[(?:\w+::)*test\b')
SUPPORT_DIRECTORY = 'support'
CHILD_MODULE = re.compile(r'^\s*(?:pub )?mod \w+;', re.MULTILINE)


def consolidated_source(package):
    root, directory, _ = PACKAGES[package]
    return Path(root) / 'tests' / directory / 'main.rs'


def module_source(main, name, attributes):
    for attribute in attributes:
        declared = PATH_ATTRIBUTE.match(attribute)
        if declared:
            return Path(os.path.normpath(main.parent / declared.group(1)))
    flat = main.parent / f'{name}.rs'
    return flat if flat.exists() else main.parent / name / 'mod.rs'


def declares_tests(source):
    if SUPPORT_DIRECTORY in source.parent.parts:
        return False
    text = source.read_text()
    return bool(TEST_ATTRIBUTE.search(text) or CHILD_MODULE.search(text))


def consolidated_modules(package):
    main = consolidated_source(package)
    modules = []
    attributes = []
    for line in main.read_text().splitlines():
        if line.startswith('#['):
            attributes.append(line)
            continue
        declared = CONSOLIDATED_MODULE.match(line)
        if declared and declares_tests(module_source(main, declared.group(1), attributes)):
            modules.append(declared.group(1))
        attributes = []
    return modules


def module_exists(package, module):
    if module not in consolidated_modules(package):
        source = consolidated_source(package)
        raise ValueError(f'{package}: selected test module {module} is absent from {source}')


def commands(arguments):
    if not arguments or arguments[0] != 'test':
        return [arguments]
    selection = selected_targets(arguments[1:])
    if selection is None:
        return [arguments]
    package, before, selected, after = selection
    _, _, consolidated = PACKAGES[package]
    positional = None
    if before and not before[-1].startswith('-'):
        preceding = before[-2] if len(before) > 1 else None
        if preceding not in ('-p', '--package', '--features', '--target', '--profile',
                             '--bin', '--bench', '--example', '--manifest-path',
                             '--message-format', '--jobs', '-j', '--color'):
            positional = before.pop()
    declared = declared_test_targets(package)
    ambiguous = positional is not None or bool(after and not after[0].startswith('-'))
    groups = {}
    for index, target in enumerate(selected):
        if target == '--lib' or target in declared:
            key = ('test', tuple(declared.get(target, ())))
        else:
            module_exists(package, target)
            key = ('module',)
        groups.setdefault(key + ((index,) if ambiguous else ()), []).append(target)
    tail = ['--', *after] if after else []
    commands = []
    for key, members in groups.items():
        if key[0] == 'module':
            before_filter, filters = module_filters(members, positional, after)
            commands.append(['test', *before, '--test', consolidated,
                             *([before_filter] if before_filter else []), '--', *filters])
        else:
            flags = [argument for target in members
                     for argument in (['--lib'] if target == '--lib' else ['--test', target])]
            commands.append(['test', *before, *flags,
                             *(['--features', ','.join(key[1])] if key[1] else []),
                             *([positional] if positional else []), *tail])
    return commands


def module_filters(modules, positional, after):
    if positional is not None:
        return f'{modules[0]}::{positional}', list(after)
    if after and not after[0].startswith('-'):
        return None, [f'{modules[0]}::{after[0]}', *after[1:]]
    return None, [*(f'{module}::' for module in modules), *after]


def main(arguments):
    failures = 0
    for command in commands(arguments):
        status = subprocess.call([sys.executable, str(SNAPSHOT), *command])
        if status != 0:
            failures += 1
            if '--no-fail-fast' not in arguments:
                return status
    return 1 if failures else 0


if __name__ == '__main__':
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError) as error:
        print(f'cargo test targets: {error}', file=sys.stderr)
        sys.exit(1)
