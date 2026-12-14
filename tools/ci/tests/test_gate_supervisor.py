import importlib.util
from contextlib import redirect_stderr, redirect_stdout
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock
import subprocess
import signal
import os
import tarfile
import time
import shutil
import threading
from types import SimpleNamespace
from process_bounds import PROCESS_START_SECONDS, ceiling, outlasting


SOURCE = Path(__file__).resolve().parents[1] / 'gate.py'
CANONICAL_COMMAND = ['dagger', 'call', '--progress', 'plain', '-m', 'ci',
                     'verify', '--source=.', '--run-id=']
PROBE_CAP_SECONDS = 0.2
WRAPPED_PROBE_SILENCE_SECONDS = 1
PIPE_SILENCE_SECONDS = 30
KILL_SILENCE_SECONDS = 1
HANG_SILENCE_SECONDS = 0.25
PROBE_SILENCE_SECONDS = 0.2
LAUNCH_SILENCE_SECONDS = 3
DRAIN_PROBE_SECONDS = 1
DRAIN_SILENCE_SECONDS = ceiling(DRAIN_PROBE_SECONDS)
RESOLVER_SILENCE_SECONDS = 0.25
ARCHIVE_PREPARATION_SECONDS = 10.0
ARCHIVE_POLL_SECONDS = 0.01
STALLED_COPY_GUARD_SECONDS = 30
ARCHIVE_ALARM_SECONDS = 0.25
CHILD_READY_POLL_SECONDS = 0.01
DETACHED_STOP_SECONDS = 8
GROUP_REAP_SECONDS = 10
SPEC = importlib.util.spec_from_file_location('gate', SOURCE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class Arguments:
    def __init__(self, **values):
        self.__dict__.update(values)


class GateSupervisorTests(unittest.TestCase):
    def started_when(self, ready, started):
        start_child = gate.start_child

        def ready_child(command, **options):
            process = start_child(command, **options)
            deadline = time.monotonic() + PROCESS_START_SECONDS
            while not ready(process) and time.monotonic() < deadline:
                time.sleep(CHILD_READY_POLL_SECONDS)
            started.append(time.monotonic())
            return process

        return mock.patch.object(gate, 'start_child', ready_child)

    def test_linux_group_alive_requires_a_live_member(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            zombie = root / '42'
            live = root / '43'
            other = root / '44'
            zombie.mkdir()
            live.mkdir()
            other.mkdir()
            (zombie / 'stat').write_bytes(b'42 (fixture) Z 1 1234 0\n')
            (live / 'stat').write_bytes(b'43 (fixture) S 1 1234 0\n')
            (other / 'stat').write_bytes(b'44 (fixture) S 1 5678 0\n')
            self.assertEqual(len(list(root.iterdir())), 3)
            with mock.patch.object(gate.sys, 'platform', 'linux'):
                with mock.patch.object(gate, 'LINUX_PROC', root):
                    with mock.patch.object(gate.os, 'killpg'):
                        self.assertTrue(gate.group_alive(1234))
                        (live / 'stat').write_bytes(b'43 (fixture) Z 1 1234 0\n')
                        self.assertFalse(gate.group_alive(1234))
                with mock.patch.object(gate, 'LINUX_PROC', root / 'missing'):
                    with mock.patch.object(gate.os, 'killpg'):
                        self.assertTrue(gate.group_alive(1234))

    def linux_group_alive(self, root, pgid):
        with mock.patch.object(gate.sys, 'platform', 'linux'):
            with mock.patch.object(gate, 'LINUX_PROC', root):
                with mock.patch.object(gate.os, 'killpg', side_effect=[None, ProcessLookupError]):
                    return gate.group_alive(pgid)

    def test_linux_group_alive_handles_comm_with_spaces_and_parentheses(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            member = root / '42'
            member.mkdir()
            (member / 'stat').write_bytes(b'42 (a) b (c) d) Z 1 1234 0\n')
            self.assertEqual(len(list(root.iterdir())), 1)
            self.assertEqual(gate.linux_member(member), (1234, b'Z'))
            self.assertFalse(self.linux_group_alive(root, 1234))
            (member / 'stat').write_bytes(b'42 (a) b (c) d) S 1 1234 0\n')
            self.assertTrue(self.linux_group_alive(root, 1234))

    def test_linux_group_alive_skips_a_pid_that_vanishes_during_scan(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            vanished = root / '41'
            vanished.mkdir()
            zombie = root / '42'
            zombie.mkdir()
            (zombie / 'stat').write_bytes(b'42 (fixture) Z 1 1234 0\n')
            self.assertEqual(len([entry for entry in root.iterdir() if entry.name.isdecimal()]), 2)
            read_bytes = Path.read_bytes

            def read_and_vanish(path):
                if path == vanished / 'stat':
                    vanished.rmdir()
                    raise ProcessLookupError()
                return read_bytes(path)

            with mock.patch.object(Path, 'read_bytes', autospec=True,
                                   side_effect=read_and_vanish):
                self.assertFalse(self.linux_group_alive(root, 1234))
            self.assertFalse(vanished.exists())

    def test_linux_group_alive_keeps_lock_for_unreadable_or_malformed_stat(self):
        for stat in (None, b'43 (fixture) Z 1\n',
                     b'43 (fixture) Z 1 notanumber 0\n',
                     b'garbage) Z 1 1234 0\n',
                     b'44 (fixture) Z 1 1234 0\n',
                     b'43 (fixture) Z nope 1234 0\n',
                     b'43 (fixture) Z 1 1234 nope\n',
                     b'43 (fixture) ZZ 1 1234 0\n'):
            with self.subTest(stat=stat), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                proc = root / 'proc'
                proc.mkdir()
                zombie = proc / '42'
                zombie.mkdir()
                (zombie / 'stat').write_bytes(b'42 (fixture) Z 1 1234 0\n')
                unknown = proc / '43'
                unknown.mkdir()
                if stat is None:
                    (unknown / 'stat').mkdir()
                else:
                    (unknown / 'stat').write_bytes(stat)
                self.assertEqual(len([entry for entry in proc.iterdir()
                                      if entry.name.isdecimal()]), 2)
                self.assertIs(gate.linux_member(unknown), gate.UNKNOWN_LINUX_MEMBER)
                self.assertTrue(self.linux_group_alive(proc, 1234))
                lock = root / 'gate.lock'
                lock.mkdir()
                gate.owner(Arguments(lock=lock, pid=4321, token='first'))
                gate.record_group(lock, 'first', 1234)
                with mock.patch.object(gate, 'alive', return_value=False):
                    with mock.patch.object(gate.sys, 'platform', 'linux'):
                        with mock.patch.object(gate, 'LINUX_PROC', proc):
                            with mock.patch.object(gate.os, 'killpg'):
                                self.assertEqual(gate.stale(Arguments(lock=lock)), 1)
                self.assertTrue(lock.exists())

    def test_linux_group_alive_with_no_listed_member_defers_to_the_probe(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with mock.patch.object(gate.sys, 'platform', 'linux'):
                with mock.patch.object(gate, 'LINUX_PROC', root):
                    with mock.patch.object(gate.os, 'killpg', side_effect=[None, None]):
                        self.assertTrue(gate.group_alive(1234))
                    with mock.patch.object(gate.os, 'killpg', side_effect=[None, ProcessLookupError]):
                        self.assertFalse(gate.group_alive(1234))

    def test_zombie_only_group_releases_stale_lock_and_live_group_keeps_it(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            proc = root / 'proc'
            proc.mkdir()
            member = proc / '42'
            member.mkdir()
            lock = root / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='first'))
            gate.record_group(lock, 'first', 1234)
            with mock.patch.object(gate, 'alive', return_value=False):
                with mock.patch.object(gate.sys, 'platform', 'linux'):
                    with mock.patch.object(gate, 'LINUX_PROC', proc):
                        with mock.patch.object(gate.os, 'killpg'):
                            (member / 'stat').write_bytes(b'42 (fixture) S 1 1234 0\n')
                            self.assertEqual(gate.stale(Arguments(lock=lock)), 1)
                            self.assertTrue(lock.exists())
                            (member / 'stat').write_bytes(b'42 (fixture) Z 1 1234 0\n')
                            self.assertEqual(gate.stale(Arguments(lock=lock)), 0)
            self.assertFalse(lock.exists())

    def test_explicit_engine_and_empty_docker_host_use_local_docker(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / '.env.dagger').write_text('DOCKER_HOST=ssh://file-host\n')
            args = Arguments(action='lane', engine='docker-image://fixture', docker_host='')
            shell = mock.Mock(returncode=0, stdout=b'KEY=value\0')
            with mock.patch.object(gate, 'ROOT', root):
                with mock.patch.dict(os.environ, {}, clear=True):
                    with mock.patch.object(gate, 'dagger_variable',
                                           return_value='ssh://file-host') as setting:
                        with mock.patch.object(gate, 'engine_check', return_value=None) as check:
                            with mock.patch.object(gate, 'probe_command', return_value=shell):
                                result = gate.managed_environment(args)
            setting.assert_not_called()
            self.assertEqual(result, {'KEY': 'value'})
            self.assertEqual(check.call_args.args[:2], (args.engine, ''))
            self.assertNotIn('DOCKER_HOST', check.call_args.args[2])

    def test_missing_engine_uses_env_file_docker_host(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / '.env.dagger').write_text('DOCKER_HOST=ssh://file-host\n')
            args = Arguments(engine='', docker_host='')
            values = {'_EXPERIMENTAL_DAGGER_RUNNER_HOST': 'docker-container://fixture',
                      'DOCKER_HOST': 'ssh://file-host'}
            with mock.patch.object(gate, 'ROOT', root):
                with mock.patch.dict(os.environ, {}, clear=True):
                    with mock.patch.object(gate, 'dagger_variable', side_effect=values.__getitem__) as setting:
                        engine, docker_host = gate.routed_engine(args)
            self.assertEqual((engine, docker_host),
                             ('docker-container://fixture', 'ssh://file-host'))
            self.assertEqual(setting.call_args_list,
                             [mock.call('_EXPERIMENTAL_DAGGER_RUNNER_HOST'),
                              mock.call('DOCKER_HOST')])

    def test_explicit_empty_docker_host_ignores_process_docker_host(self):
        args = Arguments(engine='docker-image://fixture', docker_host='')
        with mock.patch.dict(os.environ, {'DOCKER_HOST': 'ssh://shell-host'}, clear=True):
            with mock.patch.object(gate, 'dagger_variable') as setting:
                self.assertEqual(gate.routed_engine(args), (args.engine, ''))
        setting.assert_not_called()

    def assert_group_stopped(self, pid):
        deadline = time.monotonic() + GROUP_REAP_SECONDS
        while gate.group_alive(pid) and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertFalse(gate.group_alive(pid))

    def term_resistant_git(self, root):
        pid = root / 'git.pid'
        child = root / 'git'
        child.write_text(
            f'#!{sys.executable}\n'
            'import os,pathlib,signal,time\n'
            'signal.signal(signal.SIGTERM, signal.SIG_IGN)\n'
            f'pid=pathlib.Path({str(pid)!r})\n'
            'ready=pid.with_suffix(".ready")\n'
            'ready.write_text(str(os.getpid()))\n'
            'ready.replace(pid)\n'
            'while True: time.sleep(1)\n')
        child.chmod(0o755)
        return pid

    def test_stop_bounds_wait_after_sigkill(self):
        group = mock.Mock(pid=12345)
        group.wait.side_effect = subprocess.TimeoutExpired(['fixture'], gate.STOP_SECONDS)
        with mock.patch.object(gate.os, 'killpg') as kill:
            with self.assertRaisesRegex(gate.GateSilenceTimeout,
                                        'remained hung after SIGKILL'):
                gate.stop(group)
        self.assertEqual(group.wait.call_count, 2)
        self.assertEqual(group.wait.call_args_list,
                         [mock.call(timeout=gate.STOP_SECONDS)] * 2)
        self.assertEqual(kill.call_count, 2)

    def test_stop_allows_descendant_reaping_after_red_verdict(self):
        group = mock.Mock(pid=12345)
        group.wait.side_effect = [subprocess.TimeoutExpired(['fixture'],
                                                            gate.POST_VERDICT_TERM_SECONDS), 0]
        with mock.patch.object(gate.os, 'killpg') as kill:
            gate.stop(group, deadline=time.monotonic() - 1, red_written=True)
        self.assertEqual(kill.call_args_list,
                         [mock.call(group.pid, signal.SIGTERM),
                          mock.call(group.pid, signal.SIGKILL)])
        self.assertEqual(group.wait.call_args_list,
                         [mock.call(timeout=gate.POST_VERDICT_TERM_SECONDS),
                          mock.call(timeout=gate.STOP_SECONDS)])

    def test_stop_timeout_reports_stalled_lane(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(action='run', log=root / 'gate.log',
                             raw=root / 'gate.raw.log', silence_seconds=0.2,
                             stream=False, managed=False,
                             command=[sys.executable, '-c',
                                      'import time; time.sleep(30)'])
            def hung_stop(group, **_kwargs):
                os.killpg(group.pid, signal.SIGKILL)
                group.wait(timeout=gate.STOP_SECONDS)
                raise gate.GateSilenceTimeout('Gate command remained hung after SIGKILL')
            with tempfile.TemporaryFile(mode='w+') as errors:
                with mock.patch.object(gate, 'stop', side_effect=hung_stop):
                    with redirect_stderr(errors):
                        self.assertEqual(gate.run(args), 1)
                errors.seek(0)
                diagnostic = errors.read()
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertIn('Gate command remained hung after SIGKILL', diagnostic)

    def test_failed_command_with_open_pipe_marks_red_promptly(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            parent = ('import subprocess,sys; '
                      f'subprocess.Popen([sys.executable,"-c","import time; '
                      f'time.sleep({ceiling(PIPE_SILENCE_SECONDS)})"]); '
                      'sys.exit(2)')
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=PIPE_SILENCE_SECONDS, stream=False,
                             command=[sys.executable, '-c', parent])
            started = time.monotonic()
            self.assertEqual(gate.run(args), 2)
            self.assertLess(time.monotonic() - started, args.silence_seconds)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assert_group_stopped(args.process_pid)

    def test_hanging_docker_probe_respects_silence_bound(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            docker = root / 'docker'
            docker.write_text(f'#!/bin/sh\nexec sleep {outlasting(HANG_SILENCE_SECONDS)}\n')
            docker.chmod(0o755)
            args = Arguments(action='run', log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=HANG_SILENCE_SECONDS, stream=False, managed=True,
                             engine='docker-image://fixture', docker_host='',
                             command=[sys.executable, '-c', 'print("started")'])
            environment = {'PATH': str(root) + os.pathsep + os.environ['PATH'],
                           'GATE_PROBE_SECONDS': str(outlasting(HANG_SILENCE_SECONDS))}
            with mock.patch.dict(os.environ, environment):
                with mock.patch.object(gate, 'hook_index_check', return_value=None):
                    with mock.patch.object(gate, 'nix_check', return_value=None):
                        with mock.patch.object(gate, 'dagger_variable', return_value=''):
                            started = time.monotonic()
                            self.assertEqual(gate.run(args), 1)
                            elapsed = time.monotonic() - started
            self.assertLess(elapsed, ceiling(args.silence_seconds))
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.raw.read_bytes())

    def test_probe_timeout_excludes_process_launch_time(self):
        now = [0]
        process = mock.Mock(returncode=0, stdout=None, stderr=None)
        process.communicate.return_value = (b'output', b'')

        def launch(*_args, **_kwargs):
            now[0] = 5
            return process

        token = gate.SILENCE_DEADLINE.set(10)
        try:
            with mock.patch.dict(os.environ, {'GATE_PROBE_SECONDS': '20'}):
                with mock.patch.object(gate.time, 'monotonic', side_effect=lambda: now[0]):
                    with mock.patch.object(gate, 'start_child', side_effect=launch):
                        result = gate.probe_command(['fixture'])
        finally:
            gate.SILENCE_DEADLINE.reset(token)
        self.assertEqual(result.stdout, b'output')
        process.communicate.assert_called_once_with(timeout=5)

    def test_term_ignoring_docker_probe_writes_red_before_kill(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            pid = root / 'docker.pid'
            docker = root / 'docker'
            docker.write_text(
                '#!/bin/sh\n'
                f'echo $$ > {pid}\n'
                "trap '' TERM\n"
                f'sleep {outlasting(LAUNCH_SILENCE_SECONDS)}\n')
            docker.chmod(0o755)
            args = Arguments(action='run', log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=LAUNCH_SILENCE_SECONDS, stream=False, managed=True,
                             engine='docker-image://fixture', docker_host='',
                             command=[sys.executable, '-c', 'print("started")'])
            environment = {'PATH': str(root) + os.pathsep + os.environ['PATH'],
                           'GATE_PROBE_SECONDS': str(outlasting(LAUNCH_SILENCE_SECONDS))}
            killed_after_red = []
            signals = []
            killpg = os.killpg

            def observe_killpg(group, signum):
                signals.append(signum)
                if signum == signal.SIGKILL:
                    killed_after_red.append(args.log.read_text().splitlines()[0] == gate.RED)
                killpg(group, signum)

            with mock.patch.dict(os.environ, environment):
                with mock.patch.object(gate, 'hook_index_check', return_value=None):
                    with mock.patch.object(gate, 'nix_check', return_value=None):
                        with mock.patch.object(gate, 'dagger_variable', return_value=''):
                            with mock.patch.object(gate.os, 'killpg', side_effect=observe_killpg):
                                started = time.monotonic()
                                self.assertEqual(gate.run(args), 1)
                                elapsed = time.monotonic() - started
            self.assertLess(elapsed, ceiling(args.silence_seconds))
            self.assertTrue(pid.exists())
            self.assertEqual(killed_after_red, [True])
            self.assertEqual(signals, [signal.SIGKILL])
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assert_group_stopped(int(pid.read_text()))
            self.assertFalse(args.raw.read_bytes())

    def test_stalled_tcp_resolution_marks_red_within_silence_bound(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(action='run', log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=RESOLVER_SILENCE_SECONDS, stream=False, managed=True,
                             engine='tcp://fixture.invalid:1234', docker_host='',
                             command=[sys.executable, '-c', 'print("started")'])
            entered = threading.Event()
            release = threading.Event()

            def stalled_resolver(*_args):
                entered.set()
                release.wait(outlasting(RESOLVER_SILENCE_SECONDS))
                raise OSError('resolver stalled')

            try:
                with mock.patch.object(gate, 'hook_index_check', return_value=None):
                    with mock.patch.object(gate, 'nix_check', return_value=None):
                        with mock.patch.object(gate, 'dagger_variable', return_value=''):
                            with mock.patch.object(gate.socket, 'create_connection',
                                                   side_effect=stalled_resolver):
                                with mock.patch.object(gate, 'start_child') as child:
                                    started = time.monotonic()
                                    self.assertEqual(gate.run(args), 1)
                                    elapsed = time.monotonic() - started
                                    child.assert_not_called()
            finally:
                release.set()
            self.assertTrue(entered.is_set())
            self.assertLess(elapsed, ceiling(args.silence_seconds))
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertIn('engine resolution', args.log.read_text())
            self.assertFalse(args.raw.read_bytes())

    def test_precommand_times_out_and_emits_failure_sentinel(self):
        with tempfile.TemporaryDirectory() as temporary:
            command = [sys.executable, '-c',
                       f'import time; time.sleep({outlasting(PROBE_CAP_SECONDS)})']
            args = Arguments(command=command, label='git-path', sentinel='__INVALID_GIT_PATH__',
                             silence_seconds=outlasting(PROBE_CAP_SECONDS))
            output = io.StringIO()
            errors = io.StringIO()
            with mock.patch.object(gate, 'PROBE_DEFAULT_SECONDS', PROBE_CAP_SECONDS):
                with mock.patch.dict(os.environ, {'GATE_PROBE_SECONDS': str(PROBE_CAP_SECONDS)}):
                    started = time.monotonic()
                    with redirect_stdout(output), redirect_stderr(errors):
                        self.assertEqual(gate.precommand(args), 1)
                    self.assertLess(time.monotonic() - started,
                                    ceiling(PROBE_CAP_SECONDS))
            self.assertEqual(output.getvalue().strip(), args.sentinel)
            self.assertIn('gate-precommand: git-path failed', errors.getvalue())

    def test_precommand_caps_probe_at_silence_bound(self):
        command = [sys.executable, '-c',
                   f'import time; time.sleep({outlasting(PROBE_SILENCE_SECONDS)})']
        args = Arguments(command=command, label='git-path', sentinel='__INVALID_GIT_PATH__',
                         silence_seconds=PROBE_SILENCE_SECONDS)
        output = io.StringIO()
        errors = io.StringIO()
        with mock.patch.dict(os.environ, {'GATE_PROBE_SECONDS': str(outlasting(PROBE_SILENCE_SECONDS))}):
            started = time.monotonic()
            with redirect_stdout(output), redirect_stderr(errors):
                self.assertEqual(gate.precommand(args), 1)
            elapsed = time.monotonic() - started
        self.assertLess(elapsed, ceiling(args.silence_seconds))
        self.assertEqual(output.getvalue().strip(), args.sentinel)
        self.assertIn('Gate silence bound expired', errors.getvalue())
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        invocations = [line for line in make.splitlines() if 'gate.py precommand' in line]
        self.assertEqual(len(invocations), 11)
        for invocation in invocations:
            self.assertTrue('--silence-seconds "$${GATE_SILENCE_SECONDS}"' in invocation
                            or '--silence-seconds $(call shell-quote,$(parse-silence))' in invocation)

    def test_standalone_macos_sdk_probe_stops_hanging_xcrun(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        sdk_lines = [line for line in make.splitlines() if 'xcrun --sdk macosx --show-sdk-path' in line]
        self.assertEqual(len(sdk_lines), 6)
        for line in sdk_lines:
            self.assertIn('gate.py precommand --label macos-sdk', line)
            self.assertIn('--silence-seconds "$${GATE_SILENCE_SECONDS}"', line)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            xcrun = root / 'xcrun'
            pid = root / 'xcrun.pid'
            xcrun.write_text(f'#!/bin/sh\nprintf "%s" "$$" > "{pid}"\nsleep {outlasting(WRAPPED_PROBE_SILENCE_SECONDS)}\n')
            xcrun.chmod(0o700)
            environment = {**os.environ, 'PATH': str(root) + os.pathsep + os.environ['PATH'],
                           'GATE_PROBE_SECONDS': str(outlasting(WRAPPED_PROBE_SILENCE_SECONDS))}
            started = time.monotonic()
            result = subprocess.run(
                [sys.executable, str(SOURCE), 'precommand', '--label', 'macos-sdk',
                 '--silence-seconds', str(WRAPPED_PROBE_SILENCE_SECONDS), '--', 'xcrun', '--sdk', 'macosx',
                 '--show-sdk-path'],
                cwd=SOURCE.parents[2], env=environment, capture_output=True, text=True,
                timeout=PROCESS_START_SECONDS, check=False)
            elapsed = time.monotonic() - started
            self.assertEqual(result.returncode, 1)
            self.assertLess(elapsed, ceiling(WRAPPED_PROBE_SILENCE_SECONDS))
            self.assertTrue(pid.exists())
            self.assertFalse(gate.alive(int(pid.read_text())))
            self.assertIn('gate-precommand: macos-sdk failed', result.stderr)
            self.assertIn('Gate silence bound expired', result.stderr)
            spec = importlib.util.spec_from_file_location(
                'gate_summary', SOURCE.parent / 'gate_summary.py')
            classifier = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(classifier)
            self.assertEqual(classifier.classify_failure(result.stderr)['failure_class'],
                             'gate_unavailable')

    def test_probe_drain_closes_pipe_held_by_detached_descendant(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            pid = root / 'descendant.pid'
            helper = (
                'import pathlib,subprocess,sys\n'
                'child=subprocess.Popen([sys.executable,"-c",'
                f'"import time; time.sleep({outlasting(DRAIN_SILENCE_SECONDS)})"],'
                'start_new_session=True)\n'
                'pathlib.Path(sys.argv[1]).write_text(str(child.pid))\n'
            )
            args = Arguments(action='run', log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=DRAIN_SILENCE_SECONDS, stream=False, managed=True,
                             command=[sys.executable, '-c', 'print("started")'])
            def preflight(_args):
                gate.probe_command([sys.executable, '-c', helper, str(pid)])
            try:
                with mock.patch.dict(os.environ, {'GATE_PROBE_SECONDS': str(DRAIN_PROBE_SECONDS)}):
                    with mock.patch.object(gate, 'managed_environment', side_effect=preflight), \
                            self.started_when(lambda _process: pid.exists() and pid.read_text(), []):
                        started = time.monotonic()
                        self.assertEqual(gate.run(args), 1)
                        elapsed = time.monotonic() - started
                self.assertLess(elapsed, ceiling(args.silence_seconds))
                self.assertTrue(pid.exists())
                verdict = args.log.read_text()
                self.assertEqual(verdict.splitlines()[0], gate.RED)
                self.assertIn('Gate command could not start', verdict)
                spec = importlib.util.spec_from_file_location(
                    'gate_summary', SOURCE.parent / 'gate_summary.py')
                classifier = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(classifier)
                self.assertEqual(classifier.classify_failure(verdict)['failure_class'],
                                 'gate_unavailable')
            finally:
                if pid.exists():
                    try:
                        os.kill(int(pid.read_text()), signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_both_gate_targets_use_managed_supervisor(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        targets = {}
        for name in ('verify-fast', 'verify'):
            marker = f'\n{name}:\n'
            self.assertIn(marker, make)
            targets[name] = make.split(marker, 1)[1].split('\n\n', 1)[0]
        self.assertEqual(len(targets), 2)
        for name, recipe in targets.items():
            action = 'run' if name == 'verify-fast' else 'verify'
            self.assertIn(f'gate.py {action}', recipe)
            self.assertIn('--managed', recipe)
            self.assertIn('$(GATE_DAGGER_RUN) verify', recipe)
        self.assertIn('--stamp "$(GATE_SHA)"', targets['verify'])
        self.assertIn('locked-shell --lock "$(GATE_LOCK)"', make)
        self.assertNotIn('git rev-parse HEAD > .gate.sha', targets['verify'])

    def test_both_gate_targets_use_preflight_and_supervisor(self):
        actions = ('run', 'verify')
        self.assertEqual(len(actions), 2)
        for action in actions:
            with self.subTest(action=action):
                args = Arguments(action=action, engine='tcp://fixture.invalid:1234',
                                 docker_host='')
                shell = mock.Mock(returncode=0, stdout=b'KEY=value\0')
                with mock.patch.object(gate, 'routed_engine', return_value=(args.engine, '')):
                    with mock.patch.object(gate, 'hook_index_check', return_value=None) as hooks:
                        with mock.patch.object(gate, 'nix_check', return_value=None) as nix:
                            with mock.patch.object(gate, 'engine_check', return_value=None) as engine:
                                with mock.patch.object(gate, 'probe_command', return_value=shell) as probe:
                                    environment = gate.managed_environment(args)
                hooks.assert_called_once()
                nix.assert_called_once()
                engine.assert_called_once()
                probe.assert_called_once()
                self.assertEqual(environment['KEY'], 'value')

    def test_verify_fast_preserves_green_evidence_and_streams_output(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        fast = make.split('\nverify-fast:\n', 1)[1].split('\n\n', 1)[0]
        self.assertNotIn('rm -f .gate.log .gate.sha', fast)
        self.assertIn('gate.py run --managed', fast)
        self.assertIn('GATE_SILENCE_DEFAULT_SECONDS := 1000', make)
        self.assertIn('GATE_SILENCE_SECONDS ?= $(GATE_SILENCE_DEFAULT_SECONDS)', make)
        self.assertIn('DAGGER_CALL := dagger call --progress plain', make)
        self.assertIn('DAGGER_RUN := python3 $(GATE_SCRIPT) lane --managed', make)
        self.assertIn('rm -f "$(GATE_RAW_LOG).fast.verdict"', fast)

    def test_silence_timeout_full_gate_keeps_raw_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            def timed_out(gated):
                args.raw.write_text('partial output\n')
                gate.verdict(args.log, gate.RED, 'fixture timeout')
                gated.timed_out = True
                return 1
            def git(*arguments):
                return '' if arguments[0] == 'status' else 'fixture-revision'
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=timed_out):
                        self.assertEqual(gate.verify(args), 1)
            self.assertEqual(args.raw.read_text(), 'partial output\n')
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertIn('fixture timeout', args.log.read_text())
            self.assertFalse(args.stamp.exists())

    def test_stalled_full_gate_keeps_raw_log(self):
        self.test_silence_timeout_full_gate_keeps_raw_log()

    def test_command_override_cannot_stamp_green(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            commands = (
                ['true', '-m', 'ci', 'verify', '--source=.'],
                ['dagger', 'call', '--progress', 'plain', '-m', 'ci',
                 'verify', '--source=.', '--tests=false'],
            )
            checked = 0
            for command in commands:
                args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                                 stamp=root / '.gate.sha', managed=True, command=command)
                args.stamp.write_text('stale revision\n')
                with mock.patch.object(gate, 'git') as git:
                    self.assertEqual(gate.verify(args), 1)
                git.assert_not_called()
                self.assertFalse(args.stamp.exists())
                self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
                checked += 1
            self.assertGreaterEqual(checked, 1)

    def test_head_move_during_gate_rejects_green_stamp(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            args.stamp.write_text('stale-revision\n')
            head = ['first-revision']
            queries = []
            def git(*arguments):
                queries.append(arguments)
                if arguments[0] == 'status':
                    return ''
                if arguments[-1] == 'HEAD^{commit}':
                    return head[0]
                return 'first-tree'
            def moved(_args):
                args.raw.write_text('fixture passed\n')
                head[0] = 'second-revision'
                return 0
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=moved) as runner:
                        self.assertEqual(gate.verify(args), 1)
            runner.assert_called_once()
            self.assertEqual(queries[0], ('rev-parse', '--verify', 'HEAD^{commit}'))
            self.assertEqual(queries[2], ('status', '--porcelain', '--untracked-files=all'))
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def test_head_move_away_and_back_gates_captured_export(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            head = ['first-revision']
            exports = []

            def git(*arguments):
                if arguments[0] == 'status':
                    return ''
                return head[0] if arguments[-1] == 'HEAD^{commit}' else 'first-tree'

            def export(revision, source):
                exports.append((revision, source))
                (source / 'revision.txt').write_text(revision)

            def completed(gate_args):
                head[0] = 'second-revision'
                sources = [argument for argument in gate_args.command
                           if argument.startswith('--source=')]
                self.assertEqual(len(sources), 1)
                self.assertEqual(len(exports), 1)
                source = Path(sources[0].split('=', 1)[1])
                self.assertEqual(source, exports[0][1])
                self.assertEqual((source / 'revision.txt').read_text(), 'first-revision')
                head[0] = 'first-revision'
                args.raw.write_text('fixture passed\n')
                return 0

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision', side_effect=export):
                    with mock.patch.object(gate, 'run', side_effect=completed):
                        self.assertEqual(gate.verify(args), 0)
            self.assertEqual(len(exports), 1)
            self.assertEqual(exports[0][0], 'first-revision')
            self.assertFalse(exports[0][1].exists())
            self.assertEqual(args.stamp.read_text(), 'first-revision\n')

    def test_head_move_away_and_back_executes_captured_module(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            live = root / 'live'
            (live / 'ci/src').mkdir(parents=True)
            (live / 'ci/src/index.ts').write_text('revision A')
            finished = root / 'finished'
            launcher = root / 'dagger_fixture.py'
            launcher.write_text(
                'import os\n'
                'from pathlib import Path\n'
                'import sys\n'
                'arguments = sys.argv[1:]\n'
                "module = Path(arguments[arguments.index('-m') + 1])\n"
                "source = Path(next(value.split('=', 1)[1] for value in arguments "
                "if value.startswith('--source=')))\n"
                "if not module.is_absolute(): module = Path(os.environ['LIVE_REPO']) / module\n"
                "if (Path.cwd() != source.resolve() or module != source / 'ci' "
                "or module.joinpath('src/index.ts').read_text() != 'revision A'): sys.exit(3)\n"
                "Path(os.environ['FINISHED']).write_text('revision A')\n"
                "print('fixture passed', flush=True)\n")
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', silence_seconds=5, stream=False,
                             command=[sys.executable, str(launcher), '-m', 'ci',
                                      'verify', '--source=.'])
            head = ['revision A']

            def git(*arguments):
                if arguments[0] == 'status':
                    return ''
                if arguments[-1] == 'HEAD^{commit}':
                    return 'revision A' if finished.exists() else head[0]
                return 'tree A'

            def export(revision, source):
                self.assertEqual(revision, 'revision A')
                (source / 'ci/src').mkdir(parents=True)
                (source / 'ci/src/index.ts').write_text('revision A')
                head[0] = 'revision B'
                (live / 'ci/src/index.ts').write_text('revision B')

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision', side_effect=export):
                    with mock.patch.dict(os.environ, {'LIVE_REPO': str(live),
                                                      'FINISHED': str(finished)}):
                        with mock.patch.object(gate, 'canonical_verify_command'):
                            self.assertEqual(gate.verify(args), 0)
            self.assertEqual(finished.read_text(), 'revision A')
            self.assertEqual(args.stamp.read_text(), 'revision A\n')

    def test_verify_rejects_unpinned_module(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            cases = (['dagger', 'verify', '--source=.'],
                     ['dagger', '-m', 'other', 'verify', '--source=.'],
                     ['dagger', '-m', 'ci', '--mod', 'other', 'verify', '--source=.'],
                     ['dagger', '--mod=ci', 'verify', '--source=.'],
                     ['dagger', '-m', 'ci', 'verify', '--source=.', '--source', '/live'])
            self.assertGreater(len(cases), 0)
            for command in cases:
                with self.subTest(command=command):
                    with self.assertRaises(ValueError):
                        gate.command_with_source(command, source)

    def test_verify_pins_command_line_module_alias(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            command = ['dagger', '--mod', 'ci', 'call', 'verify', '--source=.']
            self.assertEqual(gate.command_with_source(command, source),
                             ['dagger', '--mod', str(source / 'ci'), 'call', 'verify',
                              f'--source={source}'])

    def test_export_revision_archives_exact_commit(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            source.mkdir()

            def archive(command, **options):
                self.assertEqual(options['cwd'], gate.ROOT)
                self.assertTrue(options['check'])
                if command[1] == 'ls-tree':
                    self.assertEqual(command, ['git', 'ls-tree', '-r', '-z', 'captured-revision'])
                    return subprocess.CompletedProcess(command, 0, b'100644 blob 0\trevision.txt\0', b'')
                self.assertEqual(command, ['git', 'archive', '--format=tar', 'captured-revision'])
                content = b'captured tree'
                entry = tarfile.TarInfo('revision.txt')
                entry.size = len(content)
                with tarfile.open(fileobj=options['stdout'], mode='w') as output:
                    output.addfile(entry, io.BytesIO(content))

            with mock.patch.object(gate, 'probe_command', side_effect=archive) as runner:
                gate.export_revision('captured-revision', source)
            self.assertEqual(runner.call_count, 2)
            self.assertEqual((source / 'revision.txt').read_bytes(), b'captured tree')

    def test_export_revision_extracts_gitlinked_submodule_at_its_commit(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            source.mkdir()
            module = 'crates/providers/graphql/octokit'
            listings = {gate.ROOT: f'160000 commit pinned\t{module}\0'.encode(),
                        gate.ROOT / module: b'100644 blob 0\tschema.graphql\0'}

            def archive(command, **options):
                if command[1] == 'ls-tree':
                    return subprocess.CompletedProcess(command, 0, listings[options['cwd']], b'')
                with tarfile.open(fileobj=options['stdout'], mode='w') as output:
                    if options['cwd'] == gate.ROOT:
                        self.assertEqual(command, ['git', 'archive', '--format=tar', 'captured-revision'])
                        directory = tarfile.TarInfo(module)
                        directory.type = tarfile.DIRTYPE
                        output.addfile(directory)
                        return
                    self.assertEqual(options['cwd'], gate.ROOT / module)
                    self.assertEqual(command, ['git', 'archive', '--format=tar',
                                               f'--prefix={module}/', 'pinned'])
                    entry = tarfile.TarInfo(f'{module}/schema.graphql')
                    entry.size = len(b'schema')
                    output.addfile(entry, io.BytesIO(b'schema'))

            with mock.patch.object(gate, 'probe_command', side_effect=archive) as runner:
                gate.export_revision('captured-revision', source)
            self.assertEqual(runner.call_count, 4)
            self.assertEqual((source / module / 'schema.graphql').read_bytes(), b'schema')

    def test_export_revision_times_out_closed(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            source.mkdir()
            with mock.patch.object(gate, 'probe_command',
                                   side_effect=subprocess.TimeoutExpired(['git', 'archive'], 5)) as run:
                with self.assertRaisesRegex(ValueError, 'Git archive timed out'):
                    gate.export_revision('captured-revision', source)
            self.assertTrue(run.call_args.kwargs['check'])

    def test_git_preparation_alarm_kills_term_resistant_group_and_reports_red(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            pid = self.term_resistant_git(root)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', silence_seconds=1.0,
                             command=CANONICAL_COMMAND.copy())
            with mock.patch.dict(os.environ, {'PATH': str(root) + os.pathsep + os.environ['PATH']}):
                with mock.patch.object(gate, 'STOP_SECONDS', 0.5):
                    self.assertEqual(gate.verify(args), 1)
            self.assertTrue(pid.exists())
            self.assert_group_stopped(int(pid.read_text()))
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def test_archive_alarm_kills_term_resistant_group_and_reports_red(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            pid = self.term_resistant_git(root)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha',
                             silence_seconds=ARCHIVE_PREPARATION_SECONDS,
                             command=CANONICAL_COMMAND.copy())
            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'
            start_child = gate.start_child

            def start_archive(command, **options):
                process = start_child(command, **options)
                if command[:2] == ['git', 'archive']:
                    ready = time.monotonic() + PROCESS_START_SECONDS
                    while not pid.exists() and time.monotonic() < ready:
                        time.sleep(ARCHIVE_POLL_SECONDS)
                    if not pid.exists():
                        try:
                            gate.stop(process, deadline=time.monotonic(), red_written=True)
                        finally:
                            if process.stdout is not None:
                                process.stdout.close()
                            if process.stderr is not None:
                                process.stderr.close()
                        self.fail('Archive child did not become ready')
                    self.assertTrue(pid.exists())
                    gate.SILENCE_DEADLINE.set(time.monotonic() + ARCHIVE_ALARM_SECONDS)
                    signal.setitimer(signal.ITIMER_REAL, ARCHIVE_ALARM_SECONDS)
                return process

            with mock.patch.dict(os.environ, {'PATH': str(root) + os.pathsep + os.environ['PATH']}):
                with mock.patch.object(gate, 'STOP_SECONDS', 0.5):
                    with mock.patch.object(gate, 'git', side_effect=git):
                        with mock.patch.object(gate, 'start_child', side_effect=start_archive):
                            self.assertEqual(gate.verify(args), 1)
            self.assertTrue(pid.exists())
            self.assert_group_stopped(int(pid.read_text()))
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def probe_interrupted_before(self, target):
        temporary = self.enterContext(tempfile.TemporaryDirectory())
        root = Path(temporary)
        pid = self.term_resistant_git(root)
        self.addCleanup(self.kill_group, pid)
        start_child = gate.start_child
        original = getattr(gate, target)

        def alarm(_signum, _frame):
            raise gate.GateSilenceTimeout('alarm')

        def start_ready(command, **options):
            process = start_child(command, **options)
            ready = time.monotonic() + PROCESS_START_SECONDS
            while not pid.exists() and time.monotonic() < ready:
                time.sleep(ARCHIVE_POLL_SECONDS)
            return process

        def interrupted(*arguments, **options):
            signal.raise_signal(signal.SIGALRM)
            return original(*arguments, **options)

        previous_handler = signal.signal(signal.SIGALRM, alarm)
        log_token = gate.SILENCE_LOG.set(root / 'gate.log')
        try:
            with mock.patch.dict(os.environ, {'PATH': str(root) + os.pathsep + os.environ['PATH']}):
                with mock.patch.object(gate, 'start_child', side_effect=start_ready):
                    with mock.patch.object(gate, 'bounded_probe_seconds', return_value=(0, True)):
                        with mock.patch.object(gate, target, side_effect=interrupted):
                            with self.assertRaises(gate.GateSilenceTimeout):
                                gate.probe_command(['git', 'archive'])
        finally:
            gate.SILENCE_LOG.reset(log_token)
            signal.signal(signal.SIGALRM, previous_handler)
        self.assertTrue(pid.exists())
        self.assert_group_stopped(int(pid.read_text()))


    def kill_group(self, pid):
        if pid.exists():
            try:
                os.killpg(int(pid.read_text()), signal.SIGKILL)
            except ProcessLookupError:
                pass

    def test_probe_stops_child_when_preflight_verdict_write_is_interrupted(self):
        self.probe_interrupted_before('verdict')

    def test_probe_stops_child_when_alarm_lands_before_cleanup_starts(self):
        self.probe_interrupted_before('stop_probe')

    def test_alarm_blocked_restores_mask_when_handler_raises_while_blocking(self):
        before = signal.pthread_sigmask(signal.SIG_BLOCK, ())
        self.assertNotIn(signal.SIGALRM, before)
        real_mask = signal.pthread_sigmask
        self.addCleanup(real_mask, signal.SIG_SETMASK, before)

        def block_then_raise(how, signals):
            result = real_mask(how, signals)
            if signal.SIGALRM in signals and how == signal.SIG_BLOCK:
                raise gate.GateSilenceTimeout('alarm')
            return result

        with mock.patch.object(gate.signal, 'pthread_sigmask', side_effect=block_then_raise):
            with self.assertRaises(gate.GateSilenceTimeout):
                with gate.alarm_blocked():
                    self.fail('body must not run')
        self.assertNotIn(signal.SIGALRM, real_mask(signal.SIG_BLOCK, ()))

    def test_probe_stops_child_when_alarm_lands_before_stop_masks_it(self):
        self.probe_interrupted_before('stop')

    def test_verify_stalled_extraction_fails_before_supervisor(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', silence_seconds=0.15,
                             command=CANONICAL_COMMAND.copy())

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def archive(_command, **options):
                entry = tarfile.TarInfo('revision.txt')
                entry.size = 1
                with tarfile.open(fileobj=options['stdout'], mode='w') as output:
                    output.addfile(entry, io.BytesIO(b'x'))

            never_released = threading.Event()
            entered = threading.Event()
            released = []

            def stalled_copy(_source, _destination):
                entered.set()
                released.append(never_released.wait(STALLED_COPY_GUARD_SECONDS))

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'probe_command', side_effect=archive):
                    with mock.patch.object(gate.shutil, 'copyfileobj', side_effect=stalled_copy):
                        with mock.patch.object(gate, 'run') as supervisor:
                            self.assertEqual(gate.verify(args), 1)
            self.assertTrue(entered.is_set())
            self.assertEqual(released, [])
            supervisor.assert_not_called()
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def test_preparation_alarm_during_supervised_output_kills_child(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            pid = root / 'child.pid'
            script = (
                'import os,pathlib,sys,time\n'
                'pathlib.Path(sys.argv[1]).write_text(str(os.getpid()))\n'
                'while True:\n'
                ' print("alive",flush=True)\n'
                ' time.sleep(0.02)\n'
            )
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=LAUNCH_SILENCE_SECONDS, stream=False,
                             command=[sys.executable, '-c', script, str(pid)])
            token = gate.SILENCE_DEADLINE.set(
                time.monotonic() + PROCESS_START_SECONDS + LAUNCH_SILENCE_SECONDS)

            def arm_alarm_after_start():
                ready = time.monotonic() + PROCESS_START_SECONDS
                while not pid.exists() and time.monotonic() < ready:
                    time.sleep(ARCHIVE_POLL_SECONDS)
                signal.setitimer(signal.ITIMER_REAL, LAUNCH_SILENCE_SECONDS)

            try:
                threading.Thread(target=arm_alarm_after_start, daemon=True).start()
                with gate.preparation_deadline():
                    self.assertEqual(gate.run(args), 1)
                self.assertTrue(pid.exists())
                self.assertGreater(args.raw.stat().st_size, 0)
                self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
                self.assertFalse(gate.alive(int(pid.read_text())))
            finally:
                gate.SILENCE_DEADLINE.reset(token)
                if pid.exists():
                    try:
                        os.killpg(int(pid.read_text()), signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_timeout_while_reporting_silence_still_kills_child(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            pid = root / 'child.pid'
            script = ('import os,pathlib,sys,time\n'
                      'pathlib.Path(sys.argv[1]).write_text(str(os.getpid()))\n'
                      'time.sleep(30)\n')
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.2, stream=False,
                             command=[sys.executable, '-c', script, str(pid)])
            original_verdict = gate.verdict
            interrupted = []

            def interrupt_verdict(path, state, message):
                if 'No command output' in message and not interrupted:
                    interrupted.append(True)
                    raise gate.GateSilenceTimeout('Preparation alarm during silence verdict')
                original_verdict(path, state, message)

            try:
                with mock.patch.object(gate, 'verdict', side_effect=interrupt_verdict):
                    self.assertEqual(gate.run(args), 1)
                self.assertEqual(interrupted, [True])
                self.assertTrue(pid.exists())
                self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
                self.assertFalse(gate.alive(int(pid.read_text())))
            finally:
                if pid.exists():
                    try:
                        os.killpg(int(pid.read_text()), signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_finished_preparation_releases_alarm_to_output_supervisor(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = ('import time\n'
                      'for _ in range(12):\n'
                      ' print("alive",flush=True)\n'
                      ' time.sleep(0.12)\n')
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1.0, stream=False,
                             command=[sys.executable, '-c', script])
            token = gate.SILENCE_DEADLINE.set(time.monotonic() + args.silence_seconds)
            try:
                with gate.preparation_deadline() as finish:
                    finish()
                    started = time.monotonic()
                    self.assertEqual(gate.run(args), 0)
                self.assertGreater(time.monotonic() - started, args.silence_seconds)
                self.assertEqual(args.raw.read_text().count('alive'), 12)
                self.assertFalse(args.log.exists())
            finally:
                gate.SILENCE_DEADLINE.reset(token)

    def test_export_revision_rejects_unsafe_members(self):
        cases = (tarfile.TarInfo('/absolute.txt'),
                 tarfile.TarInfo('../traversal.txt'),
                 tarfile.TarInfo('nested/../../traversal.txt'),
                 tarfile.TarInfo('escape-link'),
                 tarfile.TarInfo('device'))
        self.assertGreater(len(cases), 0)
        cases[3].type = tarfile.SYMTYPE
        cases[3].linkname = '../traversal.txt'
        cases[4].type = tarfile.CHRTYPE

        for member in cases:
            with self.subTest(member=member.name):
                with tempfile.TemporaryDirectory() as temporary:
                    root = Path(temporary)
                    source = root / 'source'
                    source.mkdir()

                    def archive(_command, **options):
                        with tarfile.open(fileobj=options['stdout'], mode='w') as output:
                            output.addfile(member)

                    with mock.patch.object(gate, 'probe_command', side_effect=archive):
                        with self.assertRaises(ValueError):
                            gate.export_revision('captured-revision', source)
                    self.assertEqual(list(source.iterdir()), [])
                    self.assertFalse((root / 'traversal.txt').exists())

    def test_export_revision_retains_internal_symlink(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            source.mkdir()

            def archive(command, **options):
                if command[1] == 'ls-tree':
                    return subprocess.CompletedProcess(command, 0, b'', b'')
                content = b'captured tree'
                entry = tarfile.TarInfo('revision.txt')
                entry.size = len(content)
                link = tarfile.TarInfo('current.txt')
                link.type = tarfile.SYMTYPE
                link.linkname = 'revision.txt'
                with tarfile.open(fileobj=options['stdout'], mode='w') as output:
                    output.addfile(entry, io.BytesIO(content))
                    output.addfile(link)

            with mock.patch.object(gate, 'probe_command', side_effect=archive):
                gate.export_revision('captured-revision', source)
            self.assertTrue((source / 'current.txt').is_symlink())
            self.assertEqual((source / 'current.txt').read_bytes(), b'captured tree')

    def test_interrupted_verify_summarizes_failure_without_a_prior_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            args.stamp.write_text('stale-revision\n')

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def interrupted(_args):
                self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))
                args.raw.write_text('ERROR: test_fixture (fixture.GateTests.test_fixture)\n')
                raise KeyboardInterrupt

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=interrupted):
                        with self.assertRaises(KeyboardInterrupt):
                            gate.verify(args)
            self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))
            self.assertIn('test_fixture', args.log.read_text())
            self.assertFalse(args.stamp.exists())

    def test_interrupted_export_does_not_summarize_previous_raw_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            previous = b'ERROR: previous_test (fixture.GateTests.previous_test)\n'
            args.raw.write_bytes(previous)
            args.stamp.write_text('stale-revision\n')

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision', side_effect=KeyboardInterrupt):
                    with mock.patch.object(gate, 'summarize_failure') as summarize:
                        with mock.patch.object(gate, 'run') as runner:
                            with self.assertRaises(KeyboardInterrupt):
                                gate.verify(args)
            summarize.assert_not_called()
            runner.assert_not_called()
            self.assertEqual(args.raw.read_bytes(), previous)
            self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))
            self.assertNotIn('previous_test', args.log.read_text())
            self.assertFalse(args.stamp.exists())

    def test_interrupted_run_without_output_does_not_summarize_previous_raw_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            args.raw.write_text('ERROR: previous_test (fixture.GateTests.previous_test)\n')

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def interrupted(_args):
                self.assertFalse(args.raw.exists())
                raise KeyboardInterrupt

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=interrupted) as runner:
                        with mock.patch.object(gate, 'summarize_failure') as summarize:
                            with self.assertRaises(KeyboardInterrupt):
                                gate.verify(args)
            runner.assert_called_once()
            summarize.assert_not_called()
            self.assertFalse(args.raw.exists())
            self.assertEqual(args.log.read_text().splitlines(),
                             [gate.RED, 'Gate verification interrupted before command output was created'])
            self.assertFalse(args.stamp.exists())

    def test_binary_child_failure_reaches_summary(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            failure = b'ERROR: binary_test (fixture.GateTests.binary_test)\xff\n'

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def failed(gate_args):
                gate_args.raw.write_bytes(failure)
                with gate_args.log.open('ab') as output:
                    output.write(failure)
                return 1

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=failed):
                        with mock.patch.object(gate, 'summarize_failure') as summarize:
                            self.assertEqual(gate.verify(args), 1)
            summarize.assert_called_once_with(args.log, args.raw)
            self.assertIn(failure, args.log.read_bytes())
            self.assertFalse(args.stamp.exists())

    def test_live_gate_log_keeps_failing_name_before_summary(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=5, stream=False, live_log=True,
                             command=[sys.executable, '-c',
                                      'print("ERROR: test_fixture (fixture.GateTests.test_fixture)", flush=True); raise SystemExit(1)'])
            gate.verdict(args.log, gate.RED, 'verification started')
            self.assertEqual(gate.run(args), 1)
            self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))
            self.assertIn('test_fixture', args.log.read_text())

    def test_failed_summary_preserves_live_named_test_failure(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha',
                             command=CANONICAL_COMMAND.copy())
            failure = 'ERROR: test_fixture (fixture.GateTests.test_fixture)\n'

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def failed(gate_args):
                self.assertTrue(gate_args.live_log)
                gate_args.raw.write_text(failure)
                with gate_args.log.open('a') as output:
                    output.write(failure)
                return 1

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=failed):
                        with mock.patch.object(gate, 'probe_command',
                                               side_effect=subprocess.CalledProcessError(1, 'summary')) as summary:
                            self.assertEqual(gate.verify(args), 1)
            summary.assert_called_once_with(
                [sys.executable, str(gate.GATE_SUMMARY), 'summary', str(args.raw)],
                check=True)
            log = args.log.read_text()
            self.assertTrue(log.startswith(gate.RED + '\n'))
            self.assertIn(failure, log)
            self.assertIn('Cannot summarize gate failure', log)
            self.assertEqual(args.raw.read_text(), failure)
            self.assertFalse(args.stamp.exists())

    def test_git_queries_use_export_repository(self):
        result = mock.Mock(stdout='captured-revision\n')
        with mock.patch.object(gate, 'probe_command', return_value=result) as runner:
            self.assertEqual(gate.git('rev-parse', 'HEAD'), 'captured-revision')
        runner.assert_called_once_with(['git', 'rev-parse', 'HEAD'], cwd=gate.ROOT,
                                       text=True, check=True)

    def test_dirty_tree_after_gate_rejects_green_stamp(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            statuses = iter(('', ' M changed-file'))
            def git(*arguments):
                if arguments[0] == 'status':
                    return next(statuses)
                return 'first-revision' if arguments[-1] == 'HEAD^{commit}' else 'first-tree'
            def completed(_args):
                args.raw.write_text('fixture passed\n')
                return 0
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=completed) as runner:
                        self.assertEqual(gate.verify(args), 1)
            runner.assert_called_once()
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def test_dirty_tree_before_gate_skips_command(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            args.stamp.write_text('stale-revision\n')
            def git(*arguments):
                return ' M changed-file' if arguments[0] == 'status' else 'captured-revision'
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'run') as runner:
                    self.assertEqual(gate.verify(args), 1)
            runner.assert_not_called()
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def test_unchanged_revision_stamps_captured_head(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            def git(*arguments):
                if arguments[0] == 'status':
                    return ''
                return 'captured-revision' if arguments[-1] == 'HEAD^{commit}' else 'captured-tree'
            def completed(_args):
                args.raw.write_text('fixture passed\n')
                return 0
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=completed) as runner:
                        self.assertEqual(gate.verify(args), 0)
            runner.assert_called_once()
            self.assertEqual(args.stamp.read_text(), 'captured-revision\n')
            self.assertTrue(args.log.read_text().startswith('GATE GREEN\n'))
            self.assertFalse(args.raw.exists())

    def test_cleanup_targets_use_advisory_lock(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        guarded = make.split('override GATED_TARGETS := ', 1)[1].split('\n', 1)[0].split()
        self.assertEqual(len(guarded), 50)
        targets = ('build-daemon', 'remote-live-testbin', 'gpui-macos-binary')
        self.assertTrue(set(targets) <= set(guarded))
        self.assertIn('locked-shell --lock "$(GATE_LOCK)"', make)
        self.assertIn('--evidence-lock "$(GATE_EVIDENCE_LOCK)"', make)

    def test_remote_live_export_releases_lock_on_success(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(SOURCE.parents[2] / 'Makefile', root / 'Makefile')
            gate_copy = root / 'tools/ci/gate.py'
            gate_copy.parent.mkdir(parents=True)
            shutil.copyfile(SOURCE, gate_copy)
            shutil.copyfile(SOURCE.with_name('read_dagger_var.py'),
                            gate_copy.with_name('read_dagger_var.py'))
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            binary = root / 'bin'
            binary.mkdir()
            nix = binary / 'nix'
            nix.write_text('#!/bin/sh\nshift 2\nexec "$@"\n')
            nix.chmod(0o700)
            exporter = binary / 'dagger'
            exporter.write_text(
                f'#!{sys.executable}\n'
                'import pathlib,sys\n'
                'path=next(arg.split("=",1)[1] for arg in sys.argv if arg.startswith("--path="))\n'
                'pathlib.Path(path).write_text("fixture")\n')
            exporter.chmod(0o700)
            result = subprocess.run(
                ['make', 'remote-live-testbin', 'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                cwd=root, env={**os.environ, 'PATH': f'{binary}{os.pathsep}{os.environ["PATH"]}'},
                capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'dist/live-remote/live_remote').read_text(), 'fixture')
            locks = [path for path in (root / '.git').glob('gate.*.lock')
                     if path.name != 'gate.evidence.lock']
            self.assertEqual(len(locks), 1)
            evidence = root / '.git/gate.evidence.lock'
            self.assertTrue(evidence.is_file())
            probe = subprocess.run([sys.executable, str(gate_copy), 'locked-shell',
                                    '--lock', str(locks[0]), '--evidence-lock', str(evidence),
                                    '--wait', '0', '--goal', 'probe', '--', '-c', 'true'],
                                   cwd=root, capture_output=True, text=True)
            self.assertEqual(probe.returncode, 0, probe.stderr)

    def test_stream_copies_child_output_to_raw_and_terminal(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1, stream=True,
                             command=[sys.executable, '-c', 'print("fixture output", flush=True)'])
            exited = self.started_when(lambda process: process.poll() is not None, [])
            with tempfile.TemporaryFile() as terminal:
                with mock.patch.object(gate.sys, 'stdout', SimpleNamespace(buffer=terminal)):
                    with exited:
                        self.assertEqual(gate.run(args), 0)
                terminal.seek(0)
                self.assertEqual(terminal.read(), b'fixture output\n')
            self.assertEqual(args.raw.read_text(), 'fixture output\n')

    def test_successful_nix_ping_passes(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate, 'probe_command', return_value=mock.Mock(returncode=0)):
                self.assertIsNone(gate.nix_check())

    def test_socket_failure_names_socket(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=False):
            self.assertIn('socket', gate.nix_check())

    def test_nix_protocol_failure_names_recovery(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate, 'probe_command', return_value=mock.Mock(returncode=1)):
                failure = gate.nix_check()
        self.assertIn('protocol probe failed', failure)
        self.assertIn(gate.NIX_RECOVERY, failure)

    def test_nix_protocol_timeout_names_recovery(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate, 'probe_command',
                                   side_effect=subprocess.TimeoutExpired('nix', gate.PROBE_DEFAULT_SECONDS)):
                self.assertIn(gate.NIX_RECOVERY, gate.nix_check())

    def test_probe_timeout_uses_environment_override(self):
        with mock.patch.dict(os.environ, {'GATE_PROBE_SECONDS': '12'}):
            with mock.patch.object(gate.Path, 'is_socket', return_value=True):
                with mock.patch.object(gate, 'probe_command', return_value=mock.Mock(returncode=0)) as run:
                    self.assertIsNone(gate.nix_check())
                    self.assertEqual(gate.probe_seconds(), 12)
        run.assert_called_once()

    def test_local_docker_probe_uses_environment_timeout(self):
        with mock.patch.dict(os.environ, {'GATE_PROBE_SECONDS': '12'}):
            with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
                with mock.patch.object(gate, 'probe_command', return_value=mock.Mock(returncode=0)) as run:
                    self.assertIsNone(gate.engine_check('', ''))
                    self.assertEqual(gate.probe_seconds(), 12)
        run.assert_called_once()

    def test_preflight_writes_red_first_line(self):
        with tempfile.TemporaryDirectory() as temporary:
            log = Path(temporary) / 'gate.log'
            args = Arguments(engine='docker-image://engine', docker_host='', log=log)
            with mock.patch.object(gate, 'nix_check', return_value='Nix daemon absent; recover: restart'):
                self.assertEqual(gate.preflight(args), 1)
            self.assertEqual(log.read_text().splitlines()[0], gate.RED)

    def test_unreachable_container_engine_names_recovery(self):
        result = mock.Mock(returncode=1, stdout='')
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate, 'probe_command', return_value=result):
                failure = gate.engine_check('docker-container://engine', '')
        self.assertIn('Dagger engine unreachable', failure)
        self.assertIn('docker info', failure)

    def test_networkless_container_engine_is_refused(self):
        cases = ((b'true none 1', 'network mode none'), (b'true bridge 0', 'no network attached'),
                 (b'true bridge', 'unexpected output'))
        for inspected, expected in cases:
            with self.subTest(inspected=inspected):
                with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
                    with mock.patch.object(gate, 'probe_command', return_value=mock.Mock(
                            returncode=0, stdout=inspected)):
                        failure = gate.engine_check('docker-container://engine', '')
                self.assertIn(expected, failure)

    def test_attached_container_engine_is_accepted(self):
        for inspected in (b'true bridge 1', b'true host 1', b'true bridge 2', b'true container:abc 0'):
            with self.subTest(inspected=inspected):
                results = [mock.Mock(returncode=0), mock.Mock(returncode=0, stdout=inspected),
                           mock.Mock(returncode=0)]
                with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
                    with mock.patch.object(gate, 'probe_command', side_effect=results) as run:
                        self.assertIsNone(gate.engine_check('docker-container://engine', ''))
                self.assertEqual(run.call_args.args[0][:3], ['docker', 'exec', 'engine'])

    def test_container_engine_that_cannot_resolve_is_refused(self):
        results = [mock.Mock(returncode=0), mock.Mock(returncode=0, stdout=b'true bridge 1'),
                   mock.Mock(returncode=1, stderr=b'server misbehaving\n')]
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate, 'probe_command', side_effect=results):
                failure = gate.engine_check('docker-container://engine', '')
        self.assertIn('cannot resolve', failure)
        self.assertIn('(server misbehaving)', failure)

    def test_container_engine_without_resolver_is_not_a_dns_fault(self):
        results = [mock.Mock(returncode=0), mock.Mock(returncode=0, stdout=b'true bridge 1'),
                   mock.Mock(returncode=126, stderr=b'executable file not found\n')]
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate, 'probe_command', side_effect=results):
                failure = gate.engine_check('docker-container://engine', '')
        self.assertIn(f'cannot run {gate.ENGINE_RESOLVER[0]}', failure)
        self.assertIn('executable file not found', failure)
        self.assertNotIn('cannot resolve', failure)

    def test_timed_out_engine_is_named(self):
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate, 'probe_command',
                                   side_effect=subprocess.TimeoutExpired('docker info', 5)):
                failure = gate.engine_check('docker-container://engine', '')
        self.assertIn('Dagger engine unreachable', failure)
        self.assertIn('docker info', failure)

    def test_empty_engine_probes_local_docker_after_nix(self):
        with tempfile.TemporaryDirectory() as temporary:
            args = Arguments(engine='', docker_host='', log=Path(temporary) / 'gate.log')
            with mock.patch.object(gate, 'hook_index_check', return_value=None):
                with mock.patch.object(gate, 'nix_check', return_value=None) as nix:
                    with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
                        with mock.patch.object(gate, 'probe_command', return_value=mock.Mock(returncode=0)) as run:
                            self.assertEqual(gate.preflight(args), 0)
            nix.assert_called_once_with()
            self.assertEqual(run.call_count, 1)
            self.assertEqual(run.call_args.args[0], ['docker', 'info'])

    def test_empty_engine_reports_local_docker_failure(self):
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate, 'probe_command', return_value=mock.Mock(returncode=1)):
                failure = gate.engine_check('', '')
        self.assertIn('local Docker', failure)

    def test_dead_owner_lock_is_recovered(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            (lock / 'pid').write_text('4321\n')
            with mock.patch.object(gate, 'alive', return_value=False):
                self.assertEqual(gate.stale(Arguments(lock=lock)), 0)
            self.assertFalse(lock.exists())

    def test_live_owner_lock_is_retained(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            (lock / 'pid').write_text('4321\n')
            with mock.patch.object(gate, 'alive', return_value=True):
                self.assertEqual(gate.stale(Arguments(lock=lock)), 1)
            self.assertTrue(lock.exists())

    def test_live_orphan_group_keeps_dead_owner_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='first'))
            gate.record_group(lock, 'first', 9876)
            with mock.patch.object(gate, 'alive', return_value=False):
                with mock.patch.object(gate, 'group_alive', return_value=True):
                    self.assertEqual(gate.stale(Arguments(lock=lock)), 1)
                with mock.patch.object(gate, 'group_alive', return_value=False):
                    self.assertEqual(gate.stale(Arguments(lock=lock)), 0)
            self.assertFalse(lock.exists())

    def test_stale_recovery_waits_for_real_orphan_group_exit(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='first'))
            child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'],
                                     start_new_session=True)
            try:
                gate.record_group(lock, 'first', child.pid)
                with mock.patch.object(gate, 'alive', return_value=False):
                    self.assertEqual(gate.stale(Arguments(lock=lock)), 1)
                    os.killpg(child.pid, signal.SIGTERM)
                    child.wait(timeout=PROCESS_START_SECONDS)
                    self.assertEqual(gate.stale(Arguments(lock=lock)), 0)
            finally:
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait(timeout=PROCESS_START_SECONDS)

    def test_group_registration_requires_current_owner(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='first'))
            with self.assertRaises(ValueError):
                gate.record_group(lock, 'second', 9876)
            self.assertFalse(gate.group_file(lock).exists())

    def test_only_current_owner_releases_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='first'))
            self.assertEqual(gate.release(Arguments(lock=lock, token='second')), 1)
            self.assertTrue(lock.exists())
            self.assertEqual(gate.release(Arguments(lock=lock, token='first')), 0)
            self.assertFalse(lock.exists())

    def test_release_refuses_live_child_group(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='first'))
            gate.record_group(lock, 'first', 9876)
            with mock.patch.object(gate, 'group_alive', return_value=True):
                self.assertEqual(gate.release(Arguments(lock=lock, token='first')), 1)
            self.assertTrue(lock.exists())
            with mock.patch.object(gate, 'group_alive', return_value=False):
                self.assertEqual(gate.release(Arguments(lock=lock, token='first')), 0)
            self.assertFalse(lock.exists())

    def test_stale_recovery_does_not_remove_new_owner(self):
        with tempfile.TemporaryDirectory() as temporary:
            lock = Path(temporary) / 'gate.lock'
            lock.mkdir()
            gate.owner(Arguments(lock=lock, pid=4321, token='old'))
            def race(_pid):
                (lock / 'pid').write_text('9876 new\n')
                return False
            with mock.patch.object(gate, 'alive', side_effect=race):
                self.assertEqual(gate.stale(Arguments(lock=lock)), 1)
            self.assertEqual((lock / 'pid').read_text(), '9876 new\n')

    def test_signal_stops_child_before_supervisor_exits(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            child = root / 'child.pid'
            command = ('import os,time,pathlib; '
                       'child = pathlib.Path(os.environ["CHILD_PID"]); '
                       'ready = child.with_suffix(".ready"); '
                       'ready.write_text(str(os.getpid())); '
                       'ready.replace(child); '
                       'time.sleep(30)')
            process = subprocess.Popen([sys.executable, str(SOURCE), 'run',
                                        '--log', str(root / 'gate.log'),
                                        '--raw', str(root / 'gate.raw.log'),
                                        '--silence-seconds', '30',
                                        '--', sys.executable, '-c', command],
                                       env={**os.environ, 'CHILD_PID': str(child)})
            try:
                ready = time.monotonic() + PROCESS_START_SECONDS
                while not child.exists() and time.monotonic() < ready:
                    time.sleep(CHILD_READY_POLL_SECONDS)
                self.assertTrue(child.exists())
                process.send_signal(signal.SIGTERM)
                self.assertEqual(process.wait(timeout=PROCESS_START_SECONDS), 128 + signal.SIGTERM)
                self.assertFalse(gate.alive(int(child.read_text())))
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()

    def test_signal_handler_is_installed_before_spawn(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1, stream=False, command=['fixture'])
            def interrupted_spawn(*_args, **_kwargs):
                signal.raise_signal(signal.SIGTERM)
                raise OSError('fixture launch failure')
            with mock.patch.object(gate.subprocess, 'Popen', side_effect=interrupted_spawn):
                self.assertEqual(gate.run(args), 1)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)

    def test_signal_handler_does_not_wait_while_poll_is_locked(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1, stream=False, command=['fixture'])
            poll_lock = threading.Lock()
            process = mock.Mock(pid=123, stdout=io.BufferedReader(io.BytesIO(b'')),
                                returncode=-signal.SIGTERM)
            def poll():
                with poll_lock:
                    signal.raise_signal(signal.SIGTERM)
                return None
            def wait(timeout=None):
                self.assertFalse(poll_lock.locked())
                return -signal.SIGTERM
            process.poll.side_effect = poll
            process.wait.side_effect = wait
            with mock.patch.object(gate.subprocess, 'Popen', return_value=process):
                with mock.patch.object(gate.os, 'killpg'):
                    self.assertEqual(gate.run(args), 128 + signal.SIGTERM)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)

    def test_silent_process_is_stopped_and_marked_red(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.1, stream=False,
                             command=[sys.executable, '-c', 'import time; time.sleep(30)'])
            with tempfile.TemporaryFile(mode='w+') as stderr:
                with mock.patch.object(gate, 'POLL_SECONDS', 0.02), redirect_stderr(stderr):
                    self.assertEqual(gate.run(args), 1)
                stderr.seek(0)
                self.assertIn('gate-silence: GATE RED: No command output', stderr.read())
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)

    def test_silence_timeout_does_not_wait_for_detached_pipe_holders(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'descendant.pid'
            script = (
                'import pathlib,subprocess,sys,time; '
                'child=subprocess.Popen([sys.executable,"-c","import time; time.sleep(30)"],'
                'start_new_session=True); '
                'pathlib.Path(sys.argv[1]).write_text(str(child.pid)); '
                'time.sleep(30)'
            )
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.2, stream=False,
                             preserve_stderr=True,
                             command=[sys.executable, '-c', script, str(marker)])
            started = []
            detached = self.started_when(lambda _process: marker.exists() and marker.read_text(),
                                         started)
            token = gate.SILENCE_DEADLINE.set(
                time.monotonic() + PROCESS_START_SECONDS + args.silence_seconds)
            try:
                with detached:
                    self.assertEqual(gate.run(args), 1)
                self.assertLess(time.monotonic() - started[0], DETACHED_STOP_SECONDS)
                self.assertTrue(marker.exists())
                verdict = args.log.read_text()
                self.assertEqual(verdict.splitlines()[0], gate.RED)
                self.assertIn('No command output', verdict)
            finally:
                gate.SILENCE_DEADLINE.reset(token)
                if marker.exists():
                    try:
                        os.killpg(int(marker.read_text()), signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_term_ignoring_child_writes_red_within_silence_bound(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / 'child.pid'
            child = ('import os,pathlib,signal,sys,time; '
                     'signal.signal(signal.SIGTERM, signal.SIG_IGN); '
                     'pathlib.Path(sys.argv[1]).write_text(str(os.getpid())); '
                     f'time.sleep({outlasting(KILL_SILENCE_SECONDS)})')
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=KILL_SILENCE_SECONDS, stream=False,
                             command=[sys.executable, '-c', child, str(marker)])
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                started = time.monotonic()
                self.assertEqual(gate.run(args), 1)
                elapsed = time.monotonic() - started
            self.assertLess(elapsed, ceiling(args.silence_seconds))
            self.assertTrue(marker.exists())
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assert_group_stopped(int(marker.read_text()))

    def test_growing_log_survives_silence_bound(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = 'import time; [print(i, flush=True) or time.sleep(0.1) for i in range(15)]'
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1, stream=False, command=[sys.executable, '-c', script])
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                started = time.monotonic()
                self.assertEqual(gate.run(args), 0)
                self.assertGreater(time.monotonic() - started, args.silence_seconds)
            self.assertFalse(args.log.exists())

    def test_child_receives_full_silence_window_after_bounded_launch(self):
        launch_elapsed_seconds = 1.8
        silence_seconds = 2
        output_delay_seconds = 0.35
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = f'import time; time.sleep({output_delay_seconds}); print("ready", flush=True)'
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=silence_seconds, stream=False,
                             command=[sys.executable, '-c', script])
            clock = {'launch_elapsed_seconds': 0}
            original_start_child = gate.start_child

            def monotonic():
                return time.monotonic() + clock['launch_elapsed_seconds']

            def launched_child(*command, **options):
                process = original_start_child(*command, **options)
                clock['launch_elapsed_seconds'] = launch_elapsed_seconds
                return process

            with mock.patch.object(gate, 'time', SimpleNamespace(monotonic=monotonic,
                                                                 sleep=time.sleep)):
                with mock.patch.object(gate, 'start_child', side_effect=launched_child):
                    self.assertEqual(gate.run(args), 0)
            self.assertEqual(args.raw.read_text(), 'ready\n')
            self.assertFalse(args.log.exists())

    def test_noncanonical_supervised_command_cannot_stamp(self):
        cases = (
            ['true', '-m', 'ci', 'verify', '--source=.'],
            [*CANONICAL_COMMAND[:8], '--tests=false', *CANONICAL_COMMAND[8:]],
        )
        self.assertEqual(len(cases), 2)
        for command in cases:
            with self.subTest(command=command):
                with tempfile.TemporaryDirectory() as temporary:
                    root = Path(temporary)
                    args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                                     stamp=root / 'gate.sha', command=command)
                    args.stamp.write_text('stale-revision\n')
                    with mock.patch.object(gate, 'git') as git:
                        with mock.patch.object(gate, 'run') as runner:
                            self.assertEqual(gate.verify(args), 1)
                    git.assert_not_called()
                    runner.assert_not_called()
                    self.assertFalse(args.stamp.exists())
                    self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))

    def test_remote_live_export_releases_advisory_lock_on_success(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(SOURCE.parents[2] / 'Makefile', root / 'Makefile')
            gate_copy = root / 'tools/ci/gate.py'
            gate_copy.parent.mkdir(parents=True)
            shutil.copyfile(SOURCE, gate_copy)
            shutil.copyfile(SOURCE.with_name('read_dagger_var.py'),
                            gate_copy.with_name('read_dagger_var.py'))
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            binary = root / 'bin'
            binary.mkdir()
            nix = binary / 'nix'
            nix.write_text('#!/bin/sh\nshift 2\nexec "$@"\n')
            nix.chmod(0o700)
            exporter = binary / 'dagger'
            exporter.write_text(
                f'#!{sys.executable}\n'
                'import pathlib,sys\n'
                'path=next(arg.split("=",1)[1] for arg in sys.argv if arg.startswith("--path="))\n'
                'pathlib.Path(path).write_text("fixture")\n')
            exporter.chmod(0o700)
            lock = root / 'gate.lock'
            evidence = root / 'evidence.lock'
            result = subprocess.run(
                ['make', 'remote-live-testbin',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234', f'GATE_LOCK={lock}',
                 f'GATE_EVIDENCE_LOCK={evidence}',
                 'GATE_RAW_LOG=unused'],
                cwd=root, env={**os.environ, 'PATH': f'{binary}{os.pathsep}{os.environ["PATH"]}'},
                capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            derived = subprocess.run([sys.executable, str(gate_copy), 'lock-path',
                                      '--engine', 'tcp://fixture.invalid:1234',
                                      '--docker-host', ''], cwd=root, capture_output=True,
                                     text=True, check=True)
            derived_lock = Path(derived.stdout.strip())
            derived_evidence = subprocess.run(
                ['git', 'rev-parse', '--git-path', 'gate.evidence.lock'], cwd=root,
                capture_output=True, text=True, check=True)
            derived_evidence_lock = (root / derived_evidence.stdout.strip()).resolve()
            selected = [path.resolve() for path in root.glob('*.lock')]
            selected += [path.resolve() for path in (root / '.git').glob('*.lock')]
            self.assertEqual(len(selected), 2)
            self.assertEqual(set(selected), {derived_lock, derived_evidence_lock})
            self.assertFalse(lock.exists())
            self.assertFalse(evidence.exists())
            probe = subprocess.run([sys.executable, str(gate_copy), 'locked-shell',
                                    '--lock', str(derived_lock),
                                    '--evidence-lock', str(derived_evidence_lock),
                                    '--wait', '0', '--goal', 'probe', '--', '-c', 'true'],
                                   cwd=root, capture_output=True, text=True)
            self.assertEqual(probe.returncode, 0, probe.stderr)
            self.assertEqual((root / 'dist/live-remote/live_remote').read_text(), 'fixture')

    def test_silent_process_stops_descendant_group(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            descendant = (
                'import time\n'
                'print("ready",flush=True)\n'
                'time.sleep(30)\n'
            )
            parent = (
                'import signal,subprocess,sys\n'
                'signal.signal(signal.SIGTERM,signal.SIG_IGN)\n'
                'child=subprocess.Popen([sys.executable,"-c",sys.argv[1]])\n'
                'child.wait()\n'
            )
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=LAUNCH_SILENCE_SECONDS, stream=False,
                             command=[sys.executable, '-c', parent, descendant])
            with tempfile.TemporaryFile(mode='w+') as stderr:
                with mock.patch.object(gate, 'POLL_SECONDS', 0.05), redirect_stderr(stderr):
                    self.assertEqual(gate.run(args), 1)
                stderr.seek(0)
                self.assertIn('gate-silence: GATE RED: No command output', stderr.read())
            self.assertIn('ready', args.raw.read_text())
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assert_group_stopped(args.process_pid)

    def test_silent_process_is_stopped_and_marked_stalled(self):
        self.test_silent_process_stops_descendant_group()
