#!/usr/bin/env python3
import argparse
import copy
import contextvars
from contextlib import ExitStack, contextmanager
import ctypes
import errno
import fcntl
import hashlib
import importlib.util
import math
import os
from pathlib import Path, PurePosixPath
import re
import select
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import uuid
from urllib.parse import urlparse


NIX_SOCKET = Path('/nix/var/nix/daemon-socket/socket')
PROBE_DEFAULT_SECONDS = 120
CONTAINER_INSPECT_FIELDS = ('{{.State.Running}}', '{{.HostConfig.NetworkMode}}', '{{len .NetworkSettings.Networks}}')
CONTAINER_INSPECT_FORMAT = ' '.join(CONTAINER_INSPECT_FIELDS)
NO_NETWORK_MODE = 'none'
SHARED_NETWORK_PREFIX = 'container:'
ENGINE_RESOLVE_NAME = 'registry.dagger.io'
ENGINE_RESOLVER = ('getent', 'hosts', ENGINE_RESOLVE_NAME)
EXEC_UNAVAILABLE_STATUSES = (126, 127)
SILENCE_DEADLINE = contextvars.ContextVar('gate_silence_deadline', default=None)
SILENCE_LOG = contextvars.ContextVar('gate_silence_log', default=None)
SIGNAL_WAKEUP_FD = contextvars.ContextVar('gate_signal_wakeup_fd', default=None)
POLL_SECONDS = 1
SILENCE_POLL_DIVISOR = 4
BUSY_STATUS = 17
STOP_SECONDS = 3
KILL_WAIT_SECONDS = 0.2
POST_VERDICT_TERM_SECONDS = 0.2
POST_EXIT_DRAIN_SECONDS = 1
DIAGNOSTIC_WRITE_SECONDS = 0.2
NESTED_CLEANUP_SECONDS = (DIAGNOSTIC_WRITE_SECONDS + POST_VERDICT_TERM_SECONDS
                          + POST_EXIT_DRAIN_SECONDS)
PIPE_LINK_FORMAT = 'pipe:[{}]'
OUTPUT_CHUNK_BYTES = 65536
FILE_PERMISSION_MASK = 0o777
AT_FDCWD = -100
RENAME_EXCHANGE = 2
RED = 'GATE RED'
GREEN = 'GATE GREEN'
ROOT = Path(__file__).resolve().parents[2]
GATE_SUMMARY = ROOT / 'tools/ci/gate_summary.py'
GIT_HOOKS_PATH = Path('.claude/hooks/git')
GUARD_FILES = Path('tools/ci/guard-files.txt')
GUARD_DIRECTORIES = ('.claude/hooks', '.codex/hooks', 'tools/shims', 'tools/youtrack')
SCHEMA_RECOVERY = 'git submodule update --init'
OCTOKIT_SCHEMA = Path('crates/providers/graphql/octokit/schema.graphql')
EXECUTABLE_GIT_MODE = '100755'
GITLINK_MODE = b'160000'
GATE_MODULE = 'ci'
LINUX_PROC = Path('/proc')
LINUX_PROC_STATE_FIELD = 0
LINUX_PROC_PARENT_FIELD = 1
LINUX_PROC_GROUP_FIELD = 2
LINUX_PROC_SESSION_FIELD = 3
LINUX_PROC_NUMERIC_FIELDS = (LINUX_PROC_PARENT_FIELD, LINUX_PROC_GROUP_FIELD,
                             LINUX_PROC_SESSION_FIELD)
DEAD_PROCESS_STATES = {b'Z', b'X', b'x'}
UNKNOWN_LINUX_MEMBER = object()
MODULE_FLAGS = ('-m', '--mod')
SOURCE_ARGUMENT = '--source=.'
FAST_GATE_LOG = '.gate.fast.log'
FAST_GATE_STAMP = '.gate.fast.sha'
ENV_FILES = ('.env.dagger', '.env.dagger.local')
ENV_READER = ROOT / 'tools/ci/read_dagger_var.py'
MAKE_FACT_PREFIX = 'FACT.'
EVIDENCE_LOCK_NAME = 'gate.evidence.lock'
RAW_LOG_NAME = 'gate.raw.log'
LEASE_CLIENT = ROOT / 'ci/dagger-lease/dagger-lease'
LEASE_UNAVAILABLE_STATUS = 75
LEASE_LOST_STATUS = 76
LEASE_OFF = '0'
LEASE_PROFILE_FAST = 'verify-fast'
LEASE_REPOSITORY = 'exploshot/next-git-gui'
LEASE_ACTIVE_VARIABLE = 'DAGGER_LEASE_ACTIVE'
LEASE_ENGINE_ID_VARIABLE = 'DAGGER_ENGINE_ID'
LEASE_CONFIG_DIRECTORY = Path('.config/dagger-broker')
LEASE_URL_FILE_NAME = 'url'
LEASE_TOKEN_FILE_NAME = 'token'
CACHE_STATE_FILE_VARIABLE = 'DAGGER_LEASE_CACHE_STATE_FILE'
CACHE_CONTENT_LINE = re.compile(rb'(?m)(?:^|\| )cargo content: checked=(\d+) changed=(\d+)\r?$')
CACHE_WARM_CHANGED_DIVISOR = 10
FAST_BUDGET_LINE = re.compile(rb'fast gate exceeded the \d+ minute wall clock budget')
LEASE_STATE_LOST = 'lost'
LEASE_STATE_TIME_LIMIT = 'time-limit'
LEASE_UNSAFE_JOB_CHARACTERS = re.compile(r'[^a-z0-9]+')
LEASE_FORWARDED_SIGNALS = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
FLAKE = ROOT / 'flake.nix'
ENGINE_VERSION = re.compile(r'^\s*daggerVersion = "([^"]+)";\s*$', re.MULTILINE)
PINNED_DAGGER = ('dagger', 'call', '--progress', 'plain', '-m', GATE_MODULE)
CACHE_SLOT_PATTERN = re.compile(r'[a-z0-9]{1,8}')
CACHE_SLOT_OPTION = '--cache-slot='
ENGINE_SLOTS_OPTION = '--engine-slots='
ENGINE_SLOTS_VARIABLE = 'DAGGER_ENGINE_SLOTS'
ENGINE_MEMORY_OPTION = '--engine-memory-bytes='
ENGINE_LEASED_OPTION = '--engine-leased=true'
ENGINE_MEMORY_VARIABLE = 'DAGGER_ENGINE_MEMORY_BYTES'
ENGINE_SLOTS_PATTERN = re.compile(r'[1-9][0-9]*')
LOCAL_DOCKER_PREFIXES = ('docker-image://', 'docker-container://')
VERIFY_MINUTES_OPTION = '--verify-minutes='
DEFAULT_VERIFY_MINUTES = 30
MAX_VERIFY_MINUTES = DEFAULT_VERIFY_MINUTES
VERIFY_GRACE_SECONDS = 900
SECONDS_PER_MINUTE = 60
VERIFY_NUMERIC_OPTIONS = ('--cargo-jobs=', '--lane-concurrency=', '--verify-minutes=')
LANE_TARGETS_OPTION = '--lane-targets='
FAST_LANES_RECORD = '.gate.fast.lanes'
LANE_ENTRY = re.compile(r'([A-Za-z0-9_-]+):([A-Za-z0-9_]+(?:,[A-Za-z0-9_]+)*)')
CHANGED_PATHS_OPTION = '--changed-paths='
VERIFY_OPTIONAL_FLAGS = ('--run-id=', '--macos-sdk=', CHANGED_PATHS_OPTION, LANE_TARGETS_OPTION)
NIX_RECOVERY = ('sudo launchctl kickstart -k system/systems.determinate.nix-daemon'
                if sys.platform == 'darwin' else 'sudo systemctl restart nix-daemon')


def verdict(path, state, message):
    Path(path).write_text(f'{state}\n{message}\n')


def probe_seconds():
    seconds = float(os.environ.get('GATE_PROBE_SECONDS', PROBE_DEFAULT_SECONDS))
    if not math.isfinite(seconds) or seconds <= 0:
        raise ValueError('GATE_PROBE_SECONDS must be a finite positive number')
    return seconds


class GateSilenceTimeout(Exception):
    pass


class GateInterrupted(Exception):
    def __init__(self, signum):
        self.signum = signum


class GitRepositoryUnavailable(RuntimeError):
    pass


def bounded_seconds():
    deadline = SILENCE_DEADLINE.get()
    seconds = probe_seconds()
    if deadline is not None:
        seconds = min(seconds, deadline - time.monotonic())
    if seconds <= 0:
        raise GateSilenceTimeout('Gate silence bound expired during preflight')
    return seconds


def bounded_probe_seconds():
    seconds = probe_seconds()
    deadline = SILENCE_DEADLINE.get()
    if deadline is None:
        return seconds, False
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise GateSilenceTimeout('Gate silence bound expired during preflight')
    if remaining < seconds:
        timeout = (max(0, remaining - KILL_WAIT_SECONDS)
                   if remaining < 2 * KILL_WAIT_SECONDS else remaining)
        return timeout, True
    return seconds, False


@contextmanager
def alarm_blocked():
    previous = signal.pthread_sigmask(signal.SIG_BLOCK, ())
    try:
        signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGALRM})
        yield
    finally:
        signal.pthread_sigmask(signal.SIG_SETMASK, previous)


@contextmanager
def preparation_deadline():
    deadline = SILENCE_DEADLINE.get()
    if deadline is None:
        raise ValueError('Verification preparation requires a silence deadline')
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise GateSilenceTimeout('Gate silence bound expired during verification preparation')
    previous_handler = signal.getsignal(signal.SIGALRM)
    previous_timer = signal.getitimer(signal.ITIMER_REAL)
    started = time.monotonic()
    preparing = True

    def expired(_signum, _frame):
        if preparing:
            raise GateSilenceTimeout('Gate silence bound expired during verification preparation')

    def finish():
        nonlocal preparing
        signal.setitimer(signal.ITIMER_REAL, 0)
        preparing = False
        if time.monotonic() >= deadline:
            raise GateSilenceTimeout('Gate silence bound expired during verification preparation')

    signal.signal(signal.SIGALRM, expired)
    signal.setitimer(signal.ITIMER_REAL, remaining)
    try:
        yield finish
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, previous_handler)
        if previous_timer[0] > 0:
            elapsed = time.monotonic() - started
            signal.setitimer(signal.ITIMER_REAL,
                             max(previous_timer[0] - elapsed, 0.000001), previous_timer[1])


