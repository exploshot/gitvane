#!/usr/bin/env python3
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import subprocess
import sys
import tomllib
import time

from cargo_cache_freshness import LOCK as CONTENT_LOCK, MANIFEST as CONTENT_MANIFEST, read_manifest
import cargo_units
from cargo_progress import run_build

SOURCE_ROOTS = (
    'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'rustfmt.toml',
    'crates', 'vendor',
)
EXCLUDED = {'target', 'node_modules', '.git', '__pycache__', '.DS_Store'}
# NGG-204
MARKER = '.gitvane-source-v2'
LEGACY_MARKER = '.gitvane-source-v1'
LOCK = '.gitvane-source.lock'
# NGG-265
RECOVERY_JOURNAL = '.gitvane-recovery-v1'
# NGG-2239
LEGACY_JOURNAL_VERSION = 1
JOURNAL_VERSION = 2
OWNED_TARGET_ENV = 'NGG_CARGO_CACHE_TARGET'
CACHE_TAG = 'CACHEDIR.TAG'
CACHE_SIGNATURE = b'Signature: 8a477f597d28d172789f06886806bc55'
# NGG-555
MTIME_LEDGER = '.gitvane-mtimes-v1'
MTIME_LEDGER_VERSION = 1
SHA256_HEX_LENGTH = hashlib.sha256().digest_size * 2
LOWER_HEX_DIGITS = frozenset('0123456789abcdef')
MTIME_FUTURE_TOLERANCE_NS = 5 * 60 * 1_000_000_000
TEST_BINARY_HEADER = re.compile(r'^\s*Running .+ \((\S+)\)$')
TEST_RESULT_HEADER = re.compile(r'^test result: ')
PIPE_READ_BYTES = 4096
COMPILE_FINISHED_HEADER = re.compile(r'^\s*Finished .+ target\(s\) in ')
CLI_PACKAGE = 'gitvane-cli'
CLI_INTEGRATION_TARGET = 'gitvane_cli_integration'
STRUCTURAL_HELPER_PACKAGE = 'git-engine'
STRUCTURAL_HELPER_BINARY = 'gitvane-structural-helper'
NO_RUN_FLAG = '--no-run'
UNIT_SET_DIGEST_LENGTH = 12
DEPENDENCY_ARTIFACT_DIRECTORY = ('debug', 'deps')
DEPENDENCY_ARTIFACT_SUFFIXES = ('.rlib', '.rmeta', '.so', '.dylib')


def dependency_artifact_count(target):
    directory = target.joinpath(*DEPENDENCY_ARTIFACT_DIRECTORY)
    if not directory.is_dir():
        return 0
    return sum(1 for entry in os.scandir(directory) if entry.name.endswith(DEPENDENCY_ARTIFACT_SUFFIXES))


def atomic_write_json(path, data):
    tmp_path = path.parent / f'{path.name}.tmp.{os.getpid()}'
    tmp_path.unlink(missing_ok=True)
    try:
        content = json.dumps(data, indent=2).encode('utf-8')
        with tmp_path.open('wb') as output:
            output.write(content)
            output.flush()
            os.fsync(output.fileno())
        os.replace(tmp_path, path)
    finally:
        tmp_path.unlink(missing_ok=True)


def validate_and_read_json(path, description):
    if not path.exists():
        return None
    if path.is_symlink():
        raise ValueError(f'{description} must not be a symlink')
    if not path.is_file():
        raise ValueError(f'{description} must be a regular file')
    try:
        content = path.read_bytes()
        if not content:
            raise ValueError(f'{description} is empty')
        data = json.loads(content.decode('utf-8'))
    except Exception as error:
        raise ValueError(f'{description} is malformed: {error}') from error
    if not isinstance(data, dict):
        raise ValueError(f'{description} must be a JSON object')
    return data


