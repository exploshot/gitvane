import importlib.util
import io
import json
import os
import shlex
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import nullcontext, redirect_stdout
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch


SOURCE = Path(__file__).resolve().parents[1] / 'auto_fast.py'
sys.path.insert(0, str(SOURCE.parent))
import app_runner
SPEC = importlib.util.spec_from_file_location('auto_fast', SOURCE)
auto_fast = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_fast)
FULL_SOURCE = SOURCE.with_name('auto_fast_full.py')
FULL_SPEC = importlib.util.spec_from_file_location('auto_fast_full', FULL_SOURCE)
auto_fast_full = importlib.util.module_from_spec(FULL_SPEC)
FULL_SPEC.loader.exec_module(auto_fast_full)


TEST_RUN_TOKEN = 'test-run-token'
UNREADABLE_PID = 99999993
SIGNAL_TEST_TIMEOUT_SECONDS = 5
SIGNAL_TEST_POLL_SECONDS = 0.02
FAKE_FIXTURE_DELAY_SECONDS = 0.2
ELAPSED_TOLERANCE_SECONDS = 0.5
LATE_CONTAINER_TEST_SECONDS = 0.03
LATE_CONTAINER_POLL_SECONDS = 0.005
PROMPT_CLEANUP_TEST_SECONDS = 0.25
CHILD_SHUTDOWN_TEST_SECONDS = 2
FAKE_EXECUTABLE = '''import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

BLOCK_SECONDS = 30
SSH_PORT = 49152
state = Path(os.environ['FAKE_E2E_STATE'])
tool = Path(sys.argv[0]).name
args = sys.argv[1:]

def record(**details):
    with (state / 'calls.jsonl').open('a') as output:
        output.write(json.dumps({'tool': tool, 'args': args, **details}) + '\\n')

if tool in ('dbus-run-session', 'xvfb-run'):
    os.execvp(args[1], args[1:])
elif tool == 'ssh-keygen':
    record()
    key = Path(args[args.index('-f') + 1])
    key.write_text('private key')
    key.with_suffix('.pub').write_text('ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIE=')
elif tool == 'docker':
    action = args[0]
    record(containerPresent=(state / 'container').exists())
    if action == 'context':
        print(os.environ.get('FAKE_E2E_DOCKER_ENDPOINT', 'unix:///var/run/docker.sock'))
    elif action == 'image':
        print('image-id')
    elif action == 'run':
        (state / 'container').write_text(args[args.index('--name') + 1])
        if os.environ.get('FAKE_E2E_BLOCK') == 'docker':
            (state / 'blocked').write_text('docker')
            time.sleep(BLOCK_SECONDS)
        print('container-id')
    elif action == 'port':
        print(f'127.0.0.1:{SSH_PORT}')
    elif action == 'exec':
        guest = args[2:]
        if guest[:2] == ['cat', '/etc/ssh/ssh_host_ed25519_key.pub']:
            print('ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIE=')
        elif guest[:1] == ['cat']:
            print((state / (Path(guest[1]).parts[-3] + '.json')).read_text())
        elif guest[:2] == ['git', '-C']:
            os.execvp('git', ['git', '-C', str(state / Path(guest[2]).name), *guest[3:]])
    elif action == 'container':
        if os.environ.get('FAKE_E2E_INSPECT_FAILURE'):
            print('transient inspect failure', file=sys.stderr)
            sys.exit(1)
        print('container-id')
    elif action == 'rm':
        container = state / 'container'
        if container.exists():
            container.unlink()
            print(args[-1])
        else:
            print(f'Error response from daemon: No such container: {args[-1]}', file=sys.stderr)
            sys.exit(1)
    elif action == 'ps':
        container = state / 'container'
        if container.exists():
            print(container.read_text())
elif tool == 'ssh':
    record()
    if 'IdentitiesOnly=yes' not in args:
        print('injected key was not pinned', file=sys.stderr)
        sys.exit(1)
    if args[-2:] == ['git', '--version']:
        failures = state / 'ssh_failures'
        if failures.exists():
            remaining = int(failures.read_text())
            if remaining:
                failures.write_text(str(remaining - 1))
                print('SSH daemon is starting', file=sys.stderr)
                sys.exit(255)
        print('git version 2.47.0')
    elif args[-3] == '/usr/local/bin/e2e_fixtures':
        binary = shutil.which('e2e_fixtures')
        os.execv(binary, [binary, *args[-2:]])
    else:
        sys.exit(1)
elif tool == 'e2e_fixtures':
    record()
    scale = args[0]
    fields = {'small': {'commits': 8, 'files': 600},
              'medium': {'commits': 10000, 'branches': 50, 'conflictPairs': 49}}[scale]
    repository = state / scale
    subprocess.run(['git', 'init', '-q', '--initial-branch=main', str(repository)], check=True)
    branch_count = fields.get('branches', 1)
    main_commits = fields['commits'] - branch_count + 1 - (os.environ.get('FAKE_E2E_SHORT_GIT') == scale)
    records = []

    def append_commit(reference, marker, parent, file_count):
        message = f'{scale} {marker}'
        records.append(f'commit {reference}\\nmark :{marker}\\n'
                       f'author Fixture <fixture@example.test> {marker} +0000\\n'
                       f'committer Fixture <fixture@example.test> {marker} +0000\\n'
                       f'data {len(message)}\\n{message}\\n')
        if parent is not None:
            records.append(f'from :{parent}\\n')
        for file_index in range(file_count):
            contents = f'{marker} {file_index}'
            records.append(f'M 100644 inline file-{file_index}.txt\\n'
                           f'data {len(contents)}\\n{contents}\\n')
        records.append('\\n')

    for index in range(main_commits):
        append_commit('refs/heads/main', index + 1, index if index else None,
                      fields.get('files', 1) if index == 0 else 1)
    for branch in range(1, branch_count):
        parent = main_commits * branch // branch_count
        append_commit(f'refs/heads/fixture-{branch:02}', main_commits + branch, parent, 1)
    subprocess.run(['git', '-C', str(repository), 'fast-import', '--quiet'],
                   input=''.join(records), text=True, check=True, capture_output=True)
    subprocess.run(['git', '-C', str(repository), 'reset', '--hard', '-q', 'HEAD'], check=True)
    head = subprocess.run(['git', '-C', str(repository), 'rev-parse', 'HEAD'],
                          check=True, capture_output=True, text=True).stdout.strip()
    if os.environ.get('FAKE_E2E_WRONG_HEAD') == scale:
        head = 'a' * 40
    manifest = {'scale': scale, 'head': head, **fields}
    payload = json.dumps(manifest)
    (repository / '.git' / 'gitvane-e2e-fixture.json').write_text(payload)
    (state / (scale + '.json')).write_text(payload)
    if os.environ.get('FAKE_E2E_MISSING_HEAD') == scale:
        subprocess.run(['git', '-C', str(repository), 'update-ref', '-d', 'refs/heads/main'], check=True)
    time.sleep(float(os.environ.get('FAKE_E2E_DELAY_SECONDS', '0')))
    if os.environ.get('FAKE_E2E_BLOCK') == scale:
        (state / 'blocked').write_text(scale)
        time.sleep(BLOCK_SECONDS)
    print(payload)
elif tool == 'ps':
    record()
    detached = state / 'detached'
    if detached.exists() and not (state / 'detached-exited').exists():
        print(f'{detached.read_text()} Wed Oct 7 12:00:00 2026 python GITVANE_E2E_RUN_TOKEN={(state / "detached-token").read_text()}')
else:
    sys.exit(1)
'''