def start_child(command, **options):
    bounded_seconds()
    process = None
    try:
        record_session = options.pop('record_session', True)
        environment = options.get('env')
        child_environment = os.environ if environment is None else environment
        sessions = child_environment.get('GATE_CHILD_SESSIONS') if record_session else None
        if sessions is not None:
            command = [sys.executable, str(Path(__file__).resolve()), 'session-exec',
                       '--sessions', sessions, '--', *command]
        with alarm_blocked():
            process = subprocess.Popen(command, start_new_session=True, **options)
        return process
    except BaseException:
        if process is not None:
            stop(process)
        raise


def stop_probe(process, error, outer_limited):
    try:
        if isinstance(error, subprocess.TimeoutExpired) and outer_limited:
            stop(process, deadline=time.monotonic())
        elif isinstance(error, subprocess.TimeoutExpired) and process.poll() is not None:
            stop(process, deadline=time.monotonic() + STOP_SECONDS)
        else:
            stop(process)
    finally:
        if process.stdout is not None:
            process.stdout.close()
        if process.stderr is not None:
            process.stderr.close()


@alarm_blocked()
def probe_command(command, environment=None, cwd=None, stdout=subprocess.PIPE,
                  text=False, check=False):
    process = None
    outer_limited = False
    try:
        process = start_child(command, stdout=stdout, stderr=subprocess.PIPE,
                              env=environment, cwd=cwd, text=text)
        timeout, outer_limited = bounded_probe_seconds()
        stdout, stderr = process.communicate(timeout=timeout)
        result = subprocess.CompletedProcess(command, process.returncode, stdout, stderr)
        if check:
            result.check_returncode()
        return result
    except BaseException as error:
        if process is not None:
            try:
                if isinstance(error, subprocess.TimeoutExpired) and outer_limited:
                    log = SILENCE_LOG.get()
                    if log is not None:
                        verdict(log, RED, 'Gate silence bound expired during preflight')
            finally:
                stop_probe(process, error, outer_limited)
        if isinstance(error, subprocess.TimeoutExpired) and (outer_limited or
                (SILENCE_DEADLINE.get() is not None
                 and time.monotonic() >= SILENCE_DEADLINE.get())):
            raise GateSilenceTimeout('Gate silence bound expired during preflight') from error
        raise


def dagger_variable(name):
    try:
        result = probe_command([sys.executable, str(ENV_READER), name, *ENV_FILES], check=True)
    except subprocess.CalledProcessError as error:
        raise ValueError(f'Cannot read {name} from Dagger settings') from error
    value = result.stdout.decode().strip()
    if value in {'__INVALID_DAGGER_VAR__', '__MISSING_DAGGER_MAIN_WORKTREE__'}:
        raise ValueError(f'Invalid Dagger settings for {name}: {value}')
    return value


def settings_available():
    return (ROOT / '.git').exists() or any((ROOT / name).exists() for name in ENV_FILES)


def lease_setting(name, environment):
    return environment.get(name) or (dagger_variable(name) if settings_available() else '')


def lease_url(environment, config_directory):
    url = lease_setting('DAGGER_BROKER_URL', environment)
    if url:
        return url
    explicit = lease_setting('DAGGER_BROKER_URL_FILE', environment)
    path = Path(explicit) if explicit else config_directory / LEASE_URL_FILE_NAME
    if not explicit and not path.is_file():
        return ''
    try:
        return path.read_text().strip()
    except (OSError, UnicodeError) as error:
        raise ValueError('Cannot read the broker URL file') from error


def lease_config(environment=None, home=None):
    environment = os.environ if environment is None else environment
    config_directory = (Path.home() if home is None else home) / LEASE_CONFIG_DIRECTORY
    token_file = lease_setting('DAGGER_BROKER_TOKEN_FILE', environment)
    default_token = config_directory / LEASE_TOKEN_FILE_NAME
    if not token_file and default_token.is_file():
        token_file = str(default_token)
    url = lease_url(environment, config_directory)
    return (url, token_file) if url and token_file else None


def lease_active():
    return (LEASE_ACTIVE_VARIABLE not in os.environ
            and LEASE_ENGINE_ID_VARIABLE not in os.environ
            and lease_setting('DAGGER_LEASE', os.environ) != LEASE_OFF
            and lease_config() is not None)


def lease_job_id(goal):
    return f'desk-{os.getpid()}-{LEASE_UNSAFE_JOB_CHARACTERS.sub("-", goal.lower()).strip("-")}'


def goal_log(goal):
    return FAST_GATE_LOG if goal == 'verify-fast' else '.gate.log'


def invalidate_verification(goal, log, message):
    if goal in ('verify', 'verify-fast'):
        Path(FAST_GATE_STAMP if goal == 'verify-fast' else '.gate.sha').unlink(missing_ok=True)
        if goal == 'verify-fast':
            Path(FAST_LANES_RECORD).unlink(missing_ok=True)
        verdict(log, RED, message)


def lease_exec(args):
    try:
        log = goal_log(args.goal)
    except ValueError as error:
        print(f'gate-lease: {error}', file=sys.stderr)
        return 1
    invalidate_verification(args.goal, log, 'Gate verification has not completed')
    try:
        url, token_file = lease_config()
    except ValueError as error:
        print(f'gate-lease: {error}', file=sys.stderr)
        return 1
    environment = os.environ.copy()
    environment['DAGGER_BROKER_URL'] = url
    environment['DAGGER_BROKER_TOKEN_FILE'] = token_file
    environment[LEASE_ACTIVE_VARIABLE] = '1'
    profile = ['--profile', LEASE_PROFILE_FAST] if args.goal == LEASE_PROFILE_FAST else []
    process = subprocess.Popen(
        [sys.executable, str(LEASE_CLIENT), '--require', '--repo', LEASE_REPOSITORY,
         '--job-id', lease_job_id(args.goal), *profile, '--', 'make', '--no-print-directory',
         *args.goal.split()], env=environment)
    previous = {signum: signal.signal(signum, lambda signum, _frame: process.send_signal(signum))
                for signum in LEASE_FORWARDED_SIGNALS}
    try:
        status = process.wait()
    finally:
        for signum, handler in previous.items():
            signal.signal(signum, handler)
    if status == LEASE_UNAVAILABLE_STATUS:
        invalidate_verification(args.goal, log, 'No engine leased; verification not run')
        print(f'gate-lease: no engine leased for {args.goal}; unverified, not retrying',
              file=sys.stderr)
    if status == LEASE_LOST_STATUS:
        # the client exits 76 also when the command had finished before the loss was noticed: evidence it wrote is void
        invalidate_verification(args.goal, log, 'Engine lease lost during verification; verification not trusted')
        print(f'gate-lease: engine lease lost during {args.goal}; unverified, not retrying',
              file=sys.stderr)
    return status


def routed_engine(args):
    environment = os.environ
    engine = args.engine or environment.get('_EXPERIMENTAL_DAGGER_RUNNER_HOST')
    optional_empty = environment.get('DAGGER_ENGINE_OPTIONAL') == 'yes' and not engine
    if not engine and settings_available() and not optional_empty:
        engine = dagger_variable('_EXPERIMENTAL_DAGGER_RUNNER_HOST')
    docker_host = args.docker_host
    if not args.engine and not docker_host:
        docker_host = environment.get('DOCKER_HOST')
        if not docker_host and settings_available():
            docker_host = dagger_variable('DOCKER_HOST')
    if not engine and not optional_empty:
        version = ENGINE_VERSION.search(FLAKE.read_text())
        if version is None:
            raise ValueError('Cannot read daggerVersion from flake.nix')
        engine = f'docker-image://registry.dagger.io/engine:v{version.group(1)}'
        docker_host = ''
    return engine, docker_host


def managed_environment(args):
    environment = os.environ.copy()
    engine, docker_host = routed_engine(args)
    if not docker_host:
        environment.pop('DOCKER_HOST', None)
    if docker_host:
        environment['DOCKER_HOST'] = docker_host
    environment['_EXPERIMENTAL_DAGGER_RUNNER_HOST'] = engine
    if getattr(args, 'action', None) in ('verify', 'run'):
        failure = schema_check() or hook_index_check() or nix_check() or engine_check(engine, docker_host, environment)
    elif engine.startswith('docker-image://'):
        failure = engine_check(engine, docker_host, environment)
    else:
        failure = None
    if failure:
        raise ValueError(failure)
    shell = probe_command(['nix', 'develop', '--command', 'env', '-0'], environment)
    if shell.returncode:
        raise ValueError(f'Nix dev shell failed ({shell.stderr.decode(errors="replace")})')
    entries = shell.stdout.split(b'\0')
    if not entries or entries[-1] != b'':
        raise ValueError('Nix dev shell returned invalid environment')
    result = {}
    for entry in entries[:-1]:
        key, separator, value = entry.partition(b'=')
        if not separator or not key:
            raise ValueError('Nix dev shell returned invalid environment')
        result[os.fsdecode(key)] = os.fsdecode(value)
    return result


def nix_check(socket_path=NIX_SOCKET):
    if not socket_path.is_socket():
        return f'Nix daemon socket {socket_path} is unavailable; recover: {NIX_RECOVERY}'
    try:
        result = probe_command(['nix', 'store', 'ping', '--store', 'daemon'])
    except (OSError, subprocess.SubprocessError) as error:
        return f'Nix daemon protocol probe failed ({error}); recover: {NIX_RECOVERY}'
    if result.returncode:
        return f'Nix daemon protocol probe failed at {socket_path}; recover: {NIX_RECOVERY}'
    return None


