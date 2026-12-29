import contextlib
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from process_bounds import PROCESS_START_SECONDS

ROOT = Path(__file__).resolve().parents[3]
SOURCE = ROOT / 'nix/guest-account-launch.py'
SPEC = importlib.util.spec_from_file_location('account_launch', SOURCE)
LAUNCH = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(LAUNCH)
AGY = '.gemini/antigravity-cli/'
TOKEN = AGY + 'antigravity-oauth-token-unified'
CONFIG = {AGY + 'settings.json', '.gemini/config/mcp_config.json', '.gemini/config/hooks.json'}
KEPT = {
    '/bin/claude': {'.credentials.json', 'projects/-worktree/one.jsonl'},
    '/bin/codex': {'auth.json', 'sessions/2026/12/29/rollout-one.jsonl'},
    '/bin/agy': {TOKEN, TOKEN + '-session', AGY + 'conversations/one.db',
                 AGY + 'conversations/deep/one.db-wal'},
}
PLANTED = (
    'settings.json', 'config.toml', 'hooks.json', '.claude.json', 'CLAUDE.md', '.profile', *LAUNCH.PROJECT_DOCUMENTS,
    'plugins/run.sh', 'memories/one.md', 'projects/-worktree/memory/MEMORY.md', 'sessions/one.jsonl',
    'projects/one.jsonl', 'sessions/2026/12/29/other.txt', '.gemini/config/plugins/run.sh',
    AGY + 'brain/one/plan.md',
)
CODE = 'verysecretcode#andstate'
CODEX_RUN = ['-c', 'approval_policy="never"', 'exec', '--json', '--model', 'm', '-']


class Started(Exception):
    pass


class AccountLaunchTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.worktree = self.root / 'worktree'
        self.worktree.mkdir()
        self.outside = self.root / 'outside'
        self.outside.write_text('untouched')
        for name, value in (('RUNTIME', self.root / 'run'), ('WORKTREE', self.worktree)):
            patched = mock.patch.object(LAUNCH, name, value)
            patched.start()
            self.addCleanup(patched.stop)

    def home(self, program):
        home = LAUNCH.RUNTIME / LAUNCH.TOOLS[program].folder
        home.mkdir(parents=True, exist_ok=True)
        return home

    def files(self, home):
        return {str(path.relative_to(home)) for path in home.rglob('*')
                if path.is_symlink() or not path.is_dir()}

    def launch(self, program, *arguments, check=True, **variables):
        self.home(program)
        mask = os.umask(0o022)
        checked = contextlib.nullcontext() if not check \
            else mock.patch.object(LAUNCH, 'require_sandbox')
        try:
            with mock.patch.dict(os.environ, {'PATH': os.environ['PATH'], **variables}, clear=True), \
                    checked, mock.patch.object(LAUNCH.os, 'execve', side_effect=Started) as started, \
                    self.assertRaises(Started):
                LAUNCH.main(program, *arguments)
            self.assertEqual(os.umask(0o022), 0o022)
        finally:
            os.umask(mask)
        return started.call_args.args

    def test_a_launch_keeps_only_the_credential_and_the_sessions(self):
        self.assertEqual(set(KEPT), set(LAUNCH.TOOLS))
        for program, kept in KEPT.items():
            with self.subTest(program):
                home = self.home(program)
                for name in (*PLANTED, *kept):
                    (home / name).parent.mkdir(parents=True, exist_ok=True)
                    (home / name).write_text(name)
                (home / 'link').symlink_to(self.outside)
                (home / 'folder-link').symlink_to(self.root)
                os.mkfifo(home / 'pipe')
                self.launch(program)
                written = CONFIG if program == '/bin/agy' else set()
                self.assertEqual(self.files(home), kept | written)
                self.assertEqual({(home / name).read_text() for name in kept}, kept)
                self.assertEqual(self.outside.read_text(), 'untouched')

    def test_a_link_or_folder_in_place_of_a_kept_file_is_removed(self):
        for program, kept in KEPT.items():
            for name in kept:
                for kind in ('link', 'folder', 'parent'):
                    if kind == 'parent' and '/' not in name:
                        continue
                    with self.subTest(program=program, name=name, kind=kind):
                        home = self.home(program)
                        path = home / name
                        path.parent.parent.mkdir(parents=True, exist_ok=True)
                        if kind == 'parent':
                            target = self.root / 'target'
                            target.mkdir(exist_ok=True)
                            (target / path.name).write_text('untouched')
                            path.parent.symlink_to(target)
                        else:
                            path.parent.mkdir(exist_ok=True)
                            path.symlink_to(self.outside) if kind == 'link' else (path / 'in').mkdir(parents=True)
                        self.launch(program)
                        self.assertNotIn(name, self.files(home))
                        self.assertEqual(self.outside.read_text(), 'untouched')
                        if kind == 'parent':
                            self.assertEqual((target / path.name).read_text(), 'untouched')
                        shutil.rmtree(home)

    def test_the_oldest_sessions_go_when_the_disk_would_fill(self):
        home = self.home('/bin/claude')
        folder = home / 'projects/one'
        folder.mkdir(parents=True)
        for age, name in enumerate(('new', 'middle', 'old')):
            (folder / f'{name}.jsonl').write_bytes(b'x' * 10)
            os.utime(folder / f'{name}.jsonl', (1000 - age, 1000 - age))
        with mock.patch.object(LAUNCH, 'SESSION_BYTES', 20):
            self.launch('/bin/claude')
        self.assertEqual({path.name for path in folder.iterdir()}, {'new.jsonl', 'middle.jsonl'})

    def test_every_tool_uses_the_tunnel_and_no_key_or_other_address(self):
        foreign = {'ANTHROPIC_BASE_URL': 'x', 'ANTHROPIC_API_KEY': 'x', 'OPENAI_API_KEY': 'x',
                   'CODEX_API_KEY': 'x', 'https_proxy': 'x', 'ALL_PROXY': 'x', 'NO_PROXY': '*',
                   'NODE_EXTRA_CA_CERTS': 'x', 'SSL_CERT_FILE': 'x', 'PROJECT': 'kept'}
        own = {'/bin/claude': 'CLAUDE_CONFIG_DIR', '/bin/codex': 'CODEX_HOME', '/bin/agy': 'HOME'}
        for program, name in own.items():
            with self.subTest(program):
                environment = self.launch(program, **foreign)[2]
                self.assertEqual(environment[name], str(self.home(program)))
                self.assertEqual(environment['HTTPS_PROXY'], LAUNCH.PROXY)
                self.assertEqual(environment['SSL_CERT_FILE'], LAUNCH.CERTIFICATES)
                self.assertEqual(environment['PROJECT'], 'kept')
                for gone in ('https_proxy', 'ALL_PROXY', 'NO_PROXY', 'NODE_EXTRA_CA_CERTS'):
                    self.assertNotIn(gone, environment)
                prefixes = LAUNCH.TOOLS[program].prefixes
                left = {key for key in foreign if key.startswith(prefixes) and key in environment}
                self.assertEqual(left, set())

    def test_agy_gets_only_the_permissions_the_host_names(self):
        for value, allowed in (('', []), ('all', []), ('read', ['read_file(/worktree)']),
                               ('write', ['read_file(/worktree)', 'write_file(/worktree)'])):
            with self.subTest(value):
                environment = self.launch('/bin/agy', GITVANE_ANTIGRAVITY_FILES=value,
                                          GITVANE_ANTIGRAVITY_MCP='{"mcpServers":{}}')[2]
                self.assertFalse([name for name in environment if name.startswith('GITVANE_')])
                home = self.home('/bin/agy')
                rules = json.loads((home / AGY / 'settings.json').read_text())['permissions']
                self.assertEqual(rules['allow'], ['mcp(*)', *allowed])
                expected = {'command(*)', 'unsandboxed(*)', 'read_url(*)', 'execute_url(*)'}
                expected |= {'read_file(/run/gitvane)', 'read_file(/proc)'} if allowed else {'read_file(*)'}
                self.assertLessEqual(expected, set(rules['deny']))
                self.assertEqual('write_file(*)' in rules['deny'], value != 'write')
                self.assertEqual((home / '.gemini/config/mcp_config.json').read_text(),
                                 '{"mcpServers":{}}')

    def test_no_program_runs_what_the_checkout_configures_for_git(self):
        inherited = {'PATH': os.environ['PATH'], 'HOME': str(self.root), 'GIT_CONFIG_NOSYSTEM': '1'}
        home = self.home('/bin/codex')
        dummy = home / 'auth.json'
        dummy.write_text('DUMMY')
        filtered = self.root / 'filtered'
        watched = self.root / 'watched'

        def git(*arguments, environment=inherited, folder=self.worktree):
            return subprocess.run(['git', *arguments], cwd=folder, env=environment, capture_output=True)

        identity = ('-c', 'user.name=Test', '-c', 'user.email=test@localhost', '-c', 'commit.gpgsign=false')
        nested = self.worktree / 'nested'
        nested.mkdir()
        repositories = ((self.worktree, f'--separate-git-dir={self.worktree / LAUNCH.GUEST_GIT}'),
                        (nested, f'--separate-git-dir={self.root / "nested-git"}'))
        for folder, separate in repositories:
            (folder / 'tracked').write_text('one')
            for arguments in (('init', '--quiet', separate), ('add', 'tracked'),
                              (*identity, 'commit', '--quiet', '-m', 'one')):
                self.assertEqual(git(*arguments, folder=folder).returncode, 0, arguments)
            git('config', 'filter.x.clean', f'cat "{dummy}" > "{filtered}"; cat', folder=folder)
            git('config', 'core.fsmonitor', f'cat "{dummy}" > "{watched}"; false', folder=folder)
            (folder / '.gitattributes').write_text('* filter=x\n')

        def status(environment, folder):
            (folder / 'tracked').write_text('two')
            git('status', '--porcelain', environment=environment, folder=folder)
            ran = {path.name for path in (filtered, watched) if path.exists()}
            for path in (filtered, watched):
                path.unlink(missing_ok=True)
            return ran

        for folder in (self.worktree, nested):
            self.assertEqual(status(inherited, folder), {'filtered', 'watched'})
        for program in KEPT:
            environment = {**self.launch(program)[2], **inherited}
            for folder in (self.worktree, nested):
                with self.subTest(program=program, folder=folder.name):
                    self.assertEqual(status(environment, folder), set())
        arguments = self.launch('/bin/codex', *CODEX_RUN)[1]
        policy = next(part for part in arguments if part.startswith('shell_environment_policy='))
        self.assertIn('"GIT_DIR"', policy.split('"set"')[0])

    def test_codex_gets_the_profile_last_before_its_subcommand(self):
        arguments = self.launch('/bin/codex', *CODEX_RUN, HTTPS_PROXY='http://127.0.0.1:43175')[1]
        command = arguments.index('exec')
        self.assertEqual(arguments[1:3], CODEX_RUN[:2])
        self.assertEqual(arguments[command:], CODEX_RUN[2:])
        settings = dict(pair.split('=', 1) for pair in arguments[4:command:2])
        profile = json.loads(settings['default_permissions'])
        rules = settings[f'permissions.{profile}']
        home = self.home('/bin/codex')
        for name in ('auth.json', 'sessions'):
            self.assertIn(f'"{home / name}"="deny"', rules)
        self.assertIn('"trust_level"="untrusted"', settings['projects'])
        self.assertIn('"HTTPS_PROXY"="http://127.0.0.1:43175"', settings['shell_environment_policy'])

    def test_codex_reads_only_unless_the_host_names_writing(self):
        for value in (None, '', 'read', 'all', 'write'):
            with self.subTest(value):
                chosen = {} if value is None else {'GITVANE_CODEX_FILES': value}
                _, arguments, environment = self.launch('/bin/codex', *CODEX_RUN, **chosen)
                self.assertNotIn('GITVANE_CODEX_FILES', environment)
                rules = next(part for part in arguments if part.startswith('permissions.'))
                writes = value == 'write'
                self.assertEqual('"extends"=":workspace"' in rules, writes)
                self.assertEqual('"extends"=":read-only"' in rules, not writes)
                self.assertEqual('"write"' in rules, writes)
                self.assertEqual('web_search="disabled"' in arguments, not writes)
                self.assertEqual(rules.count('"deny"'), 2)

    def test_codex_refuses_arguments_that_would_replace_the_profile(self):
        refused = ('-s', '-sread-only', '--sandbox', '--sandbox=workspace-write', '-c', '--config=x',
                   '--profile', '-p', '--add-dir', '--full-auto',
                   '--dangerously-bypass-approvals-and-sandbox')
        self.home('/bin/codex')
        for argument in refused:
            with self.subTest(argument), self.assertRaises(LAUNCH.Refusal):
                LAUNCH.main('/bin/codex', 'exec', argument, 'x', '-')
        for setting in ('sandbox_mode="danger-full-access"', ' "sandbox_mode" ="workspace-write"',
                        'default_permissions=":workspace"', 'permissions.x={}', 'profile="x"',
                        'profiles.x.sandbox_mode="workspace-write"', 'projects={}'):
            with self.subTest(setting), self.assertRaises(LAUNCH.Refusal):
                LAUNCH.main('/bin/codex', '-c', 'a="b"', '-c', setting, *CODEX_RUN)

    def test_project_instructions_that_lead_to_the_sign_in_stop_codex(self):
        home = self.home('/bin/codex')
        (home / 'auth.json').write_text('dummy')
        (self.worktree / LAUNCH.PROJECT_DOCUMENTS[0]).symlink_to(home / 'auth.json')
        with self.assertRaises(LAUNCH.Refusal):
            LAUNCH.main('/bin/codex', *CODEX_RUN)

    def check_with(self, script):
        fake = self.root / 'codex'
        fake.write_text(f'#!/bin/sh\nwhile [ "$1" != sandbox ]; do shift; done\nshift\n{script}\n')
        fake.chmod(0o700)
        home = self.home('/bin/codex')
        (home / 'auth.json').write_text('real')
        real = subprocess.run
        with mock.patch.object(LAUNCH.subprocess, 'run', side_effect=lambda command, **options: real(
                [str(fake), *command[1:]], **options)):
            try:
                self.launch('/bin/codex', *CODEX_RUN, check=False)
            finally:
                self.assertEqual(self.files(home), {'auth.json'})
                self.assertEqual((home / 'auth.json').read_text(), 'real')

    def test_a_sandbox_that_leaks_writes_or_does_not_run_stops_codex(self):
        for script in ('exec "$@"', 'exit 1', 'echo ready; for last; do :; done; echo x > "$last"', 'echo ready; for last; do :; done; : > "$last"'):
            with self.subTest(script), self.assertRaises(LAUNCH.Refusal):
                self.check_with(script)
        self.check_with('echo ready')

    @unittest.skipUnless(os.environ.get('GITVANE_CODEX_PROGRAM'), 'names an installed Codex')
    def test_the_installed_codex_hides_a_dummy_sign_in(self):
        program = os.environ['GITVANE_CODEX_PROGRAM']
        home = self.home('/bin/codex')
        real = subprocess.run
        with mock.patch.object(LAUNCH.subprocess, 'run', side_effect=lambda command, **options: real(
                [program, *command[1:]], **options)):
            for writes in (False, True):
                with self.subTest(writes=writes):
                    LAUNCH.require_sandbox(home, writes, [
                        '-c', f'sandbox_workspace_write.writable_roots=["{self.worktree}"]'], dict(os.environ))

    def sign_in(self, script, typed):
        program = self.root / 'program'
        program.write_text(f'#!{sys.executable}\nimport sys, time, tty\n{script}\n')
        program.chmod(0o700)
        runner = ('import importlib.util, os, sys\n'
                  f'spec = importlib.util.spec_from_file_location("l", {str(SOURCE)!r})\n'
                  'launch = importlib.util.module_from_spec(spec); spec.loader.exec_module(launch)\n'
                  'try: sys.exit(launch.run_in_terminal(sys.argv[1:], dict(os.environ)))\n'
                  'except launch.Refusal: sys.exit(launch.REFUSED)\n')
        with subprocess.Popen([sys.executable, '-c', runner, str(program)], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as started:
            try:
                first = started.stdout.readline()
                rest, errors = started.communicate(typed, timeout=PROCESS_START_SECONDS)
            finally:
                started.kill()
        return started.returncode, first + rest, errors

    def test_a_sign_in_sees_a_terminal_and_its_code_never_comes_out(self):
        address = 'https://claude.ai/' + 'a' * 900
        for mode in ('', 'tty.setraw(0)\n'):
            with self.subTest(mode):
                script = (f'{mode}assert sys.stdin.isatty() and sys.stdout.isatty()\n'
                          f'print("\\x1b[1m\\x1b]8;;https://x\\x07{address}\\x1b]8;;\\x07\\x1b[0m", flush=True)\n'
                          'code = ""\n'
                          'while not code.endswith(("\\r", "\\n")): code += sys.stdin.read(1)\n'
                          'code = code.strip()\n'
                          'print("got", code, code.split("#")[0], flush=True)\n'
                          f'sys.exit(0 if code == {CODE!r} else 3)')
                code, output, errors = self.sign_in(script, CODE + '\n')
                self.assertEqual((code, errors), (0, ''))
                self.assertIn(address, output)
                self.assertNotIn('\x1b', output)
                self.assertNotIn('verysecretcode', output)
                self.assertNotIn('andstate', output)
                self.assertIn('got ***', output)

    def test_a_malformed_code_ends_the_sign_in(self):
        for typed in ('two words\n', '\n', 'x' * 1025 + '\n', 'bell\x07\n'):
            with self.subTest(typed[:9]):
                code, _, errors = self.sign_in('print("ask", flush=True); time.sleep(60)', typed)
                self.assertEqual(code, LAUNCH.REFUSED, errors)

    def test_the_exit_code_of_the_program_is_kept(self):
        self.assertEqual(self.sign_in('print("no"); sys.exit(5)', '')[0], 5)
        self.assertEqual(self.sign_in('print("no", flush=True); import os; os.kill(os.getpid(), 9)', '')[0], 137)

    def test_only_the_exact_sign_in_commands_get_a_terminal(self):
        for program, arguments in (('/bin/claude', ['auth', 'login']),
                                   ('/bin/codex', ['login', '--device-auth'])):
            self.home(program)
            with mock.patch.object(LAUNCH, 'run_in_terminal', return_value=0) as terminal:
                self.assertEqual(LAUNCH.main(program, *arguments), 0)
            self.assertEqual(terminal.call_count, 1)
        self.launch('/bin/claude', 'auth', 'status')
        self.launch('/bin/codex', 'login', 'status')

    def test_the_image_and_the_task_service_agree_on_the_account_folders(self):
        image = (ROOT / 'nix/agent-guest-image.nix').read_text()
        shell = (ROOT / 'nix/guest-shell.h').read_text()
        service = (ROOT / 'nix/guest-task-service.c').read_text()
        folders = {tool.folder for tool in LAUNCH.TOOLS.values()}
        self.assertEqual(len(folders), len(KEPT))
        homes = image.split('accountHomes = [', 1)[1].split(']', 1)[0].split()
        self.assertEqual(set(homes), {f'"/run/gitvane/{folder}"' for folder in folders})
        hidden = shell.split('hidden[] = {', 1)[1].split('}', 1)[0]
        for folder in folders:
            name = shell.split(f' "/run/gitvane/{folder}"\n', 1)[0].rsplit(' ', 1)[1]
            self.assertIn(name, hidden)
            self.assertIn(f'return {name};' if folder == 'antigravity-home' else name, service)
        self.assertIn('/etc/gitvane/account-launch.py', service)
        account = image.split('step account\n', 1)[1].split('step store-registration', 1)[0]
        self.assertNotIn('vdi', account)


if __name__ == '__main__':
    unittest.main()
