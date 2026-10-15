#!/usr/bin/env python3
import argparse
import copy
import errno
import fcntl
import hashlib
import math
import os
from pathlib import Path, PurePosixPath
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
from urllib.parse import urlparse


NIX_SOCKET = Path('/nix/var/nix/daemon-socket/socket')
PROBE_DEFAULT_SECONDS = 5
POLL_SECONDS = 1
BUSY_STATUS = 17
STOP_SECONDS = 3
OUTPUT_CHUNK_BYTES = 65536
FILE_PERMISSION_MASK = 0o777
RED = 'GATE RED'
GREEN = 'GATE GREEN'
STALLED = 'GATE STALLED'
ROOT = Path(__file__).resolve().parents[2]
GATE_SUMMARY = ROOT / 'tools/agent-queue/agentq_gate.py'
GIT_HOOKS_PATH = Path('.claude/hooks/git')
EXECUTABLE_GIT_MODE = '100755'
GATE_MODULE = 'ci'
MODULE_FLAGS = ('-m', '--mod')
SOURCE_ARGUMENT = '--source=.'
FAST_GATE_LOG = '.gate.fast.log'
FAST_GATE_STAMP = '.gate.fast.sha'
NIX_RECOVERY = ('sudo launchctl kickstart -k system/systems.determinate.nix-daemon'
                if sys.platform == 'darwin' else 'sudo systemctl restart nix-daemon')


def verdict(path, state, message):
    Path(path).write_text(f'{state}\n{message}\n')


def probe_seconds():
    seconds = float(os.environ.get('GATE_PROBE_SECONDS', PROBE_DEFAULT_SECONDS))
    if seconds <= 0:
        raise ValueError('GATE_PROBE_SECONDS must be positive')
    return seconds


def nix_check(socket_path=NIX_SOCKET):
    if not socket_path.is_socket():
        return f'Nix daemon socket {socket_path} is unavailable; recover: {NIX_RECOVERY}'
    try:
        result = subprocess.run(['nix', 'store', 'ping', '--store', 'daemon'],
                                capture_output=True, text=True, timeout=probe_seconds(),
                                check=False)
    except (OSError, subprocess.SubprocessError) as error:
        return f'Nix daemon protocol probe failed ({error}); recover: {NIX_RECOVERY}'
    if result.returncode:
        return f'Nix daemon protocol probe failed at {socket_path}; recover: {NIX_RECOVERY}'
    return None


def engine_check(engine, docker_host):
    parsed = urlparse(engine)
    if not engine or parsed.scheme in {'docker-container', 'docker-image'}:
        if shutil.which('docker') is None:
            return 'Dagger engine unreachable: docker is missing; recover: start Docker and run docker info'
        try:
            result = subprocess.run(['docker', 'info'], capture_output=True, text=True,
                                    timeout=probe_seconds(), check=False)
        except (OSError, subprocess.SubprocessError) as error:
            return f'Dagger engine unreachable at {docker_host or "local Docker"} ({error}); recover: start Docker and run docker info'
        if result.returncode:
            return f'Dagger engine unreachable at {docker_host or "local Docker"}; recover: start Docker and run docker info'
        if parsed.scheme == 'docker-container':
            name = parsed.netloc or parsed.path.lstrip('/')
            try:
                result = subprocess.run(['docker', 'inspect', '--format', '{{.State.Running}}', name],
                                        capture_output=True, text=True, timeout=probe_seconds(),
                                        check=False)
            except (OSError, subprocess.SubprocessError) as error:
                return f'Dagger engine unreachable at {engine} ({error}); recover: docker ps -a'
            if result.returncode:
                return f'Dagger engine unreachable at {engine}; recover: docker ps -a'
            if result.stdout.strip() != 'true':
                return f'Dagger engine unreachable at {engine}; recover: docker start {name}'
        return None
    if parsed.scheme in {'tcp', 'http', 'https'}:
        try:
            with socket.create_connection((parsed.hostname, parsed.port), probe_seconds()):
                return None
        except (OSError, ValueError, TypeError) as error:
            return f'Dagger engine unreachable at {engine} ({error}); recover: verify the runner host and restart the engine'
    if parsed.scheme == 'unix':
        try:
            with socket.socket(socket.AF_UNIX) as connection:
                connection.settimeout(probe_seconds())
                connection.connect(parsed.path)
        except OSError as error:
            return f'Dagger engine unreachable at {engine} ({error}); recover: start the engine at {parsed.path}'
        return None
    return f'Dagger engine address {engine!r} is unsupported; recover: set _EXPERIMENTAL_DAGGER_RUNNER_HOST to a reachable engine'