def engine_check(engine, docker_host, environment=None):
    parsed = urlparse(engine)
    if not engine or parsed.scheme in {'docker-container', 'docker-image'}:
        if shutil.which('docker') is None:
            return 'Dagger engine unreachable: docker is missing; recover: start Docker and run docker info'
        try:
            result = probe_command(['docker', 'info'], environment)
        except (OSError, subprocess.SubprocessError) as error:
            return f'Dagger engine unreachable at {docker_host or "local Docker"} ({error}); recover: start Docker and run docker info'
        if result.returncode:
            return f'Dagger engine unreachable at {docker_host or "local Docker"}; recover: start Docker and run docker info'
        if parsed.scheme == 'docker-container':
            name = parsed.netloc or parsed.path.lstrip('/')
            try:
                result = probe_command(
                    ['docker', 'inspect', '--format', CONTAINER_INSPECT_FORMAT, name], environment)
            except (OSError, subprocess.SubprocessError) as error:
                return f'Dagger engine unreachable at {engine} ({error}); recover: docker ps -a'
            if result.returncode:
                return f'Dagger engine unreachable at {engine}; recover: docker ps -a'
            fields = result.stdout.decode().split()
            if len(fields) != len(CONTAINER_INSPECT_FIELDS):
                return f'Dagger engine inspect of {name} returned unexpected output {fields!r}; recover: docker inspect {name}'
            running, network_mode, network_count = fields
            if running != 'true':
                return f'Dagger engine unreachable at {engine}; recover: docker start {name}'
            if network_mode == NO_NETWORK_MODE:
                return f'Dagger engine container {name} has network mode none at {engine}; recover: recreate the container with a network'
            if network_count == '0' and not network_mode.startswith(SHARED_NETWORK_PREFIX):
                return f'Dagger engine container {name} has no network attached at {engine}; recover: docker network connect bridge {name}'
            try:
                result = probe_command(
                    ['docker', 'exec', name, *ENGINE_RESOLVER], environment)
            except (OSError, subprocess.SubprocessError) as error:
                return f'Dagger engine container {name} cannot resolve {ENGINE_RESOLVE_NAME} ({error}); recover: check the container DNS'
            if result.returncode in EXEC_UNAVAILABLE_STATUSES:
                return f'Dagger engine container {name} cannot run {ENGINE_RESOLVER[0]} (exit {result.returncode}: {result.stderr.decode(errors="replace").strip()}); recover: docker exec {name} which {ENGINE_RESOLVER[0]}'
            if result.returncode:
                return f'Dagger engine container {name} cannot resolve {ENGINE_RESOLVE_NAME} ({result.stderr.decode(errors="replace").strip()}); recover: check the container DNS'
        return None
    if parsed.scheme in {'tcp', 'http', 'https'}:
        try:
            timeout = bounded_seconds()
            completed = threading.Event()
            failures = []

            def connect():
                try:
                    with socket.create_connection((parsed.hostname, parsed.port), timeout):
                        pass
                except BaseException as error:
                    failures.append(error)
                finally:
                    completed.set()

            threading.Thread(target=connect, daemon=True).start()
            if not completed.wait(timeout):
                raise GateSilenceTimeout('Gate silence bound expired during engine resolution')
            if failures:
                raise failures[0]
            return None
        except (OSError, ValueError, TypeError) as error:
            return f'Dagger engine unreachable at {engine} ({error}); recover: verify the runner host and restart the engine'
    if parsed.scheme == 'unix':
        try:
            with socket.socket(socket.AF_UNIX) as connection:
                connection.settimeout(bounded_seconds())
                connection.connect(parsed.path)
        except OSError as error:
            return f'Dagger engine unreachable at {engine} ({error}); recover: start the engine at {parsed.path}'
        return None
    return f'Dagger engine address {engine!r} is unsupported; recover: set _EXPERIMENTAL_DAGGER_RUNNER_HOST to a reachable engine'


def hook_index_check(root=ROOT):
    hooks_dir = root / GIT_HOOKS_PATH
    try:
        listed = set((root / GUARD_FILES).read_text().splitlines())
        if not listed:
            return f'{GUARD_FILES} lists no guard file'
        inventory = probe_command(['git', 'ls-files', '-z', '--', *GUARD_DIRECTORIES, *sorted(listed)],
                                  cwd=root, check=True)
        tracked = {os.fsdecode(path) for path in inventory.stdout.split(b'\0') if path}
        missing = {name for name in listed if name not in tracked or not (root / name).is_file()}
        if missing or tracked - listed:
            return f'Guard files missing: {sorted(missing)}; not listed in {GUARD_FILES}: {sorted(tracked - listed)}'
        if str(GIT_HOOKS_PATH / 'pre-push') not in listed:
            return None
        hooks = {str(path.relative_to(root)) for path in hooks_dir.iterdir() if path.is_file()}
        result = probe_command(['git', 'ls-files', '-s', '-z', '--', str(GIT_HOOKS_PATH)],
                               cwd=root, check=True)
    except (OSError, subprocess.CalledProcessError, subprocess.TimeoutExpired,
            GateSilenceTimeout) as error:
        return f'Cannot inspect tracked git hooks at {hooks_dir} ({error})'
    if not hooks:
        return f'No git hooks found under {GIT_HOOKS_PATH}; expected at least one'
    modes = {}
    for entry in result.stdout.split(b'\0'):
        if not entry:
            continue
        try:
            metadata, path = entry.split(b'\t', 1)
            mode, _, stage = metadata.decode('ascii').split(' ')
            name = os.fsdecode(path)
        except (ValueError, UnicodeDecodeError) as error:
            return f'Cannot parse tracked git hook mode ({error})'
        if Path(name).parent == GIT_HOOKS_PATH:
            if stage != '0':
                return f'Git hook {name} has unresolved index stage {stage}'
            modes[name] = mode
    if set(modes) != hooks:
        return f'Git hook index mismatch under {GIT_HOOKS_PATH}: working files {sorted(hooks)}, tracked files {sorted(modes)}'
    for name, mode in sorted(modes.items()):
        if mode != EXECUTABLE_GIT_MODE:
            return f'Git hook {name} has tracked mode {mode}; expected {EXECUTABLE_GIT_MODE}; fix: git update-index --chmod=+x {name}'
    return None


def schema_check(root=ROOT):
    schema = root / OCTOKIT_SCHEMA
    try:
        size = schema.stat().st_size
    except OSError as error:
        return f'GitHub GraphQL schema unreadable at {schema} ({error}); recover: {SCHEMA_RECOVERY}'
    if not size:
        return f'GitHub GraphQL schema at {schema} is empty; recover: {SCHEMA_RECOVERY}'
    return None


def preflight(args):
    try:
        failure = hook_index_check() or nix_check() or engine_check(args.engine, args.docker_host)
    except (OSError, subprocess.SubprocessError, ValueError, GateSilenceTimeout) as error:
        failure = f'Gate preflight failed ({error}); recover: check the Nix daemon and Dagger engine'
    if failure:
        verdict(args.log, RED, failure)
        print(f'gate-preflight: {failure}', file=sys.stderr)
        return 1
    return 0


def cache_slot(value):
    if value and CACHE_SLOT_PATTERN.fullmatch(value) is None:
        raise ValueError('DAGGER_CACHE_SLOT must be empty or match [a-z0-9]{1,8}')
    return value


def cache_slot_argument(value):
    try:
        return cache_slot(value)
    except ValueError as error:
        raise argparse.ArgumentTypeError(str(error)) from error


def gate_lock(engine, docker_host, cache_slot_value, engine_id=''):
    slot = cache_slot(cache_slot_value)
    try:
        result = probe_command(['git', 'rev-parse', '--git-common-dir'], text=True, check=True)
    except (OSError, subprocess.SubprocessError) as error:
        raise GitRepositoryUnavailable('Cannot resolve gate lock without a Git repository') from error
    if not result.stdout.strip():
        raise GitRepositoryUnavailable('Git repository returned an empty common directory')
    common_dir = Path(result.stdout.strip()).resolve()
    if not common_dir.is_dir():
        raise GitRepositoryUnavailable(f'Git common directory is unavailable: {common_dir}')
    docker_host = docker_host if urlparse(engine).scheme in {
        'docker-container', 'docker-image',
    } else ''
    identity = f'{engine}\0{docker_host}'
    if slot:
        identity += f'\0{engine_id}/{slot}' if engine_id else f'\0{slot}'
    key = hashlib.sha256(identity.encode()).hexdigest()
    return common_dir / f'gate.{key}.lock'


def make_fact(name, value, space_mark):
    if space_mark in value or any(character.isspace() and character != ' ' for character in value):
        raise ValueError(f'{name} cannot be passed to make: {value!r}')
    return f'{MAKE_FACT_PREFIX}{name}={value.replace(" ", space_mark)}'


def probe_text(command):
    return probe_command(command, text=True, check=True).stdout.strip()


def dagger_settings(names):
    spec = importlib.util.spec_from_file_location('read_dagger_var', ENV_READER)
    reader = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(reader)
    return reader.main(['--settings', *names, '--', *ENV_FILES])


def make_facts(args, collect):
    token = SILENCE_DEADLINE.set(time.monotonic() + args.silence_seconds)
    try:
        facts = collect()
    except (OSError, subprocess.SubprocessError, ValueError, GateSilenceTimeout,
            GitRepositoryUnavailable) as error:
        print(f'{args.action}: {error}', file=sys.stderr)
        return 1
    finally:
        SILENCE_DEADLINE.reset(token)
    print(' '.join([*facts, make_fact('OK', '1', args.space_mark)]))
    return 0


def settings(args):
    def collect():
        facts = [dagger_settings(args.dagger_names)] if args.dagger_names else []
        facts.append(make_fact('HOST_OS', probe_text(['uname', '-s']), args.space_mark))
        facts.append(make_fact('HOST_ARCH', probe_text(['uname', '-m']), args.space_mark))
        if args.git_paths:
            for name, git_name in (('EVIDENCE_LOCK', EVIDENCE_LOCK_NAME), ('RAW_LOG', RAW_LOG_NAME)):
                path = probe_text(['git', 'rev-parse', '--git-path', git_name])
                if not path:
                    raise ValueError(f'Cannot resolve Git path {git_name}')
                facts.append(make_fact(name, path, args.space_mark))
        return facts
    return make_facts(args, collect)


def gate_state(args):
    def collect():
        lock = gate_lock(args.engine, args.docker_host, args.cache_slot,
                         os.environ.get(LEASE_ENGINE_ID_VARIABLE, ''))
        leased = args.lease and lease_active()
        return [make_fact('LOCK', str(lock), args.space_mark),
                make_fact('LEASE', 'yes' if leased else '', args.space_mark)]
    return make_facts(args, collect)