def parse_scope_selectors(scope_key):
    if not isinstance(scope_key, str):
        raise ValueError('Cargo scope key must be a string')
    try:
        data = json.loads(scope_key)
    except Exception as error:
        raise ValueError(f'Cargo scope key is malformed JSON: {error}') from error
    if not isinstance(data, dict):
        raise ValueError('Cargo scope key must decode to a JSON object')
    config = data.get('configuration')
    if config is not None and (not isinstance(config, dict) or not all(isinstance(k, str) and isinstance(v, str) for k, v in config.items())):
        raise ValueError('Cargo scope key configuration must map strings to strings')
    env_target = data.get('environment_target')
    if env_target is not None and not isinstance(env_target, str):
        raise ValueError('Cargo scope key environment_target must be a string')
    selectors = data.get('selectors')
    if not isinstance(selectors, list) or not all(isinstance(item, str) for item in selectors):
        raise ValueError('Cargo scope key selectors must be a list of strings')
    profile = None
    targets = set()
    i = 0
    while i < len(selectors):
        if selectors[i] == '--profile':
            if i + 1 >= len(selectors) or selectors[i + 1].startswith('-'):
                raise ValueError('Cargo scope key selectors --profile requires a value')
            profile = selectors[i + 1]
            i += 2
        elif selectors[i] == '--target':
            if i + 1 >= len(selectors) or selectors[i + 1].startswith('-'):
                raise ValueError('Cargo scope key selectors --target requires a value')
            targets.add(selectors[i + 1])
            i += 2
        else:
            i += 1
    return config, env_target, targets, profile


def validate_test_sets(scope_val, description):
    test_sets = scope_val.get('test_sets', [])
    if not isinstance(test_sets, list) or not all(isinstance(item, str) for item in test_sets):
        raise ValueError(f'{description} test_sets must be a list of strings')


def validate_journal(data):
    if not isinstance(data, dict):
        raise ValueError('Cargo recovery journal must be a JSON object')
    version = data.get('version')
    if type(version) is not int or version not in (LEGACY_JOURNAL_VERSION, JOURNAL_VERSION):
        raise ValueError('Cargo recovery journal has an unsupported version')
    last_success = data.get('last_success')
    if not isinstance(last_success, dict):
        raise ValueError('Cargo recovery journal last_success must be a dictionary')
    for scope_key, scope_val in last_success.items():
        if not isinstance(scope_key, str) or not isinstance(scope_val, dict):
            raise ValueError('Cargo recovery journal last_success entry is invalid')
        parse_scope_selectors(scope_key)
        packages = scope_val.get('packages')
        if not isinstance(packages, dict) or not all(isinstance(k, str) and isinstance(v, str) for k, v in packages.items()):
            raise ValueError('Cargo recovery journal last_success packages must map strings to strings')
        source = scope_val.get('source')
        if source is not None and not isinstance(source, str):
            raise ValueError('Cargo recovery journal last_success source must be a string')
        workspace = scope_val.get('workspace')
        if workspace is not None and (not isinstance(workspace, list) or not all(isinstance(item, str) for item in workspace)):
            raise ValueError('Cargo recovery journal last_success workspace must be a list of strings')
        validate_test_sets(scope_val, 'Cargo recovery journal last_success')
    attempted = data.get('attempted_packages')
    if not isinstance(attempted, dict) or not all(isinstance(k, str) and isinstance(v, str) for k, v in attempted.items()):
        raise ValueError('Cargo recovery journal attempted_packages must map strings to strings')
    dirty_by_scope = data.get('dirty_by_scope')
    if not isinstance(dirty_by_scope, dict):
        raise ValueError('Cargo recovery journal dirty_by_scope must be a dictionary')
    for scope_key, dirty_list in dirty_by_scope.items():
        if not isinstance(scope_key, str) or not isinstance(dirty_list, list) or not all(isinstance(item, str) for item in dirty_list):
            raise ValueError('Cargo recovery journal dirty_by_scope entries must map strings to string lists')
        parse_scope_selectors(scope_key)


def write_journal(path, last_success, attempted_packages, dirty_by_scope):
    atomic_write_json(path, {
        'version': JOURNAL_VERSION,
        'last_success': last_success,
        'attempted_packages': attempted_packages,
        'dirty_by_scope': dirty_by_scope,
    })


def journaled_dirty_by_scope(journal, last_success):
    if journal['version'] == JOURNAL_VERSION:
        return dict(journal['dirty_by_scope'])
    attempted = journal['attempted_packages']
    return {
        scope: sorted(spec for spec in dirty if attempted.get(spec)
                      != last_success.get(scope, {}).get('packages', {}).get(spec))
        for scope, dirty in journal['dirty_by_scope'].items()
    }


