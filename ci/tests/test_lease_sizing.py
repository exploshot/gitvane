import contextlib
import importlib.machinery
import importlib.util
import os
import re
import shlex
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

from ts_source import method_body

ROOT = Path(__file__).resolve().parents[2]

SAFE_PGID = 424242


@contextlib.contextmanager
def exited_group(client):
    """The mocked child has a real int pid, and os.killpg is patched so nothing can be signalled: the group reads as already gone.
    No watchdog is started: its Popen would be the mock too."""
    with mock.patch.object(client.os, 'killpg', side_effect=ProcessLookupError) as killpg, \
            mock.patch.object(client, 'start_watchdog', return_value=None):
        yield killpg
    assert killpg.call_args_list == [mock.call(SAFE_PGID, 0)], killpg.call_args_list


def load(name, path):
    loader = importlib.machinery.SourceFileLoader(name, str(ROOT / path))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


class LeaseSizingTests(unittest.TestCase):
    def test_lease_reply_capacity_is_required_before_running_a_child(self):
        client = load('lease_sizing_client', 'ci/dagger-lease/dagger-lease')
        broker = mock.Mock()
        reply = {'lease_id': 'l1', 'engine': 'lab', 'engine_id': 'stable-lab',
                 'engine_url': 'tcp://lab:8080', 'slot': 2, 'slots': 4, 'ttl': 3600}
        broker.call.return_value = (200, reply, {})
        lease, error = client.acquire(broker, 'org/repo', 'job', 'runner', 10, None, ())
        self.assertIsNone(error)
        self.assertEqual([c.args[:2] for c in broker.call.call_args_list if c.args[:2] == ('POST', '/lease')], [('POST', '/lease')])
        broker.reset_mock()
        try:
            self.assertEqual(lease.slots(), 4)
            broker.call.assert_not_called()
            with tempfile.TemporaryDirectory() as directory, \
                    mock.patch.object(client, 'cache_state_dir', return_value=directory), \
                    mock.patch.object(client, 'pick_engine', return_value=(lease, lease.url, '')), \
                    exited_group(client), \
                    mock.patch.object(client.subprocess, 'Popen') as child:
                child.return_value.pid = SAFE_PGID
                child.return_value.wait.return_value = 0
                status = client.main(['--require', '--', 'true'], env={
                    'DAGGER_BROKER_URL': 'http://broker.invalid',
                    'DAGGER_BROKER_TOKEN': 'a' * 40, 'DAGGER_REPO': 'org/repo',
                })
            self.assertEqual(status, 0)
            self.assertEqual(child.call_args.kwargs['env']['DAGGER_ENGINE_SLOTS'], '4')
            for slots in (None, 0, -1, True, 1.5, '4', 2):
                lease.engine_slots = slots
                with self.assertRaises(ValueError):
                    lease.slots()
                with mock.patch.object(client, 'pick_engine', return_value=(lease, lease.url, '')), \
                        mock.patch.object(client, 'start_watchdog', return_value=None), \
                        mock.patch.object(client.subprocess, 'Popen') as child:
                    status = client.main(['--require', '--', 'true'], env={
                        'DAGGER_BROKER_URL': 'http://broker.invalid',
                        'DAGGER_BROKER_TOKEN': 'a' * 40, 'DAGGER_REPO': 'org/repo',
                    })
                self.assertEqual(status, client.EX_TEMPFAIL)
                child.assert_not_called()
            self.assertTrue(lease.done)
        finally:
            lease.release()

    def test_fallback_preserves_operator_capacity_without_engine_identity(self):
        client = load('fallback_sizing_client', 'ci/dagger-lease/dagger-lease')
        with exited_group(client), mock.patch.object(client.subprocess, 'Popen') as child:
            child.return_value.pid = SAFE_PGID
            child.return_value.wait.return_value = 0
            status = client.main(['--require', '--', 'true'], env={
                'DAGGER_FALLBACK_URL': 'tcp://fallback:8080', 'DAGGER_TRUST': 'trusted',
                'DAGGER_ENGINE_SLOTS': '4', 'DAGGER_ENGINE_ID': 'stale',
            })
        self.assertEqual(status, 0)
        environment = child.call_args.kwargs['env']
        self.assertEqual(environment['DAGGER_ENGINE_SLOTS'], '4')
        self.assertNotIn('DAGGER_ENGINE_ID', environment)
        self.assertEqual(environment[client.RUNNER_VAR], 'tcp://fallback:8080')

    def test_release_artifacts_compile_serially_inside_one_lease(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        whole = method_body(source, 'gpuiMacosReleaseBinaryBody')
        daemons = method_body(source, 'gpuiMacosDaemonsBody')
        for body in (whole, daemons):
            self.assertNotIn('Promise.all', body)
        self.assertLess(whole.index('this.gpuiMacosAppBody('), whole.index('this.gpuiMacosDaemonsBody('))
        self.assertIn('this.gpuiMacosJoined(', whole)
        self.assertIn('() => builder.sync()', method_body(source, 'gpuiMacosAppBody'))
        self.assertIn('this.daemonBuildBody(', daemons)
        joined = method_body(source, 'gpuiMacosJoined')
        self.assertIn('this.macosDaemonBundleBody(', joined)
        self.assertIn('MACOS_PART_REVISION_MISMATCH', joined)

    def test_only_the_daemon_program_pass_uses_the_link_jobs(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        passes = source[source.index('function releaseDaemonPasses('):]
        passes = passes[:passes.index('\n}\n')]
        self.assertEqual(passes.count('`${build} '), 3)
        self.assertEqual(passes.count('--jobs'), 1)
        self.assertLess(passes.index('--lib`'), passes.index('--bin verify_daemon_bundle`'))
        self.assertLess(passes.index('--bin verify_daemon_bundle`'), passes.index('--jobs ${linkJobs}'))
        for name in ('daemonBuildBody', 'nativeDaemonProbeArtifacts'):
            self.assertIn('releaseDaemonPasses(nativeTarget, linkJobs,', method_body(source, name))

    def test_release_targets_request_a_broker_lease_even_with_a_pinned_engine(self):
        source = (ROOT / 'Makefile').read_text()
        preamble = source.split('override DAGGER_PREFLIGHT :=', 1)[0]
        state = next(line for line in source.splitlines() if line.startswith('override GATE_STATE ='))
        releases = next(line for line in source.splitlines()
                        if line.startswith('override BROKER_RELEASE_TARGETS :=')).split(':=', 1)[1].split()
        self.assertEqual(set(releases), {'gpui-macos-binary', 'gpui-linux-binary', 'gpui-bundle'})
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'tools/ci').mkdir(parents=True)
            (root / 'tools/ci/gate.py').write_text(
                "import shlex, sys\n"
                "print('FACT.OK=yes' if sys.argv[1] == 'settings' else shlex.join(sys.argv[1:]))\n")
            (root / 'Makefile').write_text(preamble + state + '\n' +
                ' '.join([*releases, 'probe']) + ':\n\t@echo $(GATE_STATE)\n')
            environment = {key: value for key, value in os.environ.items()
                           if not key.startswith(('DAGGER_', 'MAKE')) and key not in
                           {'_EXPERIMENTAL_DAGGER_RUNNER_HOST', 'DOCKER_HOST'}}
            for target in [*releases, 'probe']:
                for leased in (False, True):
                    with self.subTest(target=target, leased=leased):
                        result = subprocess.run(
                            ['make', '-n', target, 'DAGGER_ENGINE=tcp://pinned:8080'], cwd=root,
                            env={**environment, **({'DAGGER_ENGINE_ID': 'lab',
                                 '_EXPERIMENTAL_DAGGER_RUNNER_HOST': 'tcp://leased:8080'} if leased else {})},
                            capture_output=True, text=True, check=True)
                        arguments = shlex.split(result.stdout)
                        self.assertEqual(arguments[arguments.index('--engine') + 1],
                                         'tcp://leased:8080' if leased else 'tcp://pinned:8080')
                        self.assertEqual('--lease' in arguments, leased or target != 'probe')

    def test_module_resource_options_survive_both_gate_validators(self):
        gate = load('lease_sizing_gate', 'tools/ci/gate.py')
        source = (ROOT / 'ci/src/index.ts').read_text()
        self.assertIn('lease_slots: this.engineSlots', method_body(source, 'engineCapacity'))
        with mock.patch.dict(gate.os.environ, {'DAGGER_ENGINE_ID': 'lab'}, clear=True), \
                mock.patch.object(gate, 'lease_config', return_value=('url', 'token')):
            self.assertFalse(gate.lease_active())
        command = ['dagger', 'call', '--progress', 'plain', '-m', 'ci', '--cache-slot=0',
                   '--engine-slots=4', 'verify', '--source=.', '--run-id=fixture']
        gate.validate_verify_command(gate.argparse.Namespace(command=command, stamp='.gate.sha'))
        gate.canonical_verify_command(command)
        self.assertGreater(gate.verify_wall_seconds(command), 0)
        with self.assertRaises(ValueError):
            gate.validate_verify_command(gate.argparse.Namespace(
                command=[value.replace('--engine-slots=4', '--engine-slots=0') for value in command],
                stamp='.gate.sha'))

    def test_invocation_derives_capacity_and_only_local_engines_get_one_slot(self):
        gate = load('lease_slots_gate', 'tools/ci/gate.py')
        command = ['dagger', 'call', '--progress', 'plain', '-m', 'ci',
                   '--cache-slot=b', 'verify', '--source=.']
        env = {'DAGGER_ENGINE_ID': 'lab', 'DAGGER_ENGINE_SLOTS': '4', 'DAGGER_ENGINE_MEMORY_BYTES': '8947848533'}
        actual = gate.module_command_slots(command, env)
        self.assertEqual(actual[7], '--engine-slots=4')
        rewritten = gate.command_with_source(command, Path('/tmp/source'))
        self.assertIn('--engine-slots=4', gate.module_command_slots(rewritten, env))
        cli = ['dagger', '--mod', 'ci', 'call', '--cache-slot=b', 'verify', '--source=.']
        self.assertEqual(gate.module_command_slots(cli, env)[5], '--engine-slots=4')
        with mock.patch.object(gate.os, 'execvpe') as execute, \
                mock.patch.dict(gate.os.environ, env, clear=True):
            gate.dagger_call(gate.argparse.Namespace(command=['--', *cli]))
        self.assertEqual(execute.call_args.args[1][5], '--engine-slots=4')
        for slots in ('', '0', '-1', 'true', '1.5'):
            with self.assertRaises(ValueError):
                gate.module_command_slots(command, dict(env, DAGGER_ENGINE_SLOTS=slots))
        engines = ('', 'docker-container://engine', 'docker-image://engine', 'unix:///run/engine.sock',
                   'tcp://remote:8080')
        hosts = ('', 'unix:///var/run/docker.sock', 'ssh://remote', 'tcp://remote:2375', 'unix://remote/socket')
        for engine in engines:
            for host in hosts:
                environment = {'_EXPERIMENTAL_DAGGER_RUNNER_HOST': engine, 'DOCKER_HOST': host}
                with self.subTest(engine=engine, host=host):
                    if engine.startswith('unix:///') or ((not engine or engine.startswith('docker-')) and host in hosts[:2]):
                        self.assertEqual(gate.module_command_slots(command, environment)[7], '--engine-slots=1')
                    else:
                        with self.assertRaisesRegex(ValueError, r'DAGGER_ENGINE_SLOTS.*\.env\.dagger\.local.*\.env\.dagger'):
                            gate.module_command_slots(command, environment)
                    self.assertEqual(gate.module_command_slots(command, dict(environment, DAGGER_ENGINE_SLOTS='4'))[7],
                                     '--engine-slots=4')

    def test_lease_memory_reaches_the_ci_module_and_the_capacity_probe(self):
        client = load('lease_memory_client', 'ci/dagger-lease/dagger-lease')
        gate = load('lease_memory_gate', 'tools/ci/gate.py')
        source = (ROOT / 'ci/src/index.ts').read_text()
        broker = mock.Mock()
        reply = {'lease_id': 'l1', 'engine': 'lab', 'engine_id': 'stable-lab', 'engine_url': 'tcp://lab:8080',
                 'slot': 2, 'slots': 3, 'ttl': 3600, 'memory_bytes': 8947848533}
        broker.call.return_value = (200, reply, {})
        lease, error = client.acquire(broker, 'org/repo', 'job', 'runner', 10, None, ())
        self.assertIsNone(error)
        self.assertEqual(lease.lease_memory_bytes, 8947848533)
        for memory in (None, 0, -1, True, 1.5, '4'):
            broker.call.return_value = (200, dict(reply, memory_bytes=memory), {})
            other, error = client.acquire(broker, 'org/repo', 'job', 'runner', 10, None, ())
            self.assertIsNone(other.lease_memory_bytes)
            other.release()
        broker.call.return_value = (200, reply, {})
        try:
            with tempfile.TemporaryDirectory() as directory, \
                    mock.patch.object(client, 'cache_state_dir', return_value=directory), \
                    mock.patch.object(client, 'pick_engine', return_value=(lease, lease.url, '')), \
                    exited_group(client), \
                    mock.patch.object(client.subprocess, 'Popen') as child:
                child.return_value.pid = SAFE_PGID
                child.return_value.wait.return_value = 0
                env = {'DAGGER_BROKER_URL': 'http://broker.invalid', 'DAGGER_BROKER_TOKEN': 'a' * 40,
                       'DAGGER_REPO': 'org/repo', 'DAGGER_ENGINE_MEMORY_BYTES': '1'}
                self.assertEqual(client.main(['--require', '--', 'true'], env=env), 0)
            self.assertEqual(child.call_args.kwargs['env']['DAGGER_ENGINE_MEMORY_BYTES'], '8947848533')
        finally:
            lease.release()
        command = ['dagger', 'call', '--progress', 'plain', '-m', 'ci', '--cache-slot=0', 'verify', '--source=.', '--run-id=fixture']
        env = {'DAGGER_ENGINE_ID': 'lab', 'DAGGER_ENGINE_SLOTS': '3', 'DAGGER_ENGINE_MEMORY_BYTES': '8947848533'}
        actual = gate.module_command_slots(command, env)
        position = actual.index('--engine-slots=3')
        self.assertEqual(actual[position:position + 2], ['--engine-slots=3', '--engine-memory-bytes=8947848533'])
        gate.validate_verify_command(gate.argparse.Namespace(command=actual, stamp='.gate.sha'))
        gate.canonical_verify_command(actual)
        self.assertGreater(gate.verify_wall_seconds(actual), 0)
        self.assertIn('--engine-leased=true', actual)
        self.assertEqual(actual.index('--engine-leased=true'), position + 2)
        gate.validate_verify_command(gate.argparse.Namespace(command=actual, stamp='.gate.sha'))
        unleased = {key: value for key, value in env.items() if key != 'DAGGER_ENGINE_ID'}
        self.assertEqual(len(gate.module_command_slots(command, dict(unleased, DAGGER_ENGINE_MEMORY_BYTES=''))), len(command) + 1)
        for memory in ('0', '-1', 'x', '1.5'):
            with self.assertRaises(ValueError):
                gate.module_command_slots(command, dict(env, DAGGER_ENGINE_MEMORY_BYTES=memory))
            with self.assertRaises(ValueError):
                gate.validate_verify_command(gate.argparse.Namespace(
                    command=[value.replace('=8947848533', '=' + memory) for value in actual], stamp='.gate.sha'))
        self.assertIn('engineLeased', source)
        self.assertIn('lease_memory_bytes: this.engineMemoryBytes', method_body(source, 'engineCapacity'))
        self.assertIn('sizeTestWorkers(await this.engineCapacity(source))', method_body(source, 'ciTests'))

    def test_ci_tool_tests_keep_at_least_four_workers_and_shards_are_not_compile_processes(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        workers = re.search(r'^const CI_TOOL_TEST_WORKERS = (\d+)$', source, re.MULTILINE)
        self.assertIsNotNone(workers)
        self.assertGreaterEqual(int(workers[1]), 4)
        self.assertNotIn('MAX_CONCURRENT_TEST_SHARDS : Number(laneGates', source)
        self.assertIn("const concurrentRustProcesses = new Map([[RUST_LANE, Number(tests || cargoLaneGates.length > 0)]])", source)

    def test_every_clippy_run_names_all_errors(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        runs = re.findall(r"\[\.\.\.CARGO_SNAPSHOT, 'clippy'[^\n]*", source)
        self.assertGreaterEqual(len(runs), 4)
        for run in runs:
            with self.subTest(run=run):
                self.assertIn("'--keep-going'", run)

    def test_rust_concurrency_counts_shards_workspace_and_ci_tools(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        body = method_body(source, 'verifyBody')
        self.assertIn('tests ? withoutRustLane || laneNames.every(name => name === RUST_LANE || !CARGO_LANE_NAMES.has(name)) : cargoLaneGates.length > 0', body)
        self.assertIn('sharesCompiler ? sizeRustcTokens(capacity, sizing) : undefined', body)
        self.assertIn('laneConcurrency === AUTO_SIZING ? laneNames.length : sizing.laneConcurrency', body)
        self.assertIn('maxConcurrent: maxLanes, reportAll: reportAll || sharesTokens', body)
        self.assertIn('Number(right === MACOS_CLIPPY_LANE) - Number(left === MACOS_CLIPPY_LANE)', body)
        self.assertNotIn('PACKAGE_TEST_BUILD_JOB_FACTOR', source)
        self.assertIn('sizedLaneNames, CARGO_LANE_NAMES, concurrentRustProcesses', body)
        self.assertIn('laneNames.filter(name => !ADMISSION_LANE_NAMES.has(name))', body)
        self.assertIn('fatalNames: ADMISSION_LANE_NAMES', body)
        self.assertIn("'--jobs', String(CI_TOOL_TEST_WORKERS)", method_body(source, 'ciToolTestsBody'))
        self.assertIn('const runCargo = limitConcurrency(sizing.cargoConcurrency)', body)
        self.assertIn("{ name: 'ciToolTests', run: () => this.ciToolTestsBody(source, runId, sizing.cargoJobs, changedPaths) }", body)
        self.assertIn('run: () => runLint(run)', body)
        self.assertIn('const shardConcurrency = sharesTokens ? SHARED_GATE_TEST_SHARDS : sizing.cargoConcurrency', body)
        self.assertIn('sizing.cargoJobs, timeoutMs, runShards, shardConcurrency)', body)
        shards = method_body(source, 'runPreparedTestShards')
        self.assertIn('await runCargo(() => prepared.file(manifest).contents())', shards)
        self.assertIn('await runCargo(() => shard.stdout())', shards)
        self.assertIn('await runCargo(() => serialContainer.stdout())', shards)

    def test_clippy_beside_macos_ends_with_the_full_workspace_lint(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        body = method_body(source, 'verifyBody')
        self.assertIn('await macosClippySettled\n      return beside.withExec(CLIPPY_ALL_TARGETS).stdout()', body)
        self.assertIn('clippyProduction(lint).withExec(CLIPPY_BESIDE_MACOS).sync()', body)
        self.assertIn('.finally(settleMacosClippy)', body)
        self.assertIn('sizeRustcTokens(capacity, sizing, SIDE_BY_SIDE_CARGO_PROCESSES)', body)
        self.assertIn("'--exclude', 'gitvane-gpui'", source)

    def test_full_check_builds_the_guest_pins_beside_the_volume_chain(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        body = method_body(source, 'verifyBody')
        self.assertIn('(tests || macosSdk !== undefined) ? sizeRustcTokens(capacity, sizing, SIDE_BY_SIDE_CARGO_PROCESSES)', body)
        self.assertIn('sharesTokens && sideBySideTokens === undefined ? GUEST_PINS_CONCURRENT_BUILDS : 1', body)
        self.assertIn("volumeLanes.filter(({ name }) => name !== 'clippy')", body)
        self.assertIn('maxConcurrent: rustTasks.length', body)

    def test_musl_shard_lanes_share_their_own_rustc_tokens(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        body = method_body(source, 'verifyBody')
        for name in ('muslClippy', 'muslDaemonTests', 'gitCredentialAttributes'):
            with self.subTest(lane=name):
                self.assertIn(f'{name}: () => this.{name}Body(source, runId, sizing.cargoJobs, rustcTokens)', body)
                self.assertIn('rustcTokens, MUSL_SHARD_RUSTC_TOKENS_VOLUME)', method_body(source, f'{name}Body'))

    def test_release_parts_size_their_jobs_from_the_lease_not_the_verify_override(self):
        makefile = (ROOT / 'Makefile').read_text()
        recipe = makefile[makefile.index('\ngpui-bundle:'):]
        recipe = recipe[:recipe.index('\n\n')]
        self.assertGreaterEqual(recipe.count('$(DAGGER_RUN) gpui-'), 6)
        for override in ('CARGO_JOBS_ARG', 'GATE_CARGO_JOBS', 'GATE_SIZING_ARGS'):
            with self.subTest(override=override):
                self.assertNotIn(override, recipe)

    def test_leased_engine_requires_memory_before_any_engine_call(self):
        gate = load('lease_required_gate', 'tools/ci/gate.py')
        command = ['dagger', 'call', '--progress', 'plain', '-m', 'ci', '--cache-slot=0', 'verify', '--source=.']
        leased = {'DAGGER_ENGINE_ID': 'lab', 'DAGGER_ENGINE_SLOTS': '3'}
        for memory in (None, '', '0', '-1', 'x', '1.5'):
            environment = dict(leased) if memory is None else dict(leased, DAGGER_ENGINE_MEMORY_BYTES=memory)
            with self.subTest(memory=memory):
                with self.assertRaises(ValueError):
                    gate.module_command_slots(command, environment)
        with self.assertRaisesRegex(ValueError, r'DAGGER_ENGINE_MEMORY_BYTES.*memory_bytes.*per-engine memory'):
            gate.module_command_slots(command, leased)
        with mock.patch.object(gate.os, 'execvpe') as execute, \
                mock.patch.dict(gate.os.environ, leased, clear=True):
            self.assertEqual(gate.dagger_call(gate.argparse.Namespace(command=['--', *command])), 1)
        execute.assert_not_called()
        with mock.patch.object(gate, 'start_child') as start, \
                mock.patch.dict(gate.os.environ, leased, clear=True):
            with self.assertRaises(ValueError):
                gate.module_command_slots(command, os.environ)
        start.assert_not_called()

    def test_leased_engine_with_memory_and_unleased_engine_without_memory_work(self):
        gate = load('lease_optional_gate', 'tools/ci/gate.py')
        source = (ROOT / 'ci/src/index.ts').read_text()
        command = ['dagger', 'call', '--progress', 'plain', '-m', 'ci', '--cache-slot=0', 'verify', '--source=.']
        actual = gate.module_command_slots(command, {'DAGGER_ENGINE_ID': 'lab', 'DAGGER_ENGINE_SLOTS': '3',
                                                      'DAGGER_ENGINE_MEMORY_BYTES': '8947848533'})
        self.assertIn('--engine-memory-bytes=8947848533', actual)
        self.assertIn('--engine-leased=true', actual)
        for environment in ({'DAGGER_ENGINE_SLOTS': '3'}, {'_EXPERIMENTAL_DAGGER_RUNNER_HOST': 'unix:///run/engine.sock'},
                            {'_EXPERIMENTAL_DAGGER_RUNNER_HOST': 'tcp://engine.example.test:1234', 'DAGGER_ENGINE_SLOTS': '2'}):
            result = gate.module_command_slots(command, environment)
            self.assertFalse([value for value in result if value.startswith(('--engine-memory-bytes', '--engine-leased'))])
        with self.assertRaises(ValueError):
            gate.module_command_slots([*command, '--engine-leased=false'], {'DAGGER_ENGINE_SLOTS': '3'})
        self.assertIn('DAGGER_ENGINE_MEMORY_BYTES is required on a leased engine', source)

    def test_git_entry_at_or_above_the_temp_root_is_rejected(self):
        gate = load('temp_root_gate', 'tools/ci/gate.py')
        real = os.path.lexists
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            temp = base / 'a' / 'tmp'
            temp.mkdir(parents=True)
            inside = lambda path: real(path) and Path(path).is_relative_to(base)
            with mock.patch.object(gate.tempfile, 'gettempdir', return_value=str(temp)), \
                    mock.patch.object(gate.os.path, 'lexists', inside):
                gate.reject_git_above_temp_root()
                for kind in ('dir', 'file'):
                    for where in (temp, base / 'a', base):
                        marker = where / '.git'
                        marker.mkdir() if kind == 'dir' else marker.write_text('')
                        try:
                            with self.assertRaisesRegex(ValueError, re.escape(str(marker)) + '.*TMPDIR'):
                                gate.reject_git_above_temp_root()
                        finally:
                            marker.rmdir() if kind == 'dir' else marker.unlink()
                gate.reject_git_above_temp_root()

    def test_verify_stops_before_creating_the_source_directory_when_the_temp_root_is_in_a_repository(self):
        source = (ROOT / 'tools/ci/gate.py').read_text()
        body = source[source.index('def verify_revision'):]
        self.assertLess(body.index('reject_git_above_temp_root()'), body.index("TemporaryDirectory(prefix='gitvane-gate-source-')"))
