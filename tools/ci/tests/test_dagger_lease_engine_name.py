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

    def ok(self):
        self.okayed = True

    def release(self):
        self.released = True


class FakeProcess:
    pid = 0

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