def hook_index_check(root=ROOT):
    hooks_dir = root / GIT_HOOKS_PATH
    try:
        hooks = {str(path.relative_to(root)) for path in hooks_dir.iterdir() if path.is_file()}
        result = subprocess.run(['git', 'ls-files', '-s', '-z', '--', str(GIT_HOOKS_PATH)],
                                cwd=root, capture_output=True, check=True,
                                timeout=probe_seconds())
    except (OSError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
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


def preflight(args):
    try:
        failure = hook_index_check() or nix_check() or engine_check(args.engine, args.docker_host)
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        failure = f'Gate preflight failed ({error}); recover: check the Nix daemon and Dagger engine'
    if failure:
        verdict(args.log, RED, failure)
        print(f'gate-preflight: {failure}', file=sys.stderr)
        return 1
    return 0


def lock_path(args):
    result = subprocess.run(['git', 'rev-parse', '--git-common-dir'],
                            capture_output=True, text=True, check=True)
    common_dir = Path(result.stdout.strip()).resolve()
    docker_host = args.docker_host if urlparse(args.engine).scheme in {
        'docker-container', 'docker-image',
    } else ''
    key = hashlib.sha256(f'{args.engine}\0{docker_host}'.encode()).hexdigest()
    print(common_dir / f'gate.{key}.lock')
    return 0


def locked_shell(args):
    if args.wait < 0:
        print('gate-lock: TE_GATE_LOCK_WAIT must be nonnegative', file=sys.stderr)
        return 1
    descriptors = []
    process = None
    previous = {}
    deadline = time.monotonic() + args.wait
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
            metadata = (f'pid={os.getpid()} worktree={Path.cwd().resolve()} '
                        f'target={args.goal} started={time.time()}\n').encode()
            os.ftruncate(descriptor, 0)
            os.write(descriptor, metadata)
        command = args.command[1:] if args.command[:1] == ['--'] else args.command
        if not command:
            raise ValueError('Missing shell command')
        environment = os.environ.copy()
        environment['GATE_INHERITED_FDS'] = ','.join(map(str, descriptors))

        def interrupted(signum, _frame):
            raise GateInterrupted(signum)

        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            previous[signum] = signal.signal(signum, interrupted)
        process = subprocess.Popen(['bash', *command], pass_fds=tuple(descriptors),
                                   start_new_session=True, env=environment)
        return process.wait()
    except GateInterrupted as error:
        return 128 + error.signum
    except (OSError, ValueError) as error:
        print(f'gate-lock: failed at {path}: {error}', file=sys.stderr)
        return 1
    finally:
        try:
            if process is not None:
                stop(process)
        except OSError as error:
            print(f'gate-lock: failed to stop process group {process.pid}: {error}',
                  file=sys.stderr)
            return 1
        finally:
            for signum, handler in previous.items():
                signal.signal(signum, handler)
            for descriptor in reversed(descriptors):
                os.close(descriptor)


class GateInterrupted(Exception):
    def __init__(self, signum):
        self.signum = signum


def lock_held(args):
    try:
        raw = os.environ['GATE_INHERITED_FDS'].split(',')
        if len(raw) != 2:
            return 1
        descriptors = tuple(int(value) for value in raw)
        if len(set(descriptors)) != 2:
            return 1
        for descriptor, path in zip(descriptors, (args.evidence_lock, args.lock)):
            held = os.fstat(descriptor)
            current = os.stat(path, follow_symlinks=False)
            if not stat.S_ISREG(held.st_mode) or (held.st_dev, held.st_ino) != (current.st_dev, current.st_ino):
                return 1
            independent = os.open(path, os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW)
            try:
                try:
                    fcntl.flock(independent, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except OSError as error:
                    if error.errno not in (errno.EACCES, errno.EAGAIN, errno.EWOULDBLOCK):
                        raise
                else:
                    print(f'gate-lock: inherited descriptor does not hold {path}', file=sys.stderr)
                    return 1
            finally:
                os.close(independent)
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError as error:
                if error.errno in (errno.EACCES, errno.EAGAIN, errno.EWOULDBLOCK):
                    print(f'gate-lock: inherited descriptor does not own {path}', file=sys.stderr)
                    return 1
                raise
        return 0
    except (KeyError, OSError, ValueError):
        return 1


def stop(group):
    try:
        os.killpg(group.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    except PermissionError:
        if group.poll() is None:
            raise
    try:
        group.wait(timeout=STOP_SECONDS)
    except subprocess.TimeoutExpired:
        pass
    try:
        os.killpg(group.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    except PermissionError:
        if group.poll() is None:
            raise
    group.wait()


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


def run(args):
    if not math.isfinite(args.silence_seconds) or args.silence_seconds <= 0:
        run_failure(args, 'Invalid silence bound; recover: set GATE_SILENCE_SECONDS to a finite positive number')
        return 1
    raw = Path(args.raw)
    inherited = os.environ.get('GATE_INHERITED_FDS')
    with raw.open('wb') as output:
        received = []
        previous = {}
        process = None
        def forward(signum, _frame):
            received.append(signum)
            if process is not None:
                try:
                    os.killpg(process.pid, signum)
                except ProcessLookupError:
                    pass

        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            previous[signum] = signal.signal(signum, forward)
        try:
            if received:
                run_failure(args, f'Gate command interrupted by signal {received[0]}')
                return 128 + received[0]
            descriptors = tuple(int(value) for value in inherited.split(',')) if inherited is not None else ()
            process = subprocess.Popen(args.command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                       pass_fds=descriptors, start_new_session=True,
                                       cwd=getattr(args, 'cwd', None))
            if received:
                try:
                    os.killpg(process.pid, received[0])
                except ProcessLookupError:
                    pass
            def copy_output():
                live = Path(args.log).open('ab') if getattr(args, 'live_log', False) else None
                try:
                    with process.stdout:
                        while chunk := process.stdout.read1(OUTPUT_CHUNK_BYTES):
                            output.write(chunk)
                            output.flush()
                            if live is not None:
                                live.write(chunk)
                                live.flush()
                            if args.stream:
                                sys.stdout.buffer.write(chunk)
                                sys.stdout.buffer.flush()
                finally:
                    if live is not None:
                        live.close()

            copier = threading.Thread(target=copy_output, daemon=True)
            copier.start()
            last_size = 0
            last_growth = time.monotonic()
            while (process.poll() is None or copier.is_alive()) and not received:
                size = raw.stat().st_size
                if size > last_size:
                    last_size = size
                    last_growth = time.monotonic()
                if time.monotonic() - last_growth >= args.silence_seconds:
                    stop(process)
                    copier.join(timeout=STOP_SECONDS)
                    message = (f'No command output for {args.silence_seconds:g}s; '
                               'recover: check the Nix daemon and Dagger engine')
                    verdict(args.log, STALLED, message)
                    print(f'gate-silence: {STALLED}: {message}', file=sys.stderr)
                    return 1
                time.sleep(POLL_SECONDS)
            copier.join(timeout=STOP_SECONDS)
            if received:
                stop(process)
                run_failure(args, f'Gate command interrupted by signal {received[0]}')
                return 128 + received[0]
            if process.returncode:
                run_failure(args, f'Gate command exited {process.returncode}; inspect {raw}')
            return process.returncode
        except (OSError, ValueError) as error:
            if process is not None:
                try:
                    stop(process)
                except OSError as stop_error:
                    error = stop_error
            run_failure(args, f'Gate command failed ({error})')
            return 1
        finally:
            for signum, handler in previous.items():
                signal.signal(signum, handler)


def git(*arguments):
    result = subprocess.run(['git', *arguments], cwd=ROOT,
                            capture_output=True, text=True, check=True)
    return result.stdout.strip()


def lane(args):
    with tempfile.TemporaryDirectory(prefix='gitvane-lane-') as temporary:
        args.raw = Path(temporary) / 'raw.log'
        args.log = Path(temporary) / 'verdict.log'
        args.stream = True
        return run(args)


def export_revision(revision, source):
    archive = source.parent / 'source.tar'
    with archive.open('wb') as output:
        subprocess.run(['git', 'archive', '--format=tar', revision], cwd=ROOT,
                       stdout=output, check=True)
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


def summarize_failure(log, raw, retain_raw=False):
    try:
        summary = subprocess.run([sys.executable, str(GATE_SUMMARY), 'summary', str(raw)],
                                 capture_output=True, check=True).stdout
        log.write_bytes(summary + b'---\n' + raw.read_bytes())
        if not retain_raw:
            raw.unlink()
    except (OSError, subprocess.CalledProcessError) as error:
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


def canonical_verify_command(command, source=None, fast=False):
    module = GATE_MODULE if source is None else str(source / GATE_MODULE)
    tree = SOURCE_ARGUMENT if source is None else f'--source={source}'
    expected = ['dagger', 'call', '--progress', 'plain', '-m', module, 'verify', tree]
    if command[:len(expected)] != expected:
        raise ValueError('verify requires the canonical Dagger command')
    remaining = command[len(expected):]
    if fast and remaining[:1] == ['--tests=false']:
        remaining = remaining[1:]
    elif fast:
        raise ValueError('fast verification requires disabled tests')
    if not remaining or not remaining[0].startswith('--run-id='):
        raise ValueError('verify requires a Dagger run ID argument')
    remaining = remaining[1:]
    for option in ('--cargo-jobs=', '--lane-concurrency='):
        if remaining and remaining[0].startswith(option):
            remaining = remaining[1:]
    if remaining[:1] == ['--report-all=true']:
        remaining = remaining[1:]
    if remaining and remaining[0].startswith('--macos-sdk='):
        remaining = remaining[1:]
    if remaining:
        raise ValueError('verify received a noncanonical Dagger argument')


def verify(args):
    stamp = Path(args.stamp)
    log = Path(args.log)
    raw = Path(args.raw)
    stamp.unlink(missing_ok=True)
    verdict(log, RED, f'Gate verification has not completed; inspect {raw}')
    try:
        fast = getattr(args, 'fast', False)
        if fast and (stamp.name != FAST_GATE_STAMP or log.name != FAST_GATE_LOG):
            raise ValueError('fast verification requires fast evidence paths')
        canonical_verify_command(args.command, fast=fast)
        revision = git('rev-parse', '--verify', 'HEAD^{commit}')
        tree = git('rev-parse', '--verify', revision + '^{tree}')
        if git('status', '--porcelain', '--untracked-files=all'):
            raise ValueError('verify refuses a dirty tree: commit or stash first')
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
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
            canonical_verify_command(gated.command, source, fast=fast)
            gated.live_log = True
            raw.unlink(missing_ok=True)
            raw_cleared = True
            status = run(gated)
    except KeyboardInterrupt:
        if raw_cleared and raw.exists():
            summarize_failure(log, raw, retain_raw=True)
        else:
            verdict(log, RED, 'Gate verification interrupted before command output was created')
        raise
    except (OSError, subprocess.CalledProcessError, tarfile.TarError, ValueError) as error:
        verdict(log, RED, f'Cannot export gated revision ({error})')
        print(f'verify: {error}', file=sys.stderr)
        return 1
    if status:
        if log.exists() and log.read_bytes().startswith(STALLED.encode()):
            return status
        summarize_failure(log, raw)
        print(RED)
        return status

    try:
        canonical_verify_command(gated.command, source, fast=fast)
        if (git('rev-parse', '--verify', 'HEAD^{commit}') != revision
                or git('rev-parse', '--verify', 'HEAD^{tree}') != tree
                or git('status', '--porcelain', '--untracked-files=all')):
            raise ValueError('HEAD or working tree changed during verification')
        output = raw.read_bytes()
        log.write_bytes(f'{GREEN}\nfailing tests: none\n'.encode() + output)
        stamp.write_text(revision + '\n')
        raw.unlink()
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        stamp.unlink(missing_ok=True)
        verdict(log, RED, f'Verification evidence rejected ({error})')
        print(f'verify: {error}', file=sys.stderr)
        return 1
    print(GREEN)
    return 0


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest='action', required=True)
    check = commands.add_parser('preflight')
    check.add_argument('--engine', required=True)
    check.add_argument('--docker-host', default='')
    check.add_argument('--log', required=True)
    path = commands.add_parser('lock-path')
    path.add_argument('--engine', required=True)
    path.add_argument('--docker-host', default='')
    hold = commands.add_parser('locked-shell')
    hold.add_argument('--lock', required=True)
    hold.add_argument('--evidence-lock', required=True)
    hold.add_argument('--wait', required=True, type=int)
    hold.add_argument('--goal', required=True)
    hold.add_argument('command', nargs=argparse.REMAINDER)
    inherited = commands.add_parser('lock-held')
    inherited.add_argument('--lock', required=True)
    inherited.add_argument('--evidence-lock', required=True)
    for action in ('run', 'verify', 'lane'):
        supervise = commands.add_parser(action)
        if action != 'lane':
            supervise.add_argument('--log', required=True)
            supervise.add_argument('--raw', required=True)
        supervise.add_argument('--silence-seconds', required=True, type=silence_seconds)
        if action != 'lane':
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
    return {'preflight': preflight, 'lock-path': lock_path, 'locked-shell': locked_shell,
            'lock-held': lock_held,
            'run': run, 'verify': verify, 'lane': lane}[args.action](args)


if __name__ == '__main__':
    sys.exit(main())
