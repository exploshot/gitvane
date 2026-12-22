"""Per-unit completion markers that let a Cargo run continue where an aborted one stopped.

NGG-4143. cargo_snapshot cleans every package that was dirty when a run was aborted. A package
whose units all finished before the abort does not need that clean. A marker is written for a
unit only after cargo reported it finished in its JSON message stream. It is keyed on the unit,
its package digest, the keys of all its dependencies, the scope, the command, the toolchain,
the build environment and the workspace root files. It also records size and mtime of the files
the unit produced: a marker whose artifacts are missing, truncated or replaced is worthless.
Anything missing, unreadable or from another format is ignored and the package is cleaned as
before.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

DIRECTORY = '.gitvane-units-v1'
FORMAT = 2
COMMANDS = ('build', 'check', 'clippy', 'test')
BUILD_MODES = frozenset(('build', 'check', 'test'))
SCRIPT_MODE = 'run-custom-build'
# Doctests leave no build artifact in the target directory.
UNTRACKED_MODES = frozenset(('doctest',))
CUSTOM_BUILD = ['custom-build']
KEY_ENVIRONMENT = re.compile(
    r'^(CARGO_(PROFILE|TARGET|BUILD|ENCODED|INCREMENTAL|UNSTABLE|HOME)|RUST|CC|CXX|AR|CFLAGS|'
    r'CXXFLAGS|CPPFLAGS|LDFLAGS|PKG_CONFIG|SDKROOT|MACOSX_DEPLOYMENT|ZIG|HOST_|TARGET_)')
# Sized from the engine of each run; neither value reaches a compiled artifact.
EXCLUDED_ENVIRONMENT = frozenset(('CARGO_BUILD_JOBS', 'RUST_TEST_THREADS'))
SHA256_HEX_LENGTH = hashlib.sha256().digest_size * 2
LOWER_HEX_DIGITS = frozenset('0123456789abcdef')
RERUN_PATH = re.compile(r'^cargo::?rerun-if-changed=(.+)$')
RERUN_ENVIRONMENT = re.compile(r'^cargo::?rerun-if-env-changed=(.+)$')
UNIT_GRAPH_VERSION = 1
UNIT_GRAPH_TIMEOUT_SECONDS = 300


def supported(arguments):
    return bool(arguments) and arguments[0] in COMMANDS


def digest_text(value):
    return hashlib.sha256(value.encode()).hexdigest()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'))


def message_format_is_json(arguments):
    options = arguments[:arguments.index('--')] if '--' in arguments else arguments
    for index, argument in enumerate(options):
        if argument.startswith('--message-format='):
            value = argument.partition('=')[2]
        elif argument == '--message-format' and index + 1 < len(options):
            value = options[index + 1]
        else:
            continue
        return value.startswith('json')
    return False


def unit_graph_command(arguments):
    options = arguments[:arguments.index('--')] if '--' in arguments else list(arguments)
    command = []
    index = 0
    while index < len(options):
        if options[index] == '--message-format':
            index += 2
            continue
        if not options[index].startswith('--message-format='):
            command.append(options[index])
        index += 1
    return ['cargo', *command, '-Z', 'unstable-options', '--unit-graph']


def load_unit_graph(arguments, environment=None):
    # The pinned stable toolchain only accepts the unstable flag with RUSTC_BOOTSTRAP; the call
    # compiles nothing. Any failure disables the markers and falls back to the plain clean.
    # Without CARGO_CACHE_RUSTC_INFO=0 cargo would store the cfg values rustc prints under
    # RUSTC_BOOTSTRAP in target/.rustc_info.json, and the build scripts of the real run would get
    # them as CARGO_CFG_* variables.
    env = dict(os.environ if environment is None else environment, RUSTC_BOOTSTRAP='1',
               CARGO_CACHE_RUSTC_INFO='0')
    output = subprocess.run(unit_graph_command(arguments), env=env, capture_output=True,
                            text=True, check=True, timeout=UNIT_GRAPH_TIMEOUT_SECONDS).stdout
    graph = json.loads(output)
    units = graph.get('units') if isinstance(graph, dict) else None
    if graph.get('version') != UNIT_GRAPH_VERSION or not isinstance(units, list) or not units:
        raise ValueError('Cargo unit graph has an unsupported layout')
    return graph


def key_context(scope, command, root_digest, rustc_version, environment=None):
    environment = os.environ if environment is None else environment
    variables = sorted((name, digest_text(value)) for name, value in environment.items()
                       if KEY_ENVIRONMENT.match(name) and name not in EXCLUDED_ENVIRONMENT)
    return digest_text(canonical({
        'format': FORMAT, 'scope': scope, 'command': command, 'root': root_digest,
        'rustc': rustc_version, 'environment': variables,
    }))


def relative_path(root, value):
    try:
        return Path(value).relative_to(root).as_posix()
    except ValueError:
        return value


def compile_descriptor(pkg_id, target, features, opt_level, root):
    # Check units of a test and of the library share all of these fields, so a descriptor names
    # a group of units and the group counts as finished only when every member was reported.
    return canonical([pkg_id, target['kind'], target['crate_types'], target['name'],
                      relative_path(root, target['src_path']), sorted(features), str(opt_level)])


def script_descriptor(pkg_id):
    return canonical([SCRIPT_MODE, pkg_id])


class Plan:
    def __init__(self, graph, root, packages, context):
        """packages maps a Cargo package id to (spec, source digest, manifest directory)."""
        self.root = root
        self.packages = packages
        self.required = {}
        self.unsupported = set()
        self.groups = {}
        units = graph['units']
        keys = self.unit_keys(units, context)
        for unit, key in zip(units, keys):
            known = packages.get(unit['pkg_id'])
            if known is None or unit['mode'] in UNTRACKED_MODES:
                continue
            spec = known[0]
            if unit['mode'] not in BUILD_MODES and unit['mode'] != SCRIPT_MODE:
                self.unsupported.add(spec)
                continue
            self.required.setdefault(spec, set()).add(key)
            if unit['mode'] == SCRIPT_MODE:
                descriptor = script_descriptor(unit['pkg_id'])
            else:
                descriptor = compile_descriptor(unit['pkg_id'], unit['target'], unit['features'],
                                                unit['profile']['opt_level'], root)
            self.groups.setdefault(descriptor, []).append(key)

    def unit_keys(self, units, context):
        keys = [None] * len(units)
        visiting = set()
        for start in range(len(units)):
            stack = [(start, False)]
            while stack:
                index, expanded = stack.pop()
                unit = units[index]
                dependencies = unit['dependencies']
                if not expanded:
                    if keys[index] is not None:
                        continue
                    if index in visiting:
                        raise ValueError('Cargo unit graph has a dependency cycle')
                    visiting.add(index)
                    stack.append((index, True))
                    stack.extend((dependency['index'], False) for dependency in dependencies)
                    continue
                body = {key: value for key, value in unit.items() if key != 'dependencies'}
                body['target'] = dict(unit['target'],
                                      src_path=relative_path(self.root, unit['target']['src_path']))
                known = self.packages.get(unit['pkg_id'])
                keys[index] = digest_text(canonical({
                    'context': context, 'unit': body,
                    'package': known[1] if known else None,
                    'dependencies': sorted([dependency['extern_crate_name'], keys[dependency['index']]]
                                           for dependency in dependencies),
                }))
                visiting.discard(index)
        return keys

    def finished(self, spec, carried):
        keys = self.required.get(spec)
        return bool(keys) and spec not in self.unsupported and keys <= carried.keys()


def path_digest(path):
    if path.is_symlink():
        raise ValueError('build script input must not be a symlink')
    if not path.exists():
        return None
    if path.is_file():
        return hashlib.sha256(path.read_bytes()).hexdigest()
    digest = hashlib.sha256()
    for directory, children, entries in os.walk(path):
        children.sort()
        for child in children:
            if (Path(directory) / child).is_symlink():
                raise ValueError('build script input must not contain symlinks')
        for entry in sorted(entries):
            member = Path(directory) / entry
            if member.is_symlink():
                raise ValueError('build script input must not contain symlinks')
            digest.update(canonical(member.relative_to(path).as_posix()).encode())
            digest.update(hashlib.sha256(member.read_bytes()).digest())
    return digest.hexdigest()


def environment_digest(name, environment=None):
    value = (os.environ if environment is None else environment).get(name)
    return None if value is None else digest_text(value)


def script_output(out_directory):
    return Path(out_directory).parent / 'output'


def script_inputs(out_directory, package_directory, environment=None):
    """Inputs the build script declared (rerun-if-changed and rerun-if-env-changed)."""
    output = script_output(out_directory)
    inputs = []
    for line in output.read_text().splitlines():
        path = RERUN_PATH.match(line)
        variable = RERUN_ENVIRONMENT.match(line)
        if path:
            location = package_directory / path.group(1)
            inputs.append({'kind': 'path', 'path': path.group(1), 'digest': path_digest(location)})
        elif variable:
            inputs.append({'kind': 'environment', 'name': variable.group(1),
                           'digest': environment_digest(variable.group(1), environment)})
    return sorted(inputs, key=canonical)


def inputs_current(marker, package_directory, environment=None):
    inputs = marker['inputs']
    if inputs is None:
        return True
    for item in inputs:
        if item['kind'] == 'path':
            current = path_digest(package_directory / item['path'])
        else:
            current = environment_digest(item['name'], environment)
        if current != item['digest']:
            return False
    return True


def output_state(target, paths):
    """Size and mtime of every produced file, keyed by its path below the target directory."""
    state = {}
    for path in paths:
        information = os.lstat(path)
        state[Path(path).relative_to(target).as_posix()] = [information.st_size, information.st_mtime_ns]
    return state


def outputs_current(marker, target):
    outputs = marker['outputs']
    return output_state(target, [target / path for path in outputs]) == outputs


def valid_outputs(outputs):
    return isinstance(outputs, dict) and bool(outputs) and all(
        isinstance(state, list) and [type(value) for value in state] == [int, int]
        for state in outputs.values())


def valid_marker(data, name):
    if not isinstance(data, dict) or type(data.get('format')) is not int or data['format'] != FORMAT:
        return False
    key = data.get('key')
    if not isinstance(key, str) or name != f'{key}.json' or len(key) != SHA256_HEX_LENGTH \
            or not all(digit in LOWER_HEX_DIGITS for digit in key):
        return False
    if not isinstance(data.get('package'), str) or not valid_outputs(data.get('outputs')):
        return False
    inputs = data.get('inputs')
    if inputs is None:
        return True
    return isinstance(inputs, list) and all(
        isinstance(item, dict) and item.get('kind') in ('path', 'environment')
        and isinstance(item.get('path' if item.get('kind') == 'path' else 'name'), str)
        and (item.get('digest') is None or isinstance(item.get('digest'), str))
        for item in inputs)


def read_markers(directory):
    markers = {}
    if directory.is_symlink() or not directory.is_dir():
        return markers
    for entry in os.scandir(directory):
        if not entry.name.endswith('.json') or not entry.is_file(follow_symlinks=False):
            continue
        try:
            data = json.loads(Path(entry.path).read_bytes().decode('utf-8'))
        except (OSError, ValueError):
            continue
        if valid_marker(data, entry.name):
            markers[data['key']] = data
    return markers


def purge(directory):
    """Remove every marker. Called before cargo may rewrite a unit, so a killed rewrite can
    never leave a marker that vouches for half-written outputs."""
    if directory.is_symlink():
        directory.unlink()
        return
    if not directory.is_dir():
        return
    for entry in os.scandir(directory):
        if entry.is_dir(follow_symlinks=False):
            continue
        try:
            os.unlink(entry.path)
        except FileNotFoundError:
            pass


def write_marker(directory, marker):
    directory.mkdir(exist_ok=True)
    path = directory / f"{marker['key']}.json"
    temporary = directory / f"{marker['key']}.tmp.{os.getpid()}"
    try:
        with temporary.open('wb') as output:
            output.write(canonical(marker).encode())
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)
    descriptor = os.open(directory, os.O_RDONLY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


class Tracker:
    """Writes a marker for every unit group that cargo reports as finished."""

    def __init__(self, directory, plan, carried, environment=None):
        self.directory = directory
        self.plan = plan
        self.carried = carried
        self.environment = environment
        self.seen = {}
        self.fresh = {}
        self.compiled_scripts = {}
        self.pending_inputs = {}
        self.outputs = {}
        self.written = 0
        self.failed = False

    def finished(self, spec):
        return self.plan.finished(spec, self.carried)

    def observe_line(self, raw):
        if self.failed or not raw.lstrip().startswith(b'{'):
            return
        try:
            message = json.loads(raw)
            if isinstance(message, dict):
                reason = message.get('reason')
                if reason == 'compiler-artifact':
                    self.artifact(message)
                elif reason == 'build-script-executed':
                    self.script(message)
        except (OSError, ValueError, KeyError, TypeError):
            # The build must not fail because the markers could not be kept; no marker is
            # written from here on and the next run cleans as before.
            self.failed = True

    def artifact(self, message):
        target = message['target']
        profile = message['profile']
        descriptor = compile_descriptor(message['package_id'], target, message['features'],
                                        profile['opt_level'], self.plan.root)
        keys = self.plan.groups.get(descriptor)
        if keys is None:
            return
        fresh = message['fresh']
        if type(fresh) is not bool:
            raise ValueError('Cargo artifact has no freshness')
        if target['kind'] == CUSTOM_BUILD:
            self.compiled_scripts.setdefault(message['package_id'], []).append(not fresh)
        self.seen[descriptor] = self.seen.get(descriptor, 0) + 1
        self.fresh[descriptor] = self.fresh.get(descriptor, 0) + (1 if fresh else 0)
        self.outputs.setdefault(descriptor, []).extend(message['filenames'])
        if self.seen[descriptor] == len(keys):
            self.mark(keys, self.fresh[descriptor] == 0, message['package_id'], None,
                      self.outputs[descriptor])

    def script(self, message):
        pkg_id = message['package_id']
        descriptor = script_descriptor(pkg_id)
        keys = self.plan.groups.get(descriptor)
        if keys is None:
            return
        known = self.plan.packages[pkg_id]
        self.pending_inputs.setdefault(pkg_id, []).extend(
            script_inputs(message["out_dir"], known[2], self.environment))
        self.seen[descriptor] = self.seen.get(descriptor, 0) + 1
        self.outputs.setdefault(descriptor, []).append(script_output(message['out_dir']))
        if self.seen[descriptor] == len(keys):
            compiled = self.compiled_scripts.get(pkg_id)
            built = bool(compiled) and all(compiled)
            unique = {canonical(item): item for item in self.pending_inputs[pkg_id]}
            self.mark(keys, built, pkg_id, sorted(unique.values(), key=canonical),
                      self.outputs[descriptor])

    def mark(self, keys, compiled_now, pkg_id, inputs, produced):
        # A unit compiled by this run reflects the sources hashed before cargo started. A unit
        # cargo found fresh is only vouched for when it already had a valid marker.
        if not (compiled_now or all(key in self.carried for key in keys)):
            return
        spec = self.plan.packages[pkg_id][0]
        outputs = output_state(self.directory.parent, produced)
        for key in sorted(set(keys)):
            write_marker(self.directory, {'format': FORMAT, 'key': key, 'package': spec,
                                          'inputs': inputs, 'outputs': outputs})
            self.written += 1


def prepare(directory, arguments, root, packages, context, environment=None):
    """Build the plan, collect the markers that are still valid, then drop all markers."""
    plan = Plan(load_unit_graph(arguments, environment), root, packages, context)
    wanted = {key for keys in plan.required.values() for key in keys}
    directories = {known[0]: known[2] for known in packages.values()}
    carried = {}
    for key, marker in read_markers(directory).items():
        if key not in wanted:
            continue
        try:
            current = (inputs_current(marker, directories[marker['package']], environment)
                       and outputs_current(marker, directory.parent))
        except (OSError, ValueError, KeyError):
            continue
        if current:
            carried[key] = marker
    purge(directory)
    return Tracker(directory, plan, carried, environment)
