import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock


SOURCE = Path(__file__).resolve().parents[1] / 'gate.py'
SPEC = importlib.util.spec_from_file_location('gate_desk_lease_test', SOURCE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)
URL = 'http://broker.example:8480'
TOKEN_FILE = '/tokens/pool'


class FakeProcess:
    def __init__(self, status):
        self.status = status

    def wait(self):
        return self.status

    def send_signal(self, _signum):
        return None


class DeskLeaseConfig(unittest.TestCase):
    def resolve(self, environment, files=None, settings=None):
        settings = settings or {}
        with tempfile.TemporaryDirectory() as home:
            for name, content in (files or {}).items():
                path = Path(home) / gate.LEASE_CONFIG_DIRECTORY / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)
            with mock.patch.object(gate, 'settings_available', return_value=bool(settings)), \
                    mock.patch.object(gate, 'dagger_variable', side_effect=lambda n: settings.get(n, '')):
                return gate.lease_config(environment, Path(home))

    def test_disabled_without_both_settings(self):
        self.assertIsNone(self.resolve({}))
        self.assertIsNone(self.resolve({'DAGGER_BROKER_URL': URL}))
        self.assertIsNone(self.resolve({'DAGGER_BROKER_TOKEN_FILE': TOKEN_FILE}))

    def test_enabled_from_environment(self):
        environment = {'DAGGER_BROKER_URL': URL, 'DAGGER_BROKER_TOKEN_FILE': TOKEN_FILE}
        self.assertEqual(self.resolve(environment), (URL, TOKEN_FILE))

    def test_enabled_from_dagger_env_files(self):
        settings = {'DAGGER_BROKER_URL': URL, 'DAGGER_BROKER_TOKEN_FILE': TOKEN_FILE}
        self.assertEqual(self.resolve({}, settings=settings), (URL, TOKEN_FILE))

    def test_enabled_from_default_config_files(self):
        url, token_file = self.resolve({}, {'url': f'{URL}\n', 'token': 'x'})
        self.assertEqual(url, URL)
        self.assertTrue(token_file.endswith('dagger-broker/token'))

    def test_default_url_file_with_explicit_token_file(self):
        self.assertEqual(self.resolve({'DAGGER_BROKER_TOKEN_FILE': TOKEN_FILE}, {'url': URL}),
                         (URL, TOKEN_FILE))

    def test_unreadable_explicit_url_file_fails(self):
        with self.assertRaises(ValueError):
            self.resolve({'DAGGER_BROKER_URL_FILE': '/missing/url', 'DAGGER_BROKER_TOKEN_FILE': TOKEN_FILE})


class DeskLeaseVerdict(unittest.TestCase):
    def run_in_tree(self, goal, status):
        args = gate.argparse.Namespace(goal=goal)
        with tempfile.TemporaryDirectory() as tree:
            previous = os.getcwd()
            os.chdir(tree)
            try:
                for name in ('.gate.sha', '.gate.fast.sha'):
                    Path(name).write_text('stale\n')
                for name in ('.gate.log', '.gate.fast.log'):
                    Path(name).write_text(f'{gate.GREEN}\n')
                with mock.patch.object(gate, 'lease_config', return_value=(URL, TOKEN_FILE)), \
                        mock.patch.object(gate.subprocess, 'Popen', return_value=FakeProcess(status)), \
                        mock.patch('sys.stderr'):
                    gate.lease_exec(args)
                return {name: (Path(name).read_text() if Path(name).exists() else None)
                        for name in ('.gate.sha', '.gate.fast.sha', '.gate.log', '.gate.fast.log')}
            finally:
                os.chdir(previous)

    def test_exit_75_invalidates_fast_evidence(self):
        state = self.run_in_tree('verify-fast', gate.LEASE_UNAVAILABLE_STATUS)
        self.assertIsNone(state['.gate.fast.sha'])
        self.assertTrue(state['.gate.fast.log'].startswith(gate.RED))
        self.assertEqual(state['.gate.sha'], 'stale\n')

    def test_exit_75_invalidates_full_evidence(self):
        state = self.run_in_tree('verify', gate.LEASE_UNAVAILABLE_STATUS)
        self.assertIsNone(state['.gate.sha'])
        self.assertTrue(state['.gate.log'].startswith(gate.RED))

    def test_exit_76_voids_evidence_the_command_wrote_before_the_loss_was_noticed(self):
        for goal, sha, log in (('verify-fast', '.gate.fast.sha', '.gate.fast.log'), ('verify', '.gate.sha', '.gate.log')):
            state = self.run_in_tree(goal, gate.LEASE_LOST_STATUS)
            self.assertIsNone(state[sha])
            self.assertTrue(state[log].startswith(gate.RED))

    def test_other_goals_leave_evidence(self):
        state = self.run_in_tree('lint', gate.LEASE_UNAVAILABLE_STATUS)
        self.assertEqual(state['.gate.sha'], 'stale\n')


