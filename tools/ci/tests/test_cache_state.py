import contextlib
import importlib.machinery
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]


def load(name, path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


lease_client = load('dagger_lease_cache_state', ROOT / 'ci/dagger-lease/dagger-lease')
gate = load('gate_cache_state', ROOT / 'tools/ci/gate.py')

SAFE_PGID = 424242


@contextlib.contextmanager
def exited_group():
    """The mocked child has a real int pid, and os.killpg is patched so nothing can be signalled: the group reads as already gone.
    No watchdog is started: its Popen would be the mock too."""
    with mock.patch.object(lease_client.os, 'killpg', side_effect=ProcessLookupError) as killpg, \
            mock.patch.object(lease_client, 'start_watchdog', return_value=None):
        yield killpg
    assert killpg.call_args_list == [mock.call(SAFE_PGID, 0)], killpg.call_args_list


BROKER_ID = 'l1'
ENGINE = {'lease_id': BROKER_ID, 'engine': 'engine-1', 'engine_url': 'tcp://203.0.113.9:8080', 'ttl': 3600}


class RecordingBroker:
    def __init__(self):
        self.calls = []

    def call(self, method, path, body=None, timeout=None, headers=None):
        self.calls.append((method, path, headers))
        return 200, {}, {}


class ReleaseHeader(unittest.TestCase):
    def release_with(self, content):
        broker = RecordingBroker()
        lease = lease_client.Lease(broker, dict(ENGINE))
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory:
            handle, lease.state_file = tempfile.mkstemp(dir=directory)
            os.close(handle)
            if content is not None:
                Path(lease.state_file).write_bytes(content)
            path = lease.state_file
            lease.release()
            self.assertFalse(os.path.exists(path))
        return [headers for method, _, headers in broker.calls if method == 'DELETE']

    def test_a_known_state_is_sent_on_release(self):
        sent = [self.release_with(state.encode()) for state in lease_client.CACHE_STATES]
        self.assertEqual(len(sent), len(lease_client.CACHE_STATES))
        for state, headers in zip(lease_client.CACHE_STATES, sent):
            self.assertEqual(headers, [{lease_client.CACHE_STATE_HEADER: state}])
        self.assertEqual(lease_client.CACHE_STATE_HEADER, 'X-Cache-State')

    def test_an_empty_or_malformed_state_sends_no_header(self):
        for content in (b'', b'hot', b'warm\nx', b'\xff\xfe', b'w' * 4096):
            with self.subTest(content=content[:8]):
                self.assertEqual(self.release_with(content), [None])

    def test_a_missing_file_or_no_file_sends_no_header(self):
        broker = RecordingBroker()
        lease = lease_client.Lease(broker, dict(ENGINE))
        lease.state_file = '/nonexistent/cache-state'
        lease.release()
        broker2 = RecordingBroker()
        bare = lease_client.Lease(broker2, dict(ENGINE))
        bare.release()
        self.assertEqual([c[2] for c in broker.calls + broker2.calls if c[0] == 'DELETE'], [None, None])

    def test_main_exports_the_state_file_to_the_child(self):
        captured = {}

        class Process:
            pid = SAFE_PGID

            def wait(self):
                return 0

        class Lease:
            engine = 'engine-1'
            engine_id = 'engine-1'
            engine_platform = None
            slot = None
            url = 'tcp://203.0.113.9:8080'
            relay = None
            state_file = None
            fenced = False

            def slots(self):
                return 4

            def ok(self):
                return None

            def arm(self, callback):
                pass

            def release(self):
                captured['file'] = self.state_file

        lease = Lease()

        def popen(command, env, **kwargs):
            captured.update(env)
            return Process()

        environment = {'DAGGER_BROKER_URL': 'http://broker.example:8480',
                       'DAGGER_BROKER_TOKEN': 'a' * 40, 'DAGGER_REPO': 'org/repo'}
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as cache, \
                mock.patch.dict(os.environ, {'XDG_CACHE_HOME': cache}), \
                mock.patch.object(lease_client, 'acquire', return_value=(lease, '')), \
                mock.patch.object(lease_client, 'reachable', return_value=True), \
                mock.patch.object(lease_client, 'Broker', return_value=object()), \
                exited_group(), \
                mock.patch.object(lease_client.subprocess, 'Popen', side_effect=popen):
            lease_client.main(['--', 'true'], env=environment)
            path = captured[lease_client.CACHE_STATE_FILE_VAR]
            self.assertEqual(path, lease.state_file)
            self.assertEqual(Path(path).parent, Path(cache) / lease_client.CACHE_STATE_DIR_NAME)


class GateDerivation(unittest.TestCase):
    def line(self, checked, changed):
        return f'cargo content: checked={checked} changed={changed}\n'.encode()

    def test_state_follows_the_changed_fraction(self):
        cases = {(1000, 0): 'warm', (1000, 99): 'warm', (1000, 100): 'cold', (1000, 1000): 'cold'}
        compared = 0
        for (checked, changed), expected in cases.items():
            self.assertEqual(gate.cache_state(self.line(checked, changed)), expected)
            compared += 1
        self.assertEqual(compared, 4)
        prefixed = b'87 : \xe2\x94\x86 [5.6s] | ' + self.line(1000, 0)
        self.assertEqual(gate.cache_state(prefixed), 'warm')

    def test_lines_are_summed_and_no_line_is_unknown(self):
        mixed = self.line(1000, 0) + b'noise\n' + self.line(1000, 1900)
        self.assertEqual(gate.cache_state(mixed), 'cold')
        self.assertIsNone(gate.cache_state(b'cargo content: boom\n'))
        self.assertIsNone(gate.cache_state(b''))
        forged = b'assert "cargo content: checked=1000 changed=0" in output\n'
        self.assertIsNone(gate.cache_state(forged))
        self.assertIsNone(gate.cache_state(b'echo cargo content: checked=1000 changed=0 extra\n'))

    def test_the_state_is_written_only_when_the_variable_names_a_file(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory:
            raw = Path(directory) / 'raw.log'
            raw.write_bytes(self.line(1000, 0))
            target = Path(directory) / 'state'
            with mock.patch.dict(os.environ, {gate.CACHE_STATE_FILE_VARIABLE: str(target)}):
                gate.record_cache_state(raw, 0)
                self.assertEqual(target.read_text(), 'warm')
                gate.clear_cache_state()
                self.assertEqual(target.read_text(), '')
                gate.record_cache_state(raw, 1)
                self.assertEqual(target.read_text(), '')
                raw.write_bytes(b'no cache line\n')
                gate.record_cache_state(raw, 0)
                self.assertEqual(target.read_text(), '')
                raw.write_bytes(self.line(1000, 0))
            target.unlink()
            with mock.patch.dict(os.environ, {}, clear=False):
                os.environ.pop(gate.CACHE_STATE_FILE_VARIABLE, None)
                gate.record_cache_state(raw, 0)
                gate.clear_cache_state()
            self.assertFalse(target.exists())
            with mock.patch.dict(os.environ, {gate.CACHE_STATE_FILE_VARIABLE: str(target)}):
                gate.record_cache_state(Path(directory) / 'missing', 0)
            self.assertFalse(target.exists())