def locked_shell(args):
    if args.wait < 0:
        print('gate-lock: TE_GATE_LOCK_WAIT must be nonnegative', file=sys.stderr)
        return 1
    descriptors = []
    previous = {}
    supervised = None
    silence_token = None
    log_token = None
    session_directory = None
    deadline = time.monotonic() + args.wait
    owner_identity = f'{os.getpid()}:{uuid.uuid4().hex}'
    try:
        for path in (args.evidence_lock, args.lock):
            descriptor = os.open(path, os.O_RDWR | os.O_CREAT | os.O_CLOEXEC | os.O_NOFOLLOW,
                                 0o600)
            descriptors.append(descriptor)
            if not stat.S_ISREG(os.fstat(descriptor).st_mode):
                raise OSError(f'Lock path is not a regular file: {path}')
            while True:
                try:
                    fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except OSError as error:
                    if error.errno not in (errno.EACCES, errno.EAGAIN, errno.EWOULDBLOCK):
                        raise
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        print(f'gate-lock: another build/verification owns the lock at {path} '
                              f'(busy after {args.wait}s, not retrying)', file=sys.stderr)
                        print(f'gate-lock: to wait for it, retry with: '
                              f'TE_GATE_LOCK_WAIT=1800 make {args.goal}', file=sys.stderr)
                        return BUSY_STATUS
                    time.sleep(min(POLL_SECONDS, remaining))
            metadata = (f'owner={owner_identity} worktree={Path.cwd().resolve()} '
                        f'target={args.goal} started={time.time()}\n').encode()
            os.ftruncate(descriptor, 0)
            os.write(descriptor, metadata)
        command = args.command[1:] if args.command[:1] == ['--'] else args.command
        if not command:
            raise ValueError('Missing shell command')
        environment = os.environ.copy()
        environment['GATE_LOCK_OWNER'] = owner_identity
        environment['GATE_INHERITED_FDS'] = ','.join(map(str, descriptors))
        session_directory = tempfile.TemporaryDirectory(prefix='gate-sessions-')
        sessions = Path(session_directory.name) / 'children'
        sessions.touch(mode=0o600)
        environment['GATE_CHILD_SESSIONS'] = str(sessions)

        def interrupted(signum, _frame):
            raise GateInterrupted(signum)

        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            previous[signum] = signal.signal(signum, interrupted)
        selected_log = getattr(args, 'log', None)
        log = Path(selected_log) if selected_log else Path(f'{args.lock}.verdict.log')
        raw = Path(f'{args.lock}.raw.log')
        wrapper_log = Path(f'{args.lock}.supervisor.log')
        silence_token = SILENCE_DEADLINE.set(time.monotonic() + args.silence_seconds)
        log_token = SILENCE_LOG.set(wrapper_log)
        make_options = os.environ.get('MAKEFLAGS', '').split(' ', 1)[0]
        dry_run = not make_options.startswith('-') and 'n' in make_options
        if selected_log and not dry_run:
            invalidate_verification(args.goal, log, 'Gate verification has not completed')
        supervised = argparse.Namespace(log=wrapper_log, raw=raw,
                                        silence_seconds=getattr(args, 'silence_seconds',
                                                                PROBE_DEFAULT_SECONDS),
                                        stream=True, preserve_stderr=True, managed=False,
                                        nested_gate=True, command=['bash', *command], environment=environment,
                                        sessions=sessions, pass_fds=tuple(descriptors),
                                        record_session=False)
        status = run(supervised)
        if getattr(supervised, 'process', None) is not None and not supervised.timed_out:
            stop(supervised.process)
        if supervised.timed_out:
            verdict(log, RED, wrapper_log.read_text().splitlines()[1])
        if status == 0:
            raw.unlink(missing_ok=True)
            wrapper_log.unlink(missing_ok=True)
        return status
    except GateInterrupted as error:
        return 128 + error.signum
    except GateSilenceTimeout as error:
        selected_log = getattr(args, 'log', None)
        log = Path(selected_log) if selected_log else Path(f'{args.lock}.verdict.log')
        verdict(log, RED, str(error))
        print(f'gate-silence: {RED}: {error}', file=sys.stderr)
        return 1
    except PermissionError as error:
        selected_log = getattr(args, 'log', None)
        log = Path(selected_log) if selected_log else Path(f'{args.lock}.verdict.log')
        verdict(log, RED, str(error))
        if supervised is not None and getattr(supervised, 'process_pid', None) is not None:
            print(f'gate-lock: failed to stop process group {supervised.process_pid}: {error}',
                  file=sys.stderr)
        else:
            print(f'gate-lock: failed at {path}: {error}', file=sys.stderr)
        return 1
    except (OSError, ValueError) as error:
        print(f'gate-lock: failed at {path}: {error}', file=sys.stderr)
        return 1
    finally:
        if session_directory is not None:
            session_directory.cleanup()
        if log_token is not None:
            SILENCE_LOG.reset(log_token)
        if silence_token is not None:
            SILENCE_DEADLINE.reset(silence_token)
        for signum, handler in previous.items():
            signal.signal(signum, handler)
        for descriptor in reversed(descriptors):
            os.close(descriptor)