class DeskLeaseExec(unittest.TestCase):
    def run_exec(self, status):
        args = gate.argparse.Namespace(goal='verify-fast verify')
        with mock.patch.object(gate, 'lease_config', return_value=(URL, TOKEN_FILE)), \
                mock.patch.object(gate.subprocess, 'Popen', return_value=FakeProcess(status)) as popen:
            result = gate.lease_exec(args)
        return result, popen

    def test_exit_75_is_reported_unverified_and_never_zero(self):
        with mock.patch('sys.stderr') as stderr:
            result, _ = self.run_exec(gate.LEASE_UNAVAILABLE_STATUS)
        self.assertEqual(result, gate.LEASE_UNAVAILABLE_STATUS)
        written = ''.join(call.args[0] for call in stderr.write.call_args_list)
        self.assertIn('unverified', written)
        self.assertNotIn(gate.GREEN, written)

    def test_exit_76_is_passed_through_and_never_zero(self):
        with mock.patch('sys.stderr') as stderr:
            result, _ = self.run_exec(gate.LEASE_LOST_STATUS)
        self.assertEqual(result, 76)
        written = ''.join(call.args[0] for call in stderr.write.call_args_list)
        self.assertIn('lease lost', written)
        self.assertNotIn(gate.GREEN, written)

    def test_profile_is_passed_only_for_verify_fast(self):
        seen = {}
        for goal in ('verify-fast', 'verify', 'verify-fast verify', 'lint'):
            args = gate.argparse.Namespace(goal=goal)
            with mock.patch.object(gate, 'lease_config', return_value=(URL, TOKEN_FILE)), \
                    mock.patch.object(gate.subprocess, 'Popen', return_value=FakeProcess(0)) as popen:
                gate.lease_exec(args)
            seen[goal] = popen.call_args.args[0]
        self.assertEqual(len(seen), 4)
        self.assertEqual(gate.LEASE_PROFILE_FAST, 'verify-fast')
        for goal, command in seen.items():
            with self.subTest(goal=goal):
                if goal == 'verify-fast':
                    self.assertEqual(command[command.index('--profile') + 1], 'verify-fast')
                    self.assertLess(command.index('--profile'), command.index('--'))
                else:
                    self.assertNotIn('--profile', command)

    def test_disabled_by_off_switch(self):
        with mock.patch.dict(gate.os.environ, {'DAGGER_LEASE': '0'}), \
                mock.patch.object(gate, 'lease_config', return_value=(URL, TOKEN_FILE)):
            self.assertFalse(gate.lease_active())

    def test_disabled_when_already_leased(self):
        with mock.patch.dict(gate.os.environ, {gate.LEASE_ACTIVE_VARIABLE: '1'}), \
                mock.patch.object(gate, 'lease_config', return_value=(URL, TOKEN_FILE)):
            self.assertFalse(gate.lease_active())

    def test_command_requires_lease_and_hides_secrets(self):
        _, popen = self.run_exec(0)
        command = popen.call_args.args[0]
        self.assertIn('--require', command)
        self.assertEqual(command[command.index('--repo') + 1], gate.LEASE_REPOSITORY)
        self.assertTrue(command[command.index('--job-id') + 1].startswith('desk-'))
        self.assertEqual(command[command.index('--') + 1:], ['make', '--no-print-directory', 'verify-fast', 'verify'])
        self.assertNotIn(URL, ' '.join(command))
        self.assertEqual(popen.call_args.kwargs['env'][gate.LEASE_ACTIVE_VARIABLE], '1')


