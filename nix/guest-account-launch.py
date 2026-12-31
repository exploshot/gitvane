import fcntl
import json
import os
import pty
import re
import secrets
import select
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time
from collections.abc import Callable
from fnmatch import fnmatchcase
from pathlib import Path
from typing import NamedTuple

RUNTIME = Path('/run/gitvane')
WORKTREE = Path('/worktree')
GUEST_GIT = '.gitvane-guest-git'
NO_GIT_DIRECTORY = '/dev/null'
PROXY = 'http://127.0.0.1:43177'
CERTIFICATES = '/etc/gitvane/ca-bundle.crt'
CERTIFICATE_NAMES = ('SSL_CERT_FILE', 'SSL_CERT_DIR', 'NODE_EXTRA_CA_CERTS')
SESSION_BYTES = 128 * 1024 * 1024
WHOLE_TREE = '**'
REFUSED = 78
SIGNAL_EXIT_BASE = 128
CHECK_SECONDS = 30
CHECK_READY = 'ready'
SHELL = '/bin/sh'
PROBE = f'for path; do cat "$path"; echo changed > "$path"; done; echo {CHECK_READY}'
TERMINAL_SIZE = struct.pack('HHHH', 50, 4096, 0, 0)
READ_BYTES = 65536
QUIET_SECONDS = 0.2
HELD_SECONDS = 1.0
CODE = re.compile(rb'[!-~]{1,1024}')
CODE_PART_BYTES = 6
CODE_MASK = b'***'
ESCAPES = re.compile(
    rb'\x1b(?:\][^\x07\x1b]*(?:\x07|\x1b\\)|[PX^_][^\x1b]*\x1b\\|\[[0-?]*[ -/]*[@-~]|[ -/]*[0-Z\\^-~])')
CONTROLS = re.compile(rb'[\x00-\x08\x0b-\x1f\x7f]')
AGY_STATE = ('.gemini', 'antigravity-cli')
AGY_TOKEN = 'antigravity-oauth-token-unified'
AGY_PRIVATE = ('/run/gitvane', '/proc', '/worktree/.git', '/worktree/.gitvane-guest-git')
CODEX_SIGN_IN = 'auth.json'
CODEX_SESSIONS = 'sessions'
CODEX_REFUSED = re.compile(
    r'-[scp].*|--(?:sandbox|config|profile|add-dir|approve-for-me|full-auto|dangerously-).*')
CODEX_OWN_SETTINGS = ('sandbox_mode', 'default_permissions', 'permissions', 'profile', 'profiles', 'projects')
PROJECT_DOCUMENTS = ('AGENTS.md', 'AGENTS.override.md')


class Refusal(Exception):
    pass


class Tool(NamedTuple):
    folder: str
    kept: tuple
    sessions: tuple
    prefixes: tuple
    sign_in: list | None
    prepare: Callable


def matches(parts, pattern):
    if pattern[-1] == WHOLE_TREE:
        head = pattern[:-1]
        return len(parts) > len(head) and matches(parts[:len(head)], head)
    return len(parts) == len(pattern) and all(map(fnmatchcase, parts, pattern))


def leads_to(parts, pattern):
    head = pattern[:-1]
    if pattern[-1] == WHOLE_TREE and len(parts) > len(head):
        return matches(parts[:len(head)], head)
    return len(parts) <= len(head) and all(map(fnmatchcase, parts, head))


def keep_only(home, tool):
    patterns = (*tool.kept, tool.sessions)
    sessions = []

    def clear(directory, parts):
        with os.scandir(directory) as entries:
            found = list(entries)
        for entry in found:
            inner = (*parts, entry.name)
            if entry.is_dir(follow_symlinks=False):
                if any(leads_to(inner, pattern) for pattern in patterns):
                    clear(entry.path, inner)
                else:
                    shutil.rmtree(entry.path)
            elif not entry.is_file(follow_symlinks=False) \
                    or not any(matches(inner, pattern) for pattern in patterns):
                os.unlink(entry.path)
            elif matches(inner, tool.sessions):
                sessions.append((entry.stat(follow_symlinks=False), entry.path))

    clear(home, ())
    if tool.sessions[-1] == WHOLE_TREE:
        return
    total = 0
    for details, path in sorted(sessions, key=lambda found: -found[0].st_mtime_ns):
        total += details.st_size
        if total > SESSION_BYTES:
            os.unlink(path)


def is_route(name):
    return name in CERTIFICATE_NAMES or name.upper().endswith('_PROXY')


def program_environment(tool):
    environment = {name: value for name, value in os.environ.items()
                   if not name.startswith(tool.prefixes) and not is_route(name)}
    environment['GIT_DIR'] = NO_GIT_DIRECTORY
    environment['HTTPS_PROXY'] = PROXY
    environment['SSL_CERT_FILE'] = CERTIFICATES
    return environment


def prepare_claude(home, arguments, environment):
    environment.update(CLAUDE_CONFIG_DIR=str(home), CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                       DISABLE_AUTOUPDATER='1', ENABLE_CLAUDEAI_MCP_SERVERS='false')
    return arguments