def lock_held(args):
    if 'GATE_LOCK_OWNER' not in os.environ:
        return 1
    try:
        identity = os.environ['GATE_LOCK_OWNER']
        pid_text, token = identity.split(':', 1)
        pid = int(pid_text)
        if pid <= 0 or not token or not alive(pid):
            return 1
        for path in (args.evidence_lock, args.lock):
            independent = os.open(path, os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW)
            try:
                if not stat.S_ISREG(os.fstat(independent).st_mode):
                    return 1
                metadata = os.read(independent, 4096).decode()
                if f'owner={identity}' not in metadata.split():
                    print(f'gate-lock: owner identity does not match {path}', file=sys.stderr)
                    return 1
                try:
                    fcntl.flock(independent, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except OSError as error:
                    if error.errno not in (errno.EACCES, errno.EAGAIN, errno.EWOULDBLOCK):
                        raise
                else:
                    fcntl.flock(independent, fcntl.LOCK_UN)
                    print(f'gate-lock: owner does not hold {path}', file=sys.stderr)
                    return 1
            finally:
                os.close(independent)
        return 0
    except (KeyError, OSError, ValueError) as error:
        print(f'gate-lock: cannot inspect lock owner ({error})', file=sys.stderr)
        return 1


def owner_file(lock):
    return Path(lock) / 'pid'


def group_file(lock):
    return Path(lock) / 'pgid'


def owner(args):
    owner_file(args.lock).write_text(f'{args.pid} {args.token}\n')
    return 0


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def group_alive(pgid):
    try:
        os.killpg(pgid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    if sys.platform == 'linux':
        found = False
        try:
            entries = tuple(LINUX_PROC.iterdir())
        except OSError:
            return True
        for entry in entries:
            if not entry.name.isdecimal():
                continue
            member = linux_member(entry)
            if member is UNKNOWN_LINUX_MEMBER:
                return True
            if member is None or member[0] != pgid:
                continue
            found = True
            if member[1] not in DEAD_PROCESS_STATES:
                return True
        if found:
            return False
        try:
            os.killpg(pgid, 0)
        except ProcessLookupError:
            return False
    return True


def linux_member(entry):
    try:
        raw = (entry / 'stat').read_bytes()
    except OSError:
        return linux_unknown_or_gone(entry)
    identity, separator, remainder = raw.rpartition(b') ')
    if not separator or not identity.startswith(entry.name.encode() + b' ('):
        return linux_unknown_or_gone(entry)
    fields = remainder.split()
    if (len(fields) <= LINUX_PROC_SESSION_FIELD or
            len(fields[LINUX_PROC_STATE_FIELD]) != 1 or
            any(not fields[index].isdigit() for index in LINUX_PROC_NUMERIC_FIELDS)):
        return linux_unknown_or_gone(entry)
    try:
        return int(fields[LINUX_PROC_GROUP_FIELD]), fields[LINUX_PROC_STATE_FIELD]
    except ValueError:
        return linux_unknown_or_gone(entry)


def linux_unknown_or_gone(entry):
    try:
        entry.stat()
    except (FileNotFoundError, ProcessLookupError):
        return None
    except OSError:
        return UNKNOWN_LINUX_MEMBER
    return UNKNOWN_LINUX_MEMBER


def record_group(lock, token, pgid):
    if owner_file(lock).read_text().strip().split()[1:] != [token]:
        raise ValueError('Gate lock owner changed before group registration')
    group_file(lock).write_text(f'{pgid}\n')


def stale(args):
    lock = Path(args.lock)
    recovery = lock.with_name(f'{lock.name}.recovery')
    with recovery.open('a+b') as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        try:
            recorded = owner_file(lock).read_text().strip()
            pid = int(recorded.split()[0])
            group = group_file(lock)
            pgid = int(group.read_text().strip()) if group.exists() else None
            if (pid <= 0 or alive(pid) or
                    (pgid is not None and (pgid <= 0 or group_alive(pgid))) or
                    owner_file(lock).read_text().strip() != recorded or
                    (pgid is not None and group.read_text().strip() != str(pgid))):
                return 1
            tombstone = lock.with_name(f'{lock.name}.stale.{uuid.uuid4().hex}')
            lock.rename(tombstone)
        except (OSError, ValueError, IndexError):
            return 1
        try:
            (tombstone / 'pid').unlink()
            orphan = tombstone / 'pgid'
            if orphan.exists():
                orphan.unlink()
            tombstone.rmdir()
        except OSError:
            return 1
    print(f'gate-lock: recovered stale lock at {args.lock} (owner pid {pid} exited)', file=sys.stderr)
    return 0


def release(args):
    path = owner_file(args.lock)
    try:
        if path.read_text().strip().split()[1:] != [args.token]:
            return 1
        group = group_file(args.lock)
        if group.exists():
            pgid = int(group.read_text().strip())
            if pgid <= 0 or group_alive(pgid):
                return 1
            group.unlink()
        path.unlink()
        Path(args.lock).rmdir()
    except (OSError, ValueError):
        return 1
    return 0


def session_exec(args):
    command = args.command[1:] if args.command[:1] == ['--'] else args.command
    if not command:
        raise ValueError('Missing session command')
    descriptor = os.open(args.sessions, os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        with os.fdopen(descriptor, 'r+', closefd=False) as registry:
            if 'closed' in registry.read().splitlines():
                return 1
            registry.write(f'{os.getpid()}\n')
            registry.flush()
    finally:
        os.close(descriptor)
    os.execvpe(command[0], command, os.environ)


def stop_registered_sessions(path, close=False):
    descriptor = os.open(path, os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        with os.fdopen(descriptor, 'r+', closefd=False) as registry:
            lines = registry.read().splitlines()
            if close and 'closed' not in lines:
                registry.write('closed\n')
                registry.flush()
    finally:
        os.close(descriptor)
    groups = {int(line) for line in lines if line != 'closed'}
    for signum in (signal.SIGTERM, signal.SIGKILL):
        for group in groups:
            try:
                os.killpg(group, signum)
            except ProcessLookupError:
                pass


@alarm_blocked()
def stop(group, deadline=None, red_written=False):
    if deadline is None:
        deadline = SILENCE_DEADLINE.get()
    grace = (STOP_SECONDS if deadline is None else
             min(STOP_SECONDS, max(0, deadline - time.monotonic())))
    if red_written:
        grace = max(grace, POST_VERDICT_TERM_SECONDS)
    if grace > 0:
        try:
            os.killpg(group.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        except PermissionError:
            if group.poll() is None:
                raise
        try:
            group.wait(timeout=grace)
        except subprocess.TimeoutExpired:
            pass
    expired = deadline is not None and time.monotonic() >= deadline
    log = SILENCE_LOG.get()
    if expired and log is not None and not red_written:
        verdict(log, RED, 'Gate silence bound expired during process cleanup')
    try:
        os.killpg(group.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    except PermissionError:
        if group.poll() is None:
            raise
    try:
        group.wait(timeout=STOP_SECONDS if red_written or deadline is None
                   else KILL_WAIT_SECONDS)
    except subprocess.TimeoutExpired as error:
        raise GateSilenceTimeout('Gate command remained hung after SIGKILL') from error
    if expired and not red_written:
        raise GateSilenceTimeout('Gate silence bound expired during process cleanup')


def run_failure(args, message):
    if getattr(args, 'live_log', False) and Path(args.log).exists():
        with Path(args.log).open('a') as output:
            output.write(message + '\n')
    else:
        verdict(args.log, RED, message)


def silence_seconds(value):
    try:
        seconds = float(value)
    except ValueError as error:
        raise argparse.ArgumentTypeError('GATE_SILENCE_SECONDS must be a finite positive number') from error
    if not math.isfinite(seconds) or seconds <= 0:
        raise argparse.ArgumentTypeError('GATE_SILENCE_SECONDS must be a finite positive number')
    return seconds


def export_sizes(path):
    sizes = {}
    pending = [path]
    while pending:
        current = pending.pop()
        try:
            metadata = current.lstat()
        except FileNotFoundError:
            continue
        if stat.S_ISREG(metadata.st_mode):
            sizes[current] = metadata.st_size
        elif stat.S_ISDIR(metadata.st_mode):
            try:
                pending.extend(current.iterdir())
            except FileNotFoundError:
                continue
    return sizes


@contextmanager
def signal_wakeup():
    with ExitStack() as descriptors:
        reader, writer = os.pipe()
        descriptors.callback(os.close, reader)
        descriptors.callback(os.close, writer)
        os.set_blocking(reader, False)
        os.set_blocking(writer, False)
        previous = signal.set_wakeup_fd(writer)
        token = SIGNAL_WAKEUP_FD.set(reader)
        try:
            yield reader
        finally:
            signal.set_wakeup_fd(previous)
            SIGNAL_WAKEUP_FD.reset(token)


def flush_terminal(terminal):
    for stream in (sys.stdout, sys.stderr):
        if getattr(stream, 'buffer', None) is terminal and hasattr(stream, 'flush'):
            stream.flush()
    terminal.flush()


def write_terminal(terminal, chunk, deadline, received):
    descriptor = terminal.fileno()
    blocking = os.get_blocking(descriptor)
    pending = memoryview(chunk)
    flushed = False
    wakeup = SIGNAL_WAKEUP_FD.get()
    signals = [] if wakeup is None else [wakeup]
    try:
        with alarm_blocked():
            os.set_blocking(descriptor, False)
        while (pending or not flushed) and not received:
            remaining = deadline - time.monotonic()
            ready, writable, _ = select.select(signals, [descriptor], [],
                                               max(0, min(POLL_SECONDS, remaining)))
            if ready:
                os.read(wakeup, OUTPUT_CHUNK_BYTES)
            if received:
                break
            if not writable:
                if remaining <= 0:
                    raise GateSilenceTimeout('Gate terminal output stalled while forwarding command output')
                continue
            if not flushed:
                try:
                    flush_terminal(terminal)
                except BlockingIOError:
                    continue
                flushed = True
                continue
            try:
                written = os.write(descriptor, pending)
            except BlockingIOError:
                continue
            if written <= 0:
                raise OSError('Gate terminal output accepted no bytes')
            pending = pending[written:]
    finally:
        with alarm_blocked():
            os.set_blocking(descriptor, blocking)


def pipe_holders(inodes, proc):
    targets = {PIPE_LINK_FORMAT.format(inode) for inode in inodes}
    own = os.getpid()
    holders = set()
    for entry in proc.iterdir():
        if not entry.name.isdecimal() or int(entry.name) == own:
            continue
        try:
            descriptors = tuple((entry / 'fd').iterdir())
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
        for descriptor in descriptors:
            try:
                target = os.readlink(descriptor)
            except OSError:
                continue
            if target in targets:
                holders.add(int(entry.name))
                break
    return holders


def stop_pipe_holders(streams):
    if sys.platform != 'linux':
        return set()
    holders = pipe_holders({os.fstat(stream.fileno()).st_ino for stream in streams},
                           LINUX_PROC)
    for pid in holders:
        try:
            os.kill(pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
    return holders


def nests_lane(command):
    return (len(command) > 2 and Path(command[1]).name == Path(__file__).name
            and command[2] == 'lane')


def report_failure(args, message):
    try:
        write_terminal(sys.stderr, f'gate-silence: {message}\n'.encode(),
                       time.monotonic() + DIAGNOSTIC_WRITE_SECONDS, [])
    except (GateSilenceTimeout, OSError, ValueError) as error:
        with Path(args.log).open('a') as output:
            output.write(f'Gate diagnostic delivery failed ({error})\n')


def verify_wall_seconds(command):
    flags = [index for index, argument in enumerate(command) if argument in MODULE_FLAGS]
    if command[:2] != ['dagger', 'call'] or len(flags) != 1:
        return None
    rest = module_resource_options(command[flags[0] + 2:])
    if rest[:1] != ['verify']:
        return None
    minutes = next((int(option[len(VERIFY_MINUTES_OPTION):]) for option in rest
                    if option.startswith(VERIFY_MINUTES_OPTION)), DEFAULT_VERIFY_MINUTES)
    return minutes * SECONDS_PER_MINUTE + VERIFY_GRACE_SECONDS


def run(args):
    args.timed_out = False
    if not math.isfinite(args.silence_seconds) or args.silence_seconds <= 0:
        run_failure(args, 'Invalid silence bound; recover: set GATE_SILENCE_SECONDS to a finite positive number')
        return 1
    silence = args.silence_seconds + (
        NESTED_CLEANUP_SECONDS if getattr(args, 'nested_gate', False) else 0)
    deadline = SILENCE_DEADLINE.get()
    token = None
    if deadline is None:
        deadline = time.monotonic() + silence
        token = SILENCE_DEADLINE.set(deadline)
    log_token = SILENCE_LOG.set(args.log)
    raw = Path(args.raw)
    with raw.open('wb') as output, ExitStack() as readers, signal_wakeup() as wakeup:
        received = []
        previous = {}
        process = None
        termination_complete = False
        def interrupted(signum, _frame):
            received.append(signum)

        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            previous[signum] = signal.signal(signum, interrupted)
        try:
            if received:
                run_failure(args, f'Gate command interrupted by signal {received[0]}')
                return 128 + received[0]
            if getattr(args, 'managed', False):
                args.environment = managed_environment(args)
            bounded_seconds()
            with alarm_blocked():
                stderr = (subprocess.PIPE if getattr(args, 'preserve_stderr', False)
                          else subprocess.STDOUT)
                pass_fds = getattr(args, 'pass_fds', ())
                environment = getattr(args, 'environment', None) or os.environ
                command = module_command_slots(args.command, environment)
                header = lease_header(environment) if command is not args.command else None
                if header:
                    print(header, file=sys.stderr, flush=True)
                process = start_child(command, stdout=subprocess.PIPE,
                                      stderr=stderr, cwd=getattr(args, 'cwd', None),
                                      env=getattr(args, 'environment', None), pass_fds=pass_fds,
                                      record_session=getattr(args, 'record_session', True))
                args.process = process
                args.process_pid = process.pid
            streams = {readers.enter_context(process.stdout): sys.stdout.buffer}
            if getattr(args, 'preserve_stderr', False):
                streams[readers.enter_context(process.stderr)] = getattr(
                    sys.stderr, 'buffer', sys.stdout.buffer)
            live = (readers.enter_context(Path(args.log).open('ab'))
                    if getattr(args, 'live_log', False) else None)
            bounded_seconds()
            last_size = 0
            last_growth = time.monotonic()
            deadline = last_growth + silence
            SILENCE_DEADLINE.set(deadline)
            last_export_sizes = {}
            activity_path = getattr(args, 'activity_path', None)
            drain_deadline = None
            wall_seconds = verify_wall_seconds(args.command)
            wall_deadline = None if wall_seconds is None else time.monotonic() + wall_seconds
            while not received:
                status = process.poll()
                if received:
                    break
                if status is not None:
                    if drain_deadline is None:
                        drain_deadline = time.monotonic() + POST_EXIT_DRAIN_SECONDS
                        sessions = getattr(args, 'sessions', None)
                        if sessions is not None:
                            stop_registered_sessions(sessions, close=True)
                        stop(process, deadline=time.monotonic() + STOP_SECONDS)
                        termination_complete = True
                    remaining = drain_deadline - time.monotonic()
                    if not streams or remaining <= 0:
                        break
                else:
                    size = raw.stat().st_size
                    current_export_sizes = (export_sizes(activity_path)
                                            if activity_path is not None else {})
                    output_grew = size > last_size
                    export_grew = any(file_size > last_export_sizes.get(path, 0)
                                      for path, file_size in current_export_sizes.items())
                    if output_grew or export_grew:
                        last_size = size
                        last_growth = time.monotonic()
                        deadline = last_growth + silence
                        SILENCE_DEADLINE.set(deadline)
                        if export_grew:
                            progress = (f'gate-export: {sum(current_export_sizes.values())} '
                                        'bytes transferred\n').encode()
                            write_terminal(sys.stdout.buffer, progress, deadline, received)
                    last_export_sizes = current_export_sizes
                    now = time.monotonic()
                    wall_expired = wall_deadline is not None and now >= wall_deadline
                    remaining = min(deadline, wall_deadline or deadline) - now
                    if remaining <= 0:
                        if process.poll() is not None:
                            continue
                        args.timed_out = True
                        activity = ('command output or export growth' if activity_path is not None
                                    else 'command output')
                        if wall_expired:
                            message = (f'Verification outlived its budget of {wall_seconds}s; '
                                       f'command pid={process.pid} still running; '
                                       f'open output streams={len(streams)}; '
                                       f'the gate exceeded the {MAX_VERIFY_MINUTES}-minute cap; fix the slow lanes, see the lane report')
                        else:
                            message = (f'No {activity} for {args.silence_seconds:g}s; '
                                       f'command pid={process.pid} still running; '
                                       f'open output streams={len(streams)}; '
                                       'recover: check the Nix daemon and Dagger engine')
                        verdict(args.log, RED, message)
                        report_failure(args, f'{RED}: {message}')
                        sessions = getattr(args, 'sessions', None)
                        if sessions is not None:
                            stop_registered_sessions(sessions, close=True)
                        try:
                            stop(process, deadline=deadline, red_written=True)
                        except GateSilenceTimeout as error:
                            report_failure(args, f'{RED}: {error}')
                            return 1
                        termination_complete = True
                        drain_deadline = time.monotonic() + POST_EXIT_DRAIN_SECONDS
                        continue
                ready, _, _ = select.select([*streams, wakeup], [], [], min(
                    POLL_SECONDS, silence / SILENCE_POLL_DIVISOR, remaining))
                if wakeup in ready:
                    os.read(wakeup, OUTPUT_CHUNK_BYTES)
                    ready.remove(wakeup)
                if received:
                    break
                for stream in ready:
                    chunk = stream.read1(OUTPUT_CHUNK_BYTES)
                    if not chunk:
                        del streams[stream]
                        continue
                    output.write(chunk)
                    output.flush()
                    if drain_deadline is None:
                        last_size = output.tell()
                        last_growth = time.monotonic()
                        deadline = last_growth + silence
                        SILENCE_DEADLINE.set(deadline)
                    if live is not None:
                        live.write(chunk)
                        live.flush()
                    if args.stream:
                        write_terminal(streams[stream], chunk,
                                       deadline if drain_deadline is None else drain_deadline,
                                       received)
            if streams and not received and process.poll() is not None:
                stop_pipe_holders(streams)
            if args.timed_out:
                return 1
            if received:
                run_failure(args, f'Gate command interrupted by signal {received[0]}')
                stop(process, red_written=True)
                termination_complete = True
                return 128 + received[0]
            if process.returncode:
                run_failure(args, f'Gate command exited {process.returncode}; inspect {raw}')
            return process.returncode
        except GateSilenceTimeout as error:
            args.timed_out = True
            verdict(args.log, RED, str(error))
            if process is not None and not termination_complete:
                try:
                    stop(process, deadline=deadline, red_written=True)
                except GateSilenceTimeout as stop_error:
                    error = stop_error
            report_failure(args, f'{RED}: {error}')
            return 1
        except (OSError, subprocess.SubprocessError, ValueError) as error:
            if process is not None:
                try:
                    stop(process)
                except GateSilenceTimeout as stop_error:
                    verdict(args.log, RED, str(stop_error))
                    report_failure(args, f'{RED}: {stop_error}')
                    return 1
            if time.monotonic() >= deadline:
                args.timed_out = True
                verdict(args.log, RED, f'Gate silence bound expired during preflight ({error})')
                report_failure(args, f'{RED}: {error}')
                return 1
            failure = 'could not start' if process is None else 'failed'
            message = f'Gate command {failure} ({error})'
            run_failure(args, message)
            report_failure(args, message)
            return 1
        finally:
            for signum, handler in previous.items():
                signal.signal(signum, handler)
            if token is not None:
                SILENCE_DEADLINE.reset(token)
            SILENCE_LOG.reset(log_token)


def git(*arguments):
    command = ['git', *arguments]
    try:
        result = probe_command(command, cwd=ROOT, text=True, check=True)
    except subprocess.TimeoutExpired as error:
        if SILENCE_DEADLINE.get() is not None and time.monotonic() >= SILENCE_DEADLINE.get():
            raise GateSilenceTimeout(f'Gate silence bound expired during Git {arguments[0]}') from error
        raise ValueError(f'Git {arguments[0]} timed out') from error
    return result.stdout.strip()


def precommand(args):
    command = args.command[1:] if args.command[:1] == ['--'] else args.command
    token = SILENCE_DEADLINE.set(time.monotonic() + args.silence_seconds)
    result = None
    try:
        result = probe_command(command, check=True)
    except (OSError, subprocess.SubprocessError, ValueError, GateSilenceTimeout) as error:
        stderr = result.stderr if result is not None else getattr(error, 'stderr', None)
        if stderr:
            sys.stderr.buffer.write(stderr)
        print(f'gate-precommand: {args.label} failed ({error})', file=sys.stderr)
        return 1
    finally:
        SILENCE_DEADLINE.reset(token)
    sys.stdout.buffer.write(result.stdout)
    return 0


def exchange_paths(source, target):
    library = ctypes.CDLL(None, use_errno=True)
    if sys.platform == 'darwin':
        operation = getattr(library, 'renamex_np', None)
        operation_args = (os.fsencode(source), os.fsencode(target), RENAME_EXCHANGE)
        operation_types = (ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint)
    elif sys.platform == 'linux':
        operation = getattr(library, 'renameat2', None)
        operation_args = (AT_FDCWD, os.fsencode(source), AT_FDCWD,
                          os.fsencode(target), RENAME_EXCHANGE)
        operation_types = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int,
                           ctypes.c_char_p, ctypes.c_uint)
    else:
        raise OSError(errno.ENOTSUP, f'Atomic artifact exchange is unsupported on {sys.platform}')
    if operation is None:
        raise OSError(errno.ENOTSUP, f'Atomic artifact exchange is unavailable on {sys.platform}')
    operation.argtypes = operation_types
    operation.restype = ctypes.c_int
    if operation(*operation_args) != 0:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), os.fspath(target))


def explain_engine_cache(raw, engine):
    try:
        message = probe_command([sys.executable, str(GATE_SUMMARY), 'engine-cache', str(raw),
                                 '--engine', engine], check=True).stdout
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        message = f'Cannot classify lane failure ({error})\n'.encode()
    sys.stderr.buffer.write(message)


def lane_run(args):
    status = run(args)
    if status and not args.timed_out:
        explain_engine_cache(args.raw, args.engine)
    return status


def lane(args):
    with tempfile.TemporaryDirectory(prefix='gitvane-lane-') as temporary:
        args.raw = Path(temporary) / 'raw.log'
        args.log = Path(temporary) / 'verdict.log'
        args.stream = True
        if len(args.command) < 2 or args.command[-2] != 'export':
            return lane_run(args)
        option = args.command[-1]
        if not option.startswith('--path='):
            return lane_run(args)
        destination = Path(os.path.abspath(option.partition('=')[2]))
        dist_path = Path.cwd() / 'dist'
        dist_root = dist_path.resolve()
        dist_destination = dist_path.parent.resolve() / dist_path.name
        destination_parent = destination.parent.resolve()
        destination = destination_parent / destination.name
        if destination != dist_destination and not destination_parent.is_relative_to(dist_root):
            return lane_run(args)
        staging = None
        try:
            destination.parent.mkdir(parents=True, exist_ok=True)
            staging = Path(tempfile.mkdtemp(prefix='.export.', dir=destination.parent))
            artifact = staging / 'artifact'
            args.command = [*args.command[:-1], f'--path={artifact}']
            args.activity_path = artifact
            result = lane_run(args)
            if result:
                return result
            if not artifact.exists() and not artifact.is_symlink():
                raise FileNotFoundError(f'Export produced no artifact at {artifact}')
            if destination.exists() or destination.is_symlink():
                exchange_paths(artifact, destination)
            else:
                os.replace(artifact, destination)
            return 0
        except (OSError, ValueError) as error:
            print(f'gate-export: {RED}: {error}', file=sys.stderr)
            return 1
        finally:
            if staging is not None:
                shutil.rmtree(staging)


def revision_probe(command, repository, stdout=subprocess.PIPE):
    try:
        return probe_command(command, cwd=repository, stdout=stdout, check=True)
    except subprocess.TimeoutExpired as error:
        if SILENCE_DEADLINE.get() is not None and time.monotonic() >= SILENCE_DEADLINE.get():
            raise GateSilenceTimeout(f'Gate silence bound expired during Git {command[1]}') from error
        raise ValueError(f'Git {command[1]} timed out') from error


def export_revision(revision, source, repository=ROOT, prefix=''):
    archive = source.parent / 'source.tar'
    options = [f'--prefix={prefix}'] if prefix else []
    with archive.open('wb') as output:
        revision_probe(['git', 'archive', '--format=tar', *options, revision], repository, output)
    extract_archive(archive, source)
    listing = revision_probe(['git', 'ls-tree', '-r', '-z', revision], repository).stdout
    for entry in filter(None, listing.split(b'\0')):
        metadata, path = entry.split(b'\t', 1)
        mode, _, commit = metadata.split(b' ')
        if mode == GITLINK_MODE:
            name = os.fsdecode(path)
            export_revision(commit.decode(), source, repository / name, f'{prefix}{name}/')


def extract_archive(archive, source):
    with tarfile.open(archive) as contents:
        members = contents.getmembers()
        seen = set()
        root = source.resolve()
        for member in members:
            path = PurePosixPath(member.name)
            if (path.is_absolute() or not path.parts or '..' in path.parts
                    or member.name in seen
                    or not (member.isdir() or member.isfile() or member.issym())):
                raise ValueError(f'Unsafe archive member: {member.name}')
            seen.add(member.name)
            if member.issym():
                target = Path(member.linkname)
                if (target.is_absolute() or
                        not (root.joinpath(*path.parts).parent / target).resolve().is_relative_to(root)):
                    raise ValueError(f'Unsafe archive link: {member.name}')
        for member in members:
            path = PurePosixPath(member.name)
            destination = root.joinpath(*path.parts)
            parent = destination.parent
            while parent != root:
                if parent.is_symlink():
                    raise ValueError(f'Archive member traverses a link: {member.name}')
                parent = parent.parent
            if member.isdir():
                if destination.is_symlink():
                    raise ValueError(f'Archive directory is a link: {member.name}')
                destination.mkdir(parents=True, exist_ok=True)
            elif member.isfile():
                destination.parent.mkdir(parents=True, exist_ok=True)
                data = contents.extractfile(member)
                if data is None:
                    raise tarfile.ExtractError(f'Archive file has no data: {member.name}')
                with data, destination.open('xb') as output:
                    shutil.copyfileobj(data, output)
                destination.chmod(member.mode & FILE_PERMISSION_MASK)
            else:
                target = Path(member.linkname)
                if not (destination.parent / target).resolve().is_relative_to(root):
                    raise ValueError(f'Unsafe archive link: {member.name}')
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.symlink_to(member.linkname)


def summarize_failure(log, raw, engine, retain_raw=False):
    try:
        summary = probe_command([sys.executable, str(GATE_SUMMARY), 'summary', str(raw), '--engine', engine],
                                check=True).stdout
        log.write_bytes(summary + b'---\n' + raw.read_bytes())
        if not retain_raw:
            raw.unlink()
    except (OSError, subprocess.SubprocessError, GateSilenceTimeout) as error:
        message = f'Cannot summarize gate failure ({error})'
        if log.exists():
            with log.open('a') as output:
                output.write(message + '\n')
        else:
            verdict(log, RED, message)


def command_with_source(command, source):
    sources = [index for index, argument in enumerate(command)
               if argument == '--source' or argument.startswith('--source=')]
    if len(sources) != 1 or command[sources[0]] != SOURCE_ARGUMENT:
        raise ValueError(f'verify requires exactly one {SOURCE_ARGUMENT} argument')
    modules = [index for index, argument in enumerate(command)
               if argument in MODULE_FLAGS or any(argument.startswith(flag + '=') for flag in MODULE_FLAGS)]
    if (len(modules) != 1 or command[modules[0]] not in MODULE_FLAGS
            or modules[0] + 1 >= len(command) or command[modules[0] + 1] != GATE_MODULE):
        raise ValueError(f'verify requires exactly one module flag selecting {GATE_MODULE}')
    result = command.copy()
    result[sources[0]] = f'--source={source}'
    result[modules[0] + 1] = str(source / GATE_MODULE)
    return result


def module_command_slots(command, environment):
    if not command or command[0] != 'dagger' or 'call' not in command:
        return command
    modules = [index for index, value in enumerate(command) if value in MODULE_FLAGS]
    if (len(modules) != 1 or modules[0] + 1 >= len(command)
            or Path(command[modules[0] + 1]).name != GATE_MODULE):
        raise ValueError('Dagger invocation requires exactly one CI module')
    slots = environment.get(ENGINE_SLOTS_VARIABLE, '')
    if ENGINE_SLOTS_VARIABLE not in environment and not environment.get(LEASE_ENGINE_ID_VARIABLE):
        engine = environment.get('_EXPERIMENTAL_DAGGER_RUNNER_HOST', '')
        docker_host = environment.get('DOCKER_HOST', '')
        if (engine.startswith('unix:///') or (not engine or engine.startswith(LOCAL_DOCKER_PREFIXES))
                and (not docker_host or docker_host.startswith('unix:///'))):
            slots = '1'
    if not ENGINE_SLOTS_PATTERN.fullmatch(slots):
        raise ValueError('DAGGER_ENGINE_SLOTS is missing or not a positive integer: an engine without a broker lease and without a local Docker socket needs its capacity; set DAGGER_ENGINE_SLOTS=<slots> in the environment or in .env.dagger.local (or .env.dagger)')
    if any(value.startswith(ENGINE_SLOTS_OPTION) for value in command):
        raise ValueError('Engine slots are derived from DAGGER_ENGINE_SLOTS')
    index = max(modules[0] + 2, command.index('call') + 1)
    if index < len(command) and command[index].startswith(CACHE_SLOT_OPTION):
        index += 1
    memory = environment.get(ENGINE_MEMORY_VARIABLE, '')
    if memory and not ENGINE_SLOTS_PATTERN.fullmatch(memory):
        raise ValueError('DAGGER_ENGINE_MEMORY_BYTES must be a positive integer')
    if any(value.startswith(ENGINE_MEMORY_OPTION) for value in command):
        raise ValueError('Engine memory is derived from DAGGER_ENGINE_MEMORY_BYTES')
    leased = bool(environment.get(LEASE_ENGINE_ID_VARIABLE))
    if leased and not memory:
        raise ValueError('DAGGER_ENGINE_MEMORY_BYTES is missing on a leased engine: the capacity probe would see the host memory instead of the engine container cap and the gate would start too many cargo jobs; the broker has to send memory_bytes in the lease reply, and its per-engine memory setting is missing')
    if any(value.startswith('--engine-leased') for value in command):
        raise ValueError('Engine lease state is derived from DAGGER_ENGINE_ID')
    memory_options = [ENGINE_MEMORY_OPTION + memory] if memory else []
    leased_options = [ENGINE_LEASED_OPTION] if leased else []
    return [*command[:index], ENGINE_SLOTS_OPTION + slots, *memory_options, *leased_options, *command[index:]]


ENGINE_NAME_VARIABLE = 'DAGGER_ENGINE_NAME'
ENGINE_NAME_PATTERN = re.compile(r'[A-Za-z0-9._-]{1,100}')
GIBIBYTE = 1024 ** 3


def lease_header(environment):
    """One log line naming the leased engine, its slots and memory budget; only gate.py's own output, never an argument
    or variable of the Dagger module (it would enter the cache keys). No token, URL or environment dump."""
    if not environment.get(LEASE_ENGINE_ID_VARIABLE):
        return None
    name = environment.get(ENGINE_NAME_VARIABLE, '')
    slots = environment.get(ENGINE_SLOTS_VARIABLE, '')
    memory = environment.get(ENGINE_MEMORY_VARIABLE, '')
    return (f'gate-lease: engine={name if ENGINE_NAME_PATTERN.fullmatch(name) else "unknown"} '
            f'slots={slots if ENGINE_SLOTS_PATTERN.fullmatch(slots) else "unknown"} '
            f'memory_bytes={memory if ENGINE_SLOTS_PATTERN.fullmatch(memory) else "unknown"}'
            + (f' ({int(memory) / GIBIBYTE:.1f} GiB per lease)' if ENGINE_SLOTS_PATTERN.fullmatch(memory) else ''))


def dagger_call(args):
    command = args.command[1:] if args.command[:1] == ['--'] else args.command
    try:
        command = module_command_slots(command, os.environ)
        os.execvpe(command[0], command, os.environ)
    except (OSError, ValueError) as error:
        print(f'gate-silence: Gate command could not start ({error})', file=sys.stderr)
        return 1


def module_resource_options(options):
    if options and options[0].startswith(CACHE_SLOT_OPTION):
        cache_slot(options[0][len(CACHE_SLOT_OPTION):])
        options = options[1:]
    if options and options[0].startswith(ENGINE_SLOTS_OPTION):
        if not ENGINE_SLOTS_PATTERN.fullmatch(options[0][len(ENGINE_SLOTS_OPTION):]):
            raise ValueError('Broker engine slots must be a positive integer')
        options = options[1:]
    if options and options[0].startswith(ENGINE_MEMORY_OPTION):
        if not ENGINE_SLOTS_PATTERN.fullmatch(options[0][len(ENGINE_MEMORY_OPTION):]):
            raise ValueError('Engine memory bytes must be a positive integer')
        options = options[1:]
    if options and options[0] == ENGINE_LEASED_OPTION:
        options = options[1:]
    return options


def validate_verify_command(args):
    command = args.command
    if tuple(command[:len(PINNED_DAGGER)]) != PINNED_DAGGER:
        raise ValueError('Verification requires the pinned Dagger command')
    options = module_resource_options(command[len(PINNED_DAGGER):])
    if options[:1] != ['verify']:
        raise ValueError('Verification requires the pinned Dagger command')
    options = options[1:]
    if options.count(SOURCE_ARGUMENT) != 1:
        raise ValueError('Verification requires exactly one source argument')
    seen = set()
    for index, option in enumerate(options):
        if option == SOURCE_ARGUMENT:
            continue
        if option == '--tests=false' and Path(args.stamp).name != '.gate.sha':
            continue
        if option == '--report-all=true':
            continue
        key = next((prefix for prefix in VERIFY_NUMERIC_OPTIONS + VERIFY_OPTIONAL_FLAGS
                    if option.startswith(prefix)), None)
        if key is None or key in seen:
            raise ValueError(f'Unsupported verification argument: {option}')
        if key == CHANGED_PATHS_OPTION and (index != len(options) - 1 or option == CHANGED_PATHS_OPTION):
            raise ValueError(f'Invalid verification argument: {option}')
        if key in VERIFY_NUMERIC_OPTIONS and not re.fullmatch(r'[1-9][0-9]*', option[len(key):]):
            raise ValueError(f'Invalid verification argument: {option}')
        if key == VERIFY_MINUTES_OPTION and int(option[len(key):]) > MAX_VERIFY_MINUTES:
            raise ValueError(f'Verification budget exceeds {MAX_VERIFY_MINUTES} minutes: {option}')
        seen.add(key)


def canonical_verify_command(command, source=None, fast=False):
    module = GATE_MODULE if source is None else str(source / GATE_MODULE)
    tree = SOURCE_ARGUMENT if source is None else f'--source={source}'
    expected = ['dagger', 'call', '--progress', 'plain', '-m', module]
    if command[:len(expected)] != expected:
        raise ValueError('verify requires the canonical Dagger command')
    position = len(command) - len(module_resource_options(command[len(expected):]))
    expected = ['verify', tree]
    if command[position:position + len(expected)] != expected:
        raise ValueError('verify requires the canonical Dagger command')
    remaining = command[position + len(expected):]
    if fast and remaining[:1] == ['--tests=false']:
        remaining = remaining[1:]
    elif fast:
        raise ValueError('fast verification requires disabled tests')
    if not remaining or not remaining[0].startswith('--run-id='):
        raise ValueError('verify requires a Dagger run ID argument')
    remaining = remaining[1:]
    for option in VERIFY_NUMERIC_OPTIONS:
        if remaining and remaining[0].startswith(option):
            remaining = remaining[1:]
    if remaining and remaining[0].startswith(LANE_TARGETS_OPTION):
        remaining = remaining[1:]
    if remaining[:1] == ['--report-all=true']:
        remaining = remaining[1:]
    if remaining and remaining[0].startswith('--macos-sdk='):
        remaining = remaining[1:]
    if remaining and remaining[0].startswith(CHANGED_PATHS_OPTION) and remaining[0] != CHANGED_PATHS_OPTION:
        remaining = remaining[1:]
    if remaining:
        raise ValueError('verify received a noncanonical Dagger argument')


def lane_option(command, option):
    values = [argument[len(option):] for argument in command if argument.startswith(option)]
    return values[0] if values else ''


def lane_record(args, revision):
    entries = lane_option(args.command, LANE_TARGETS_OPTION).split()
    lines = []
    for entry in entries:
        matched = LANE_ENTRY.fullmatch(entry)
        if matched is None:
            raise ValueError(f'lane targets entry {entry!r} is not package:target[,target]')
        lines.append(f"{matched.group(1)} {matched.group(2).replace(',', ' ')}")
    return '\n'.join([revision, *lines]) + '\n'


def verify(args):
    token = SILENCE_DEADLINE.set(time.monotonic() + getattr(args, 'silence_seconds', PROBE_DEFAULT_SECONDS))
    log_token = SILENCE_LOG.set(args.log)
    try:
        with preparation_deadline() as finish_preparation:
            return verify_revision(args, finish_preparation)
    except GateSilenceTimeout as error:
        verdict(args.log, RED, str(error))
        print(f'gate-silence: {RED}: {error}', file=sys.stderr)
        return 1
    finally:
        SILENCE_LOG.reset(log_token)
        SILENCE_DEADLINE.reset(token)


def cache_state(output):
    lines = [(int(checked), int(changed)) for checked, changed in CACHE_CONTENT_LINE.findall(output)]
    if not lines:
        return None
    checked = sum(line[0] for line in lines)
    changed = sum(line[1] for line in lines)
    return 'warm' if changed * CACHE_WARM_CHANGED_DIVISOR < checked else 'cold'


def cache_state_target():
    target = os.environ.get(CACHE_STATE_FILE_VARIABLE)
    return Path(target) if target else None


def clear_cache_state():
    target = cache_state_target()
    if target:
        target.write_text('')


def lost_records(raw, engine):
    return bool(probe_command([sys.executable, str(GATE_SUMMARY), 'engine-cache', str(raw),
                               '--engine', engine], check=True).stdout.strip())


def record_lease_state(raw, status, engine, fast, timed_out):
    target = cache_state_target()
    if not target:
        return
    states = []
    try:
        output = raw.read_bytes()
        if not status:
            states.append(cache_state(output))
        else:
            if fast and (timed_out or FAST_BUDGET_LINE.search(output)):
                states.append(LEASE_STATE_TIME_LIMIT)
            if lost_records(raw, engine):
                states.append(LEASE_STATE_LOST)
    except (OSError, subprocess.SubprocessError, GateSilenceTimeout) as error:
        print(f'verify: lease state incomplete ({error})', file=sys.stderr)
    try:
        target.write_text(' '.join(filter(None, states)))
    except OSError as error:
        print(f'verify: lease state not recorded ({error})', file=sys.stderr)


def reject_git_above_temp_root():
    root = Path(tempfile.gettempdir()).resolve()
    for candidate in (root, *root.parents):
        marker = candidate / '.git'
        if os.path.lexists(marker):
            raise ValueError(f'{marker} exists: Dagger would take {candidate} as the module context and the random gate source directory name would enter the cache volume namespace, so every gate would start with empty caches; remove it or set TMPDIR to a directory outside any repository')


def verify_revision(args, finish_preparation):
    stamp = Path(args.stamp)
    log = Path(args.log)
    raw = Path(args.raw)
    fast = getattr(args, 'fast', False)
    lanes = stamp.with_name(FAST_LANES_RECORD)
    stamp.unlink(missing_ok=True)
    if fast:
        lanes.unlink(missing_ok=True)
    verdict(log, RED, f'Gate verification has not completed; inspect {raw}')
    if getattr(args, 'managed', False):
        try:
            validate_verify_command(args)
        except ValueError as error:
            verdict(log, RED, str(error))
            print(f'verify: {error}', file=sys.stderr)
            return 1
    try:
        if fast and (stamp.name != FAST_GATE_STAMP or log.name != FAST_GATE_LOG):
            raise ValueError('fast verification requires fast evidence paths')
        canonical_verify_command(args.command, fast=fast)
        revision = git('rev-parse', '--verify', 'HEAD^{commit}')
        tree = git('rev-parse', '--verify', revision + '^{tree}')
        if git('status', '--porcelain', '--untracked-files=all'):
            raise ValueError('verify refuses a dirty tree: commit or stash first')
        record = lane_record(args, revision)
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        verdict(log, RED, str(error))
        print(f'verify: {error}', file=sys.stderr)
        return 1

    try:
        reject_git_above_temp_root()
    except ValueError as error:
        verdict(log, RED, str(error))
        print(f'verify: {error}', file=sys.stderr)
        return 1
    raw_cleared = False
    try:
        with tempfile.TemporaryDirectory(prefix='gitvane-gate-source-') as temporary:
            source = Path(temporary) / 'source'
            source.mkdir()
            export_revision(revision, source)
            gated = copy.copy(args)
            gated.cwd = source
            gated.command = command_with_source(args.command, source)
            gated.command.append(f'--build-commit={revision}')
            gated.live_log = True
            raw.unlink(missing_ok=True)
            raw_cleared = True
            clear_cache_state()
            finish_preparation()
            status = run(gated)
            record_lease_state(raw, status, args.engine, fast,
                               getattr(gated, 'timed_out', False))
    except KeyboardInterrupt:
        if raw_cleared and raw.exists():
            summarize_failure(log, raw, args.engine, retain_raw=True)
        else:
            verdict(log, RED, 'Gate verification interrupted before command output was created')
        raise
    except (OSError, subprocess.CalledProcessError, tarfile.TarError, ValueError) as error:
        verdict(log, RED, f'Cannot export gated revision ({error})')
        print(f'verify: {error}', file=sys.stderr)
        return 1
    if status:
        if getattr(gated, 'timed_out', False):
            return status
        summarize_failure(log, raw, args.engine)
        print(RED)
        return status

    try:
        if (git('rev-parse', '--verify', 'HEAD^{commit}') != revision
                or git('rev-parse', '--verify', 'HEAD^{tree}') != tree
                or git('status', '--porcelain', '--untracked-files=all')):
            raise ValueError('HEAD or working tree changed during verification')
        output = raw.read_bytes()
        log.write_bytes(f'{GREEN}\nfailing tests: none\n'.encode() + output)
        stamp.write_text(revision + '\n')
        if fast:
            lanes.write_text(record)
        raw.unlink()
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        stamp.unlink(missing_ok=True)
        if fast:
            lanes.unlink(missing_ok=True)
        verdict(log, RED, f'Verification evidence rejected ({error})')
        print(f'verify: {error}', file=sys.stderr)
        return 1
    print(GREEN)
    return 0


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest='action', required=True)
    invoke = commands.add_parser('dagger-call')
    invoke.add_argument('command', nargs=argparse.REMAINDER)
    before = commands.add_parser('precommand')
    before.add_argument('--label', required=True)
    before.add_argument('--silence-seconds', required=True, type=silence_seconds)
    before.add_argument('command', nargs=argparse.REMAINDER)
    check = commands.add_parser('preflight')
    check.add_argument('--engine', required=True)
    check.add_argument('--docker-host', default='')
    check.add_argument('--log', required=True)
    for action in ('settings', 'gate-state'):
        facts = commands.add_parser(action)
        facts.add_argument('--silence-seconds', required=True, type=silence_seconds)
        facts.add_argument('--space-mark', required=True)
        if action == 'settings':
            facts.add_argument('--dagger-names', nargs='+', default=[])
            facts.add_argument('--git-paths', action='store_true')
        else:
            facts.add_argument('--engine', required=True)
            facts.add_argument('--docker-host', default='')
            facts.add_argument('--cache-slot', default='', type=cache_slot_argument)
            facts.add_argument('--lease', action='store_true')
    leased = commands.add_parser('lease-exec')
    leased.add_argument('--goal', required=True)
    hold = commands.add_parser('locked-shell')
    hold.add_argument('--lock', required=True)
    hold.add_argument('--evidence-lock', required=True)
    hold.add_argument('--wait', required=True, type=int)
    hold.add_argument('--goal', required=True)
    hold.add_argument('--log')
    hold.add_argument('--silence-seconds', type=silence_seconds,
                      default=PROBE_DEFAULT_SECONDS)
    hold.add_argument('command', nargs=argparse.REMAINDER)
    inherited = commands.add_parser('lock-held')
    inherited.add_argument('--lock', required=True)
    inherited.add_argument('--evidence-lock', required=True)
    session = commands.add_parser('session-exec')
    session.add_argument('--sessions', required=True)
    session.add_argument('command', nargs=argparse.REMAINDER)
    for action in ('owner', 'stale', 'release'):
        sub = commands.add_parser(action)
        sub.add_argument('--lock', required=True)
        if action == 'owner':
            sub.add_argument('--pid', required=True, type=int)
        if action != 'stale':
            sub.add_argument('--token', required=True)
    for action in ('run', 'verify', 'lane'):
        supervise = commands.add_parser(action)
        supervise.add_argument('--managed', action='store_true')
        supervise.add_argument('--engine', default='')
        supervise.add_argument('--docker-host', default='')
        if action != 'lane':
            supervise.add_argument('--log', required=True)
            supervise.add_argument('--raw', required=True)
        supervise.add_argument('--silence-seconds', required=True, type=silence_seconds)
        if action != 'lane':
            supervise.add_argument('--lock')
            supervise.add_argument('--token')
            supervise.add_argument('--stream', action='store_true')
        if action == 'verify':
            supervise.add_argument('--stamp', required=True)
            supervise.add_argument('--fast', action='store_true')
        supervise.add_argument('command', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.action in ('run', 'verify', 'lane'):
        if args.command[:1] == ['--']:
            args.command = args.command[1:]
        if not args.command:
            parser.error(f'{args.action} requires a command')
        if args.command[:2] == ['dagger', 'call']:
            for argument in args.command:
                if argument.startswith(CACHE_SLOT_OPTION):
                    try:
                        cache_slot(argument[len(CACHE_SLOT_OPTION):])
                    except ValueError as error:
                        parser.error(str(error))
    if args.action == 'run':
        args.nested_gate = nests_lane(args.command)
    return {'dagger-call': dagger_call, 'precommand': precommand, 'preflight': preflight, 'owner': owner, 'stale': stale,
            'release': release, 'settings': settings,
            'gate-state': gate_state, 'lease-exec': lease_exec,
            'locked-shell': locked_shell,
            'lock-held': lock_held, 'session-exec': session_exec, 'run': run,
            'verify': verify, 'lane': lane}[args.action](args)


if __name__ == '__main__':
    sys.exit(main())
