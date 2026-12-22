import contextlib
import importlib.machinery
import importlib.util
import io
from pathlib import Path
import unittest
from unittest import mock

SOURCE = Path(__file__).resolve().parents[3] / 'ci/dagger-lease/dagger-lease'
ENGINE_NAME = 'engine-name-7'
ENGINE_URL = 'tcp://203.0.113.9:8080'
LOG_PREFIX = 'dagger-lease: '
LEASED_LINE = f'{LOG_PREFIX}leased engine {ENGINE_NAME}'
ENVIRONMENT = {
    'DAGGER_BROKER_URL': 'http://broker.example:8480',
    'DAGGER_BROKER_TOKEN': 'a' * 40,
    'DAGGER_REPO': 'org/repo',
}

LOADER = importlib.machinery.SourceFileLoader('dagger_lease_engine_name', str(SOURCE))
SPEC = importlib.util.spec_from_loader(LOADER.name, LOADER)
lease_client = importlib.util.module_from_spec(SPEC)
LOADER.exec_module(lease_client)


SAFE_PGID = 424242


@contextlib.contextmanager
def exited_group():
    """The mocked child has a real int pid, and os.killpg is patched so nothing can be signalled: the group reads as already gone.
    No watchdog is started: its Popen would be the mock too."""
    with mock.patch.object(lease_client.os, 'killpg', side_effect=ProcessLookupError) as killpg, \
            mock.patch.object(lease_client, 'start_watchdog', return_value=None):
        yield killpg
    assert killpg.call_args_list == [mock.call(SAFE_PGID, 0)], killpg.call_args_list


class FakeLease:
    def __init__(self):
        self.engine_id = ENGINE_NAME
        self.engine_platform = None
        self.slot = None
        self.engine = ENGINE_NAME
        self.url = ENGINE_URL
        self.relay = None
        self.okayed = False
        self.released = False
        self.fenced = False

    def slots(self):
        return 4

    def ok(self):
        self.okayed = True

    def release(self):
        self.released = True

    def arm(self, callback):
        pass


class FakeProcess:
    pid = SAFE_PGID

    def wait(self):
        return 0

    def poll(self):
        return 0