class AutoFastTests(unittest.TestCase):
    def fake_runner(self, directory, blocked=None):
        root = Path(directory)
        executables = root / 'bin'
        executables.mkdir()
        state = root / 'state'
        state.mkdir()
        for name in ('docker', 'ssh', 'ssh-keygen', 'e2e_fixtures', 'ps',
                     'dbus-run-session', 'xvfb-run'):
            executable = executables / name
            executable.write_text(f'#!{sys.executable}\n{FAKE_EXECUTABLE}')
            executable.chmod(0o700)
        app = root / 'app'
        app.write_text(f'#!{sys.executable}\nimport signal\nsignal.pause()\n')
        app.chmod(0o700)
        environment = dict(os.environ, PATH=f'{executables}{os.pathsep}{os.environ.get("PATH", os.defpath)}',
                           FAKE_E2E_STATE=str(state), DOCKER_CONTEXT='default')
        environment.pop('DOCKER_HOST', None)
        for name in ('FAKE_E2E_BLOCK', 'FAKE_E2E_INSPECT_FAILURE', 'FAKE_E2E_DOCKER_ENDPOINT',
                     'FAKE_E2E_SHORT_GIT', 'FAKE_E2E_WRONG_HEAD', 'FAKE_E2E_MISSING_HEAD',
                     'FAKE_E2E_DELAY_SECONDS'):
            environment.pop(name, None)
        if blocked is not None:
            environment['FAKE_E2E_BLOCK'] = blocked
        return environment, executables / 'e2e_fixtures', app, state

    def fake_bridge(self):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        connection = Mock()
        driver = Mock()
        driver.request.side_effect = [
            {'ready': True}, {'kind': 'pending'},
            {'kind': 'complete', 'selected': list(auto_fast.EXPECTED_FIXTURES),
             'listing': {'path': auto_fast_full.GUEST_FIXTURE_ROOT,
                         'entries': [{'name': name, 'isGitRepository': True}
                                     for name in auto_fast.EXPECTED_FIXTURES]}},
        ]
        bridge = SimpleNamespace(HOST='127.0.0.1', PORT=port, connect=Mock(return_value=connection),
                                 Driver=Mock(return_value=driver))
        return bridge, connection, driver

    def run_fake_main(self, environment, fixture, app):
        bridge, connection, driver = self.fake_bridge()
        output = io.StringIO()
        with patch.dict(os.environ, environment, clear=True):
            with patch.object(auto_fast_full.auto_scale_ui, 'load_bridge', return_value=bridge):
                with patch.object(auto_fast_full.auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
                    with redirect_stdout(output):
                        auto_fast_full.main(['--fixture-bin', str(fixture), '--app-binary', str(app)])
        driver.verify_repository.assert_called_once()
        self.assertEqual(driver.verify_repository.call_args.args, (auto_fast_full.REPOSITORY,))
        self.assertGreater(driver.verify_repository.call_args.kwargs['deadline'], time.monotonic())
        self.assertEqual(driver.request.call_count, 3)
        connection.close.assert_called_once()
        return json.loads(output.getvalue())

    def fake_calls(self, state):
        return [json.loads(line) for line in (state / 'calls.jsonl').read_text().splitlines()]

    def fast_recipe(self):
        makefile = (FULL_SOURCE.parents[2] / 'Makefile').read_text()
        self.assertIn('test-e2e-auto-fast: export E2E_APP_BINARY', makefile)
        lines = makefile.splitlines(keepends=True)
        start = lines.index('test-e2e-auto-fast:\n') + 1
        recipe_lines = []
        for line in lines[start:]:
            if not line.startswith('\t'):
                break
            recipe_lines.append(line[1:])
        self.assertGreater(len(recipe_lines), 0)
        recipe = ''.join(recipe_lines).lstrip('@')
        self.assertNotIn('$(E2E_APP_BINARY)', recipe)
        return recipe.replace('$$', '$')

    def fake_fast_recipe(self, directory):
        root = Path(directory)
        state = root / 'state'
        state.mkdir()
        fixture = root / 'dist' / 'e2e' / 'e2e_fixtures'
        fixture.parent.mkdir(parents=True)
        fixture.write_text('')
        fixture.chmod(0o700)
        binary = root / 'bin' / 'python3'
        binary.parent.mkdir()
        binary.write_text(f'''#!{sys.executable}
import os
import signal
import sys
import time
from pathlib import Path

state = Path('state')
(state / 'path').write_text(os.environ['E2E_APP_BINARY'])
(state / 'context').write_text(os.environ['DOCKER_CONTEXT'])
(state / 'docker_host').write_text(str('DOCKER_HOST' in os.environ))

if os.environ.get('RECIPE_RUNNER_MODE') == 'before_handler':
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    (state / 'runner_pid').write_text(str(os.getpid()))
    (state / 'before_handler').touch()
    signal.pause()

def stop(signum, frame):
    (state / 'received').write_text(str(signum))
    time.sleep(0.2)
    (state / 'cleaned').write_text('done')
    sys.exit(128 + signum)

for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
    signal.signal(signum, stop)
(state / 'ready').write_text('ready')
if os.environ.get('RECIPE_RUNNER_MODE') == 'finish':
    (state / 'cleaned').write_text('done')
else:
    while True:
        time.sleep(0.1)
''')
        binary.chmod(0o700)
        return state, binary.parent

    def test_fake_driver_validates_git_fixtures_budget_and_orphan_audit(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, fixture, app, state = self.fake_runner(directory)
            environment['FAKE_E2E_DELAY_SECONDS'] = str(FAKE_FIXTURE_DELAY_SECONDS)
            started = time.monotonic()
            result = self.run_fake_main(environment, fixture, app)
            wall_time = time.monotonic() - started
            calls = self.fake_calls(state)
            generated = [call for call in calls if call['tool'] == 'e2e_fixtures']
            self.assertEqual([call['args'][0] for call in generated], ['small', 'medium'])
            self.assertEqual(set(result['manifests']), set(auto_fast.EXPECTED_FIXTURES))
            for scale in auto_fast.EXPECTED_FIXTURES:
                self.assertEqual(result['manifests'][scale], json.loads((state / f'{scale}.json').read_text()))
                self.assertEqual(result['manifests'][scale]['scale'], scale)
                self.assertGreater(result['manifests'][scale]['commits'], 0)
                repository = state / scale
                head = subprocess.run(['git', '-C', str(repository), 'rev-parse', '--verify', 'HEAD^{commit}'],
                                      capture_output=True, text=True, check=True).stdout.strip()
                count = subprocess.run(['git', '-C', str(repository), 'rev-list', '--count', '--all'],
                                       capture_output=True, text=True, check=True).stdout.strip()
                self.assertEqual(head, result['manifests'][scale]['head'])
                self.assertEqual(int(count), result['manifests'][scale]['commits'])
                if scale == 'medium':
                    main_count = subprocess.run(['git', '-C', str(repository), 'rev-list', '--count', 'HEAD'],
                                                capture_output=True, text=True, check=True).stdout.strip()
                    self.assertLess(int(main_count), int(count))
            git_checks = [call['args'][2:] for call in calls
                          if call['tool'] == 'docker' and call['args'][:1] == ['exec']
                          and call['args'][2:3] == ['git']]
            self.assertEqual(len(git_checks), 2 * len(auto_fast.EXPECTED_FIXTURES))
            self.assertGreaterEqual(result['elapsedSeconds'],
                                    FAKE_FIXTURE_DELAY_SECONDS * len(auto_fast.EXPECTED_FIXTURES))
            self.assertLess(result['elapsedSeconds'], auto_fast_full.RUNTIME_BUDGET_SECONDS)
            self.assertLess(wall_time, auto_fast_full.RUNTIME_BUDGET_SECONDS)
            self.assertGreaterEqual(wall_time, result['elapsedSeconds'])
            self.assertLess(wall_time - result['elapsedSeconds'], ELAPSED_TOLERANCE_SECONDS)
            self.assertEqual(result['ui']['selected'], list(auto_fast.EXPECTED_FIXTURES))
            self.assertEqual(result['orphans'], [])
            removal = [call for call in calls if call['tool'] == 'docker' and call['args'][0] == 'rm']
            audits = [call for call in calls if call['tool'] == 'docker' and call['args'][0] == 'ps']
            self.assertEqual(len(removal), 1)
            self.assertEqual(len(audits), 1)
            self.assertLess(calls.index(removal[0]), calls.index(audits[0]))
            self.assertFalse(audits[0]['containerPresent'])
            self.assertFalse((state / 'container').exists())

    def test_fixture_git_mismatch_fails_before_ui_and_audits_container(self):
        cases = (('FAKE_E2E_SHORT_GIT', RuntimeError, 'commit count'),
                 ('FAKE_E2E_WRONG_HEAD', RuntimeError, 'HEAD differs'),
                 ('FAKE_E2E_MISSING_HEAD', auto_fast_full.drivers.DriverError, 'docker exited'))
        for variable, error_type, message in cases:
            with self.subTest(variable=variable), tempfile.TemporaryDirectory() as directory:
                environment, fixture, app, state = self.fake_runner(directory)
                environment[variable] = 'small'
                with patch.dict(os.environ, environment, clear=True):
                    with patch.object(auto_fast_full, 'run_ui') as run_ui:
                        with self.assertRaisesRegex(error_type, message):
                            auto_fast_full.run_fast(fixture, app)
                run_ui.assert_not_called()
                calls = self.fake_calls(state)
                self.assertEqual(len([call for call in calls if call['tool'] == 'docker'
                                      and call['args'][0] == 'ps']), 1)
                self.assertFalse((state / 'container').exists())

    def test_cleanup_removes_container_after_inspect_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, fixture, app, state = self.fake_runner(directory)
            environment['FAKE_E2E_INSPECT_FAILURE'] = '1'
            result = self.run_fake_main(environment, fixture, app)
            calls = self.fake_calls(state)
            self.assertEqual(result['orphans'], [])
            self.assertEqual(len([call for call in calls if call['tool'] == 'docker'
                                  and call['args'][0] == 'rm']), 1)
            self.assertFalse((state / 'container').exists())

    def test_transient_ssh_command_failure_is_retried_during_boot(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, fixture, app, state = self.fake_runner(directory)
            (state / 'ssh_failures').write_text('1')
            result = self.run_fake_main(environment, fixture, app)
            attempts = [call for call in self.fake_calls(state)
                        if call['tool'] == 'ssh' and call['args'][-2:] == ['git', '--version']]
            self.assertEqual(len(attempts), 2)
            self.assertEqual(result['orphans'], [])

    def test_local_docker_context_rejects_remote_endpoint_before_launch(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, fixture, app, state = self.fake_runner(directory)
            environment['FAKE_E2E_DOCKER_ENDPOINT'] = 'ssh://remote.example'
            with self.assertRaisesRegex(RuntimeError, 'Docker context is not local'):
                with patch.dict(os.environ, environment, clear=True):
                    auto_fast_full.run_fast(fixture, app)
            calls = self.fake_calls(state)
            self.assertEqual(len([call for call in calls if call['tool'] == 'docker'
                                  and call['args'][0] == 'context']), 1)
            self.assertFalse(any(call['tool'] == 'docker' and call['args'][0] == 'run'
                                 for call in calls))

    def test_unselected_remote_docker_context_cannot_launch_container(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, fixture, app, state = self.fake_runner(directory)
            config = Path(directory) / 'docker-config'
            config.mkdir()
            (config / 'config.json').write_text('{"currentContext":"remote"}')
            environment['DOCKER_CONFIG'] = str(config)
            environment.pop('DOCKER_CONTEXT')
            with self.assertRaisesRegex(RuntimeError, 'requires the default local Docker context'):
                with patch.dict(os.environ, environment, clear=True):
                    auto_fast_full.run_fast(fixture, app)
            calls = self.fake_calls(state)
            self.assertFalse(any(call['tool'] == 'docker' and call['args'][0] == 'run'
                                 for call in calls))

    def test_make_fast_target_pins_default_docker_context(self):
        makefile = (FULL_SOURCE.parents[2] / 'Makefile').read_text()
        self.assertIn('env -u DOCKER_HOST DOCKER_CONTEXT=default python3 -m unittest discover -s tools/e2e -p auto_fast_acceptance.py', makefile)

    def test_live_acceptance_is_lane_only_and_missing_app_fails(self):
        module_path = FULL_SOURCE.with_name('auto_fast_acceptance.py')
        spec = importlib.util.spec_from_file_location('auto_fast_acceptance', module_path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        suite = unittest.TestLoader().discover(str(FULL_SOURCE.parent / 'tests'))

        def test_names(item):
            if isinstance(item, unittest.TestSuite):
                for child in item:
                    yield from test_names(child)
            else:
                yield item.id().split('.')[-1]

        self.assertGreater(suite.countTestCases(), 0)
        self.assertNotIn('test_auto_fast_completes_both_scales_under_60_seconds',
                         set(test_names(suite)))
        case = module.AutoFastAcceptance('test_auto_fast_completes_both_scales_under_60_seconds')
        with patch.dict(os.environ, {'E2E_APP_BINARY': ''}):
            with self.assertRaisesRegex(AssertionError, 'E2E_APP_BINARY is required'):
                case.test_auto_fast_completes_both_scales_under_60_seconds()
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / 'app'
            binary.write_text('')
            with patch.dict(os.environ, {'E2E_APP_BINARY': str(binary)}):
                with self.assertRaisesRegex(AssertionError, 'not executable'):
                    case.test_auto_fast_completes_both_scales_under_60_seconds()

    def test_mac_process_scan_matches_only_run_token_and_scrubs_ps_environment(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        other = 'b' * (2 * app_runner.RUN_TOKEN_BYTES)
        started = 'Wed Oct 7 12:00:00 2026'
        output = (f'110 {started} app GITVANE_E2E_RUN_TOKEN={token}\n'
                  f'111 {started} app GITVANE_E2E_RUN_TOKEN={other}\n'
                  f'112 {started} app GITVANE_E2E_RUN_TOKEN={token}suffix\n')
        with patch.object(auto_fast_full.sys, 'platform', 'darwin'):
            with patch.dict(os.environ, {app_runner.RUN_TOKEN_ENV: token}):
                with patch.object(auto_fast_full.subprocess, 'run',
                                  return_value=SimpleNamespace(stdout=output)) as process:
                    self.assertEqual(app_runner.scan_runner_processes(token),
                                     [app_runner.ProcessIdentity(
                                         110, started, 'app GITVANE_E2E_RUN_TOKEN=<redacted>')])
        self.assertNotIn(app_runner.RUN_TOKEN_ENV, process.call_args.kwargs['env'])
        self.assertEqual(process.call_args.args[0][:2], ['ps', '-Ewwx'])

    def test_run_ownership_rotates_token_and_restores_environment(self):
        with patch.dict(os.environ, {app_runner.RUN_TOKEN_ENV: 'previous'}):
            with patch.object(app_runner.secrets, 'token_hex', side_effect=['first', 'second']):
                with app_runner.run_ownership() as first:
                    self.assertEqual(os.environ[app_runner.RUN_TOKEN_ENV], first)
                    with app_runner.run_ownership() as second:
                        self.assertNotEqual(first, second)
                        self.assertEqual(os.environ[app_runner.RUN_TOKEN_ENV], second)
                    self.assertEqual(os.environ[app_runner.RUN_TOKEN_ENV], first)
            self.assertEqual(os.environ[app_runner.RUN_TOKEN_ENV], 'previous')

    def test_linux_process_scan_matches_exact_environment_and_current_user(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            owned = root / '99999991'
            owned.mkdir()
            (owned / 'environ').write_bytes(f'PATH=/bin\0GITVANE_E2E_RUN_TOKEN={token}\0'.encode())
            (owned / 'stat').write_text('99999991 (owned) ' + ' '.join(['S', *(['0'] * 18), '123']))
            other = root / '99999992'
            other.mkdir()
            (other / 'environ').write_bytes(f'GITVANE_E2E_RUN_TOKEN={token}suffix\0'.encode())
            real_path = Path
            with patch.object(auto_fast_full.sys, 'platform', 'linux'):
                with patch.object(app_runner, 'Path', side_effect=lambda value: root if value == '/proc' else real_path(value)):
                    self.assertEqual(app_runner.scan_runner_processes(token),
                                     [app_runner.ProcessIdentity(99999991, '123')])
                    with patch.object(auto_fast_full.os, 'getuid', return_value=os.getuid() + 1):
                        self.assertEqual(app_runner.scan_runner_processes(token), [])

    def test_linux_process_scan_handles_protected_environments(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            owned = root / '99999991'
            protected = root / '99999992'
            owned.mkdir()
            protected.mkdir()

            def process_stat(pid, parent, state='S'):
                fields = [b'0'] * (app_runner.LINUX_PROC_START_FIELD + 1)
                fields[app_runner.LINUX_PROC_STATE_FIELD] = state.encode()
                fields[app_runner.LINUX_PROC_PARENT_FIELD] = str(parent).encode()
                fields[app_runner.LINUX_PROC_START_FIELD] = b'123'
                return f'{pid} (fixture) '.encode() + b' '.join(fields)

            (owned / 'stat').write_bytes(process_stat(owned.name, 1))
            (owned / 'environ').write_bytes(f'{app_runner.RUN_TOKEN_ENV}={token}\0'.encode())
            (protected / 'stat').write_bytes(process_stat(protected.name, 1))
            (protected / 'environ').touch()
            self.assertEqual(len(list(root.iterdir())), 2)
            read_bytes = Path.read_bytes
            retire_on_read = False

            def protected_read(path):
                if path == protected / 'environ':
                    if retire_on_read:
                        (protected / 'stat').write_bytes(
                            process_stat(protected.name, os.getpid(), 'Z'))
                    raise PermissionError('protected environment')
                return read_bytes(path)

            with patch.object(app_runner.sys, 'platform', 'linux'):
                with patch.object(app_runner, 'Path',
                                  side_effect=lambda value: root if value == '/proc' else Path(value)):
                    with patch.object(Path, 'read_bytes', autospec=True,
                                      side_effect=protected_read):
                        with self.assertRaises(app_runner.UnreadableRunnerProcess) as foreign:
                            app_runner.scan_runner_processes(token)
                        self.assertEqual(foreign.exception.pid, int(protected.name))
                        (protected / 'stat').write_bytes(
                            process_stat(protected.name, os.getpid()))
                        with self.assertRaisesRegex(app_runner.UnreadableRunnerProcess,
                                                    f'Cannot audit live E2E process PID {protected.name}') as caught:
                            app_runner.scan_runner_processes(token)
                        self.assertEqual(caught.exception.pid, int(protected.name))
                        self.assertEqual(set(app_runner.DEAD_PROCESS_STATES), {'Z', 'X'})
                        for state in app_runner.DEAD_PROCESS_STATES:
                            with self.subTest(state=state):
                                (protected / 'stat').write_bytes(
                                    process_stat(protected.name, os.getpid(), state))
                                self.assertEqual(app_runner.scan_runner_processes(token),
                                                 [app_runner.ProcessIdentity(int(owned.name), '123')])
                        (protected / 'stat').write_bytes(
                            process_stat(protected.name, os.getpid()))
                        retire_on_read = True
                        self.assertEqual(app_runner.scan_runner_processes(token),
                                         [app_runner.ProcessIdentity(int(owned.name), '123')])

    def unreadable_proc_fixture(self, root, parent, state='S', started=b'123'):
        process = root / str(UNREADABLE_PID)
        process.mkdir()
        (process / 'environ').touch()
        self.write_proc_stat(process, parent, state, started)
        return process

    def write_proc_stat(self, process, parent, state='S', started=b'123'):
        fields = [b'0'] * (app_runner.LINUX_PROC_START_FIELD + 1)
        fields[app_runner.LINUX_PROC_STATE_FIELD] = state.encode()
        fields[app_runner.LINUX_PROC_PARENT_FIELD] = str(parent).encode()
        fields[app_runner.LINUX_PROC_START_FIELD] = started
        (process / 'stat').write_bytes(f'{process.name} (fixture) '.encode() + b' '.join(fields))

    def scan_unreadable(self, root, token, on_denied=None):
        real_read = Path.read_bytes

        def read_bytes(path):
            if path.name == 'environ' and path.parent.name == str(UNREADABLE_PID):
                if on_denied is not None:
                    on_denied()
                raise PermissionError('protected environment')
            return real_read(path)

        with patch.object(app_runner.sys, 'platform', 'linux'):
            with patch.object(app_runner, 'Path',
                              side_effect=lambda value: root if value == '/proc' else Path(value)):
                with patch.object(Path, 'read_bytes', autospec=True, side_effect=read_bytes):
                    return app_runner.scan_runner_processes(token)

    def test_linux_process_scan_fails_closed_for_unreadable_live_foreign_parent(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        for parent in (1, os.getpid() + 1, os.getpid()):
            with self.subTest(parent=parent), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                self.unreadable_proc_fixture(root, parent)
                self.assertEqual(len(list(root.iterdir())), 1)
                with self.assertRaises(app_runner.UnreadableRunnerProcess) as caught:
                    self.scan_unreadable(root, token)
                self.assertEqual(caught.exception.pid, UNREADABLE_PID)
                self.assertIn(str(UNREADABLE_PID), str(caught.exception))

    def test_linux_process_scan_skips_unreadable_process_only_after_verified_death(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        for state in app_runner.DEAD_PROCESS_STATES:
            with self.subTest(state=state), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                process = self.unreadable_proc_fixture(root, 1)
                self.assertEqual(self.scan_unreadable(
                    root, token, lambda: self.write_proc_stat(process, 1, state)), [])

    def test_linux_process_scan_skips_unreadable_process_that_vanishes_before_reprobe(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        for error in (FileNotFoundError, ProcessLookupError):
            with self.subTest(error=error.__name__), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                process = self.unreadable_proc_fixture(root, 1)
                real_read = Path.read_bytes
                denied = False

                def read_bytes(path, error=error):
                    nonlocal denied
                    if path == process / 'environ':
                        denied = True
                        raise PermissionError('protected environment')
                    if path == process / 'stat' and denied:
                        raise error()
                    return real_read(path)

                with patch.object(app_runner.sys, 'platform', 'linux'):
                    with patch.object(app_runner, 'Path',
                                      side_effect=lambda value: root if value == '/proc' else Path(value)):
                        with patch.object(Path, 'read_bytes', autospec=True, side_effect=read_bytes):
                            self.assertEqual(app_runner.scan_runner_processes(token), [])
                self.assertTrue(denied)

    def test_linux_process_scan_reprobes_unreadable_process_after_pid_reuse(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            process = self.unreadable_proc_fixture(root, 1)
            real_read = Path.read_bytes
            reads = []

            def read_bytes(path):
                if path == process / 'environ':
                    reads.append(path)
                    if len(reads) == 1:
                        self.write_proc_stat(process, 1, started=b'456')
                        raise PermissionError('protected environment')
                    return b'PATH=/bin\0'
                return real_read(path)

            with patch.object(app_runner.sys, 'platform', 'linux'):
                with patch.object(app_runner, 'Path',
                                  side_effect=lambda value: root if value == '/proc' else Path(value)):
                    with patch.object(Path, 'read_bytes', autospec=True, side_effect=read_bytes):
                        self.assertEqual(app_runner.scan_runner_processes(token), [])
            self.assertEqual(len(reads), 2)

    def test_linux_process_scan_reports_token_of_process_that_reused_unreadable_pid(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            process = self.unreadable_proc_fixture(root, 1)
            real_read = Path.read_bytes
            reads = []

            def read_bytes(path):
                if path == process / 'environ':
                    reads.append(path)
                    if len(reads) == 1:
                        self.write_proc_stat(process, 1, started=b'456')
                        raise PermissionError('protected environment')
                    return f'{app_runner.RUN_TOKEN_ENV}={token}\0'.encode()
                return real_read(path)

            with patch.object(app_runner.sys, 'platform', 'linux'):
                with patch.object(app_runner, 'Path',
                                  side_effect=lambda value: root if value == '/proc' else Path(value)):
                    with patch.object(Path, 'read_bytes', autospec=True, side_effect=read_bytes):
                        self.assertEqual(app_runner.scan_runner_processes(token),
                                         [app_runner.ProcessIdentity(UNREADABLE_PID, '456')])

    def test_linux_process_scan_fails_closed_when_unreadable_pid_keeps_being_reused(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            process = self.unreadable_proc_fixture(root, 1)
            reads = []

            def reuse():
                reads.append(None)
                self.write_proc_stat(process, 1, started=str(len(reads)).encode())

            with self.assertRaises(app_runner.UnreadableRunnerProcess) as caught:
                self.scan_unreadable(root, token, reuse)
            self.assertEqual(caught.exception.pid, UNREADABLE_PID)
            self.assertEqual(len(reads), app_runner.UNREADABLE_PROBE_ATTEMPTS)

    def test_host_audit_fails_closed_for_unreadable_live_process_instead_of_reporting_clean(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.unreadable_proc_fixture(root, os.getpid() + 1)
            with patch.object(app_runner.os, 'kill') as kill:
                with self.assertRaises(app_runner.UnreadableRunnerProcess) as caught:
                    with patch.object(app_runner.sys, 'platform', 'linux'):
                        real_read = Path.read_bytes

                        def read_bytes(path):
                            if path.name == 'environ':
                                raise PermissionError('protected environment')
                            return real_read(path)

                        with patch.object(app_runner, 'Path',
                                          side_effect=lambda value: root if value == '/proc' else Path(value)):
                            with patch.object(Path, 'read_bytes', autospec=True, side_effect=read_bytes):
                                app_runner.audit_host_processes(token)
            self.assertEqual(caught.exception.pid, UNREADABLE_PID)
            kill.assert_not_called()

    def test_stop_app_cleanup_fails_closed_for_unreadable_live_process_and_still_reaps_leader(self):
        process = Mock(pid=42)
        unreadable = app_runner.UnreadableRunnerProcess(UNREADABLE_PID)
        with patch.object(app_runner, 'SHUTDOWN_SECONDS', 0):
            with patch.object(app_runner.os, 'killpg'):
                with patch.object(app_runner, 'group_has_live_members', return_value=False):
                    with patch.object(app_runner.sys, 'platform', 'linux'):
                        with patch.object(app_runner, 'linux_processes', return_value=iter(())):
                            with patch.object(app_runner, 'scan_runner_processes',
                                              side_effect=unreadable):
                                with patch.object(app_runner, 'app_exit_status', return_value=None):
                                    with self.assertRaises(app_runner.UnreadableRunnerProcess) as caught:
                                        app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        self.assertEqual(caught.exception.pid, UNREADABLE_PID)
        process.wait.assert_called_once_with(timeout=0)

    def test_linux_process_scan_discards_pid_reused_while_reading_token(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            owned = root / '99999991'
            owned.mkdir()
            (owned / 'environ').write_bytes(f'{app_runner.RUN_TOKEN_ENV}={token}\0'.encode())
            stat = owned / 'stat'
            stat.write_text('99999991 (owned) ' + ' '.join(['S', *(['0'] * 18), '123']))
            original_read = Path.read_bytes
            start_times = iter((b'123', b'456'))

            def read_bytes(path):
                if path == stat:
                    started = next(start_times)
                    return b'99999991 (owned) ' + b' '.join([b'S', *([b'0'] * 18), started])
                return original_read(path)

            with patch.object(app_runner.sys, 'platform', 'linux'):
                with patch.object(app_runner, 'Path', side_effect=lambda value: root if value == '/proc' else Path(value)):
                    with patch.object(Path, 'read_bytes', autospec=True, side_effect=read_bytes):
                        self.assertEqual(app_runner.scan_runner_processes(token), [])

    def test_host_audit_terminates_detached_child_and_still_fails(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        orphan = app_runner.ProcessIdentity(42, 'started', 'helper')
        table = {42: (orphan.started, token)}

        def scan(value):
            return [orphan] if table.get(orphan.pid) == (orphan.started, value) else []

        def kill(pid, signum):
            if signum == signal.SIGKILL:
                table.pop(pid)

        with patch.object(app_runner, 'SHUTDOWN_SECONDS', 0):
            with patch.object(app_runner, 'scan_runner_processes', side_effect=scan) as scanned:
                with patch.object(app_runner.os, 'kill', side_effect=kill) as signalled:
                    with patch.object(app_runner, 'reap_owned_child'):
                        with patch.object(app_runner.time, 'sleep') as slept:
                            with self.assertRaises(app_runner.HostProcessOrphans) as caught:
                                app_runner.audit_host_processes(token)
        self.assertGreaterEqual(scanned.call_count, 4)
        self.assertEqual([call.args for call in signalled.call_args_list],
                         [(42, signal.SIGTERM), (42, signal.SIGKILL)])
        slept.assert_not_called()
        self.assertEqual(table, {})
        self.assertEqual(caught.exception.processes, (orphan,))

    def test_host_audit_terminates_every_scanned_process(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        orphans = [app_runner.ProcessIdentity(42, 'first'), app_runner.ProcessIdentity(43, 'second')]
        table = {process.pid: (process.started, token) for process in orphans}

        def scan(value):
            return [process for process in orphans
                    if table.get(process.pid) == (process.started, value)]

        def kill(pid, signum):
            table.pop(pid)

        with patch.object(app_runner, 'scan_runner_processes', side_effect=scan):
            with patch.object(app_runner.os, 'kill', side_effect=kill) as signalled:
                with patch.object(app_runner, 'reap_owned_child'):
                    with self.assertRaises(app_runner.HostProcessOrphans) as caught:
                        app_runner.audit_host_processes(token)
        self.assertEqual([call.args for call in signalled.call_args_list],
                         [(42, signal.SIGTERM), (43, signal.SIGTERM)])
        self.assertEqual(table, {})
        self.assertEqual(caught.exception.processes, tuple(orphans))

    def test_host_audit_rechecks_start_time_and_token_before_each_signal(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        orphan = app_runner.ProcessIdentity(42, 'started', 'helper')
        replacement = app_runner.ProcessIdentity(42, 'replacement', 'unrelated')
        cases = ((2, (replacement.started, token), []),
                 (4, (orphan.started, 'other-token'), [signal.SIGTERM]))
        for change_at, replacement_identity, expected in cases:
            with self.subTest(change_at=change_at):
                table = {42: (orphan.started, token)}
                scans = 0

                def scan(value):
                    nonlocal scans
                    scans += 1
                    if scans == change_at:
                        table[42] = replacement_identity
                    return [orphan] if table.get(orphan.pid) == (orphan.started, value) else []

                with patch.object(app_runner, 'SHUTDOWN_SECONDS', 0):
                    with patch.object(app_runner, 'scan_runner_processes', side_effect=scan):
                        with patch.object(app_runner.os, 'kill') as kill:
                            with patch.object(app_runner, 'reap_owned_child'):
                                with patch.object(app_runner.time, 'sleep') as slept:
                                    with self.assertRaises(app_runner.HostProcessOrphans):
                                        app_runner.audit_host_processes(token)
                self.assertEqual([call.args[1] for call in kill.call_args_list], expected)
                slept.assert_not_called()

    def test_linux_reaps_only_matching_adopted_zombie(self):
        identity = app_runner.ProcessIdentity(42, '123')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            child = root / '42'
            child.mkdir()
            stat = child / 'stat'

            def write_stat(started, parent):
                stat.write_bytes(b'42 (child) ' + b' '.join([
                    b'Z', str(parent).encode(), *([b'0'] * 17), started.encode(),
                ]))

            with patch.object(app_runner.sys, 'platform', 'linux'):
                with patch.object(app_runner, 'Path', side_effect=lambda value: root if value == '/proc' else Path(value)):
                    with patch.object(app_runner.os, 'waitpid') as waitpid:
                        write_stat('123', os.getpid())
                        app_runner.reap_owned_child(identity)
                        write_stat('456', os.getpid())
                        app_runner.reap_owned_child(identity)
                        write_stat('123', os.getpid() + 1)
                        app_runner.reap_owned_child(identity)
        waitpid.assert_called_once_with(42, os.WNOHANG)

    def test_linux_waits_for_verified_adopted_child_to_become_reapable(self):
        identity = app_runner.ProcessIdentity(42, '123')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            child = root / '42'
            child.mkdir()
            stat = child / 'stat'

            def write_stat(state):
                stat.write_bytes(b'42 (child) ' + b' '.join([
                    state, str(os.getpid()).encode(), *([b'0'] * 17), b'123',
                ]))

            write_stat(b'R')
            with patch.object(app_runner.sys, 'platform', 'linux'):
                with patch.object(app_runner, 'Path', side_effect=lambda value: root if value == '/proc' else Path(value)):
                    with patch.object(app_runner, 'process_is_owned', return_value=False):
                        with patch.object(app_runner.time, 'monotonic', return_value=0):
                            with patch.object(app_runner.time, 'sleep', side_effect=lambda _: write_stat(b'Z')) as slept:
                                with patch.object(app_runner.os, 'waitpid') as waitpid:
                                    self.assertFalse(app_runner.wait_for_owned_process(
                                        identity, 'token', SIGNAL_TEST_TIMEOUT_SECONDS))
            slept.assert_called_once_with(app_runner.POLL_SECONDS)
            waitpid.assert_called_once_with(42, os.WNOHANG)

    def test_linux_waits_for_attested_child_with_protected_environment(self):
        identity = app_runner.ProcessIdentity(42, '123')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            child = root / '42'
            child.mkdir()
            stat = child / 'stat'

            def write_stat(state):
                stat.write_bytes(b'42 (child) ' + b' '.join([
                    state, str(os.getpid()).encode(), *([b'0'] * 17), b'123',
                ]))

            write_stat(b'R')
            with patch.object(app_runner.sys, 'platform', 'linux'):
                with patch.object(app_runner, 'Path', side_effect=lambda value: root if value == '/proc' else Path(value)):
                    with patch.object(app_runner, 'process_is_owned',
                                      side_effect=app_runner.UnreadableRunnerProcess(42)):
                        with patch.object(app_runner.time, 'monotonic', return_value=0):
                            with patch.object(app_runner.time, 'sleep', side_effect=lambda _: write_stat(b'Z')) as slept:
                                with patch.object(app_runner.os, 'waitpid') as waitpid:
                                    self.assertFalse(app_runner.wait_for_owned_process(
                                        identity, 'token', SIGNAL_TEST_TIMEOUT_SECONDS))
                    with patch.object(app_runner, 'process_is_owned',
                                      side_effect=app_runner.UnreadableRunnerProcess(43)):
                        with self.assertRaises(app_runner.UnreadableRunnerProcess):
                            app_runner.wait_for_owned_process(
                                identity, 'token', SIGNAL_TEST_TIMEOUT_SECONDS)
            slept.assert_called_once_with(app_runner.POLL_SECONDS)
            waitpid.assert_called_once_with(42, os.WNOHANG)

    def test_host_audit_includes_surviving_group_and_detached_child(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        orphan = app_runner.ProcessIdentity(42, 'Wed Oct 7 12:00:00 2026', 'ssh -N example.test')
        with patch.object(app_runner, 'scan_runner_processes', side_effect=[[orphan], []]):
            with patch.object(app_runner.os, 'kill') as kill:
                with patch.object(app_runner, 'reap_owned_child'):
                    with self.assertRaises(app_runner.HostProcessOrphans) as caught:
                        app_runner.audit_host_processes(token, 99)
        kill.assert_not_called()
        self.assertEqual(caught.exception.group, 99)
        self.assertEqual(caught.exception.processes, (orphan,))
        self.assertIn('process group 99 survived SIGKILL', str(caught.exception))
        self.assertIn('PID 42: ssh -N example.test', str(caught.exception))

    @unittest.skipUnless(sys.platform == 'darwin', 'macOS has no child subreaper')
    def test_mac_runner_terminates_detached_child_outside_owned_group(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, fixture, app, state = self.fake_runner(directory)
            child_code = '\n'.join([
                'import os, signal, time',
                'from pathlib import Path',
                'state=Path(os.environ["FAKE_E2E_STATE"])',
                'state.joinpath("child-token").write_text(os.environ["GITVANE_E2E_RUN_TOKEN"])',
                'def stop(*_):',
                '    state.joinpath("detached-exited").write_text("yes")',
                '    raise SystemExit',
                'signal.signal(signal.SIGTERM, stop)',
                'while True: time.sleep(0.02)',
            ])
            app.write_text(
                f'#!{sys.executable}\nimport os, signal, subprocess, sys\nfrom pathlib import Path\n'
                f'state = Path(os.environ["FAKE_E2E_STATE"])\n'
                f'child = subprocess.Popen([sys.executable, "-c", {child_code!r}], start_new_session=True)\n'
                f'(state / "detached").write_text(str(child.pid))\n'
                f'(state / "detached-token").write_text(os.environ["GITVANE_E2E_RUN_TOKEN"])\n'
                'signal.pause()\n'
            )
            bridge, connection, driver = self.fake_bridge()

            def wait_for_child(*args):
                deadline = time.monotonic() + SIGNAL_TEST_TIMEOUT_SECONDS
                while not (state / 'child-token').exists() and time.monotonic() < deadline:
                    time.sleep(SIGNAL_TEST_POLL_SECONDS)
                self.assertTrue((state / 'child-token').exists())
                return connection, driver

            with patch.dict(os.environ, environment, clear=True):
                with patch.object(auto_fast_full.auto_scale_ui, 'load_bridge', return_value=bridge):
                    with patch.object(auto_fast_full.auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
                        with patch.object(auto_fast_full, 'wait_for_bridge', side_effect=wait_for_child):
                            with self.assertRaises(app_runner.HostProcessOrphans) as caught:
                                auto_fast_full.run_fast(fixture, app)
            self.assertIn(int((state / 'detached').read_text()),
                          [process.pid for process in caught.exception.processes])
            self.assertEqual((state / 'child-token').read_text(), (state / 'detached-token').read_text())
            self.assertTrue((state / 'detached-exited').exists())

    @unittest.skipUnless(sys.platform.startswith('linux'), 'requires Linux child subreaper')
    def test_linux_stop_app_reaps_detached_descendant_before_audit(self):
        with tempfile.TemporaryDirectory() as directory:
            child_pid_path = Path(directory) / 'child-pid'
            child_code = 'import signal\nsignal.pause()\n'
            parent_code = (f'import subprocess, sys\nfrom pathlib import Path\n'
                           f'child = subprocess.Popen([sys.executable, "-c", {child_code!r}], '
                           f'start_new_session=True)\n'
                           f'Path({str(child_pid_path)!r}).write_text(str(child.pid))\n')
            with app_runner.run_ownership() as token:
                environment = dict(os.environ)
                process = subprocess.Popen([sys.executable, '-c', parent_code], env=environment,
                                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                           start_new_session=True)
                try:
                    deadline = time.monotonic() + SIGNAL_TEST_TIMEOUT_SECONDS
                    while app_runner.app_exit_status(process) is None and time.monotonic() < deadline:
                        time.sleep(SIGNAL_TEST_POLL_SECONDS)
                    self.assertTrue(child_pid_path.exists())
                    child_pid = int(child_pid_path.read_text())
                    self.assertIsNone(process.returncode)
                    app_runner.stop_app(process, process.pid, token)
                    self.assertIsNotNone(process.returncode)
                    with self.assertRaises(ProcessLookupError):
                        os.kill(child_pid, 0)
                finally:
                    if process.returncode is None:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)

    def test_stop_adopted_children_reaps_zombie_without_reaping_leader(self):
        leader_pid = os.getpid() + 1
        detached_pid = leader_pid + 1
        fields = [b''] * (app_runner.LINUX_PROC_START_FIELD + 1)
        fields[app_runner.LINUX_PROC_STATE_FIELD] = b'Z'
        fields[app_runner.LINUX_PROC_PARENT_FIELD] = str(os.getpid()).encode()
        with patch.object(app_runner.sys, 'platform', 'linux'):
            with patch.object(app_runner, 'linux_processes', return_value=iter(((leader_pid, fields), (detached_pid, fields)))):
                with patch.object(app_runner.os, 'waitpid') as waitpid:
                    with patch.object(app_runner, 'scan_runner_processes', return_value=[]):
                        app_runner.stop_adopted_children(TEST_RUN_TOKEN, leader_pid)
        waitpid.assert_called_once_with(detached_pid, os.WNOHANG)

    def test_stop_app_never_signals_group_after_leader_was_reaped(self):
        process = Mock(pid=42)
        with patch.object(app_runner, 'app_exit_status', side_effect=ChildProcessError):
            with patch.object(app_runner.os, 'killpg') as killpg:
                with self.assertRaises(ChildProcessError):
                    app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        killpg.assert_not_called()

    def test_fast_bridge_readiness_keeps_app_leader_unreaped(self):
        process = Mock(pid=42)
        bridge = Mock()
        with patch.object(app_runner, 'app_exit_status', return_value=None) as status:
            auto_fast_full.wait_for_bridge(bridge, TEST_RUN_TOKEN, process,
                                           time.monotonic() + SIGNAL_TEST_TIMEOUT_SECONDS)
        status.assert_called_once_with(process)
        process.poll.assert_not_called()

    def test_stop_app_reaps_leader_only_after_group_and_token_audit(self):
        process = Mock(pid=42)
        events = []
        process.wait.side_effect = lambda **_: events.append('reap')
        with patch.object(app_runner, 'SHUTDOWN_SECONDS', 0):
            with patch.object(app_runner, 'app_exit_status', side_effect=lambda _: events.append('owned')):
                with patch.object(app_runner.os, 'killpg', side_effect=lambda _, signum: events.append(signum)):
                    with patch.object(app_runner, 'group_has_live_members',
                                      side_effect=lambda _: events.append('group') or False):
                        with patch.object(app_runner, 'audit_host_processes',
                                          side_effect=lambda *_: events.append('audit')):
                            with patch.object(app_runner, 'stop_adopted_children',
                                              side_effect=lambda *_: events.append('adopted')):
                                with patch.object(app_runner.sys, 'platform', 'linux'):
                                    app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        self.assertEqual(events, ['owned', signal.SIGTERM, 'group', 'adopted', 'audit', 'reap'])

    def test_linux_group_scan_ignores_unreaped_leader_but_sees_live_member(self):
        leader = [b'Z', b'1', b'42']
        member = [b'S', b'1', b'42']
        with patch.object(app_runner.sys, 'platform', 'linux'):
            with patch.object(app_runner, 'linux_processes', return_value=iter([(42, leader), (43, member)])):
                self.assertTrue(app_runner.group_has_live_members(42))
            with patch.object(app_runner, 'linux_processes', return_value=iter([(42, leader)])):
                self.assertFalse(app_runner.group_has_live_members(42))

    def test_stop_app_leaves_unrelated_direct_child_alone(self):
        process = Mock(pid=42)
        unrelated = [b'S', str(os.getpid()).encode(), b'43']
        with patch.object(app_runner, 'SHUTDOWN_SECONDS', 0):
            with patch.object(app_runner, 'app_exit_status', return_value=None):
                with patch.object(app_runner.os, 'killpg'):
                    with patch.object(app_runner, 'group_has_live_members', return_value=False):
                        with patch.object(app_runner, 'linux_processes',
                                          side_effect=lambda: iter([(43, unrelated)])):
                            with patch.object(app_runner, 'scan_runner_processes', return_value=[]):
                                with patch.object(app_runner.os, 'kill') as kill:
                                    with patch.object(app_runner.time, 'sleep') as slept:
                                        app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        kill.assert_not_called()
        slept.assert_not_called()

    def test_make_fast_target_quotes_app_binary_from_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            state, bin_directory = self.fake_fast_recipe(directory)
            app = root / 'app"$(touch injected)"'
            app.write_text('')
            app.chmod(0o700)
            environment = dict(os.environ, PATH=f'{bin_directory}{os.pathsep}{os.environ.get("PATH", os.defpath)}',
                               E2E_APP_BINARY=str(app), RECIPE_RUNNER_MODE='finish', DOCKER_HOST='unsafe')
            result = subprocess.run(['bash', '-eu', '-o', 'pipefail', '-c', self.fast_recipe()],
                                    cwd=root, env=environment, capture_output=True, text=True,
                                    timeout=SIGNAL_TEST_TIMEOUT_SECONDS)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((state / 'path').read_text(), str(app))
            self.assertEqual((state / 'context').read_text(), 'default')
            self.assertEqual((state / 'docker_host').read_text(), 'False')
            self.assertFalse((root / 'injected').exists())

    def test_make_fast_target_signals_runner_and_waits_for_cleanup(self):
        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            with self.subTest(signum=signum), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                state, bin_directory = self.fake_fast_recipe(directory)
                app = root / 'app'
                app.write_text('')
                app.chmod(0o700)
                environment = dict(os.environ, PATH=f'{bin_directory}{os.pathsep}{os.environ.get("PATH", os.defpath)}',
                                   E2E_APP_BINARY=str(app))
                process = subprocess.Popen(
                    ['bash', '-eu', '-o', 'pipefail', '-c', self.fast_recipe()],
                    cwd=root, env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                    text=True, start_new_session=True,
                )
                try:
                    deadline = time.monotonic() + SIGNAL_TEST_TIMEOUT_SECONDS
                    while not (state / 'ready').exists() and process.poll() is None and time.monotonic() < deadline:
                        time.sleep(SIGNAL_TEST_POLL_SECONDS)
                    self.assertTrue((state / 'ready').exists())
                    process.send_signal(signum)
                    process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)
                    self.assertEqual(process.returncode, app_runner.SIGNAL_EXIT_BASE + signum)
                    expected_runner_signal = signal.SIGTERM if signum == signal.SIGINT else signum
                    self.assertEqual((state / 'received').read_text(), str(expected_runner_signal))
                    self.assertTrue((state / 'cleaned').exists())
                finally:
                    if process.poll() is None:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)

    def test_make_fast_target_second_signal_keeps_cleanup_running(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            state, bin_directory = self.fake_fast_recipe(directory)
            app = root / 'app'
            app.write_text('')
            app.chmod(0o700)
            environment = dict(os.environ, PATH=f'{bin_directory}{os.pathsep}{os.environ.get("PATH", os.defpath)}',
                               E2E_APP_BINARY=str(app))
            process = subprocess.Popen(
                ['bash', '-eu', '-o', 'pipefail', '-c', self.fast_recipe()],
                cwd=root, env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                text=True, start_new_session=True,
            )
            try:
                deadline = time.monotonic() + SIGNAL_TEST_TIMEOUT_SECONDS
                while not (state / 'ready').exists() and process.poll() is None and time.monotonic() < deadline:
                    time.sleep(SIGNAL_TEST_POLL_SECONDS)
                self.assertTrue((state / 'ready').exists())
                process.send_signal(signal.SIGINT)
                while not (state / 'received').exists() and process.poll() is None and time.monotonic() < deadline:
                    time.sleep(SIGNAL_TEST_POLL_SECONDS)
                self.assertTrue((state / 'received').exists())
                process.send_signal(signal.SIGINT)
                process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)
                self.assertEqual(process.returncode, app_runner.SIGNAL_EXIT_BASE + signal.SIGINT)
                self.assertTrue((state / 'cleaned').exists())
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)

    def test_make_fast_target_defers_signal_before_runner_pid_is_recorded(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            state, bin_directory = self.fake_fast_recipe(directory)
            app = root / 'app'
            app.write_text('')
            app.chmod(0o700)
            environment = dict(os.environ, PATH=f'{bin_directory}{os.pathsep}{os.environ.get("PATH", os.defpath)}',
                               E2E_APP_BINARY=str(app))
            intercept = '''trap 'if [ "$BASH_COMMAND" = "runner=\\$!" ]; then trap - DEBUG; while [ ! -e state/ready ]; do sleep 0.005; done; kill -s TERM "$$"; fi' DEBUG
'''
            process = subprocess.Popen(
                ['bash', '-eu', '-o', 'pipefail', '-c', intercept + self.fast_recipe()],
                cwd=root, env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                text=True, start_new_session=True,
            )
            try:
                process.wait(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)
                self.assertEqual(process.returncode, app_runner.SIGNAL_EXIT_BASE + signal.SIGTERM)
                self.assertEqual((state / 'received').read_text(), str(signal.SIGTERM))
                self.assertTrue((state / 'cleaned').exists())
            finally:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)

    def test_make_fast_target_interrupts_before_runner_handler_is_installed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            state, bin_directory = self.fake_fast_recipe(directory)
            app = root / 'app'
            app.write_text('')
            app.chmod(0o700)
            environment = dict(os.environ, PATH=f'{bin_directory}{os.pathsep}{os.environ.get("PATH", os.defpath)}',
                               E2E_APP_BINARY=str(app), RECIPE_RUNNER_MODE='before_handler')
            process = subprocess.Popen(
                ['bash', '-eu', '-o', 'pipefail', '-c', self.fast_recipe()],
                cwd=root, env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                text=True, start_new_session=True,
            )
            try:
                deadline = time.monotonic() + SIGNAL_TEST_TIMEOUT_SECONDS
                while not (state / 'before_handler').exists() and process.poll() is None and time.monotonic() < deadline:
                    time.sleep(SIGNAL_TEST_POLL_SECONDS)
                self.assertTrue((state / 'before_handler').exists())
                process.send_signal(signal.SIGINT)
                process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)
                self.assertEqual(process.returncode, app_runner.SIGNAL_EXIT_BASE + signal.SIGINT)
            finally:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)

    def test_cleanup_classifies_missing_container_and_removal_failure(self):
        name = 'gitvane-e2e-012345abcdef'
        missing = SimpleNamespace(returncode=1, stderr=f'Error response from daemon: No such container: {name}')
        failed = SimpleNamespace(returncode=1, stderr='Docker daemon unavailable')
        with patch.object(auto_fast_full, 'command', return_value=missing) as command:
            self.assertFalse(auto_fast_full.remove_container(name, 100))
        command.assert_called_once_with(['docker', 'rm', '--force', name], 100, check=False)
        with patch.object(auto_fast_full, 'command', return_value=failed):
            with self.assertRaisesRegex(RuntimeError, 'Docker daemon unavailable'):
                auto_fast_full.remove_container(name, 100)

    def test_container_cleanup_retries_transient_removal_and_audit_errors(self):
        name = 'gitvane-e2e-012345abcdef'
        deadline = time.monotonic() + PROMPT_CLEANUP_TEST_SECONDS
        present = True
        attempts = 0
        audits = 0

        def remove(container, budget):
            nonlocal present, attempts
            attempts += 1
            if attempts == 1:
                raise RuntimeError('transient removal failure')
            present = False
            return True

        def audit(container, budget):
            nonlocal audits
            audits += 1
            if audits == 1:
                raise RuntimeError('transient audit failure')
            return [name] if present else []

        with patch.object(auto_fast_full, 'remove_container', side_effect=remove):
            with patch.object(auto_fast_full, 'audit_container', side_effect=audit):
                with patch.object(auto_fast_full, 'POLL_SECONDS', LATE_CONTAINER_POLL_SECONDS):
                    self.assertEqual(auto_fast_full.cleanup_container(name, deadline), [])
        self.assertGreaterEqual(attempts, 2)
        self.assertGreaterEqual(audits, 2)
        self.assertFalse(present)
        self.assertLess(time.monotonic(), deadline)

    def test_container_cleanup_retries_audit_error_after_successful_removal(self):
        name = 'gitvane-e2e-012345abcdef'
        deadline = time.monotonic() + LATE_CONTAINER_TEST_SECONDS
        audits = 0

        def audit(container, budget):
            nonlocal audits
            audits += 1
            if audits == 1:
                raise RuntimeError('transient audit failure')
            return []

        with patch.object(auto_fast_full, 'remove_container', return_value=True) as remove:
            with patch.object(auto_fast_full, 'audit_container', side_effect=audit):
                with patch.object(auto_fast_full, 'POLL_SECONDS', LATE_CONTAINER_POLL_SECONDS):
                    self.assertEqual(auto_fast_full.cleanup_container(name, deadline), [])
        remove.assert_called_once()
        self.assertEqual(remove.call_args.args[0], name)
        self.assertLess(remove.call_args.args[1], deadline)
        self.assertGreaterEqual(audits, 2)

    def test_container_cleanup_reports_container_after_persistent_removal_failure(self):
        name = 'gitvane-e2e-012345abcdef'
        deadline = time.monotonic() + LATE_CONTAINER_TEST_SECONDS
        with patch.object(auto_fast_full, 'remove_container', side_effect=RuntimeError('removal failed')) as remove:
            with patch.object(auto_fast_full, 'audit_container', return_value=[name]) as audit:
                with patch.object(auto_fast_full, 'POLL_SECONDS', LATE_CONTAINER_POLL_SECONDS):
                    with self.assertRaisesRegex(RuntimeError, name):
                        auto_fast_full.cleanup_container(name, deadline)
        self.assertGreaterEqual(remove.call_count, 2)
        self.assertGreaterEqual(audit.call_count, 2)

    def test_container_cleanup_removes_name_created_after_missing_remove(self):
        name = 'gitvane-e2e-012345abcdef'
        deadline = time.monotonic() + LATE_CONTAINER_TEST_SECONDS
        audits = []

        def audit(container, budget):
            audits.append(container)
            return [name] if len(audits) == 2 else []

        with patch.object(auto_fast_full, 'remove_container', side_effect=[False, True]) as remove:
            with patch.object(auto_fast_full, 'audit_container', side_effect=audit):
                with patch.object(auto_fast_full, 'POLL_SECONDS', LATE_CONTAINER_POLL_SECONDS):
                    self.assertEqual(auto_fast_full.cleanup_container(name, deadline), [])
        self.assertEqual(remove.call_count, 2)
        self.assertGreaterEqual(len(audits), 3)
        self.assertLess(time.monotonic(), deadline)

    def test_container_cleanup_removes_name_first_seen_by_final_audit(self):
        name = 'gitvane-e2e-012345abcdef'
        deadline = time.monotonic() + LATE_CONTAINER_TEST_SECONDS
        final_audits = []
        audit_deadlines = []

        def audit(container, budget):
            audit_deadlines.append(budget)
            if budget > audit_deadlines[0]:
                final_audits.append(container)
                return [name] if len(final_audits) == 1 else []
            return []

        with patch.object(auto_fast_full, 'remove_container', side_effect=[False, True]) as remove:
            with patch.object(auto_fast_full, 'audit_container', side_effect=audit):
                with patch.object(auto_fast_full, 'POLL_SECONDS', LATE_CONTAINER_POLL_SECONDS):
                    self.assertEqual(auto_fast_full.cleanup_container(name, deadline), [])
        self.assertEqual(remove.call_count, 2)
        self.assertEqual(len(final_audits), 2)
        self.assertLess(remove.call_args_list[0].args[1], deadline)
        self.assertTrue(all(budget <= deadline for budget in audit_deadlines))

    def test_container_cleanup_reserves_removal_and_confirmation_after_slow_final_audit(self):
        name = 'gitvane-e2e-012345abcdef'
        clock = [0.0]
        deadline = auto_fast_full.CLEANUP_BUDGET_SECONDS
        removal_deadlines = []
        audit_deadlines = []
        present = [True]

        def remove(container, budget):
            removal_deadlines.append(budget)
            if len(removal_deadlines) == 1:
                return False
            if clock[0] >= budget:
                raise RuntimeError('removal exceeded its budget')
            clock[0] = budget
            present[0] = False
            return True

        def audit(container, budget):
            audit_deadlines.append(budget)
            if clock[0] >= budget:
                raise RuntimeError('confirmation exceeded its budget')
            if budget == removal_deadlines[0]:
                return []
            clock[0] = budget
            return [name] if present[0] else []

        def advance(seconds):
            clock[0] += seconds

        with patch.object(auto_fast_full.time, 'monotonic', side_effect=lambda: clock[0]):
            with patch.object(auto_fast_full.time, 'sleep', side_effect=advance):
                with patch.object(auto_fast_full, 'POLL_SECONDS', deadline):
                    with patch.object(auto_fast_full, 'remove_container', side_effect=remove):
                        with patch.object(auto_fast_full, 'audit_container', side_effect=audit):
                            self.assertEqual(auto_fast_full.cleanup_container(name, deadline), [])
        self.assertEqual(len(removal_deadlines), 2)
        self.assertLess(removal_deadlines[0], removal_deadlines[1])
        self.assertLess(removal_deadlines[1], deadline)
        self.assertLess(removal_deadlines[0], audit_deadlines[-2])
        self.assertLess(audit_deadlines[-2], removal_deadlines[1])
        self.assertEqual(audit_deadlines[-1], deadline)
        self.assertEqual(clock[0], deadline)

    def test_cleanup_reports_container_and_host_audit_failures(self):
        with tempfile.TemporaryDirectory() as directory:
            fixture = Path(directory) / 'fixture'
            app = Path(directory) / 'app'
            fixture.touch(mode=0o700)
            app.touch(mode=0o700)
            termination = Mock()
            termination.deferred.return_value = nullcontext()
            with patch.object(auto_fast_full, 'verify_local_docker_context', side_effect=RuntimeError('setup failed')):
                with patch.object(auto_fast_full, 'audit_container', side_effect=RuntimeError('container audit failed')):
                    with patch.object(app_runner, 'audit_host_processes', side_effect=RuntimeError('host audit failed')):
                        with self.assertRaises(ExceptionGroup) as caught:
                            auto_fast_full.run_fast_owned(fixture, app, auto_fast_full.IMAGE,
                                                          termination, TEST_RUN_TOKEN)
            self.assertEqual([str(error) for error in caught.exception.exceptions],
                             ['container audit failed', 'host audit failed'])

    def test_acceptance_budget_includes_final_container_audit(self):
        source = FULL_SOURCE.with_name('auto_fast_acceptance.py')
        spec = importlib.util.spec_from_file_location('auto_fast_acceptance_regression', source)
        acceptance = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(acceptance)
        manifests = {name: {'scale': name, 'head': 'a' * 40, **fields}
                     for name, fields in auto_fast.EXPECTED_FIXTURES.items()}
        result = {'manifests': manifests, 'ui': {'selected': list(auto_fast.EXPECTED_FIXTURES)},
                  'elapsedSeconds': auto_fast_full.RUNTIME_BUDGET_SECONDS - 1,
                  'orphans': [], 'containerName': 'gitvane-e2e-012345abcdef'}
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory) / 'app'
            app.touch(mode=0o700)
            with patch.dict(os.environ, {'E2E_APP_BINARY': str(app)}):
                with patch.object(acceptance.auto_fast_full, 'run_fast', return_value=result):
                    with patch.object(acceptance.auto_fast_full, 'audit_container', return_value=[]):
                        with patch.object(acceptance.time, 'monotonic', side_effect=[0, 59, 61]):
                            with self.assertRaises(AssertionError):
                                acceptance.AutoFastAcceptance(
                                    'test_auto_fast_completes_both_scales_under_60_seconds'
                                ).test_auto_fast_completes_both_scales_under_60_seconds()

    def test_fixture_ssh_pins_the_injected_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            environment, fixture, app, state = self.fake_runner(directory)
            self.run_fake_main(environment, fixture, app)
            fixture_calls = [call for call in self.fake_calls(state)
                             if call['tool'] == 'ssh' and '/usr/local/bin/e2e_fixtures' in call['args']]
            self.assertEqual(len(fixture_calls), len(auto_fast.EXPECTED_FIXTURES))
            for call in fixture_calls:
                self.assertIn('IdentitiesOnly=yes', call['args'])

    def test_sigint_sigterm_and_sighup_interrupt_blocking_commands_and_audit_cleanup(self):
        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            for blocked in ('docker', 'small'):
                with self.subTest(signum=signum, blocked=blocked), tempfile.TemporaryDirectory() as directory:
                    environment, fixture, app, state = self.fake_runner(directory, blocked)
                    process = subprocess.Popen(
                        [sys.executable, str(FULL_SOURCE), '--fixture-bin', str(fixture),
                         '--app-binary', str(app)], env=environment, stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE, text=True, start_new_session=True,
                    )
                    try:
                        deadline = time.monotonic() + SIGNAL_TEST_TIMEOUT_SECONDS
                        while not (state / 'blocked').exists() and process.poll() is None and time.monotonic() < deadline:
                            time.sleep(SIGNAL_TEST_POLL_SECONDS)
                        self.assertTrue((state / 'blocked').exists())
                        started = time.monotonic()
                        process.send_signal(signum)
                        process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)
                        self.assertLess(time.monotonic() - started, SIGNAL_TEST_TIMEOUT_SECONDS)
                        self.assertEqual(process.returncode, app_runner.SIGNAL_EXIT_BASE + signum)
                        calls = self.fake_calls(state)
                        self.assertEqual(len([call for call in calls if call['tool'] == 'docker'
                                              and call['args'][0] == 'rm']), 1)
                        audits = [call for call in calls if call['tool'] == 'docker' and call['args'][0] == 'ps']
                        self.assertEqual(len(audits), 1)
                        self.assertFalse(audits[0]['containerPresent'])
                        self.assertFalse((state / 'container').exists())
                    finally:
                        if process.poll() is None:
                            os.killpg(process.pid, signal.SIGKILL)
                            process.communicate(timeout=SIGNAL_TEST_TIMEOUT_SECONDS)

    def test_fast_probe_uses_shared_pinned_ssh_bootstrap(self):
        self.assertIs(auto_fast.ssh_smoke.ssh_arguments, sys.modules['ssh_smoke'].ssh_arguments)
        command = auto_fast.ssh_smoke.ssh_arguments(Path('/key'), Path('/hosts'))
        self.assertIn('StrictHostKeyChecking=yes', command)
        self.assertIn('UserKnownHostsFile=/hosts', command)
        self.assertIn('IdentitiesOnly=yes', command)

    def test_fixture_contract_requires_both_populated_repositories(self):
        self.assertEqual(set(auto_fast.EXPECTED_FIXTURES), {'small', 'medium'})
        manifests = []
        for name, fields in auto_fast.EXPECTED_FIXTURES.items():
            manifest = {'scale': name, 'head': 'a' * 40, **fields}
            manifests.append(auto_fast.assert_manifest(name, json.dumps(manifest)))
        self.assertGreater(len(manifests), 0)
        self.assertEqual(len(manifests), len(auto_fast.EXPECTED_FIXTURES))
        self.assertTrue(all(manifest['commits'] > 0 for manifest in manifests))

    def test_fixture_contract_rejects_missing_population(self):
        fields = auto_fast.EXPECTED_FIXTURES['medium'].copy()
        fields['commits'] = 0
        with self.assertRaisesRegex(RuntimeError, 'shape mismatch'):
            auto_fast.assert_manifest('medium', json.dumps({'scale': 'medium', 'head': 'a' * 40, **fields}))

    def test_fixture_contract_rejects_wrong_scale_and_missing_head(self):
        with self.assertRaisesRegex(RuntimeError, 'invalid manifest'):
            auto_fast.assert_manifest('small', json.dumps({'scale': 'medium'}))
        with self.assertRaisesRegex(RuntimeError, 'no commit HEAD'):
            auto_fast.assert_manifest('small', json.dumps({'scale': 'small', **auto_fast.EXPECTED_FIXTURES['small']}))

    def test_process_audit_requires_runtime_population_and_detects_orphans(self):
        with patch.object(auto_fast, 'process_names', return_value=[]):
            with self.assertRaisesRegex(RuntimeError, 'did not observe'):
                auto_fast.assert_clean_processes()
        with patch.object(auto_fast, 'process_names', return_value=[(os.getpid(), 'python3'), (42, 'sshd')]):
            with patch.object(auto_fast.time, 'monotonic', side_effect=[0, auto_fast.PROCESS_AUDIT_TIMEOUT_SECONDS]):
                with self.assertRaisesRegex(RuntimeError, r"E2E processes remain: \[\(42, 'sshd'\)\]"):
                    auto_fast.assert_clean_processes()
        with patch.object(auto_fast, 'process_names', return_value=[(os.getpid(), 'python3')]):
            auto_fast.assert_clean_processes()

    def test_process_audit_waits_for_connection_child_after_listener_exits(self):
        running = [(os.getpid(), 'python3'), (42, 'sshd')]
        exited = [(os.getpid(), 'python3')]
        with patch.object(auto_fast, 'process_names', side_effect=[running, exited]) as names:
            with patch.object(auto_fast.time, 'sleep') as sleep:
                auto_fast.assert_clean_processes()
        self.assertEqual(names.call_count, 2)
        sleep.assert_called_once_with(auto_fast.PROCESS_AUDIT_POLL_SECONDS)

    def test_fast_acceptance_requires_both_manifests_elapsed_bound_and_no_orphans(self):
        manifests = {
            name: {'scale': name, 'head': 'a' * 40, **fields}
            for name, fields in auto_fast.EXPECTED_FIXTURES.items()
        }
        self.assertEqual(len(manifests), len(auto_fast.EXPECTED_FIXTURES))
        auto_fast_full.assert_acceptance(manifests, 0, [])
        for missing in auto_fast.EXPECTED_FIXTURES:
            with self.subTest(missing=missing):
                with self.assertRaisesRegex(RuntimeError, 'did not populate both'):
                    auto_fast_full.assert_acceptance(
                        {name: manifest for name, manifest in manifests.items() if name != missing}, 0, [])
        with self.assertRaisesRegex(RuntimeError, 'shape mismatch'):
            auto_fast_full.assert_acceptance({**manifests, 'medium': {**manifests['medium'], 'commits': 0}}, 0, [])
        with self.assertRaisesRegex(RuntimeError, 'budget'):
            auto_fast_full.assert_acceptance(manifests, auto_fast_full.RUNTIME_BUDGET_SECONDS, [])
        with self.assertRaisesRegex(RuntimeError, 'orphans found'):
            auto_fast_full.assert_acceptance(manifests, 0, ['gitvane-e2e-012345abcdef'])
        with self.assertRaisesRegex(RuntimeError, 'orphans found'):
            auto_fast_full.assert_acceptance(manifests, 0, None)

    def test_app_ssh_wrapper_passes_identity_and_pinned_known_hosts(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory)
            capture = home / 'captured'
            binary = home / 'original-ssh'
            binary.write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" > {auto_fast_full.shlex.quote(str(capture))}\n')
            binary.chmod(0o700)
            with patch.object(auto_fast_full.shutil, 'which', return_value=str(binary)):
                wrapper_directory = auto_fast_full.configure_app_ssh(home)
            wrapper = wrapper_directory / 'ssh'
            subprocess.run([str(wrapper), '-p', '49152', 'root@127.0.0.1'], check=True)
            arguments = capture.read_text().splitlines()
            self.assertEqual(arguments[:2], ['-F', '/dev/null'])
            self.assertIn(str(home / '.ssh' / 'id_ed25519'), arguments)
            self.assertIn(f'UserKnownHostsFile={home / ".ssh" / "known_hosts"}', arguments)
            self.assertIn('IdentitiesOnly=yes', arguments)
            self.assertIn('StrictHostKeyChecking=yes', arguments)
            self.assertEqual(arguments[-3:], ['-p', '49152', 'root@127.0.0.1'])

    def test_busy_bridge_port_preserves_shared_token(self):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
            listener.bind(('127.0.0.1', 0))
            bridge = SimpleNamespace(HOST='127.0.0.1', PORT=listener.getsockname()[1])
            with patch.object(auto_fast_full.auto_scale_ui, 'load_bridge', return_value=bridge):
                with patch.object(auto_fast_full.auto_scale_ui, 'rotate_private_token') as rotate:
                    with self.assertRaisesRegex(RuntimeError, 'bridge port is occupied'):
                        auto_fast_full.run_ui(Path('/tmp/app'), Path('/tmp/home'), 49152,
                                              time.monotonic() + 1, app_runner.Termination(), TEST_RUN_TOKEN)
            rotate.assert_not_called()

    def test_bridge_lock_excludes_second_runner(self):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        bridge = SimpleNamespace(HOST='127.0.0.1', PORT=port)
        with tempfile.TemporaryDirectory() as directory:
            first = Path(directory) / 'first'
            second = Path(directory) / 'second'
            with patch.object(auto_fast_full, 'REPOSITORY', first):
                with app_runner.bridge_ownership(bridge):
                    with patch.object(auto_fast_full, 'REPOSITORY', second):
                        with self.assertRaisesRegex(RuntimeError, 'owned by another run'):
                            with app_runner.bridge_ownership(bridge):
                                self.fail('second worktree acquired the bridge')

    def test_sigterm_routes_through_container_cleanup_and_audit(self):
        with tempfile.TemporaryDirectory() as directory:
            fixture = Path(directory) / 'fixtures'
            app = Path(directory) / 'app'
            fixture.touch(mode=0o700)
            app.touch(mode=0o700)
            calls = []

            def command(argv, deadline, check=True):
                calls.append(argv)
                endpoint = 'unix:///var/run/docker.sock' if argv[1:3] == ['context', 'inspect'] else ''
                return SimpleNamespace(stdout=endpoint, returncode=0)

            def terminate(*args):
                signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
                calls.append('create resumed')

            environment = dict(os.environ, DOCKER_CONTEXT='default')
            environment.pop('DOCKER_HOST', None)
            with patch.dict(os.environ, environment, clear=True):
                with patch.object(auto_fast_full, 'command', side_effect=command):
                    with patch.object(auto_fast_full, 'configure_ssh', return_value=fixture):
                        with patch.object(auto_fast_full.drivers, 'DockerDriver') as driver_type:
                            driver = driver_type.return_value
                            driver.create.side_effect = terminate
                            with patch.object(app_runner, 'scan_runner_processes', return_value=[]):
                                with self.assertRaises(SystemExit) as exited:
                                    auto_fast_full.run_fast(fixture, app)
            self.assertEqual(exited.exception.code, app_runner.SIGNAL_EXIT_BASE + signal.SIGTERM)
            self.assertNotIn('create resumed', calls)
            self.assertTrue(any(argv[:3] == ['docker', 'rm', '--force'] for argv in calls))
            self.assertTrue(any(argv[:2] == ['docker', 'ps'] for argv in calls))

    def test_sigterm_during_container_removal_finishes_removal_and_audit(self):
        with tempfile.TemporaryDirectory() as directory:
            fixture = Path(directory) / 'fixtures'
            app = Path(directory) / 'app'
            fixture.touch(mode=0o700)
            app.touch(mode=0o700)
            calls = []

            def command(argv, deadline, check=True):
                calls.append(argv)
                if argv[1:3] == ['context', 'inspect']:
                    return SimpleNamespace(stdout='unix:///var/run/docker.sock', returncode=0)
                if argv[1] == 'rm':
                    signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
                    calls.append('removal finished')
                return SimpleNamespace(stdout='', returncode=0)

            environment = dict(os.environ, DOCKER_CONTEXT='default')
            environment.pop('DOCKER_HOST', None)
            with patch.dict(os.environ, environment, clear=True):
                with patch.object(auto_fast_full, 'command', side_effect=command):
                    with patch.object(auto_fast_full, 'configure_ssh', return_value=fixture):
                        with patch.object(auto_fast_full.drivers, 'DockerDriver') as driver_type:
                            driver_type.return_value.create.side_effect = RuntimeError('launch failed')
                            with patch.object(app_runner, 'scan_runner_processes', return_value=[]):
                                with self.assertRaisesRegex(RuntimeError, 'launch failed'):
                                    auto_fast_full.run_fast(fixture, app)
            self.assertIn('removal finished', calls)
            audits = [call for call in calls if isinstance(call, list) and call[:2] == ['docker', 'ps']]
            self.assertEqual(len(audits), 1)

    def test_sigterm_during_app_wait_finishes_shutdown_and_container_audit(self):
        process = Mock(pid=42)
        name = 'gitvane-e2e-012345abcdef'
        calls = []

        def wait(timeout):
            calls.append('wait entered')
            signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
            return 0

        def killpg(pid, signum):
            calls.append(signum)
            if signum == 0:
                raise ProcessLookupError

        process.wait.side_effect = wait
        bridge, connection, driver = self.fake_bridge()
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(auto_fast_full.sys, 'platform', 'linux'):
                with patch.object(auto_fast_full.os, 'killpg', side_effect=killpg):
                    with patch.object(auto_fast_full, 'command', return_value=SimpleNamespace(stdout='', returncode=0)) as command:
                        with patch.object(auto_fast_full.auto_scale_ui, 'load_bridge', return_value=bridge):
                            with patch.object(auto_fast_full.auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
                                with patch.object(auto_fast_full.subprocess, 'Popen', return_value=process):
                                    with patch.object(auto_fast_full, 'wait_for_bridge', return_value=(connection, driver)):
                                        with (patch.object(app_runner, 'group_has_live_members', return_value=False),
                                              patch.object(app_runner, 'linux_processes', return_value=iter(())),
                                              patch.object(app_runner, 'scan_runner_processes', return_value=[]),
                                              patch.object(app_runner, 'app_exit_status', return_value=None)):
                                            with self.assertRaises(SystemExit) as exited:
                                                with app_runner.termination_cleanup() as termination:
                                                    try:
                                                        auto_fast_full.run_ui(Path('/tmp/app'), Path(directory), 49152,
                                                                              time.monotonic() + 1, termination, TEST_RUN_TOKEN)
                                                    finally:
                                                        auto_fast_full.remove_container(name, 100)
                                                        auto_fast_full.audit_container(name, 100)
                                                        calls.append('audit finished')
        self.assertEqual(exited.exception.code, app_runner.SIGNAL_EXIT_BASE + signal.SIGTERM)
        self.assertEqual(calls, [signal.SIGTERM, 'wait entered', 'audit finished'])
        self.assertEqual([call.args[0][:2] for call in command.call_args_list],
                         [['docker', 'rm'], ['docker', 'ps']])
        connection.close.assert_called_once()

    def test_sigint_sigterm_and_sighup_during_app_launch_stop_started_process(self):
        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            with self.subTest(signum=signum), tempfile.TemporaryDirectory() as directory:
                bridge, connection, driver = self.fake_bridge()
                process = Mock(pid=42)

                def launch(*args, **kwargs):
                    signal.getsignal(signum)(signum, None)
                    return process

                with patch.object(auto_fast_full.auto_scale_ui, 'load_bridge', return_value=bridge):
                    with patch.object(auto_fast_full.auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
                        with patch.object(auto_fast_full.subprocess, 'Popen', side_effect=launch):
                            with patch.object(app_runner, 'stop_app') as stop:
                                with self.assertRaises(SystemExit) as exited:
                                    with app_runner.termination_cleanup() as termination:
                                        auto_fast_full.run_ui(Path('/tmp/app'), Path(directory), 49152,
                                                              time.monotonic() + 1, termination, TEST_RUN_TOKEN)
                self.assertEqual(exited.exception.code, app_runner.SIGNAL_EXIT_BASE + signum)
                stop.assert_called_once_with(process, process.pid, TEST_RUN_TOKEN)
                connection.close.assert_not_called()

    def test_stop_app_accepts_group_exit_before_final_kill(self):
        process = Mock(pid=42)
        with patch.object(auto_fast_full.sys, 'platform', 'linux'):
            with patch.object(auto_fast_full.os, 'killpg') as killpg:
                with patch.object(app_runner, 'group_has_live_members', return_value=False):
                    with (patch.object(app_runner, 'linux_processes', return_value=iter(())),
                          patch.object(app_runner, 'scan_runner_processes', return_value=[])):
                        with patch.object(app_runner, 'app_exit_status', return_value=None):
                            app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        process.wait.assert_called_once_with(timeout=app_runner.SHUTDOWN_SECONDS)
        self.assertEqual([call.args[1] for call in killpg.call_args_list],
                         [signal.SIGTERM])

    def test_mac_stop_app_kills_owned_group_after_parent_exits(self):
        process = Mock(pid=42)
        with patch.object(auto_fast_full.sys, 'platform', 'darwin'):
            with patch.object(app_runner, 'SHUTDOWN_SECONDS', 0):
                with patch.object(auto_fast_full.os, 'killpg') as killpg:
                    with patch.object(auto_fast_full.os, 'kill') as kill:
                        with patch.object(app_runner, 'group_has_live_members', side_effect=[True, False]):
                            with patch.object(app_runner, 'scan_runner_processes', return_value=[]):
                                with patch.object(app_runner, 'app_exit_status', return_value=0):
                                    app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        self.assertEqual([call.args for call in killpg.call_args_list],
                         [(42, signal.SIGTERM), (42, signal.SIGKILL)])
        process.terminate.assert_not_called()
        process.kill.assert_not_called()
        process.wait.assert_called_once_with(timeout=0)
        kill.assert_not_called()

    def test_stop_app_rejects_group_surviving_sigkill_without_inherited_token(self):
        process = Mock(pid=42)
        with patch.object(app_runner, 'SHUTDOWN_SECONDS', 0):
            with patch.object(app_runner.os, 'killpg') as killpg:
                with patch.object(app_runner, 'group_has_live_members', return_value=True):
                    with patch.object(app_runner, 'scan_runner_processes', return_value=[]) as scan:
                        with self.assertRaises(app_runner.HostProcessOrphans) as caught:
                            with patch.object(app_runner, 'app_exit_status', return_value=None):
                                app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        self.assertEqual([call.args for call in killpg.call_args_list],
                         [(42, signal.SIGTERM), (42, signal.SIGKILL)])
        self.assertEqual([entry.args for entry in scan.call_args_list],
                         [(TEST_RUN_TOKEN,)] * (2 if sys.platform.startswith('linux') else 1))
        self.assertEqual(caught.exception.group, 42)
        self.assertEqual(caught.exception.processes, ())
        process.wait.assert_not_called()

    def test_stop_app_rejects_group_not_owned_by_app_leader(self):
        process = Mock(pid=99)
        with patch.object(auto_fast_full.os, 'killpg') as killpg:
            with self.assertRaises(ValueError):
                app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        killpg.assert_not_called()

    def test_stop_app_audits_descendants_if_parent_wait_fails(self):
        process = Mock(pid=42)
        process.wait.side_effect = subprocess.TimeoutExpired('app', app_runner.SHUTDOWN_SECONDS)
        with patch.object(app_runner.os, 'killpg'):
            with patch.object(app_runner, 'group_has_live_members', return_value=False):
                with patch.object(app_runner, 'audit_host_processes') as audit:
                    with self.assertRaises(subprocess.TimeoutExpired):
                        with patch.object(app_runner, 'app_exit_status', return_value=None):
                            app_runner.stop_app(process, 42, TEST_RUN_TOKEN)
        audit.assert_called_once_with(TEST_RUN_TOKEN, None)

    def test_stop_app_terminates_owned_child_after_parent_exits(self):
        token = 'a' * (2 * app_runner.RUN_TOKEN_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            ready = Path(directory) / 'child-ready'
            exited = Path(directory) / 'child-exited'
            child_code = (f'import signal\nfrom pathlib import Path\n'
                          f'def stop(*_):\n    Path({str(exited)!r}).touch()\n    raise SystemExit\n'
                          f'signal.signal(signal.SIGTERM, stop)\n'
                          f'Path({str(ready)!r}).touch()\n'
                          f'signal.pause()\n')
            parent_code = (f'import subprocess, sys, time\nfrom pathlib import Path\n'
                           f'subprocess.Popen([sys.executable, "-c", {child_code!r}])\n'
                           f'while not Path({str(ready)!r}).exists():\n'
                           f'    time.sleep({SIGNAL_TEST_POLL_SECONDS})\n')
            environment = dict(os.environ, **{app_runner.RUN_TOKEN_ENV: token})
            process = subprocess.Popen([sys.executable, '-c', parent_code], env=environment,
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                       start_new_session=True)
            pgid = process.pid
            try:
                deadline = time.monotonic() + SIGNAL_TEST_TIMEOUT_SECONDS
                while app_runner.app_exit_status(process) is None and time.monotonic() < deadline:
                    time.sleep(SIGNAL_TEST_POLL_SECONDS)
                self.assertTrue(ready.exists())
                self.assertIsNone(process.returncode)
                with patch.object(app_runner, 'SHUTDOWN_SECONDS', CHILD_SHUTDOWN_TEST_SECONDS):
                    with patch.object(app_runner, 'group_has_live_members', side_effect=lambda _: not exited.exists()):
                        with patch.object(app_runner, 'scan_runner_processes', return_value=[]):
                            app_runner.stop_app(process, pgid, token)
                self.assertTrue(exited.exists())
                self.assertIsNotNone(process.returncode)
            finally:
                try:
                    os.killpg(pgid, signal.SIGKILL)
                except ProcessLookupError:
                    pass

    def test_sigterm_stops_started_app(self):
        with tempfile.TemporaryDirectory() as directory:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
                listener.bind(('127.0.0.1', 0))
                port = listener.getsockname()[1]
            bridge = SimpleNamespace(HOST='127.0.0.1', PORT=port)
            process = Mock(pid=42)
            connection = Mock()
            driver = Mock()
            driver.request.side_effect = lambda *args, **kwargs: signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
            with patch.object(auto_fast_full.auto_scale_ui, 'load_bridge', return_value=bridge):
                with patch.object(auto_fast_full.auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
                    with patch.object(auto_fast_full.subprocess, 'Popen', return_value=process):
                        with patch.object(auto_fast_full, 'wait_for_bridge', return_value=(connection, driver)):
                            with patch.object(app_runner, 'stop_app') as stop:
                                with self.assertRaises(SystemExit):
                                    with app_runner.termination_cleanup() as termination:
                                        auto_fast_full.run_ui(Path('/tmp/app'), Path(directory), 49152,
                                                              time.monotonic() + 1, termination, TEST_RUN_TOKEN)
            connection.close.assert_called_once()
            stop.assert_called_once_with(process, process.pid, TEST_RUN_TOKEN)

    def test_fast_container_audit_rejects_orphan(self):
        name = 'gitvane-e2e-012345abcdef'
        with patch.object(auto_fast_full, 'command', return_value=SimpleNamespace(stdout=name, returncode=0)):
            self.assertEqual(auto_fast_full.audit_container(name, 100), [name])

    def test_fast_ui_checks_ipc_and_both_visible_repositories(self):
        entries = [{'name': name, 'isGitRepository': True} for name in auto_fast.EXPECTED_FIXTURES]
        result = {
            'kind': 'complete',
            'selected': ['small', 'medium'],
            'listing': {'path': auto_fast_full.GUEST_FIXTURE_ROOT, 'entries': entries},
        }
        driver = Mock()
        driver.request.side_effect = [{'ready': True}, {'kind': 'pending'}, result]
        connection = Mock()
        process = Mock(pid=42)
        with tempfile.TemporaryDirectory() as directory:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
                listener.bind(('127.0.0.1', 0))
                port = listener.getsockname()[1]
            bridge = SimpleNamespace(HOST='127.0.0.1', PORT=port)
            with (
                patch.dict(os.environ, {'GITVANE_E2E_REPOSITORY_PATH': '/tmp/injected'}),
                patch.object(auto_fast_full.auto_scale_ui, 'load_bridge', return_value=bridge),
                patch.object(auto_fast_full.auto_scale_ui, 'rotate_private_token', return_value='a' * 64),
                patch.object(auto_fast_full.subprocess, 'Popen', return_value=process) as launch,
                patch.object(auto_fast_full, 'wait_for_bridge', return_value=(connection, driver)),
                patch.object(app_runner, 'stop_app') as stop,
            ):
                deadline = time.monotonic() + 1
                observed = auto_fast_full.run_ui(Path('/tmp/app'), Path(directory), 49152,
                                                 deadline, app_runner.Termination(), TEST_RUN_TOKEN)
        self.assertEqual(Path(launch.call_args.kwargs['env']['PATH'].split(os.pathsep)[0]).name, 'bin')
        self.assertNotIn('GITVANE_E2E_REPOSITORY_PATH', launch.call_args.kwargs['env'])
        self.assertEqual(observed, result)
        self.assertEqual(driver.request.call_count, 3)
        self.assertEqual([call.kwargs['deadline'] for call in driver.request.call_args_list],
                         [deadline] * 3)
        self.assertIn('auto_fast_browser.js', str(auto_fast_full.BROWSER_PROBE))
        self.assertIn('gitvaneFastProbe.start', driver.request.call_args_list[1].args[1]['script'])
        connection.close.assert_called_once()
        stop.assert_called_once_with(process, process.pid, TEST_RUN_TOKEN)


if sys.platform == 'darwin':
    del AutoFastTests.test_linux_stop_app_reaps_detached_descendant_before_audit
else:
    del AutoFastTests.test_mac_runner_terminates_detached_child_outside_owned_group


if __name__ == '__main__':
    unittest.main()
