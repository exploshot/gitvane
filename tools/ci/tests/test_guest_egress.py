import importlib.util
import io
import json
import socket
import struct
import threading
import unittest
import tempfile
from pathlib import Path
from unittest import mock
from types import SimpleNamespace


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
LARGE_REPLY_BYTES = 128 * 1024
REPLY_CHUNK_BYTES = 64 * 1024 - module.STATUS_BYTES - module.LENGTH_BYTES
LARGE_POST_BYTES = 32 * 1024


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
                frame[:module.HEADER_BYTES] + struct.pack('>HI', HTTP_OK, 2) + b'ok',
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
            self.assertEqual(module.read_message(client_peer), struct.pack('>HI', HTTP_OK, 2) + b'ok')

    def test_large_response_chunks_arrive_complete_and_in_order(self):
        host, remote = socket.socketpair()
        client, client_peer = socket.socketpair()
        body = bytes(index % 251 for index in range(LARGE_REPLY_BYTES))
        chunks = [body[index:index + REPLY_CHUNK_BYTES]
                  for index in range(0, len(body), REPLY_CHUNK_BYTES)]
        self.assertGreaterEqual(len(chunks), 2)
        self.assertEqual(sum(map(len, chunks)), LARGE_REPLY_BYTES)

        def answer():
            request = module.read_message(remote)
            header = request[:module.HEADER_BYTES - 8]
            for index, chunk in enumerate(chunks, 1):
                payload = struct.pack('>HI', HTTP_OK, len(body)) + chunk if index == 1 else chunk
                module.write_message(remote, header + struct.pack('>Q', index) + payload)

        with host, remote, client, client_peer:
            remote.settimeout(1)
            client_peer.settimeout(1)
            worker = threading.Thread(target=answer)
            sequences = []
            server = threading.Thread(target=lambda: sequences.append(
                module.serve_client(client, host, IDENTITY, CAPABILITY, 0)))
            worker.start()
            request = json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode()
            module.write_message(client_peer, request)
            server.start()
            replies = [module.read_message(client_peer) for _ in chunks]
            server.join(1)
            worker.join(1)
            self.assertFalse(server.is_alive())
            self.assertFalse(worker.is_alive())
            self.assertEqual(sequences, [1])
            self.assertEqual(replies[0][:module.STATUS_BYTES + module.LENGTH_BYTES],
                             struct.pack('>HI', HTTP_OK, LARGE_REPLY_BYTES))
            self.assertEqual(replies[0][module.STATUS_BYTES + module.LENGTH_BYTES:] +
                             b''.join(replies[1:]), body)

    def test_request_streams_all_chunks_before_closing_local_channel(self):
        body = bytes(index % 251 for index in range(LARGE_REPLY_BYTES))
        output = io.BytesIO()
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(path)
                listener.listen(1)

                def answer():
                    with listener.accept()[0] as connection:
                        module.read_message(connection)
                        module.write_message(connection, struct.pack('>HI', HTTP_OK, len(body)) +
                                             body[:REPLY_CHUNK_BYTES])
                        for index in range(REPLY_CHUNK_BYTES, len(body), REPLY_CHUNK_BYTES):
                            module.write_message(connection, body[index:index + REPLY_CHUNK_BYTES])

                worker = threading.Thread(target=answer)
                worker.start()
                with mock.patch.object(module, 'SOCKET_PATH', path), \
                        mock.patch.object(module.sys, 'argv', ['egress.py', 'request', ACCOUNT_ID,
                                                              'GET', f'https://{HOST}/']), \
                        mock.patch.object(module.sys, 'stdout', SimpleNamespace(buffer=output)):
                    self.assertEqual(module.request(), 0)
                worker.join(1)
                self.assertFalse(worker.is_alive())
                self.assertEqual(output.getvalue(), body)

    def test_post_body_above_previous_limit_is_forwarded(self):
        body = b'p' * LARGE_POST_BYTES
        self.assertGreater(len(body), 16 * 1024)
        forwarded = []
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(path)
                listener.listen(1)

                def answer():
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        module.write_message(connection, struct.pack('>HI', HTTP_OK, 0))

                worker = threading.Thread(target=answer)
                worker.start()
                with mock.patch.object(module, 'SOCKET_PATH', path), \
                        mock.patch.object(module.sys, 'argv', ['egress.py', 'request', ACCOUNT_ID,
                                                              'POST', f'https://{HOST}/']), \
                        mock.patch.object(module.sys, 'stdin', SimpleNamespace(buffer=io.BytesIO(body))), \
                        mock.patch.object(module.sys, 'stdout', SimpleNamespace(buffer=io.BytesIO())):
                    self.assertEqual(module.request(), 0)
                worker.join(1)
                self.assertFalse(worker.is_alive())
                self.assertEqual(len(forwarded), 1)
                self.assertEqual(bytes(forwarded[0]['body']), body)