def inline_table(values):
    pairs = (f'{json.dumps(name)}={inline_table(value) if isinstance(value, dict) else json.dumps(value)}'
             for name, value in values.items())
    return '{' + ','.join(pairs) + '}'


def codex_settings(home, writes):
    profile = f'gitvane-{secrets.token_hex(16)}'
    routes = {name: value for name, value in os.environ.items() if is_route(name)}
    settings = {
        'default_permissions': json.dumps(profile),
        f'permissions.{profile}': inline_table({
            'extends': ':workspace' if writes else ':read-only',
            'filesystem': {
                str(home / CODEX_SIGN_IN): 'deny',
                str(home / CODEX_SESSIONS): 'deny',
                **({':workspace_roots': {GUEST_GIT: 'write'}} if writes else {}),
            },
        }),
        'projects': inline_table({str(WORKTREE): {'trust_level': 'untrusted'}}),
        'shell_environment_policy': inline_table({
            'exclude': ['GIT_DIR', 'HTTPS_PROXY', 'SSL_CERT_FILE', 'CODEX_HOME'], 'set': routes}),
        'cli_auth_credentials_store': '"file"',
        'check_for_update_on_startup': 'false',
        'analytics.enabled': 'false',
    }
    if not writes:
        settings['web_search'] = '"disabled"'
    return [part for name, value in settings.items() for part in ('-c', f'{name}={value}')]


def require_sandbox(home, writes, options, environment):
    check = home / f'check-{secrets.token_hex(8)}'
    marker = secrets.token_hex(16)
    hidden = [check / CODEX_SIGN_IN, check / CODEX_SESSIONS / 'one']
    stray = WORKTREE / f'.gitvane-{secrets.token_hex(8)}'
    scratch = Path(tempfile.mkdtemp())
    link = scratch / 'link'
    try:
        (check / CODEX_SESSIONS).mkdir(parents=True)
        for path in hidden:
            path.write_text(marker)
        link.symlink_to(check)
        routes = [f'{start}{path}' for path in hidden for start in (
            '', '/proc/self/root', '/proc/1/root', f'/proc/{os.getpid()}/root')]
        routes += [str(route / path.relative_to(check)) for path in hidden
                   for route in (link, check / '..' / check.name)]
        if not writes:
            routes.append(str(stray))
        answer = subprocess.run(
            ['/bin/codex', *options, *codex_settings(check, writes), 'sandbox', SHELL, '-c', PROBE, SHELL, *routes],
            env={**environment, 'CODEX_HOME': str(check)}, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=CHECK_SECONDS, text=True,
            errors='replace')
        unchanged = all(path.read_text() == marker for path in hidden) and not stray.exists()
    except subprocess.TimeoutExpired as error:
        raise Refusal('Codex did not answer the check of its sandbox') from error
    finally:
        stray.unlink(missing_ok=True)
        for used in (scratch, check):
            shutil.rmtree(used, ignore_errors=True)
    if answer.stdout.split() != [CHECK_READY] or not unchanged:
        raise Refusal('the sandbox of Codex does not keep to its limits')


def prepare_codex(home, arguments, environment):
    environment['CODEX_HOME'] = str(home)
    writes = environment.pop('GITVANE_CODEX_FILES', '') == 'write'
    command = 0
    while arguments[command:command + 1] == ['-c']:
        command += 2
    names = [value.partition('=')[0].partition('.')[0].strip(' \t"\'')
             for value in arguments[1:command:2]]
    if any(CODEX_REFUSED.fullmatch(argument) for argument in arguments[command:]) \
            or any(name in CODEX_OWN_SETTINGS for name in names):
        raise Refusal('an argument would change the sandbox of Codex')
    if arguments[command:command + 1] == ['exec']:
        for name in PROJECT_DOCUMENTS:
            target = Path(os.path.realpath(WORKTREE / name))
            if target.is_relative_to(os.path.realpath(RUNTIME)):
                raise Refusal(f'{name} leads out of the repository')
        require_sandbox(home, writes, arguments[:command], environment)
    return [*arguments[:command], *codex_settings(home, writes), *arguments[command:]]


def agy_settings(files):
    allow = ['mcp(*)']
    deny = ['command(*)', 'unsandboxed(*)']
    private = [f'read_file({path})' for path in AGY_PRIVATE]
    if files == 'read':
        allow += ['read_file(/worktree)']
        deny += ['write_file(*)', *private]
    elif files == 'write':
        allow += ['read_file(/worktree)', 'write_file(/worktree)']
        deny += [*private, *(f'write_file({path})' for path in AGY_PRIVATE)]
    else:
        deny += ['read_file(*)', 'write_file(*)']
    deny += ['read_url(*)', 'execute_url(*)']
    return {'agentMode': 'default', 'toolPermission': 'request-review',
            'permissions': {'allow': allow, 'deny': deny}}


def write_new(path, text, mode):
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    with os.fdopen(descriptor, 'w') as output:
        output.write(text)


