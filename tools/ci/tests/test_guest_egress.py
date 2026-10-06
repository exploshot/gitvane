import importlib.util
import json
import socket
import struct
import threading
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[3] / 'nix' / 'guest-egress.py'
SPEC = importlib.util.spec_from_file_location('guest_egress', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)

IDENTITY = b'1' * 64
CAPABILITY = [7] * 32
ACCOUNT_ID = '101'
HOST = 'api.example.test'
SOCKET_TIMEOUT_SECONDS = 0.05
HTTP_OK = 200


class GuestEgressTests(unittest.TestCase):
    def test_incomplete_client_times_out_and_next_client_is_forwarded(self):
        host, remote = socket.socketpair()
        stalled, stalled_peer = socket.socketpair()
        client, client_peer = socket.socketpair()
        forwarded = []

        def answer():
            frame = module.read_message(remote)
            forwarded.append(frame)
            module.write_message(
                remote,
                frame[:module.HEADER_BYTES] + struct.pack('>H', HTTP_OK) + b'ok',
            )

        with host, remote, stalled, stalled_peer, client, client_peer:
            remote.settimeout(1)
            client_peer.settimeout(1)
            worker = threading.Thread(target=answer)
            worker.start()
            stalled_peer.sendall(struct.pack('>I', 8) + b'{')
            with mock.patch.object(module, 'CLIENT_TIMEOUT_SECONDS', SOCKET_TIMEOUT_SECONDS):
                sequence = module.serve_client(stalled, host, IDENTITY, CAPABILITY, 0)
                self.assertEqual(sequence, 0)
                payload = json.dumps({
                    'account_id': ACCOUNT_ID,
                    'url': f'https://{HOST}/',
                    'method': 'GET',
                    'body': [],
                }).encode()
                module.write_message(client_peer, payload)
                sequence = module.serve_client(client, host, IDENTITY, CAPABILITY, sequence)
            worker.join(1)
            self.assertFalse(worker.is_alive())
            self.assertEqual(sequence, 1)
            self.assertEqual(len(forwarded), 1)
            self.assertEqual(json.loads(forwarded[0][module.HEADER_BYTES:])['account_id'], ACCOUNT_ID)
            self.assertEqual(module.read_message(client_peer), struct.pack('>H', HTTP_OK) + b'ok')
