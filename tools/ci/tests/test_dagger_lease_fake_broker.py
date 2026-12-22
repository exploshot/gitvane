import http.server
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import unittest

SOURCE = Path(__file__).resolve().parents[3] / 'ci/dagger-lease/dagger-lease'
FAKE_TOKEN = 'fake-broker-token-' + 'x' * 32  # accepted by the client's token check; belongs to no real broker
MEMORY_BYTES = 9 * 1024 ** 3
LOST_LEASE_EXIT = 76
TIMEOUT_SECONDS = 60


class FakeBroker:
    """Answers the lease calls of the client on a loopback port; `heartbeat` is the status the heartbeat gets."""

    def __init__(self, lease, heartbeat=200):
        self.requests = []
        broker = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def answer(self, status, payload):
                data = json.dumps(payload).encode()
                self.send_response(status)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_POST(self):
                self.rfile.read(int(self.headers.get('Content-Length') or 0))
                broker.requests.append(('POST', self.path))
                if self.path == '/lease':
                    self.answer(200, broker.lease)
                else:
                    self.answer(broker.heartbeat, {'fencing': True} if broker.heartbeat == 404 else {})

            def do_DELETE(self):
                broker.requests.append(('DELETE', self.path))
                self.answer(200, {})

        self.lease, self.heartbeat = lease, heartbeat
        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.url = f'http://127.0.0.1:{self.server.server_port}'
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


class LeaseClientAgainstFakeBroker(unittest.TestCase):
    def setUp(self):
        self.engine = socket.socket()
        self.engine.bind(('127.0.0.1', 0))
        self.engine.listen()
        self.addCleanup(self.engine.close)
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)

    def lease(self, **extra):
        return {'lease_id': 'fake-lease', 'engine': 'engine-1', 'engine_id': 'engine-1', 'slots': 2, 'slot': 1,
                'engine_url': f'tcp://127.0.0.1:{self.engine.getsockname()[1]}', 'ttl': 3, 'fencing': True, **extra}

    def run_client(self, broker, command, environment=None):
        env = {key: value for key, value in os.environ.items() if not key.startswith(('DAGGER_', '_EXPERIMENTAL'))}
        env.update({'DAGGER_BROKER_URL': broker.url, 'DAGGER_BROKER_TOKEN': FAKE_TOKEN,
                    'XDG_CACHE_HOME': self.directory.name, 'DAGGER_LEASE_WAIT': '5', **(environment or {})})
        return subprocess.run([sys.executable, str(SOURCE), '--require', '--repo', 'org/repo', '--job-id', 'job',
                               '--', *command], env=env, capture_output=True, text=True, timeout=TIMEOUT_SECONDS)

    def child_environment(self, broker, code=0, environment=None):
        report = Path(self.directory.name) / 'child.json'
        script = ('import json, os, sys; '
                  'json.dump({k: v for k, v in os.environ.items() if k.startswith(("DAGGER_", "_EXPERIMENTAL"))}, '
                  f'open({str(report)!r}, "w")); sys.exit({code})')
        result = self.run_client(broker, [sys.executable, '-c', script], environment)
        return result, json.loads(report.read_text()) if report.exists() else None

    def test_the_exit_code_of_the_command_is_passed_through(self):
        broker = FakeBroker(self.lease(memory_bytes=MEMORY_BYTES))
        self.addCleanup(broker.close)
        for code in (0, 3, 42):
            with self.subTest(code=code):
                result, _ = self.child_environment(broker, code)
                self.assertEqual(result.returncode, code, result.stderr)
        self.assertIn(('DELETE', '/lease/fake-lease'), broker.requests)

    def test_memory_bytes_of_the_lease_reaches_the_command(self):
        broker = FakeBroker(self.lease(memory_bytes=MEMORY_BYTES))
        self.addCleanup(broker.close)
        result, seen = self.child_environment(broker)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(seen['DAGGER_ENGINE_MEMORY_BYTES'], str(MEMORY_BYTES))
        self.assertEqual(seen['DAGGER_ENGINE_SLOTS'], '2')
        self.assertEqual(seen['DAGGER_ENGINE_ID'], 'engine-1')

    def test_a_lease_without_memory_bytes_leaves_the_variable_unset_even_when_the_caller_set_one(self):
        broker = FakeBroker(self.lease())
        self.addCleanup(broker.close)
        result, seen = self.child_environment(broker, environment={'DAGGER_ENGINE_MEMORY_BYTES': '123'})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(seen['DAGGER_ENGINE_ID'], 'engine-1')
        self.assertNotIn('DAGGER_ENGINE_MEMORY_BYTES', seen)

    def test_a_lost_lease_ends_the_command_and_exits_76(self):
        broker = FakeBroker(self.lease(), heartbeat=404)
        self.addCleanup(broker.close)
        result = self.run_client(broker, [sys.executable, '-c', 'import time; time.sleep(30)'])
        self.assertEqual(result.returncode, LOST_LEASE_EXIT, result.stderr)
        self.assertIn('lease lost', result.stderr)

    def test_a_lost_lease_exits_76_even_when_the_command_succeeds(self):
        broker = FakeBroker(self.lease(), heartbeat=404)
        self.addCleanup(broker.close)
        script = 'import signal, time; signal.signal(signal.SIGTERM, lambda *_: exit(0)); time.sleep(30)'
        result = self.run_client(broker, [sys.executable, '-c', script])
        self.assertEqual(result.returncode, LOST_LEASE_EXIT, result.stderr)


if __name__ == '__main__':
    unittest.main()