class LeaseHeader(unittest.TestCase):
    LEASED = {'DAGGER_ENGINE_ID': 'engine-7', 'DAGGER_ENGINE_NAME': 'engine-7', 'DAGGER_ENGINE_SLOTS': '3',
              'DAGGER_ENGINE_MEMORY_BYTES': str(8 * 1024 ** 3), 'DAGGER_BROKER_URL': 'http://broker.invalid:9',
              'DAGGER_BROKER_TOKEN': 'secret-token-value', 'DAGGER_BROKER_TOKEN_FILE': '/secret/path',
              '_EXPERIMENTAL_DAGGER_RUNNER_HOST': 'tcp://203.0.113.9:8080'}

    def test_names_engine_slots_and_memory_and_nothing_else(self):
        line = gate.lease_header(self.LEASED)
        self.assertEqual(line, f'gate-lease: engine=engine-7 slots=3 memory_bytes={8 * 1024 ** 3} (8.0 GiB per lease)')
        for secret in ('secret-token-value', '/secret/path', 'broker.invalid', '203.0.113.9'):
            self.assertNotIn(secret, line)

    def test_no_header_without_a_lease(self):
        self.assertIsNone(gate.lease_header({'DAGGER_ENGINE_SLOTS': '1'}))

    def test_malformed_values_are_shown_as_unknown_not_echoed(self):
        line = gate.lease_header({**self.LEASED, 'DAGGER_ENGINE_NAME': 'bad name;rm', 'DAGGER_ENGINE_MEMORY_BYTES': 'x y'})
        self.assertEqual(line, 'gate-lease: engine=unknown slots=3 memory_bytes=unknown')

    def test_the_header_is_not_passed_into_the_dagger_module(self):
        command = ['dagger', '--mod', 'ci', 'call', 'verify']
        derived = gate.module_command_slots(command, self.LEASED)
        self.assertNotIn('gate-lease', ' '.join(derived))
        self.assertNotIn('engine-7', ' '.join(derived))


class LeasedGateLock(unittest.TestCase):
    ENGINE = 'docker-container://dagger-engine'
    HOST = 'ssh://runner.example'

    def lock(self, engine_id='', slot=''):
        with tempfile.TemporaryDirectory() as tree:
            common = Path(tree).resolve()
            result = mock.Mock(stdout=f'{common}\n')
            with mock.patch.object(gate, 'probe_command', return_value=result):
                return gate.gate_lock(self.ENGINE, self.HOST, slot, engine_id).name

    def test_leases_on_one_engine_get_distinct_locks_per_slot(self):
        self.assertNotEqual(self.lock('macbook', '0'), self.lock('macbook', '1'))
        self.assertEqual(self.lock('macbook', '3'), self.lock('macbook', '3'))

    def test_slot_zero_is_not_empty(self):
        self.assertNotEqual(self.lock('macbook', '0'), self.lock('macbook', ''))

    def test_same_slot_on_other_engines_gets_distinct_locks(self):
        self.assertNotEqual(self.lock('macbook', '0'), self.lock('other', '0'))

    def test_lease_without_slot_is_unchanged(self):
        self.assertEqual(self.lock('macbook', ''), self.lock('', ''))

    def test_slot_without_engine_id_is_unchanged(self):
        self.assertEqual(self.lock('', 'a'), self.lock('', 'a'))
        self.assertNotEqual(self.lock('', 'a'), self.lock('', 'b'))

    def test_integer_slots_pass_the_cache_slot_validator(self):
        for slot in ('0', '3', '1023'):
            self.assertEqual(gate.cache_slot(slot), slot)

    def test_gate_state_passes_the_environment_engine_id(self):
        args = gate.argparse.Namespace(engine=self.ENGINE, docker_host=self.HOST, cache_slot='2',
                                       lease=False, silence_seconds=5, space_mark='@SP@',
                                       action='gate-state')
        with mock.patch.dict(os.environ, {gate.LEASE_ENGINE_ID_VARIABLE: 'macbook'}), \
                mock.patch.object(gate, 'gate_lock', return_value=Path('/x')) as lock, \
                mock.patch('builtins.print'):
            self.assertEqual(gate.gate_state(args), 0)
        lock.assert_called_once_with(self.ENGINE, self.HOST, '2', 'macbook')


if __name__ == '__main__':
    unittest.main()