def prepare_agy(home, arguments, environment):
    servers = environment.pop('GITVANE_ANTIGRAVITY_MCP', '') or '{}'
    files = environment.pop('GITVANE_ANTIGRAVITY_FILES', '')
    environment.update(HOME=str(home), AGY_CLI_DISABLE_AUTO_UPDATE='true')
    state = home.joinpath(*AGY_STATE)
    state.mkdir(parents=True, exist_ok=True)
    config = home / '.gemini' / 'config'
    config.mkdir()
    write_new(config / 'mcp_config.json', servers, 0o400)
    write_new(config / 'hooks.json', '{}', 0o400)
    settings = agy_settings(files)
    if 'GEMINI_API_KEY' in environment:
        settings['modelProvider'] = 'gemini'
    write_new(state / 'settings.json', json.dumps(settings), 0o600)
    return arguments


TOOLS = {
    '/bin/claude': Tool('claude', (('.credentials.json',),), ('projects', '*', '*.jsonl'),
                        ('ANTHROPIC_', 'CLAUDE_'), ['auth', 'login'], prepare_claude),
    '/bin/codex': Tool('codex', ((CODEX_SIGN_IN,),), (CODEX_SESSIONS, '*', '*', '*', 'rollout-*'),
                       ('OPENAI_', 'CODEX_'), ['login', '--device-auth'], prepare_codex),
    '/bin/agy': Tool('antigravity-home',
                     ((*AGY_STATE, AGY_TOKEN), (*AGY_STATE, f'{AGY_TOKEN}-session')),
                     (*AGY_STATE, 'conversations', WHOLE_TREE), ('AGY_',), None, prepare_agy),
}


def plain_text(raw, codes):
    text = CONTROLS.sub(b'', ESCAPES.sub(b'', raw).replace(b'\r\n', b'\n'))
    for code in codes:
        text = text.replace(code, CODE_MASK)
    return text


def read_code(pending):
    line, separator, rest = pending.partition(b'\n')
    if not separator:
        if len(pending) > READ_BYTES:
            raise Refusal('the pasted code is malformed')
        return None, pending
    code = line.strip()
    if CODE.fullmatch(code) is None:
        raise Refusal('the pasted code is malformed')
    return code, rest


def write_all(descriptor, data):
    while data:
        data = data[os.write(descriptor, data):]


def run_in_terminal(command, environment):
    child, terminal = pty.fork()
    if child == 0:
        try:
            fcntl.ioctl(0, termios.TIOCSWINSZ, TERMINAL_SIZE)
            modes = termios.tcgetattr(0)
            modes[3] &= ~(termios.ECHO | termios.ECHONL)
            termios.tcsetattr(0, termios.TCSANOW, modes)
            os.execve(command[0], command, {**environment, 'TERM': 'xterm-256color'})
        finally:
            os._exit(127)
    try:
        return relay(child, terminal)
    except (Refusal, OSError):
        os.kill(child, signal.SIGKILL)
        raise


def relay(child, terminal):
    sources = [terminal, 0]
    raw = typed = b''
    seen = []
    ended = None
    oldest = 0.0
    while True:
        ready = select.select(sources, [], [], QUIET_SECONDS)[0]
        if raw and (terminal not in ready or time.monotonic() - oldest > HELD_SECONDS):
            ready_bytes = len(raw) if terminal not in ready else raw.rfind(b'\n') + 1 or len(raw)
            write_all(1, plain_text(raw[:ready_bytes], seen))
            raw = raw[ready_bytes:]
            oldest = time.monotonic()
        if ended is not None and terminal not in ready:
            return ended if ended >= 0 else SIGNAL_EXIT_BASE - ended
        if ended is None:
            finished, status = os.waitpid(child, os.WNOHANG)
            if finished == child:
                ended = os.waitstatus_to_exitcode(status)
        if terminal in ready:
            try:
                data = os.read(terminal, READ_BYTES)
            except OSError:
                data = b''
            if data:
                oldest = oldest if raw else time.monotonic()
                raw += data
            else:
                sources.remove(terminal)
        if 0 in ready:
            data = os.read(0, READ_BYTES)
            if not data:
                sources.remove(0)
            code, typed = read_code(typed + data)
            if code is not None:
                parts = {code, *(part for part in code.split(b'#') if len(part) >= CODE_PART_BYTES)}
                seen += sorted(parts, key=len, reverse=True)
                write_all(terminal, code + b'\r')


def main(program, *arguments):
    tool = TOOLS[program]
    home = RUNTIME / tool.folder
    mask = os.umask(0o077)
    os.chmod(home, 0o700)
    keep_only(home, tool)
    environment = program_environment(tool)
    command = [program, *tool.prepare(home, list(arguments), environment)]
    os.umask(mask)
    if list(arguments) == tool.sign_in:
        return run_in_terminal(command, environment)
    os.execve(program, command, environment)


if __name__ == '__main__':
    try:
        sys.exit(main(*sys.argv[1:]))
    except (Refusal, OSError) as failure:
        print(f'gitvane: {failure}', file=sys.stderr)
        sys.exit(REFUSED)