class LeasedEngineName(unittest.TestCase):
    def test_a_broker_engine_name_outside_the_allowed_characters_is_refused(self):
        hostile = ['bad\nforged line', 'a b', 'x\x1b[31m', '', 'a/b']
        refused = 0
        for name in hostile:
            lease = FakeLease()
            lease.engine = name
            with self.subTest(name=name), \
                    mock.patch.object(lease_client, 'acquire', return_value=(lease, '')), \
                    mock.patch.object(lease_client, 'reachable', return_value=True):
                picked, url, note = lease_client.pick_engine(
                    object(), 'org/repo', 'job', 'runner', 1, None)
            self.assertIsNone(picked)
            self.assertIsNone(url)
            self.assertTrue(lease.released)
            self.assertFalse(lease.okayed)
            self.assertEqual(note, lease_client.ENGINE_NAME_REJECTED)
            refused += 1
        self.assertEqual(refused, len(hostile))

    def test_pick_engine_notes_the_leased_engine_name_only(self):
        lease = FakeLease()
        with mock.patch.object(lease_client, 'acquire', return_value=(lease, '')), \
                mock.patch.object(lease_client, 'reachable', return_value=True):
            picked, url, note = lease_client.pick_engine(
                object(), 'org/repo', 'job', 'runner', 1, None)
        self.assertIs(picked, lease)
        self.assertTrue(lease.okayed)
        self.assertEqual(url, ENGINE_URL)
        self.assertIn(ENGINE_NAME, note)
        self.assertNotIn(ENGINE_URL, note)
        self.assertNotIn('203.0.113.9', note)

    def test_main_logs_the_leased_engine_name_and_never_its_url(self):
        lease = FakeLease()
        stderr = io.StringIO()
        with mock.patch.object(lease_client, 'acquire', return_value=(lease, '')), \
                mock.patch.object(lease_client, 'reachable', return_value=True), \
                mock.patch.object(lease_client, 'Broker', return_value=object()), \
                exited_group(), \
                mock.patch.object(lease_client.subprocess, 'Popen', return_value=FakeProcess()), \
                contextlib.redirect_stderr(stderr):
            status = lease_client.main(['--', 'true'], env=dict(ENVIRONMENT))
        lines = stderr.getvalue().splitlines()
        self.assertEqual(status, 0)
        self.assertIn(LEASED_LINE, lines)
        self.assertEqual([line for line in lines if line == LEASED_LINE], [LEASED_LINE])
        self.assertEqual([line for line in lines if '203.0.113.9' in line or 'tcp://' in line], [])

    def run_main(self, lease, extra):
        captured = {}

        def popen(command, env, **kwargs):
            captured.update(env)
            return FakeProcess()

        with mock.patch.object(lease_client, 'acquire', return_value=(lease, '')), \
                mock.patch.object(lease_client, 'reachable', return_value=True), \
                mock.patch.object(lease_client, 'Broker', return_value=object()), \
                exited_group(), \
                mock.patch.object(lease_client.subprocess, 'Popen', side_effect=popen), \
                contextlib.redirect_stderr(io.StringIO()):
            lease_client.main(['--', 'true'], env={**ENVIRONMENT, **extra})
        return captured

    def test_a_lease_without_a_slot_keeps_the_inherited_cache_slot(self):
        child = self.run_main(FakeLease(), {'DAGGER_CACHE_SLOT': 'a'})
        self.assertEqual(child['DAGGER_CACHE_SLOT'], 'a')

    def test_a_lease_slot_replaces_the_inherited_cache_slot(self):
        lease = FakeLease()
        lease.slot = 0
        child = self.run_main(lease, {'DAGGER_CACHE_SLOT': 'a'})
        self.assertEqual(child['DAGGER_CACHE_SLOT'], '0')


class RecordingBroker:
    def __init__(self, statuses):
        self.statuses = list(statuses)
        self.calls = []

    def call(self, method, path, body=None, timeout=None, headers=None):
        self.calls.append((method, path, headers))
        if path == '/lease' and method == 'POST':
            status = self.statuses.pop(0)
            payload = {'lease_id': 'l1', 'engine': ENGINE_NAME, 'engine_url': ENGINE_URL, 'ttl': 3600}
            return status, payload if status == 200 else {}, {'Retry-After': '1'}
        return 200, {}, {}