def validate_marker(data):
    if not isinstance(data, dict):
        raise ValueError('Cargo cache marker must be a JSON object')
    scopes = data.get('scopes')
    if not isinstance(scopes, dict):
        raise ValueError('Cargo cache marker scopes must be a dictionary')
    for scope_key, scope_val in scopes.items():
        if not isinstance(scope_key, str) or not isinstance(scope_val, dict):
            raise ValueError('Cargo cache marker scope entry is invalid')
        parse_scope_selectors(scope_key)
        packages = scope_val.get('packages')
        if not isinstance(packages, dict) or not all(isinstance(k, str) and isinstance(v, str) for k, v in packages.items()):
            raise ValueError('Cargo cache marker packages must map strings to strings')
        source = scope_val.get('source')
        if source is not None and not isinstance(source, str):
            raise ValueError('Cargo cache marker source must be a string')
        workspace = scope_val.get('workspace')
        if workspace is not None and (not isinstance(workspace, list) or not all(isinstance(item, str) for item in workspace)):
            raise ValueError('Cargo cache marker workspace must be a list of strings')
        validate_test_sets(scope_val, 'Cargo cache marker')


def scope_covers(covering_scope_key, covered_scope_key):
    c_cfg, c_env, c_targets, c_prof = parse_scope_selectors(covering_scope_key)
    d_cfg, d_env, d_targets, d_prof = parse_scope_selectors(covered_scope_key)
    if c_cfg != d_cfg or c_env != d_env or c_prof != d_prof:
        return False
    if d_targets:
        return d_targets.issubset(c_targets)
    return not c_targets


def is_source_child(name):
    return name not in EXCLUDED


def reject_source_directory_symlink(root, path):
    candidate = root
    for part in path.relative_to(root).parts:
        candidate /= part
        if candidate.is_symlink() and candidate.is_dir():
            raise ValueError(f'Cargo source directory must not be a symlink: '
                             f'{candidate.relative_to(root)}')


def source_tree(root, names=SOURCE_ROOTS):
    files = []
    directories = []
    for name in names:
        path = root / name
        reject_source_directory_symlink(root, path)
        if path.is_file():
            files.append(path)
        elif path.is_dir():
            for directory, children, entries in os.walk(path):
                directories.append(Path(directory))
                children[:] = sorted(child for child in children
                                     if is_source_child(child))
                for child in children:
                    child_path = Path(directory) / child
                    if child_path.is_symlink():
                        raise ValueError(f'Cargo source directory must not be a symlink: '
                                         f'{child_path.relative_to(root)}')
                files.extend(Path(directory) / entry for entry in entries if entry != '.DS_Store')
    return files, directories


def entry_fingerprint(root, path):
    if path.is_dir() and not path.is_symlink():
        listing = sorted(name for name in os.listdir(path) if is_source_child(name))
        content = '\0'.join(listing).encode()
    else:
        content = path.read_bytes()
    return hashlib.sha256(content).hexdigest()


def validate_mtime_ledger(data, now_ns):
    entries = data.get('entries')
    if data.get('version') != MTIME_LEDGER_VERSION or not isinstance(entries, dict):
        raise ValueError('Cargo mtime ledger has an unsupported layout')
    for entry in entries.values():
        if not (isinstance(entry, list) and len(entry) == 2
                and isinstance(entry[0], str) and len(entry[0]) == SHA256_HEX_LENGTH
                and all(digit in LOWER_HEX_DIGITS for digit in entry[0])
                and type(entry[1]) is int
                and 0 <= entry[1] <= now_ns + MTIME_FUTURE_TOLERANCE_NS):
            raise ValueError('Cargo mtime ledger has a malformed entry')
    return entries


