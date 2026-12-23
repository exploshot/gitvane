import importlib.machinery
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest import mock

SOURCE = Path(__file__).resolve().parents[3] / 'ci/dagger-lease/dagger-lease'
ENGINE_NAME = 'engine-name-7'
ENGINE_URL = 'tcp://203.0.113.9:8080'
NO_SLOT = {'error': 'no slot'}
LEASE = {'lease_id': 'l1', 'engine': ENGINE_NAME, 'engine_url': ENGINE_URL, 'ttl': 3600}
RETRY_AFTER = 5
CLIENT_WAIT = 600
TINY_WAIT = 12

LOADER = importlib.machinery.SourceFileLoader('dagger_lease_no_slot_retry', str(SOURCE))
SPEC = importlib.util.spec_from_loader(LOADER.name, LOADER)
lease_client = importlib.util.module_from_spec(SPEC)
LOADER.exec_module(lease_client)


class Clock:
    def __init__(self):
        self.now = 0.0

    def monotonic(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


class ScriptedBroker:
    def __init__(self, answers):
        self.answers = list(answers)
        self.posts = []

    def call(self, method, path, body=None, timeout=None, headers=None):
        self.posts.append((dict(body), timeout))
        status, payload = self.answers.pop(0) if len(self.answers) > 1 else self.answers[0]
        return status, payload, {'Retry-After': str(RETRY_AFTER)}


class NoSlotRetry(unittest.TestCase):
    def acquire(self, broker, wait):
        clock = Clock()
        with mock.patch.object(lease_client.time, 'monotonic', clock.monotonic), \
                mock.patch.object(lease_client.threading.Event, 'wait',
                                  lambda event, seconds: clock.sleep(seconds)):
            return lease_client.acquire(broker, 'org/repo', 'job', 'runner', wait, None, ())

    def test_two_no_slot_answers_then_a_lease_returns_it_with_a_shrinking_wait(self):
        broker = ScriptedBroker([(503, NO_SLOT), (503, NO_SLOT), (200, LEASE)])
        with mock.patch.object(lease_client, 'Lease', return_value='leased'):
            lease, reason = self.acquire(broker, CLIENT_WAIT)
        waits = [body['wait'] for body, _ in broker.posts]
        self.assertEqual(lease, 'leased')
        self.assertIsNone(reason)
        self.assertEqual(waits, [CLIENT_WAIT, CLIENT_WAIT - RETRY_AFTER, CLIENT_WAIT - 2 * RETRY_AFTER])
        timeouts = [timeout for _, timeout in broker.posts]
        self.assertEqual(timeouts, sorted(timeouts, reverse=True))

    def test_a_broker_that_never_frees_a_slot_ends_at_the_client_deadline(self):
        broker = ScriptedBroker([(503, NO_SLOT)])
        lease, reason = self.acquire(broker, TINY_WAIT)
        waits = [body['wait'] for body, _ in broker.posts]
        self.assertIsNone(lease)
        self.assertEqual(reason, 'HTTP 503 (no slot)')
        self.assertEqual(waits, [TINY_WAIT, TINY_WAIT - RETRY_AFTER, TINY_WAIT - 2 * RETRY_AFTER])

    def test_release_always_deletes_the_lease_and_reports_only_a_known_state(self):
        for content, header in ((b'warm', {lease_client.CACHE_STATE_HEADER: 'warm'}), (b'', None), (b'\xff\xfe', None), (None, None)):
            with self.subTest(content=content), tempfile.TemporaryDirectory() as directory:
                broker = mock.Mock()
                broker.call.return_value = (200, {}, {})
                lease = lease_client.Lease(broker, dict(LEASE))
                state = Path(directory) / 'state'
                lease.state_file = str(state)
                if content is not None:
                    state.write_bytes(content)
                lease.release()
                broker.call.assert_any_call('DELETE', '/lease/l1', headers=header)
                self.assertFalse(state.exists())

    def test_lost_records_and_a_time_limit_are_sent_on_release(self):
        state_header = lease_client.CACHE_STATE_HEADER
        for content, fenced, header in (
                (b'lost', True, {state_header: 'lost'}),
                (b'time-limit lost', True, {state_header: 'lost', 'X-Release-Reason': 'signal'}),
                (b'time-limit', False, None)):
            with self.subTest(content=content, fenced=fenced), tempfile.TemporaryDirectory() as directory:
                broker = mock.Mock()
                broker.call.return_value = (200, {}, {})
                lease = lease_client.Lease(broker, dict(LEASE, fencing=fenced))
                state = Path(directory) / 'state'
                lease.state_file = str(state)
                state.write_bytes(content)
                lease.release()
                broker.call.assert_any_call('DELETE', '/lease/l1', headers=header)


if __name__ == '__main__':
    unittest.main()