class LeaseProfileHeader(unittest.TestCase):
    PROFILE = 'verify-fast'

    def acquire(self, statuses, profile):
        broker = RecordingBroker(statuses)
        # wait=10 so the one-second Retry-After pause fits the deadline; Event.wait stays real (patched, the heartbeat thread would spin)
        lease, _ = lease_client.acquire(broker, 'org/repo', 'job', 'runner', 10, None, (), profile=profile)
        if lease:
            lease.release()
        return broker, lease

    def test_a_valid_profile_is_sent_on_the_first_post_and_the_429_retry(self):
        broker, lease = self.acquire([429, 200], self.PROFILE)
        posts = [c for c in broker.calls if c[:2] == ('POST', '/lease')]
        self.assertIsNotNone(lease)
        self.assertEqual(len(posts), 2)
        for _, _, headers in posts:
            self.assertEqual(headers, {lease_client.PROFILE_HEADER: self.PROFILE})
        self.assertEqual(lease_client.PROFILE_HEADER, 'X-Lease-Profile')

    def test_no_profile_sends_no_header(self):
        broker, _ = self.acquire([429, 200], None)
        posts = [c for c in broker.calls if c[:2] == ('POST', '/lease')]
        self.assertEqual(len(posts), 2)
        self.assertEqual([headers for _, _, headers in posts], [None, None])

    def test_other_broker_calls_never_carry_the_profile(self):
        broker, lease = self.acquire([200], self.PROFILE)
        lease.ok()
        others = [c for c in broker.calls if c[:2] != ('POST', '/lease')]
        self.assertGreaterEqual(len(others), 2)
        self.assertEqual([headers for _, _, headers in others], [None] * len(others))

    def test_broker_call_merges_extra_headers_into_the_request(self):
        sent = {}

        class Connection:
            def __init__(self, *args, **kwargs):
                pass

            def request(self, method, path, body=None, headers=None):
                sent.update(headers)
                raise OSError

            def close(self):
                return None

        broker = lease_client.Broker('http://broker.example:8480', 'a' * 40)
        with mock.patch.object(lease_client.http.client, 'HTTPConnection', Connection):
            status, _, _ = broker.call('POST', '/lease', {}, headers={'X-Lease-Profile': self.PROFILE})
        self.assertEqual(status, 0)
        self.assertEqual(sent['X-Lease-Profile'], self.PROFILE)
        self.assertIn('Authorization', sent)

    def run_main(self, argv, extra):
        picked = {}

        def pick(*args, **kwargs):
            picked.update(kwargs)
            picked['positional'] = args
            return None, None, 'none'

        stderr = io.StringIO()
        with mock.patch.object(lease_client, 'pick_engine', side_effect=pick), \
                mock.patch.object(lease_client, 'Broker', return_value=object()), \
                exited_group(), \
                mock.patch.object(lease_client.subprocess, 'Popen', return_value=FakeProcess()), \
                contextlib.redirect_stderr(stderr):
            lease_client.main(argv, env={**ENVIRONMENT, **extra})
        return picked, stderr.getvalue()

    def test_invalid_profiles_are_ignored_and_never_printed(self):
        hostile = ['UPPER', 'has space', 'x' * 33, 'a\nb', 'under_score', 'secret-Value']
        checked = 0
        for value in hostile:
            for argv, extra in ((['--profile', value, '--', 'true'], {}), (['--', 'true'], {'DAGGER_LEASE_PROFILE': value})):
                with self.subTest(value=value, argv=argv):
                    picked, stderr = self.run_main(argv, extra)
                    self.assertIn('positional', picked)
                    self.assertTrue(picked['positional'][-1] is None or picked['positional'][-1] != value)
                    self.assertNotIn(value, stderr)
                    self.assertNotIn(value.strip(), stderr)
                    self.assertIn('ignoring it', stderr)
                    checked += 1
        self.assertEqual(checked, len(hostile) * 2)

    def test_a_valid_profile_reaches_pick_engine_from_the_flag_and_the_environment(self):
        for argv, extra in ((['--profile', self.PROFILE, '--', 'true'], {}),
                            (['--', 'true'], {'DAGGER_LEASE_PROFILE': self.PROFILE})):
            picked, stderr = self.run_main(argv, extra)
            self.assertEqual(picked['positional'][-1], self.PROFILE)
            self.assertNotIn('ignoring it', stderr)

    def test_the_profile_is_not_exported_to_the_child(self):
        lease = FakeLease()
        captured = {}

        def popen(command, env, **kwargs):
            captured.update(env)
            return FakeProcess()

        with mock.patch.object(lease_client, 'acquire', return_value=(lease, '')), \
                mock.patch.object(lease_client, 'reachable', return_value=True), \
                mock.patch.object(lease_client, 'Broker', return_value=object()), \
                exited_group(), \
                mock.patch.object(lease_client.subprocess, 'Popen', side_effect=popen), \
                contextlib.redirect_stderr(io.StringIO()):
            lease_client.main(['--profile', self.PROFILE, '--', 'true'],
                              env={**ENVIRONMENT, 'DAGGER_LEASE_PROFILE': self.PROFILE})
        self.assertTrue(captured)
        self.assertNotIn('DAGGER_LEASE_PROFILE', captured)