def stabilize_mtimes(root, target, paths, now_ns, recorded, content, content_active):
    ledger = target / MTIME_LEDGER
    entries = {}
    restamped = 0
    fingerprint_started = time.monotonic()
    for path in paths:
        relative = path.relative_to(root).as_posix()
        fingerprint = entry_fingerprint(root, path)
        previous = recorded.get(relative)
        if previous is not None and previous[0] == fingerprint:
            mtime_ns = previous[1]
        else:
            mtime_ns = now_ns
            restamped += 1
        if content_active and path.is_file():
            freshness = content.get(relative)
            if freshness is None or freshness['digest'] != fingerprint:
                refreshed_ns = max(now_ns, freshness['stamp'] + 1 if freshness else 0)
            else:
                refreshed_ns = freshness['stamp']
            if refreshed_ns > mtime_ns:
                mtime_ns = refreshed_ns
                if previous is not None and previous[0] == fingerprint:
                    restamped += 1
        entries[relative] = [fingerprint, mtime_ns]
    atomic_write_json(ledger, {'version': MTIME_LEDGER_VERSION, 'entries': entries})
    utime_started = time.monotonic()
    touched = 0
    for path in paths:
        mtime_ns = entries[path.relative_to(root).as_posix()][1]
        if path.lstat().st_mtime_ns != mtime_ns:
            os.utime(path, ns=(mtime_ns, mtime_ns), follow_symlinks=False)
            touched += 1
    return {
        'entries': len(entries), 'restamped': restamped, 'touched': touched,
        'fingerprint_s': round(utime_started - fingerprint_started, 3),
        'utime_s': round(time.monotonic() - utime_started, 3),
    }


def source_digest(root, names=SOURCE_ROOTS):
    digest = hashlib.sha256()
    files, _ = source_tree(root, names)
    if not (root / 'Cargo.toml').is_file():
        raise ValueError('cargo snapshot requires a workspace Cargo.toml')
    for path in sorted(files):
        relative = path.relative_to(root).as_posix().encode()
        digest.update(len(relative).to_bytes(8, 'big'))
        digest.update(relative)
        content = path.read_bytes()
        digest.update(len(content).to_bytes(8, 'big'))
        digest.update(content)
    return digest.hexdigest()


def validate_owned_target(root, target):
    owned = os.environ.get(OWNED_TARGET_ENV)
    if owned is None or Path(owned).resolve() != target or target != root.resolve() / 'target':
        raise ValueError('Cargo cache is not the explicitly owned workspace mount')


def initialize_cache_tag(target):
    tag = target / CACHE_TAG
    if tag.is_symlink():
        raise ValueError('Cargo cache tag must not be a symlink')
    if tag.exists():
        if not tag.is_file() or not tag.read_bytes().startswith(CACHE_SIGNATURE):
            raise ValueError('Cargo cache tag is invalid; refusing to overwrite it')
        return
    with tag.open('xb') as output:
        output.write(CACHE_SIGNATURE + b'\n')



def cargo_configuration():
    root = Path.cwd()
    directories = [root, *root.parents]
    homes = [directory / '.cargo' for directory in directories]
    homes.append(Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo')))
    fingerprints = {}
    for home in homes:
        for name in ('config', 'config.toml'):
            path = home / name
            if not path.is_file():
                continue
            content = path.read_bytes()
            configuration = tomllib.loads(content.decode())
            if 'include' in configuration:
                raise ValueError('Cargo configuration includes are not supported')
            build = configuration.get('build', {})
            if 'target-dir' in build or 'build-dir' in build:
                raise ValueError('Cargo configuration cannot override the owned cache directories')
            fingerprints[str(path)] = hashlib.sha256(content).hexdigest()
    return fingerprints


def clean_selection(arguments):
    if arguments[0] not in ('build', 'zigbuild', 'check', 'test', 'bench', 'run', 'clippy'):
        raise ValueError('Cargo snapshot requires a supported compilation command')
    for name in ('CARGO_BUILD_TARGET_DIR', 'CARGO_BUILD_BUILD_DIR', 'CARGO_BUILD_DIR'):
        if name in os.environ:
            raise ValueError('Cargo environment cannot override the owned cache directories')
    targets = []
    profile = None
    index = 1
    while index < len(arguments):
        argument = arguments[index]
        if argument == '--':
            break
        if argument in ('--target', '--profile'):
            index += 1
            if index == len(arguments) or not arguments[index] or arguments[index].startswith('-'):
                raise ValueError(f'{argument} requires a value')
            value = arguments[index]
            if argument == '--target':
                targets.append(value)
            elif profile is None:
                profile = value
            else:
                raise ValueError('Cargo profile was selected more than once')
        elif argument.startswith('--target='):
            value = argument.removeprefix('--target=')
            if not value:
                raise ValueError('--target requires a value')
            targets.append(value)
        elif argument.startswith('--profile=') or argument in ('--release', '-r'):
            value = argument.removeprefix('--profile=') if argument.startswith('--profile=') else 'release'
            if not value or profile is not None:
                raise ValueError('Cargo profile is empty or selected more than once')
            profile = value
        elif argument == '--config' or argument.startswith('--config='):
            raise ValueError('Cargo command-line configuration overrides are not supported')
        elif argument == '--target-dir' or argument.startswith('--target-dir='):
            raise ValueError('Cargo target directory must use the explicitly owned cache mount')
        index += 1
    if profile is None:
        profile = 'release' if arguments[0] == 'bench' else 'dev'
    selectors = ['--profile', profile]
    for target in sorted(set(targets)):
        selectors.extend(['--target', target])
    scope = json.dumps({'selectors': selectors, 'environment_target': os.environ.get('CARGO_BUILD_TARGET'), 'configuration': cargo_configuration()}, sort_keys=True)
    return selectors, scope


def test_unit_set(arguments):
    if arguments[0] != 'test':
        return None
    selection = arguments[:arguments.index('--')] if '--' in arguments else arguments
    key = json.dumps([argument for argument in selection if argument != NO_RUN_FLAG])
    return hashlib.sha256(key.encode()).hexdigest()[:UNIT_SET_DIGEST_LENGTH]


def artifact_command(arguments):
    if arguments[0] != 'build':
        return None
    command = []
    index = 0
    while index < len(arguments) and arguments[index] != '--':
        argument = arguments[index]
        if argument == '--message-format':
            if index + 1 >= len(arguments) or arguments[index + 1] == '--':
                raise ValueError('--message-format requires a value')
            index += 2
            continue
        if argument.startswith('--message-format='):
            index += 1
            continue
        command.append(argument)
        index += 1
    command.append('--message-format=json-render-diagnostics')
    return ['cargo', *command]


def cli_integration_requires_helper(arguments):
    if arguments[0] != 'test':
        return False
    options = arguments[:arguments.index('--')] if '--' in arguments else arguments
    packages = set()
    tests = set()
    for index, argument in enumerate(options):
        if argument in ('-p', '--package') and index + 1 < len(options):
            packages.add(options[index + 1])
        elif argument == '--test' and index + 1 < len(options):
            tests.add(options[index + 1])
        elif argument.startswith('--package='):
            packages.add(argument.partition('=')[2])
        elif argument.startswith('--test='):
            tests.add(argument.partition('=')[2])
    return CLI_PACKAGE in packages and CLI_INTEGRATION_TARGET in tests


def report_artifacts(command, target, tracker=None):
    pending = b''

    def report_line(line):
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            print(line, end='', file=sys.stderr, flush=True)
            return
        if not isinstance(message, dict):
            raise ValueError('Cargo progress message must be a JSON object')
        if tracker is not None:
            tracker.observe_line(line.encode())
        if message.get('reason') == 'compiler-artifact':
            artifact = message.get('target')
            if not isinstance(artifact, dict) or not isinstance(artifact.get('name'), str):
                raise ValueError('Cargo compiler artifact has no target name')
            print(f"cargo snapshot: artifact {artifact['name']}", file=sys.stderr, flush=True)
        elif message.get('reason') == 'compiler-message':
            diagnostic = message.get('message')
            if isinstance(diagnostic, dict) and isinstance(diagnostic.get('rendered'), str):
                print(diagnostic['rendered'], end='', file=sys.stderr, flush=True)

    def report_output(chunk):
        nonlocal pending
        *lines, pending = (pending + chunk).split(b'\n')
        for raw in lines:
            report_line(raw.decode(errors='replace') + '\n')
    try:
        run_build(command, target, output=report_output)
    finally:
        if pending:
            report_line(pending.decode(errors='replace'))


def tee_stdout(tracker):
    """run_build keywords that pass cargo's stdout through byte for byte and feed the tracker."""
    pending = b''

    def tee(chunk):
        nonlocal pending
        sys.stdout.buffer.write(chunk)
        sys.stdout.buffer.flush()
        *lines, pending = (pending + chunk).split(b'\n')
        for raw in lines:
            tracker.observe_line(raw)
    return {'output': tee, 'merge_stderr': False}


def prepare_units(arguments, root, target, scope, local_packages, digests, needs_clean, trace):
    """Return a tracker, or None. Markers are consumed here whatever happens next."""
    directory = target / cargo_units.DIRECTORY
    try:
        if not needs_clean or not cargo_units.supported(arguments):
            cargo_units.purge(directory)
            return None
        rustc = subprocess.run(['rustc', '-vV'], capture_output=True, text=True, check=True).stdout
        context = cargo_units.key_context(
            scope, arguments[0], source_digest(root, ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml']), rustc)
        packages = {}
        for package in local_packages:
            spec = f"{package['name']}@{package['version']}"
            packages[package['id']] = (spec, digests[spec], Path(package['manifest_path']).parent)
        return cargo_units.prepare(directory, arguments, root, packages, context)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        trace('units_unavailable', error=type(error).__name__)
        try:
            cargo_units.purge(directory)
        except OSError:
            pass
        return None


def run_test_command(arguments, trace, cargo_started):
    binary = None
    binary_started = None
    compile_reported = False
    with subprocess.Popen(['cargo', *arguments], stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT) as process:
        pending = b''
        while chunk := os.read(process.stdout.fileno(), PIPE_READ_BYTES):
            sys.stdout.buffer.write(chunk)
            sys.stdout.buffer.flush()
            *lines, pending = (pending + chunk).split(b'\n')
            for raw in lines:
                line = raw.decode(errors='replace')
                if not compile_reported and COMPILE_FINISHED_HEADER.match(line):
                    trace('cargo_compile_done', compile_elapsed_s=round(time.monotonic() - cargo_started, 3))
                    compile_reported = True
                header = TEST_BINARY_HEADER.match(line)
                if header:
                    binary = header.group(1)
                    binary_started = time.monotonic()
                elif binary is not None and TEST_RESULT_HEADER.match(line):
                    trace('test_binary_done', binary=binary,
                          run_elapsed_s=round(time.monotonic() - binary_started, 3))
                    binary = None
                    binary_started = None
        status = process.wait()
    if status:
        raise subprocess.CalledProcessError(status, ['cargo', *arguments])


def compile_snapshot(arguments):
    started = time.monotonic()

    def trace(event, **fields):
        print('cargo snapshot: ' + json.dumps({
            'event': event, 'elapsed_s': round(time.monotonic() - started, 3), **fields,
        }, sort_keys=True), file=sys.stderr, flush=True)

    if not arguments:
        raise ValueError('cargo snapshot requires a Cargo command')
    selectors, scope = clean_selection(arguments)
    root = Path.cwd()
    requested = Path(os.environ.get('CARGO_TARGET_DIR', root / 'target'))
    if requested.is_symlink():
        raise ValueError('Cargo target must not be a symlink')
    target = requested.resolve()
    validate_owned_target(root, target)
    target.mkdir(parents=True, exist_ok=True)
    trace('lock_wait', scope=hashlib.sha256(scope.encode()).hexdigest()[:12])
    with (target / LOCK).open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        trace('lock_acquired')
        initialize_cache_tag(target)
        now_ns = time.time_ns()
        raw_mtimes = validate_and_read_json(target / MTIME_LEDGER, 'Cargo mtime ledger')
        recorded_mtimes = {} if raw_mtimes is None else validate_mtime_ledger(raw_mtimes, now_ns)
        content_path = target / CONTENT_MANIFEST
        recorded_content = read_manifest(content_path)
        content_active = content_path.exists() or (target / CONTENT_LOCK).exists()
        (target / LEGACY_MARKER).unlink(missing_ok=True)
        # NGG-265
        journal_file = target / RECOVERY_JOURNAL
        raw_journal = validate_and_read_json(journal_file, 'Cargo recovery journal')
        if raw_journal is not None:
            validate_journal(raw_journal)
            journal_data = raw_journal
        else:
            journal_data = None

        marker = target / MARKER
        raw_marker = validate_and_read_json(marker, 'Cargo cache marker')
        if raw_marker is not None:
            validate_marker(raw_marker)
            recorded_marker = raw_marker
        else:
            recorded_marker = {}

        trace('cache_state', marker_present=raw_marker is not None, journal_present=raw_journal is not None,
              dependency_artifacts=dependency_artifact_count(target))
        if journal_data is not None:
            last_success = dict(journal_data['last_success'])
            attempted_packages = dict(journal_data['attempted_packages'])
            if recorded_marker.get('scopes'):
                for m_scope, m_val in recorded_marker['scopes'].items():
                    last_success[m_scope] = m_val
            dirty_by_scope = journaled_dirty_by_scope(journal_data, last_success)
        else:
            last_success = dict(recorded_marker.get('scopes', {}))
            attempted_packages = {}
            dirty_by_scope = {}

        if marker.exists():
            write_journal(journal_file, last_success, attempted_packages, dirty_by_scope)
            marker.unlink(missing_ok=True)

        trace('global_hash_start')
        current = source_digest(root)
        trace('global_hash_done', source=current[:12])
        previous_success = last_success.get(scope, {})
        source_changed = (previous_success.get('source') != current)
        previous_source = previous_success.get('source')
        trace('scope_state', previous_source=previous_source[:12] if previous_source else None, source_changed=source_changed)

        unit_set = test_unit_set(arguments)
        warmed_sets = [] if source_changed else list(previous_success.get('test_sets', []))
        if unit_set is not None:
            trace('test_unit_set', set=unit_set,
                  state='warm' if unit_set in warmed_sets else 'cold')

        current_configuration, current_env_target, _, _ = parse_scope_selectors(scope)

        prior_dirty = {spec for dirty_list in dirty_by_scope.values() for spec in dirty_list}

        needs_clean = source_changed or bool(prior_dirty)

        trace('metadata_start')
        metadata = json.loads(subprocess.check_output([
            'cargo', 'metadata', '--locked', '--format-version', '1',
        ], text=True))
        trace('metadata_done')
        workspace_members = set(metadata['workspace_members'])
        local_packages = [package for package in metadata['packages'] if package['source'] is None]
        if not local_packages:
            raise ValueError('cargo metadata contains no local packages to invalidate')

        workspace_specs = sorted([
            f"{p['name']}@{p['version']}" for p in local_packages if p['id'] in workspace_members
        ])

        trace('package_hash_start', packages=len(local_packages))
        current_package_digests = {}
        for package in local_packages:
            spec = f"{package['name']}@{package['version']}"
            directory = Path(package['manifest_path']).parent
            content = source_digest(root, [directory.relative_to(root).as_posix()])
            current_package_digests[spec] = content

        trace('package_hash_done', packages=len(current_package_digests))
        previous_packages = dict(previous_success.get('packages', {}))
        clean_reasons = {}
        changed_packages = []
        for package in local_packages:
            spec = f"{package['name']}@{package['version']}"
            content = current_package_digests[spec]
            prev_content = previous_packages.get(spec)
            if prev_content is None and package['id'] not in workspace_members:
                for other_k, other_v in last_success.items():
                    o_cfg, o_env, _, _ = parse_scope_selectors(other_k)
                    if o_cfg == current_configuration and o_env == current_env_target:
                        cand = other_v.get('packages', {}).get(spec)
                        if cand is not None:
                            prev_content = cand
                            break
                if prev_content is None and spec in attempted_packages:
                    prev_content = attempted_packages[spec]
            if prev_content != content:
                changed_packages.append(spec)
                clean_reasons[spec] = ['missing' if prev_content is None else 'changed']
            trace('package_digest', package=spec, current=content[:12], previous=prev_content[:12] if prev_content else None)

        attempted_packages.update(current_package_digests)

        packages_to_clean = []
        if needs_clean:
            dirty_to_clean = set(changed_packages)
            for dirty_spec in prior_dirty:
                if any(f"{p['name']}@{p['version']}" == dirty_spec for p in local_packages):
                    dirty_to_clean.add(dirty_spec)
                    clean_reasons.setdefault(dirty_spec, []).append('prior_dirty')

            if not dirty_to_clean:
                packages_to_clean = list(workspace_specs)
                for spec in packages_to_clean:
                    clean_reasons[spec] = ['workspace_source_change']
            else:
                packages_to_clean = sorted(dirty_to_clean)

            if not packages_to_clean:
                raise ValueError('cargo metadata contains no local packages to invalidate')

        trace('clean_selection', needed=needs_clean, packages={spec: clean_reasons[spec] for spec in packages_to_clean})
        dirty_by_scope[scope] = packages_to_clean
        write_journal(journal_file, last_success, attempted_packages, dirty_by_scope)

        tracker = prepare_units(arguments, root, target, scope, local_packages,
                                current_package_digests, needs_clean, trace)
        # NGG-4143: the journal keeps every candidate as dirty; only packages without
        # a finished marker for each of their units are cleaned.
        kept = [spec for spec in packages_to_clean if tracker is not None and tracker.finished(spec)]
        if kept:
            trace('kept_finished', packages=kept)
            packages_to_clean = [spec for spec in packages_to_clean if spec not in kept]

        if needs_clean and packages_to_clean:
            clean = ['cargo', 'clean', '--target-dir', str(target), *selectors]
            package_names = {
                f"{package['name']}@{package['version']}": package['name']
                for package in local_packages
            }
            for package in packages_to_clean:
                clean.extend(['-p', package_names[package]])
            trace('cleanup_start')
            subprocess.run(clean, check=True)
            trace('cleanup_done')

        source_files, source_directories = source_tree(root)
        stabilized = stabilize_mtimes(
            root, target, [*source_files, *source_directories], now_ns,
            recorded_mtimes, recorded_content, content_active)
        trace('mtimes_stabilized', **stabilized)
        cargo_started = time.monotonic()
        if cli_integration_requires_helper(arguments):
            subprocess.run([
                'cargo', 'build', '--locked', *selectors, '-p', STRUCTURAL_HELPER_PACKAGE,
                '--bin', STRUCTURAL_HELPER_BINARY,
            ], check=True)
        trace('cargo_start', command=arguments[0])
        artifact_pass = artifact_command(arguments)
        if artifact_pass is not None:
            report_artifacts(artifact_pass, target, tracker)
            trace('cargo_artifact_done', command=arguments[0],
                  compile_elapsed_s=round(time.monotonic() - cargo_started, 3))
        execution_started = time.monotonic()
        teeing = (artifact_pass is None and tracker is not None
                  and cargo_units.message_format_is_json(arguments))
        if arguments[0] == 'test' and '--no-run' not in arguments:
            run_test_command(arguments, trace, cargo_started)
        elif artifact_pass is not None or teeing:
            run_build(['cargo', *arguments], target, **(tee_stdout(tracker) if teeing else {}))
        else:
            subprocess.run(['cargo', *arguments], check=True)
        trace('cargo_done', command=arguments[0],
              command_elapsed_s=round(time.monotonic() - execution_started, 3),
              build_elapsed_s=round(time.monotonic() - cargo_started, 3))

        cargo_units.purge(target / cargo_units.DIRECTORY)
        dirty_by_scope = {k: v for k, v in dirty_by_scope.items() if not scope_covers(scope, k)}

        last_success = {key: value for key, value in last_success.items() if value.get('source') == current}
        last_success[scope] = {
            'source': current,
            'packages': current_package_digests,
            'workspace': workspace_specs,
            'test_sets': sorted({*warmed_sets, *([unit_set] if unit_set else [])}),
        }

        atomic_write_json(marker, {'scopes': last_success})

        if not dirty_by_scope:
            journal_file.unlink(missing_ok=True)
        else:
            write_journal(journal_file, last_success, attempted_packages, dirty_by_scope)


if __name__ == '__main__':
    try:
        _, open_files = resource.getrlimit(resource.RLIMIT_NOFILE)
        resource.setrlimit(resource.RLIMIT_NOFILE, (open_files, open_files))
        compile_snapshot(sys.argv[1:])
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f'cargo snapshot: {error}', file=sys.stderr)
        sys.exit(1)
