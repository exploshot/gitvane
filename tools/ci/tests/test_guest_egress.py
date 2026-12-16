import ast
import importlib.util
import http.client
import io
import json
import socket
import struct
import threading
import unittest
import tempfile
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http import HTTPStatus
from pathlib import Path
from unittest import mock
from types import SimpleNamespace

INPUTS = (
    'nix/**',
)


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
ROUTING_DEADLINE_SECONDS = 1
HTTP_FIXTURE_DEADLINE_SECONDS = 5
BODYLESS_RESPONSE_ITERATIONS = 200
BODYLESS_STATUS_POPULATION_FLOOR = 2
MAILBOX_CAPACITY = 2
HTTP_OK = 200
LARGE_REPLY_BYTES = 128 * 1024
REPLY_CHUNK_BYTES = 64 * 1024 - module.STATUS_BYTES - module.LENGTH_BYTES
LARGE_POST_BYTES = 32 * 1024
HOST_SEND_BUFFER_BYTES = 4096
SLOW_READ_DELAY_SECONDS = 0.02
UPSTREAM_CHUNK_HEADROOM_SECONDS = 1
ZSTD_BODY = bytes.fromhex('28b52ffd20021100007b7d')
SELECTED_CHATGPT_ACCOUNT = 'acct-subscription'
UNRELATED_CHATGPT_ACCOUNT = 'acct-unrelated'
GOV_ORIGIN = 'https://gov.chatgpt.com'


class GuestEgressTests(unittest.TestCase):
    def test_service_binds_https_loopback_with_guest_certificate(self):
        addresses = []
        server_type = module.ThreadingHTTPServer
        context = mock.Mock()
        context.wrap_socket.side_effect = lambda connection, server_side: connection

        def server(address, handler):
            addresses.append(address)
            return server_type((address[0], 0), handler)

        with mock.patch.object(module, 'ThreadingHTTPServer', side_effect=server), \
                mock.patch.object(module.ssl, 'SSLContext', return_value=context), \
                mock.patch.object(module.os, 'unlink') as unlink, \
                mock.patch.object(module, 'serve_vsock'):
            module.serve()
        self.assertEqual(addresses, [(module.HTTP_HOST, module.HTTP_PORT),
                                     (module.HTTP_HOST, module.HTTPS_PORT)])
        context.load_cert_chain.assert_called_once_with(module.TLS_CERT_PATH, module.TLS_KEY_PATH)
        self.assertEqual(context.wrap_socket.call_args.kwargs, {'server_side': True})
        unlink.assert_called_once_with(module.TLS_KEY_PATH)

    def test_guest_first_reply_covers_host_chunk_budget(self):
        contract = json.loads(MODULE_PATH.with_name('egress-timeouts.json').read_text())
        image = MODULE_PATH.with_name('agent-guest-image.nix').read_text()
        self.assertIn('cp ${./egress-timeouts.json} root/etc/gitvane/egress-timeouts.json',
                      image)
        self.assertEqual(module.FIRST_REPLY_TIMEOUT_SECONDS, contract['first_reply_seconds'])
        self.assertEqual(module.INTER_CHUNK_TIMEOUT_SECONDS, contract['inter_chunk_seconds'])
        self.assertGreaterEqual(module.FIRST_REPLY_TIMEOUT_SECONDS,
                                module.INTER_CHUNK_TIMEOUT_SECONDS *
                                contract['allowed_chunk_count'])
        self.assertGreater(module.FIRST_REPLY_TIMEOUT_SECONDS,
                           module.INTER_CHUNK_TIMEOUT_SECONDS +
                           contract['total_seconds'])
        self.assertGreater(module.GUEST_INTER_CHUNK_TIMEOUT_SECONDS,
                           module.INTER_CHUNK_TIMEOUT_SECONDS)

    def test_late_first_reply_survives_two_upstream_chunk_waits(self):
        mailbox = module.ReplyMailbox()
        elapsed = module.INTER_CHUNK_TIMEOUT_SECONDS * 2 - UPSTREAM_CHUNK_HEADROOM_SECONDS
        self.assertGreater(elapsed, module.GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
        waits = 0

        def deliver_after_two_waits(_timeout):
            nonlocal waits
            waits += 1
            if waits == 2:
                mailbox.frames.append(b'complete')

        with mock.patch.object(module.time, 'monotonic', side_effect=[0, 0, elapsed]), \
                mock.patch.object(mailbox.condition, 'wait', side_effect=deliver_after_two_waits):
            self.assertEqual(mailbox.receive(), b'complete')
        self.assertEqual(waits, 2)

    def bridge_for(self, host):
        bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
        threading.Thread(target=bridge.read_responses, daemon=True).start()
        return bridge

    def test_slow_client_drains_complete_reply_while_fast_client_finishes(self):
        host, remote = socket.socketpair()
        with host, remote:
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            with mock.patch.object(module, 'MAX_QUEUED_REPLY_FRAMES', MAILBOX_CAPACITY):
                first_id, first_mailbox = bridge.submit(b'{}')
                first_request = module.read_message(remote)
                self.assertEqual(first_request[module.HEADER_BYTES:module.HEADER_BYTES + 5],
                                 bytes((module.EGRESS_REQUEST,)) +
                                 struct.pack('>I', MAILBOX_CAPACITY))
                header = first_request[:66]

                def reply(sequence, request_id, payload):
                    module.write_message(remote, header + struct.pack('>Q', sequence) +
                                         struct.pack('>Q', request_id) + payload)

                reader = threading.Thread(target=bridge.read_responses, daemon=True)
                reader.start()
                try:
                    body = [b'a', b'b', b'c', b'd', b'e']
                    self.assertGreater(len(body), MAILBOX_CAPACITY)
                    for sequence, part in enumerate(body[:MAILBOX_CAPACITY], 1):
                        reply(sequence, first_id, part)
                    second_id, second_mailbox = bridge.submit(b'{}')
                    second_request = module.read_message(remote)
                    self.assertEqual(second_request[66:module.HEADER_BYTES],
                                     struct.pack('>Q', second_id))
                    reply(MAILBOX_CAPACITY + 1, second_id, b'healthy')
                    with second_mailbox.condition:
                        ready = second_mailbox.condition.wait_for(
                            lambda: bool(second_mailbox.frames),
                            timeout=ROUTING_DEADLINE_SECONDS,
                        )
                    self.assertTrue(ready)
                    self.assertEqual(second_mailbox.receive(), b'healthy')
                    received = []
                    for index, part in enumerate(body):
                        received.append(first_mailbox.receive())
                        bridge.credit(first_id)
                        control = module.read_message(remote)
                        self.assertEqual(control[module.HEADER_BYTES:],
                                         bytes((module.EGRESS_CREDIT,)) +
                                         struct.pack('>QI', first_id, 1))
                        if index + MAILBOX_CAPACITY < len(body):
                            reply(MAILBOX_CAPACITY + 2 + index, first_id,
                                  body[index + MAILBOX_CAPACITY])
                    self.assertGreater(len(received), 0)
                    self.assertEqual(b''.join(received), b''.join(body))
                finally:
                    bridge.fail()
                    remote.shutdown(socket.SHUT_RDWR)
                    reader.join(1)
                self.assertFalse(reader.is_alive())

    def test_slow_local_client_receives_every_byte_with_credit_backpressure(self):
        host, remote = socket.socketpair()
        client, peer = socket.socketpair()
        body = bytes(index % 251 for index in range(LARGE_REPLY_BYTES))
        chunks = [body[index:index + REPLY_CHUNK_BYTES]
                  for index in range(0, len(body), REPLY_CHUNK_BYTES)]
        self.assertGreater(len(chunks), MAILBOX_CAPACITY)
        controls = []

        def answer():
            request = module.read_message(remote)
            header = request[:66]
            request_id = request[66:module.HEADER_BYTES]
            for index, chunk in enumerate(chunks):
                if index >= MAILBOX_CAPACITY:
                    controls.append(module.read_message(remote)[module.HEADER_BYTES:])
                content = struct.pack('>HI', HTTP_OK, len(body)) + chunk if index == 0 else chunk
                module.write_message(remote, header + struct.pack('>Q', index + 1) +
                                     request_id + content)

        with host, remote, client, peer, \
                mock.patch.object(module, 'MAX_QUEUED_REPLY_FRAMES', MAILBOX_CAPACITY):
            bridge = self.bridge_for(host)
            remote.settimeout(ROUTING_DEADLINE_SECONDS)
            peer.settimeout(ROUTING_DEADLINE_SECONDS)
            producer = threading.Thread(target=answer)
            server = threading.Thread(target=module.serve_client, args=(client, bridge))
            producer.start()
            module.write_message(peer, json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode())
            server.start()
            replies = []
            for _ in chunks:
                replies.append(module.read_message(peer))
                time.sleep(SLOW_READ_DELAY_SECONDS)
            server.join(ROUTING_DEADLINE_SECONDS)
            producer.join(ROUTING_DEADLINE_SECONDS)
            self.assertFalse(server.is_alive())
            self.assertFalse(producer.is_alive())
            self.assertGreater(len(replies), 0)
            self.assertEqual(replies[0][:module.STATUS_BYTES + module.LENGTH_BYTES],
                             struct.pack('>HI', HTTP_OK, len(body)))
            self.assertEqual(replies[0][module.STATUS_BYTES + module.LENGTH_BYTES:] +
                             b''.join(replies[1:]), body)
            self.assertEqual(len(controls), len(chunks) - MAILBOX_CAPACITY)
            self.assertTrue(all(control[0] == module.EGRESS_CREDIT for control in controls))

    def test_disconnected_waiting_client_sends_cancel_without_host_reply(self):
        host, remote = socket.socketpair()
        client, peer = socket.socketpair()
        with host, remote, client, peer:
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            module.write_message(peer, json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode())
            worker = threading.Thread(target=module.serve_client, args=(client, bridge))
            remote.settimeout(ROUTING_DEADLINE_SECONDS)
            with mock.patch.object(module, 'CLIENT_POLL_SECONDS', SOCKET_TIMEOUT_SECONDS):
                worker.start()
                request = module.read_message(remote)
                peer.close()
                cancel = module.read_message(remote)
                worker.join(ROUTING_DEADLINE_SECONDS)
            self.assertFalse(worker.is_alive())
            self.assertEqual(cancel[module.HEADER_BYTES:],
                             bytes((module.EGRESS_CANCEL,)) +
                             request[66:module.HEADER_BYTES])

    def test_origin_tcp_disconnect_releases_pending_slot(self):
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            host, remote = socket.socketpair()
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as http, \
                    host, remote:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(ROUTING_DEADLINE_SECONDS)
                remote.settimeout(ROUTING_DEADLINE_SECONDS)
                bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
                slots = threading.BoundedSemaphore(1)

                def serve_one():
                    client = listener.accept()[0]
                    self.assertTrue(slots.acquire(blocking=False))
                    module.serve_local_client(client, bridge, slots)

                local_worker = threading.Thread(target=serve_one)
                http_worker = threading.Thread(target=http.handle_request)
                with mock.patch.object(module, 'SOCKET_PATH', path):
                    local_worker.start()
                    http_worker.start()
                    origin = socket.create_connection(http.server_address)
                    origin.sendall(b'GET /package/cache.nixos.org/nix/store HTTP/1.1\r\n'
                                   b'Host: localhost\r\n\r\n')
                    request = module.read_message(remote)
                    self.assertEqual(request[module.HEADER_BYTES], module.EGRESS_REQUEST)
                    origin.shutdown(socket.SHUT_RDWR)
                    origin.close()
                    cancel = module.read_message(remote)
                    local_worker.join(ROUTING_DEADLINE_SECONDS)
                    http_worker.join(ROUTING_DEADLINE_SECONDS)
                self.assertFalse(local_worker.is_alive())
                self.assertFalse(http_worker.is_alive())
                self.assertEqual(cancel[module.HEADER_BYTES:],
                                 bytes((module.EGRESS_CANCEL,)) +
                                 request[66:module.HEADER_BYTES])
                self.assertTrue(slots.acquire(blocking=False))
                slots.release()

    def test_disconnected_client_releases_slot_when_host_stops_reading(self):
        host, remote = socket.socketpair()
        client, peer = socket.socketpair()
        slots = threading.BoundedSemaphore(1)
        self.assertTrue(slots.acquire(blocking=False))
        with host, remote, client, peer, \
                mock.patch.object(module, 'HOST_WRITE_TIMEOUT_SECONDS', SOCKET_TIMEOUT_SECONDS), \
                mock.patch.object(module, 'CLIENT_POLL_SECONDS', SOCKET_TIMEOUT_SECONDS):
            host.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, HOST_SEND_BUFFER_BYTES)
            remote.settimeout(ROUTING_DEADLINE_SECONDS)
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            worker = threading.Thread(target=module.serve_local_client,
                                      args=(client, bridge, slots), daemon=True)
            module.write_message(peer, json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode())
            worker.start()
            try:
                request = module.read_message(remote)
                self.assertEqual(request[module.HEADER_BYTES], module.EGRESS_REQUEST)
                self.assertEqual(len(bridge.mailboxes), 1)
                buffered = 0
                while True:
                    try:
                        buffered += host.send(b'x' * HOST_SEND_BUFFER_BYTES, socket.MSG_DONTWAIT)
                    except BlockingIOError:
                        break
                self.assertGreater(buffered, 0)
                self.assertEqual(host.gettimeout(), 0)
                peer.close()
                worker.join(ROUTING_DEADLINE_SECONDS)
                self.assertFalse(worker.is_alive())
                self.assertTrue(bridge.failed)
                self.assertEqual(len(bridge.mailboxes), 0)
                self.assertTrue(slots.acquire(blocking=False))
                slots.release()
            finally:
                remote.close()
                worker.join(ROUTING_DEADLINE_SECONDS)

    def test_partial_host_write_timeout_prevents_following_frames(self):
        host, remote = socket.socketpair()
        with host, remote, \
                mock.patch.object(module, 'HOST_WRITE_TIMEOUT_SECONDS', SOCKET_TIMEOUT_SECONDS):
            host.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, HOST_SEND_BUFFER_BYTES)
            remote.settimeout(ROUTING_DEADLINE_SECONDS)
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            body = b'x' * LARGE_REPLY_BYTES
            with self.assertRaisesRegex(TimeoutError, 'host write deadline elapsed'):
                bridge.submit(body)
            self.assertTrue(bridge.failed)
            self.assertEqual(bridge.sequence, 0)
            self.assertEqual(len(bridge.mailboxes), 1)
            with self.assertRaisesRegex(ValueError, 'host unavailable'):
                bridge.submit(b'{}')
            with self.assertRaisesRegex(ValueError, 'host unavailable'):
                next(iter(bridge.mailboxes.values())).receive()
            received = bytearray()
            while True:
                chunk = remote.recv(LARGE_REPLY_BYTES)
                if not chunk:
                    break
                received.extend(chunk)
            self.assertGreater(len(received), module.LENGTH_BYTES)
            declared = struct.unpack('>I', received[:module.LENGTH_BYTES])[0]
            self.assertEqual(declared,
                             module.HEADER_BYTES + module.EGRESS_REQUEST_HEADER_BYTES + len(body))
            self.assertLess(len(received), module.LENGTH_BYTES + declared)
            self.assertEqual(host.gettimeout(), 0)

    def test_disconnected_client_releases_slot_behind_stalled_host_write(self):
        host, remote = socket.socketpair()
        client, peer = socket.socketpair()
        slots = threading.BoundedSemaphore(1)
        self.assertTrue(slots.acquire(blocking=False))
        write_started = threading.Event()
        finish_started = threading.Event()
        release_write = threading.Event()
        failures = []
        with host, remote, client, peer, \
                mock.patch.object(module, 'HOST_WRITE_TIMEOUT_SECONDS', SOCKET_TIMEOUT_SECONDS), \
                mock.patch.object(module, 'CLIENT_POLL_SECONDS', SOCKET_TIMEOUT_SECONDS):
            host.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, HOST_SEND_BUFFER_BYTES)
            remote.settimeout(ROUTING_DEADLINE_SECONDS)
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            write = bridge.write_host_message
            finish = bridge.finish

            def waiting_write(frame):
                write_started.set()
                if not release_write.wait(ROUTING_DEADLINE_SECONDS):
                    raise TimeoutError('test host write was not released')
                write(frame)

            def waiting_finish(sequence, cancelled):
                finish_started.set()
                finish(sequence, cancelled)

            def credit(sequence):
                try:
                    bridge.credit(sequence)
                except OSError as error:
                    failures.append(error)

            module.write_message(peer, json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode())
            worker = threading.Thread(target=module.serve_local_client,
                                      args=(client, bridge, slots), daemon=True)
            worker.start()
            request = module.read_message(remote)
            sequence = struct.unpack(
                '>Q', request[module.HEADER_BYTES - module.REQUEST_ID_BYTES:module.HEADER_BYTES])[0]
            buffered = 0
            while True:
                try:
                    buffered += host.send(b'x' * HOST_SEND_BUFFER_BYTES, socket.MSG_DONTWAIT)
                except BlockingIOError:
                    break
            self.assertGreater(buffered, 0)
            writer = threading.Thread(target=credit, args=(sequence,), daemon=True)
            try:
                with mock.patch.object(bridge, 'write_host_message', side_effect=waiting_write), \
                        mock.patch.object(bridge, 'finish', side_effect=waiting_finish):
                    writer.start()
                    self.assertTrue(write_started.wait(ROUTING_DEADLINE_SECONDS))
                    peer.close()
                    self.assertTrue(finish_started.wait(ROUTING_DEADLINE_SECONDS))
                    release_write.set()
                    worker.join(ROUTING_DEADLINE_SECONDS)
                    writer.join(ROUTING_DEADLINE_SECONDS)
                self.assertFalse(worker.is_alive())
                self.assertFalse(writer.is_alive())
                self.assertEqual(len(failures), 1)
                self.assertIsInstance(failures[0], TimeoutError)
                self.assertTrue(bridge.failed)
                self.assertEqual(len(bridge.mailboxes), 0)
                self.assertTrue(slots.acquire(blocking=False))
                slots.release()
            finally:
                release_write.set()
                remote.close()
                worker.join(ROUTING_DEADLINE_SECONDS)
                writer.join(ROUTING_DEADLINE_SECONDS)

    def test_origin_tcp_disconnect_after_first_reply_releases_pending_slot(self):
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            host, remote = socket.socketpair()
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as http, \
                    host, remote:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(ROUTING_DEADLINE_SECONDS)
                remote.settimeout(ROUTING_DEADLINE_SECONDS)
                bridge = self.bridge_for(host)
                slots = threading.BoundedSemaphore(1)

                def serve_one():
                    client = listener.accept()[0]
                    self.assertTrue(slots.acquire(blocking=False))
                    module.serve_local_client(client, bridge, slots)

                local_worker = threading.Thread(target=serve_one)
                http_worker = threading.Thread(target=http.handle_request)
                with mock.patch.object(module, 'SOCKET_PATH', path):
                    local_worker.start()
                    http_worker.start()
                    origin = socket.create_connection(http.server_address)
                    origin.settimeout(ROUTING_DEADLINE_SECONDS)
                    origin.sendall(b'GET /package/cache.nixos.org/nix/store HTTP/1.1\r\n'
                                   b'Host: localhost\r\n\r\n')
                    request = module.read_message(remote)
                    self.assertEqual(request[module.HEADER_BYTES], module.EGRESS_REQUEST)
                    module.write_message(
                        remote,
                        request[:module.HEADER_BYTES - module.REQUEST_ID_BYTES] +
                        struct.pack('>Q', 1) +
                        request[module.HEADER_BYTES - module.REQUEST_ID_BYTES:module.HEADER_BYTES] +
                        struct.pack('>HI', HTTP_OK, 1),
                    )
                    self.assertIn(b'HTTP/1.1 200', origin.recv(4096))
                    origin.shutdown(socket.SHUT_RDWR)
                    origin.close()
                    credit = module.read_message(remote)
                    cancel = module.read_message(remote)
                    local_worker.join(ROUTING_DEADLINE_SECONDS)
                    http_worker.join(ROUTING_DEADLINE_SECONDS)
                self.assertFalse(local_worker.is_alive())
                self.assertFalse(http_worker.is_alive())
                self.assertEqual(credit[module.HEADER_BYTES], module.EGRESS_CREDIT)
                self.assertEqual(cancel[module.HEADER_BYTES:],
                                 bytes((module.EGRESS_CANCEL,)) +
                                 request[66:module.HEADER_BYTES])
                self.assertTrue(slots.acquire(blocking=False))
                slots.release()

    def test_full_pending_pool_answers_framed_503(self):
        host, remote = socket.socketpair()
        first, first_peer = socket.socketpair()
        second, second_peer = socket.socketpair()
        with host, remote, first, first_peer, second, second_peer:
            remote.settimeout(ROUTING_DEADLINE_SECONDS)
            second_peer.settimeout(ROUTING_DEADLINE_SECONDS)
            listener = mock.Mock()
            listener.accept.side_effect = [(first, None), (second, None), StopIteration]
            with mock.patch.object(module, 'MAX_PENDING_REQUESTS', 1):
                with self.assertRaises(StopIteration):
                    module.serve_local_clients(listener,
                                               module.EgressBridge(host, IDENTITY, CAPABILITY))
            reply = module.read_message(second_peer)
            self.assertEqual(reply, struct.pack('>HI', module.HTTP_SERVICE_UNAVAILABLE, 0))
            self.assertEqual(listener.accept.call_count, 3)
            first_peer.close()

    def test_idle_response_deadline_sends_cancel(self):
        host, remote = socket.socketpair()
        client, peer = socket.socketpair()
        with host, remote, client, peer:
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            module.write_message(peer, json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode())
            worker = threading.Thread(target=module.serve_client, args=(client, bridge))
            remote.settimeout(ROUTING_DEADLINE_SECONDS)
            with mock.patch.object(module, 'FIRST_REPLY_TIMEOUT_SECONDS', SOCKET_TIMEOUT_SECONDS):
                worker.start()
                request = module.read_message(remote)
                cancel = module.read_message(remote)
                worker.join(ROUTING_DEADLINE_SECONDS)
            self.assertFalse(worker.is_alive())
            self.assertEqual(cancel[module.HEADER_BYTES:],
                             bytes((module.EGRESS_CANCEL,)) +
                             request[66:module.HEADER_BYTES])

    def test_oversized_request_is_refused_without_failing_bridge(self):
        host, remote = socket.socketpair()
        with host, remote:
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            with mock.patch.object(module, 'MAX_REQUEST_PAYLOAD', len(b'{}')):
                with self.assertRaisesRegex(ValueError, 'request too large'):
                    bridge.submit(b'overlong')
                request_id, _ = bridge.submit(b'{}')
            request = module.read_message(remote)
            self.assertEqual(request[66:module.HEADER_BYTES], struct.pack('>Q', request_id))
            self.assertFalse(bridge.failed)

    def test_incomplete_client_refusal_and_next_client_reach_host(self):
        host, remote = socket.socketpair()
        stalled, stalled_peer = socket.socketpair()
        client, client_peer = socket.socketpair()
        forwarded = []

        def answer():
            refusal = module.read_message(remote)
            forwarded.append(refusal)
            frame = module.read_message(remote)
            forwarded.append(frame)
            module.write_message(
                remote,
                frame[:module.HEADER_BYTES] + frame[66:module.HEADER_BYTES] +
                struct.pack('>HI', HTTP_OK, 2) + b'ok',
            )

        with host, remote, stalled, stalled_peer, client, client_peer:
            bridge = self.bridge_for(host)
            remote.settimeout(1)
            client_peer.settimeout(1)
            worker = threading.Thread(target=answer)
            worker.start()
            stalled_peer.sendall(struct.pack('>I', 8) + b'{')
            with mock.patch.object(module, 'CLIENT_TIMEOUT_SECONDS', SOCKET_TIMEOUT_SECONDS):
                module.serve_client(stalled, bridge)
                self.assertEqual(bridge.sequence, 1)
                payload = json.dumps({
                    'account_id': ACCOUNT_ID,
                    'url': f'https://{HOST}/',
                    'method': 'GET',
                    'body': [],
                }).encode()
                module.write_message(client_peer, payload)
                module.serve_client(client, bridge)
            worker.join(1)
            self.assertFalse(worker.is_alive())
            self.assertEqual(bridge.sequence, 2)
            self.assertEqual(len(forwarded), 2)
            self.assertEqual(forwarded[0][module.HEADER_BYTES:],
                             bytes((module.EGRESS_REQUEST,)) +
                             struct.pack('>I', module.CREDIT_PER_FRAME) +
                             module.INVALID_EGRESS_REQUEST)
            self.assertEqual(json.loads(forwarded[1][module.HEADER_BYTES + 5:])['account_id'],
                               ACCOUNT_ID)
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
            request_id = request[module.HEADER_BYTES - module.REQUEST_ID_BYTES:module.HEADER_BYTES]
            for index, chunk in enumerate(chunks, 1):
                payload = struct.pack('>HI', HTTP_OK, len(body)) + chunk if index == 1 else chunk
                module.write_message(remote, header + struct.pack('>Q', index) + request_id + payload)

        with host, remote, client, client_peer:
            bridge = self.bridge_for(host)
            remote.settimeout(1)
            client_peer.settimeout(1)
            worker = threading.Thread(target=answer)
            sequences = []
            server = threading.Thread(target=lambda: sequences.append(
                module.serve_client(client, bridge)))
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
            self.assertEqual(sequences, [None])
            self.assertEqual(replies[0][:module.STATUS_BYTES + module.LENGTH_BYTES],
                             struct.pack('>HI', HTTP_OK, LARGE_REPLY_BYTES))
            self.assertEqual(replies[0][module.STATUS_BYTES + module.LENGTH_BYTES:] +
                             b''.join(replies[1:]), body)

    def test_stream_frame_reaches_client_before_host_finishes(self):
        host, remote = socket.socketpair()
        client, client_peer = socket.socketpair()
        release = threading.Event()
        first = b'data: one\n\n'

        def answer():
            request = module.read_message(remote)
            header = request[:module.HEADER_BYTES - 8]
            request_id = request[module.HEADER_BYTES - module.REQUEST_ID_BYTES:module.HEADER_BYTES]
            module.write_message(remote, header + struct.pack('>Q', 1) + request_id + struct.pack('>HI', HTTP_OK,
                                                                module.STREAM_LENGTH))
            module.write_message(remote, header + struct.pack('>Q', 2) + request_id +
                                 bytes((module.STREAM_DATA,)) + first)
            if release.wait(1):
                module.write_message(remote, header + struct.pack('>Q', 3) + request_id +
                                     bytes((module.STREAM_END,)))

        with host, remote, client, client_peer:
            bridge = self.bridge_for(host)
            remote.settimeout(1)
            client_peer.settimeout(1)
            worker = threading.Thread(target=answer)
            server = threading.Thread(target=lambda: module.serve_client(client, bridge))
            worker.start()
            module.write_message(client_peer, json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode())
            server.start()
            self.assertEqual(module.read_message(client_peer),
                             struct.pack('>HI', HTTP_OK, module.STREAM_LENGTH))
            self.assertEqual(module.read_message(client_peer),
                             bytes((module.STREAM_DATA,)) + first)
            release.set()
            self.assertEqual(module.read_message(client_peer), bytes((module.STREAM_END,)))
            server.join(1)
            worker.join(1)
            self.assertFalse(server.is_alive())
            self.assertFalse(worker.is_alive())

    def test_second_client_completes_while_first_stream_remains_open(self):
        host, remote = socket.socketpair()
        first, first_peer = socket.socketpair()
        second, second_peer = socket.socketpair()
        first_forwarded = threading.Event()
        release = threading.Event()
        event = b'data: one\n\n'

        def answer():
            first_request = module.read_message(remote)
            first_id = first_request[66:module.HEADER_BYTES]
            first_forwarded.set()
            header = first_request[:66]
            module.write_message(remote, header + struct.pack('>Q', 1) + first_id +
                                 struct.pack('>HI', HTTP_OK, module.STREAM_LENGTH))
            module.write_message(remote, header + struct.pack('>Q', 2) + first_id +
                                 bytes((module.STREAM_DATA,)) + event)
            while True:
                second_request = module.read_message(remote)
                if second_request[module.HEADER_BYTES] == module.EGRESS_REQUEST:
                    break
            second_id = second_request[66:module.HEADER_BYTES]
            module.write_message(remote, header + struct.pack('>Q', 3) + second_id +
                                 struct.pack('>HI', HTTP_OK, 2) + b'ok')
            if release.wait(1):
                module.write_message(remote, header + struct.pack('>Q', 4) + first_id +
                                     bytes((module.STREAM_END,)))

        with host, remote, first, first_peer, second, second_peer:
            remote.settimeout(1)
            first_peer.settimeout(1)
            second_peer.settimeout(1)
            payload = json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode()
            module.write_message(first_peer, payload)
            module.write_message(second_peer, payload)
            listener = mock.Mock()
            calls = iter(((first, None), (second, None)))

            def accept():
                result = next(calls)
                if result[0] is second and not first_forwarded.wait(1):
                    raise TimeoutError('first request was not forwarded')
                return result

            listener.accept.side_effect = accept
            worker = threading.Thread(target=answer)
            worker.start()
            try:
                with self.assertRaises(StopIteration):
                    module.serve_local_clients(listener, module.EgressBridge(host, IDENTITY,
                                                                              CAPABILITY))
                self.assertEqual(module.read_message(first_peer),
                                 struct.pack('>HI', HTTP_OK, module.STREAM_LENGTH))
                self.assertEqual(module.read_message(first_peer),
                                 bytes((module.STREAM_DATA,)) + event)
                self.assertEqual(module.read_message(second_peer),
                                 struct.pack('>HI', HTTP_OK, 2) + b'ok')
                self.assertFalse(release.is_set())
                release.set()
                self.assertEqual(module.read_message(first_peer), bytes((module.STREAM_END,)))
            finally:
                release.set()
                worker.join(1)
            self.assertFalse(worker.is_alive())

    def test_disconnected_stream_client_does_not_end_vsock_service(self):
        host, remote = socket.socketpair()
        client, client_peer = socket.socketpair()

        def answer():
            request = module.read_message(remote)
            header = request[:module.HEADER_BYTES - 8]
            request_id = request[module.HEADER_BYTES - module.REQUEST_ID_BYTES:module.HEADER_BYTES]
            module.write_message(remote, header + struct.pack('>Q', 1) + request_id + struct.pack('>HI', HTTP_OK,
                                                                module.STREAM_LENGTH))
            module.write_message(remote, header + struct.pack('>Q', 2) + request_id +
                                 bytes((module.STREAM_DATA,)) + b'data: one\n\n')
            module.write_message(remote, header + struct.pack('>Q', 3) + request_id +
                                 bytes((module.STREAM_END,)))

        with host, remote, client, client_peer:
            bridge = self.bridge_for(host)
            remote.settimeout(1)
            worker = threading.Thread(target=answer)
            worker.start()
            module.write_message(client_peer, json.dumps({
                'account_id': ACCOUNT_ID,
                'url': f'https://{HOST}/',
                'method': 'GET',
                'body': [],
            }).encode())
            client_peer.close()
            module.serve_client(client, bridge)
            self.assertEqual(bridge.sequence, 2)
            worker.join(1)
            self.assertFalse(worker.is_alive())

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

    def test_model_http_bridge_forwards_selected_account_and_host_chunks(self):
        account = '11111111-1111-1111-1111-111111111111'
        body = b'{"stream": true}'
        reply_body = b'data: first\n\ndata: second\n\n'
        forwarded = []
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        first = reply_body[:10]
                        module.write_message(connection,
                                             struct.pack('>HI', HTTP_OK, len(reply_body)) + first)
                        module.write_message(connection, reply_body[len(first):])

                host = threading.Thread(target=answer)
                http_worker = threading.Thread(target=server.serve_forever)
                host.start()
                http_worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request('POST', f'/anthropic/{account}/v1/messages', body,
                                       {'x-api-key': 'guest-token'})
                        response = client.getresponse()
                        self.assertEqual(response.status, HTTP_OK)
                        self.assertEqual(response.getheader('content-type'), 'text/event-stream')
                        self.assertEqual(response.read(), reply_body)
                        client.close()
                finally:
                    server.shutdown()
                    http_worker.join(1)
                    host.join(1)
                self.assertFalse(http_worker.is_alive())
                self.assertFalse(host.is_alive())
                self.assertEqual(len(forwarded), 1)
                self.assertEqual(forwarded[0]['account_id'], account)
                self.assertEqual(forwarded[0]['url'], 'https://api.anthropic.com/v1/messages')
                self.assertEqual(bytes(forwarded[0]['body']), body)
                self.assertIn(['x-api-key', 'guest-token'], forwarded[0]['headers'])

    def test_package_cache_route_forwards_only_pinned_host_get(self):
        forwarded = []
        body = b'cache-object'
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        module.write_message(connection, struct.pack('>HI', HTTP_OK, len(body)) + body)

                host = threading.Thread(target=answer)
                http_worker = threading.Thread(target=server.serve_forever)
                host.start()
                http_worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request('GET', '/package/cache.nixos.org/nar/abc.nar.xz',
                                       headers={'Accept': 'application/x-nix-nar'})
                        response = client.getresponse()
                        self.assertEqual(response.status, HTTP_OK)
                        self.assertEqual(response.getheader('content-type'), 'application/octet-stream')
                        self.assertEqual(response.read(), body)
                        client.close()
                finally:
                    server.shutdown()
                    http_worker.join(1)
                    host.join(1)
                self.assertGreater(len(forwarded), 0)
                self.assertEqual(forwarded[0]['account_id'], '')
                self.assertEqual(forwarded[0]['method'], 'GET')
                self.assertEqual(forwarded[0]['url'], 'https://cache.nixos.org/nar/abc.nar.xz')
                self.assertIn(['accept', 'application/x-nix-nar'], forwarded[0]['headers'])

    def test_package_cache_route_rejects_invalid_paths_and_post(self):
        cases = (('GET', '/package/cache.nixos.org/../secrets'),
                 ('GET', '/package/cache.nixos.org/%2e%2e/secrets'),
                 ('GET', '/package/other.example/nar/object'),
                 ('POST', '/package/cache.nixos.org/nar/object'))
        self.assertGreater(len(cases), 0)
        with module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                for method, path in cases:
                    with self.subTest(method=method, path=path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request(method, path)
                        response = client.getresponse()
                        self.assertEqual(response.status, module.HTTP_BAD_REQUEST)
                        response.read()
                        client.close()
            finally:
                server.shutdown()
                worker.join(1)

    def test_model_http_bridge_delivers_sse_before_host_finishes(self):
        account = '11111111-1111-1111-1111-111111111111'
        first = b'data: one\n\n'
        second = b'data: two\n\n'
        release = threading.Event()
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        module.read_message(connection)
                        module.write_message(connection,
                                             struct.pack('>HI', HTTP_OK, module.STREAM_LENGTH))
                        module.write_message(connection, bytes((module.STREAM_DATA,)) + first)
                        if release.wait(1):
                            module.write_message(connection, bytes((module.STREAM_DATA,)) + second)
                            module.write_message(connection, bytes((module.STREAM_END,)))

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request('POST', f'/anthropic/{account}/v1/messages', b'{}')
                        response = client.getresponse()
                        self.assertEqual(response.status, HTTP_OK)
                        self.assertIsNone(response.getheader('content-length'))
                        self.assertEqual(response.getheader('transfer-encoding'), 'chunked')
                        self.assertEqual(response.getheader('content-type'), 'text/event-stream')
                        self.assertEqual(response.read(len(first)), first)
                        release.set()
                        self.assertEqual(response.read(), second)
                        client.close()
                finally:
                    release.set()
                    server.shutdown()
                    worker.join(1)
                    host.join(1)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())

    def test_model_http_bridge_delivers_chunked_json_before_host_finishes(self):
        account = '11111111-1111-1111-1111-111111111111'
        first = b'{"ok":'
        second = b'true}'
        release = threading.Event()
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        module.read_message(connection)
                        module.write_message(connection,
                                             struct.pack('>HI', HTTP_OK, module.CHUNKED_LENGTH))
                        module.write_message(connection, bytes((module.STREAM_DATA,)) + first)
                        if release.wait(1):
                            module.write_message(connection, bytes((module.STREAM_DATA,)) + second)
                            module.write_message(connection, bytes((module.STREAM_END,)))

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request('POST', f'/anthropic/{account}/v1/messages', b'{}')
                        response = client.getresponse()
                        self.assertEqual(response.status, HTTP_OK)
                        self.assertEqual(response.getheader('transfer-encoding'), 'chunked')
                        self.assertEqual(response.getheader('content-type'), 'application/json')
                        self.assertEqual(response.read(len(first)), first)
                        release.set()
                        self.assertEqual(response.read(), second)
                        client.close()
                finally:
                    release.set()
                    server.shutdown()
                    worker.join(1)
                    host.join(1)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())

    def test_model_http_bridge_omits_framing_for_bodyless_statuses(self):
        account = '11111111-1111-1111-1111-111111111111'
        cases = [(status, framing) for status in sorted(module.BODYLESS_RESPONSE_STATUSES)
                 for framing in (0, module.CHUNKED_LENGTH, module.STREAM_LENGTH)]
        observed = Counter()
        closed = Counter()
        stop = threading.Event()
        write_message = module.write_message

        def write_before_peer_close(connection, payload):
            write_message(connection, payload)
            if len(payload) == module.STATUS_BYTES + module.LENGTH_BYTES:
                status, framing = struct.unpack('>HI', payload)
                if status in module.BODYLESS_RESPONSE_STATUSES:
                    self.assertEqual(connection.recv(module.DISCONNECT_PEEK_BYTES), b'')
                    closed[status, framing] += 1

        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(len(cases))
                listener.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)

                def answer():
                    for status, framing in cases * BODYLESS_RESPONSE_ITERATIONS:
                        if stop.is_set():
                            return
                        with listener.accept()[0] as connection:
                            connection.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)
                            module.read_message(connection)
                            module.write_message(connection, struct.pack('>HI', status, framing))

                with mock.patch.object(module, 'SOCKET_PATH', path), \
                        mock.patch.object(module, 'write_message', side_effect=write_before_peer_close), \
                        ThreadPoolExecutor(max_workers=1) as executor:
                    host = executor.submit(answer)
                    worker = threading.Thread(target=server.serve_forever)
                    worker.start()
                    try:
                        for status, framing in cases * BODYLESS_RESPONSE_ITERATIONS:
                            with closing(http.client.HTTPConnection(
                                    module.HTTP_HOST, server.server_port,
                                    timeout=HTTP_FIXTURE_DEADLINE_SECONDS)) as client:
                                client.request('GET', f'/openai/{account}/v1/models')
                                with client.getresponse() as response:
                                    self.assertEqual(response.status, status)
                                    self.assertIsNone(response.getheader('transfer-encoding'))
                                    self.assertIsNone(response.getheader('content-length'))
                                    self.assertEqual(response.read(), b'')
                                    observed[response.status, framing] += 1
                    finally:
                        stop.set()
                        server.shutdown()
                        worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)
                        host.result(timeout=HTTP_FIXTURE_DEADLINE_SECONDS)
                    self.assertFalse(worker.is_alive())
        self.assertGreaterEqual(len({status for status, _ in observed}),
                                BODYLESS_STATUS_POPULATION_FLOOR)
        self.assertEqual(observed, Counter({case: BODYLESS_RESPONSE_ITERATIONS for case in cases}))
        self.assertEqual(closed, observed)

    def test_model_http_bridge_bodyless_continue_and_head_responses(self):
        observed = Counter()
        cases = (('POST', HTTPStatus.CONTINUE), ('HEAD', HTTPStatus.NOT_IMPLEMENTED))
        with module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                for method, status in cases * BODYLESS_RESPONSE_ITERATIONS:
                    with socket.create_connection(server.server_address,
                                                  timeout=HTTP_FIXTURE_DEADLINE_SECONDS) as client:
                        headers = 'Expect: 100-continue\r\n' if method == 'POST' else ''
                        client.sendall((f'{method} /invalid {module.HTTP_PROTOCOL}\r\n'
                                        f'Host: localhost\r\nContent-Length: 0\r\n'
                                        f'{headers}\r\n').encode())
                        with client.makefile('rb') as response:
                            version, code, _reason = response.readline().split(b' ', 2)
                            self.assertEqual(version, module.HTTP_PROTOCOL.encode())
                            self.assertEqual(int(code), status)
                            response_headers = http.client.parse_headers(response)
                            self.assertIsNone(response_headers.get('Transfer-Encoding'))
                            if status == HTTPStatus.CONTINUE:
                                self.assertIsNone(response_headers.get('Content-Length'))
                                self.assertEqual(response.readline(),
                                                 f'{module.HTTP_PROTOCOL} '
                                                 f'{HTTPStatus.BAD_REQUEST.value} '
                                                 f'{HTTPStatus.BAD_REQUEST.phrase}\r\n'.encode())
                                final_headers = http.client.parse_headers(response)
                                self.assertEqual(len(response.read()),
                                                 int(final_headers['Content-Length']))
                            else:
                                self.assertEqual(response.read(), b'')
                            observed[method, status] += 1
            finally:
                server.shutdown()
                worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)
            self.assertFalse(worker.is_alive())
        self.assertGreaterEqual(len(observed), BODYLESS_STATUS_POPULATION_FLOOR)
        self.assertEqual(observed, Counter({case: BODYLESS_RESPONSE_ITERATIONS for case in cases}))

    def test_model_http_bridge_reports_midstream_failure(self):
        account = '11111111-1111-1111-1111-111111111111'
        first = b'data: one\n\n'
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        module.read_message(connection)
                        module.write_message(connection,
                                             struct.pack('>HI', HTTP_OK, module.STREAM_LENGTH))
                        module.write_message(connection, bytes((module.STREAM_DATA,)) + first)
                        module.write_message(connection, bytes((module.STREAM_FAILED,)))

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request('POST', f'/anthropic/{account}/v1/messages', b'{}')
                        response = client.getresponse()
                        self.assertEqual(response.status, HTTP_OK)
                        with self.assertRaises(http.client.IncompleteRead) as caught:
                            response.read()
                        self.assertEqual(caught.exception.partial, first)
                        client.close()
                finally:
                    server.shutdown()
                    worker.join(1)
                    host.join(1)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())

    def test_client_close_after_completed_stream_is_not_a_refusal(self):
        account = '11111111-1111-1111-1111-111111111111'
        completed = b'event: response.created\ndata: {}\n\nevent: response.completed\r\ndata: {}\r\n\r\n'
        midstream = b'event: response.completed\ndata: {}\nevent: response.output_text.delta\n'
        cases = [
            (completed, module.ClientDisconnected, 0),
            (completed, BrokenPipeError, 0),
            (completed, ConnectionResetError, 0),
            (midstream, module.ClientDisconnected, 1),
            (midstream, BrokenPipeError, 1),
            (b'', module.ClientDisconnected, 1),
            (completed, ValueError, 1),
        ]
        for body, error, refusals in cases:
            handler = module.ModelHttpHandler.__new__(module.ModelHttpHandler)
            handler.path = f'/chatgpt/{account}/backend-api/codex/responses'
            handler.headers = {}

            def forward(_method, handler=handler, body=body, error=error):
                handler.response_started = True
                for index in range(len(body)):
                    handler.completion.feed(body[index:index + 1])
                raise error('egress client disconnected')

            handler.forward = forward
            with mock.patch.object(module, 'log_refusal') as log:
                handler.handle_model('POST')
            self.assertEqual(log.call_count, refusals, (body, error))
            self.assertTrue(handler.close_connection)

    def test_model_http_bridge_reports_unavailable_host_channel(self):
        account = '11111111-1111-1111-1111-111111111111'
        with tempfile.TemporaryDirectory() as directory, \
                module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
            missing = str(Path(directory) / 'missing.sock')
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                with mock.patch.object(module, 'SOCKET_PATH', missing):
                    client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                        timeout=1)
                    client.request('GET', f'/openai/{account}/v1/models')
                    response = client.getresponse()
                    self.assertEqual(response.status, 503)
                    response.read()
                    client.close()
            finally:
                server.shutdown()
                worker.join(1)
            self.assertFalse(worker.is_alive())

    def test_codex_http_bridge_maps_only_chatgpt_model_path(self):
        account = '22222222-2222-2222-2222-222222222222'
        forwarded = []
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        module.write_message(connection, struct.pack('>HI', HTTP_OK, 2) + b'ok')

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request('GET', f'/chatgpt/{account}/api/auth/session')
                        denied = client.getresponse()
                        self.assertEqual(denied.status, 400)
                        denied.read()
                        client.request('POST',
                                       f'/chatgpt/{account}/backend-api/codex/responses', ZSTD_BODY,
                                       {'Authorization': 'Bearer subscription-token',
                                         'ChatGPT-Account-ID': 'acct-subscription',
                                         'Content-Encoding': 'zstd',
                                         'x-openai-account-routing-override': 'us'})
                        accepted = client.getresponse()
                        self.assertEqual(accepted.status, HTTP_OK)
                        self.assertEqual(accepted.read(), b'ok')
                        client.close()
                finally:
                    server.shutdown()
                    worker.join(1)
                    host.join(1)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())
                self.assertEqual(len(forwarded), 1)
                self.assertEqual(forwarded[0]['account_id'], account)
                self.assertEqual(forwarded[0]['url'],
                                 'https://chatgpt.com/backend-api/codex/responses')
                self.assertEqual(bytes(forwarded[0]['body']), ZSTD_BODY)
                self.assertIn(['authorization', 'Bearer subscription-token'],
                              forwarded[0]['headers'])
                self.assertIn(['chatgpt-account-id', 'acct-subscription'],
                              forwarded[0]['headers'])
                self.assertIn(['content-encoding', 'zstd'], forwarded[0]['headers'])
                self.assertIn(['x-openai-account-routing-override', 'us'],
                              forwarded[0]['headers'])

    def test_codex_workspace_routing_forwards_selected_account_to_discovered_allowlisted_host(self):
        account = '22222222-2222-2222-2222-222222222222'
        other_account = '33333333-3333-3333-3333-333333333333'
        routed = json.dumps({'accounts': [
            {'id': UNRELATED_CHATGPT_ACCOUNT, 'account_routing_override': module.ROUTING_US},
            {'id': SELECTED_CHATGPT_ACCOUNT, 'workspace_backend_origin': GOV_ORIGIN,
             'account_routing_override': module.ROUTING_US},
        ]}).encode()
        unconstrained = json.dumps({'accounts': [
            {'id': SELECTED_CHATGPT_ACCOUNT,
             'workspace_backend_origin': module.ROUTING_NO_CONSTRAINT,
             'account_routing_override': module.ROUTING_NO_CONSTRAINT},
        ]}).encode()
        bundle_response = b'{"config_toml":null,"requirements_toml":null}'
        non_chatgpt_routes = (f'/anthropic/{account}/v1/messages',
                              f'/openai/{account}/v1/responses')
        replies = [bundle_response, routed, bundle_response, b'ok', b'ok', b'ok',
                   unconstrained, b'ok'] + [b'ok'] * len(non_chatgpt_routes)
        forwarded = []
        check = 'backend-api/wham/accounts/check'
        bundle = 'backend-api/wham/config/bundle'
        model = 'backend-api/codex/responses'
        invalid_fedramp_requests = (('POST', model, 'false'),
                                    ('POST', model, 'True'),
                                    ('GET', bundle, '1'))
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(len(replies))
                listener.settimeout(1)

                def answer():
                    for reply in replies:
                        with listener.accept()[0] as connection:
                            forwarded.append(json.loads(module.read_message(connection)))
                            if reply == routed:
                                module.write_message(connection,
                                                     struct.pack('>HI', HTTP_OK,
                                                                 module.CHUNKED_LENGTH))
                                module.write_message(connection,
                                                     bytes((module.STREAM_DATA,)) + reply)
                                module.write_message(connection,
                                                     bytes((module.STREAM_END,)))
                            else:
                                module.write_message(connection,
                                                     struct.pack('>HI', HTTP_OK, len(reply)) + reply)

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()

                def send(client, method, route, chatgpt_account=SELECTED_CHATGPT_ACCOUNT,
                         extra=None, fedramp=module.FEDRAMP_TRUE):
                    headers = {'Authorization': 'Bearer subscription-token'}
                    if chatgpt_account is not None:
                        headers[module.CHATGPT_ACCOUNT_HEADER] = chatgpt_account
                    if fedramp is not None:
                        headers[module.FEDRAMP_HEADER] = fedramp
                    headers.update(extra or {})
                    client.request(method, route, b'{}' if method == 'POST' else None, headers)
                    response = client.getresponse()
                    return response.status, response.read()

                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path), \
                            mock.patch.object(module, 'WORKSPACE_ROUTES', module.WorkspaceRoutes()):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        refused = [
                            ('POST', f'/chatgpt/{account}/{check}', {}),
                            ('GET', f'/chatgpt/{account}/{check}?expand=true', {}),
                            ('GET', f'/chatgpt/{account}/backend-api/wham/accounts/other', {}),
                            ('POST', f'/chatgpt/{account}/{bundle}', {}),
                            ('GET', f'/chatgpt/{account}/{bundle}?expand=true', {}),
                            ('GET', f'/chatgpt/{account}/{bundle}?', {}),
                            ('GET', f'/chatgpt/{account}/{bundle}/other', {}),
                            ('GET', f'/chatgpt/{account}/backend-api/codex/../wham/config/bundle',
                             {}),
                            ('POST', f'/chatgpt/{account}/backend-api/codex/../wham/accounts/check',
                             {}),
                            ('GET', f'/chatgpt/{account}/backend-api/codex/%2e%2e/wham/accounts/check',
                             {}),
                            ('POST', f'/chatgpt/{account}/{model}',
                             {module.ACCOUNT_ROUTING_HEADER: 'eu'}),
                        ]
                        self.assertGreater(len(refused), 0)
                        for method, route, extra in refused:
                            with self.subTest(method=method, route=route):
                                status, _ = send(client, method, route, extra=extra)
                                self.assertEqual(status, module.HTTP_BAD_REQUEST)
                        self.assertGreater(len(invalid_fedramp_requests), 0)
                        for method, path, fedramp in invalid_fedramp_requests:
                            with self.subTest(method=method, path=path, fedramp=fedramp):
                                status, _ = send(client, method,
                                                 f'/chatgpt/{account}/{path}', fedramp=fedramp)
                                self.assertEqual(status, module.HTTP_BAD_REQUEST)
                        self.assertGreater(len(non_chatgpt_routes), 0)
                        for route in non_chatgpt_routes:
                            with self.subTest(route=route, fedramp=module.FEDRAMP_TRUE):
                                status, _ = send(client, 'POST', route,
                                                 chatgpt_account=None)
                                self.assertEqual(status, module.HTTP_BAD_REQUEST)
                        status, body = send(client, 'GET', f'/chatgpt/{account}/{bundle}')
                        self.assertEqual((status, body), (HTTP_OK, bundle_response))
                        status, body = send(client, 'GET', f'/chatgpt/{account}/{check}')
                        self.assertEqual(status, HTTP_OK)
                        delivered = json.loads(body)
                        status, body = send(client, 'GET', f'/chatgpt/{account}/{bundle}')
                        self.assertEqual((status, body), (HTTP_OK, bundle_response))
                        routing = {module.ACCOUNT_ROUTING_HEADER: module.ROUTING_US}
                        for route, chatgpt_account in [
                                (f'/chatgpt/{account}/{model}', SELECTED_CHATGPT_ACCOUNT),
                                (f'/chatgpt/{account}/{model}', UNRELATED_CHATGPT_ACCOUNT),
                                (f'/chatgpt/{other_account}/{model}', SELECTED_CHATGPT_ACCOUNT)]:
                            status, body = send(client, 'POST', route, chatgpt_account, routing)
                            self.assertEqual((status, body), (HTTP_OK, b'ok'))
                        status, body = send(client, 'GET', f'/chatgpt/{account}/{check}')
                        self.assertEqual(status, HTTP_OK)
                        self.assertEqual(body, unconstrained)
                        status, body = send(client, 'POST', f'/chatgpt/{account}/{model}')
                        self.assertEqual((status, body), (HTTP_OK, b'ok'))
                        for route in non_chatgpt_routes:
                            with self.subTest(route=route, fedramp=None):
                                status, body = send(client, 'POST', route,
                                                    chatgpt_account=None, fedramp=None)
                                self.assertEqual((status, body), (HTTP_OK, b'ok'))
                        client.close()
                finally:
                    server.shutdown()
                    worker.join(1)
                    host.join(1)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())
                self.assertEqual(delivered['accounts'][0],
                                 {'id': UNRELATED_CHATGPT_ACCOUNT,
                                  'account_routing_override': module.ROUTING_US})
                self.assertEqual(delivered['accounts'][1]['workspace_backend_origin'],
                                 module.CHATGPT_PROXY_TLS_ORIGIN)
                self.assertEqual(delivered['accounts'][1]['account_routing_override'],
                                 module.ROUTING_US)
                self.assertEqual([(entry['method'], entry['url']) for entry in forwarded], [
                    ('GET', f'https://chatgpt.com/{bundle}'),
                    ('GET', f'https://chatgpt.com/{check}'),
                    ('GET', f'https://chatgpt.com/{bundle}'),
                    ('POST', f'https://gov.chatgpt.com/{model}'),
                    ('POST', f'https://chatgpt.com/{model}'),
                    ('POST', f'https://chatgpt.com/{model}'),
                    ('GET', f'https://chatgpt.com/{check}'),
                    ('POST', f'https://chatgpt.com/{model}'),
                    ('POST', f"https://{module.MODEL_ORIGINS['anthropic']}/v1/messages"),
                    ('POST', f"https://{module.MODEL_ORIGINS['openai']}/v1/responses"),
                ])
                self.assertIn(['x-openai-account-routing-override', module.ROUTING_US],
                              forwarded[3]['headers'])
                self.assertEqual(len(forwarded), len(replies))
                for entry in forwarded[:-len(non_chatgpt_routes)]:
                    self.assertIn([module.FEDRAMP_HEADER, 'true'], entry['headers'])
                for entry in forwarded[-len(non_chatgpt_routes):]:
                    self.assertNotIn(module.FEDRAMP_HEADER,
                                     [name for name, _ in entry['headers']])

    def test_codex_workspace_route_survives_failed_and_pending_discovery(self):
        account = '22222222-2222-2222-2222-222222222222'
        check = f'/chatgpt/{account}/backend-api/wham/accounts/check'
        model = f'/chatgpt/{account}/backend-api/codex/responses'
        selected = SELECTED_CHATGPT_ACCOUNT
        replacement = json.dumps({'accounts': [{
            'id': selected, 'workspace_backend_origin': 'https://chatgpt.com',
            'account_routing_override': module.ROUTING_US,
        }]}).encode()
        missing_selected = json.dumps({'accounts': [{'id': UNRELATED_CHATGPT_ACCOUNT}]}).encode()
        invalid_other_account = json.dumps({'accounts': [
            {'id': selected, 'workspace_backend_origin': 'https://chatgpt.com',
             'account_routing_override': module.ROUTING_US},
            {'workspace_backend_origin': GOV_ORIGIN},
        ]}).encode()
        forwarded = []
        pending = threading.Event()
        release = threading.Event()
        discovery_result = []

        def send(client, method, route):
            client.request(method, route, b'{}' if method == 'POST' else None,
                           {'ChatGPT-Account-ID': selected})
            response = client.getresponse()
            return response.status, response.read()

        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(9)
                listener.settimeout(2)

                def answer_one(status, body):
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        module.write_message(connection,
                                             struct.pack('>HI', status, len(body)) + body)

                def answer():
                    answer_one(module.HTTP_SERVICE_UNAVAILABLE, b'failed')
                    answer_one(HTTP_OK, b'ok')
                    answer_one(HTTP_OK, missing_selected)
                    answer_one(HTTP_OK, b'ok')
                    answer_one(HTTP_OK, invalid_other_account)
                    answer_one(HTTP_OK, b'ok')
                    with listener.accept()[0] as discovery:
                        forwarded.append(json.loads(module.read_message(discovery)))
                        pending.set()
                        answer_one(HTTP_OK, b'ok')
                        if release.wait(2):
                            module.write_message(discovery,
                                                 struct.pack('>HI', HTTP_OK, len(replacement)) +
                                                 replacement)
                    answer_one(HTTP_OK, b'ok')

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    routes = module.WorkspaceRoutes()
                    routes.set(account, selected, 'gov.chatgpt.com')
                    with mock.patch.object(module, 'SOCKET_PATH', path), \
                            mock.patch.object(module, 'WORKSPACE_ROUTES', routes):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=2)
                        self.assertEqual(send(client, 'GET', check),
                                         (module.HTTP_SERVICE_UNAVAILABLE, b'failed'))
                        self.assertEqual(send(client, 'POST', model), (HTTP_OK, b'ok'))
                        self.assertEqual(send(client, 'GET', check), (HTTP_OK, missing_selected))
                        self.assertEqual(send(client, 'POST', model), (HTTP_OK, b'ok'))
                        self.assertEqual(send(client, 'GET', check)[0],
                                         module.HTTP_SERVICE_UNAVAILABLE)
                        self.assertEqual(send(client, 'POST', model), (HTTP_OK, b'ok'))

                        def discover():
                            discovery_client = http.client.HTTPConnection(
                                module.HTTP_HOST, server.server_port, timeout=2)
                            try:
                                discovery_result.append(send(discovery_client, 'GET', check))
                            finally:
                                discovery_client.close()

                        discovery = threading.Thread(target=discover)
                        discovery.start()
                        self.assertTrue(pending.wait(2))
                        self.assertEqual(send(client, 'POST', model), (HTTP_OK, b'ok'))
                        release.set()
                        discovery.join(2)
                        self.assertFalse(discovery.is_alive())
                        self.assertEqual(len(discovery_result), 1)
                        self.assertEqual(discovery_result[0][0], HTTP_OK)
                        self.assertEqual(send(client, 'POST', model), (HTTP_OK, b'ok'))
                        client.close()
                finally:
                    release.set()
                    server.shutdown()
                    worker.join(2)
                    host.join(2)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())
                self.assertEqual(len(forwarded), 9)
                self.assertEqual([entry['url'] for entry in forwarded], [
                    'https://chatgpt.com/backend-api/wham/accounts/check',
                    'https://gov.chatgpt.com/backend-api/codex/responses',
                    'https://chatgpt.com/backend-api/wham/accounts/check',
                    'https://gov.chatgpt.com/backend-api/codex/responses',
                    'https://chatgpt.com/backend-api/wham/accounts/check',
                    'https://gov.chatgpt.com/backend-api/codex/responses',
                    'https://chatgpt.com/backend-api/wham/accounts/check',
                    'https://gov.chatgpt.com/backend-api/codex/responses',
                    'https://chatgpt.com/backend-api/codex/responses',
                ])

    def test_codex_workspace_routing_without_selected_account_header_fails_closed(self):
        account = '22222222-2222-2222-2222-222222222222'
        reply = json.dumps({'accounts': [{
            'id': SELECTED_CHATGPT_ACCOUNT, 'workspace_backend_origin': GOV_ORIGIN,
            'account_routing_override': module.ROUTING_US,
        }]}).encode()
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        module.read_message(connection)
                        module.write_message(connection,
                                             struct.pack('>HI', HTTP_OK, len(reply)) + reply)

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request('GET', f'/chatgpt/{account}/backend-api/wham/accounts/check')
                        response = client.getresponse()
                        self.assertEqual(response.status, module.HTTP_SERVICE_UNAVAILABLE)
                        self.assertNotIn(GOV_ORIGIN.encode(), response.read())
                        client.close()
                finally:
                    server.shutdown()
                    worker.join(1)
                    host.join(1)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())

    def test_codex_workspace_routing_passes_through_responses_without_selected_route(self):
        bodies = {
            'unrelated account without origin, selected unconstrained': ({'accounts': [
                {'id': UNRELATED_CHATGPT_ACCOUNT},
                {'id': SELECTED_CHATGPT_ACCOUNT,
                  'workspace_backend_origin': module.ROUTING_NO_CONSTRAINT,
                  'account_routing_override': module.ROUTING_US_CR}]},
                  module.MODEL_ORIGINS['chatgpt']),
            'selected without origin': ({'accounts': [
                {'id': SELECTED_CHATGPT_ACCOUNT, 'account_routing_override': module.ROUTING_US}]},
                None),
            'selected absent': ({'accounts': [
                {'id': UNRELATED_CHATGPT_ACCOUNT, 'workspace_backend_origin': GOV_ORIGIN,
                  'account_routing_override': module.ROUTING_US}]}, None),
            'selected duplicated': ({'accounts': [
                {'id': SELECTED_CHATGPT_ACCOUNT, 'workspace_backend_origin': GOV_ORIGIN,
                  'account_routing_override': module.ROUTING_US},
                {'id': SELECTED_CHATGPT_ACCOUNT, 'workspace_backend_origin': GOV_ORIGIN,
                  'account_routing_override': module.ROUTING_US}]}, None),
            'account map': ({'accounts': {SELECTED_CHATGPT_ACCOUNT: {'account': {}}},
                             'account_ordering': [SELECTED_CHATGPT_ACCOUNT]}, None),
            'accounts absent': ({}, None),
        }
        self.assertEqual(len(bodies), 6)
        for name, (response, expected_host) in bodies.items():
            with self.subTest(name=name):
                body = json.dumps(response).encode()
                self.assertEqual(module.proxied_workspace_routing_response(
                    body, SELECTED_CHATGPT_ACCOUNT), (body, expected_host))

    def test_codex_workspace_routing_rewrites_only_allowlisted_selected_origin(self):
        origins = {
            'https://chatgpt.com': 'chatgpt.com',
            'https://chatgpt.com/': 'chatgpt.com',
            GOV_ORIGIN: 'gov.chatgpt.com',
            'https://GOV.chatgpt.com:443': 'gov.chatgpt.com',
        }
        self.assertEqual(len(origins), 4)
        for origin, expected in origins.items():
            with self.subTest(origin=origin):
                body = json.dumps({'accounts': [
                    {'id': UNRELATED_CHATGPT_ACCOUNT, 'workspace_backend_origin': origin,
                     'account_routing_override': module.ROUTING_US},
                    {'id': SELECTED_CHATGPT_ACCOUNT, 'workspace_backend_origin': origin,
                     'account_routing_override': module.ROUTING_US_CR},
                ]}).encode()
                rewritten, host = module.proxied_workspace_routing_response(
                    body, SELECTED_CHATGPT_ACCOUNT)
                delivered = json.loads(rewritten)
                self.assertEqual(host, expected)
                self.assertEqual(delivered['accounts'][0]['workspace_backend_origin'], origin)
                self.assertEqual(delivered['accounts'][1]['workspace_backend_origin'],
                                 module.CHATGPT_PROXY_TLS_ORIGIN)
                self.assertEqual(delivered['accounts'][1]['account_routing_override'],
                                 module.ROUTING_US_CR)

    def test_codex_workspace_routing_refuses_unlisted_or_invalid_selected_origin(self):
        origins = ('http://gov.chatgpt.com', 'https://example.com', 'https://example.com:8443',
                   'https://gov.chatgpt.com:8443', 'https://chatgpt.com.evil.com',
                   'https://evilchatgpt.com', 'https://gov.chatgpt.com.',
                   'https://gov.chatgpt.com/backend-api/', 'https://gov.chatgpt.com?query',
                   'https://gov.chatgpt.com#fragment', 'https://user:pass@gov.chatgpt.com',
                   'https://gov.chatgpt.com:bad', 'https://', ' https://gov.chatgpt.com', 7)
        self.assertEqual(len(origins), 15)
        for origin in origins:
            with self.subTest(origin=origin):
                body = json.dumps({'accounts': [{
                    'id': SELECTED_CHATGPT_ACCOUNT, 'workspace_backend_origin': origin,
                    'account_routing_override': module.ROUTING_US,
                }]}).encode()
                with self.assertRaises(ValueError):
                    module.proxied_workspace_routing_response(body, SELECTED_CHATGPT_ACCOUNT)

    def test_codex_workspace_routing_refuses_unknown_routing_override(self):
        overrides = ('eu', '', None, module.ROUTING_US.upper())
        self.assertEqual(len(overrides), 4)
        for override in overrides:
            with self.subTest(override=override):
                body = json.dumps({'accounts': [{
                    'id': SELECTED_CHATGPT_ACCOUNT, 'workspace_backend_origin': GOV_ORIGIN,
                    'account_routing_override': override,
                }]}).encode()
                with self.assertRaises(ValueError):
                    module.proxied_workspace_routing_response(body, SELECTED_CHATGPT_ACCOUNT)

    def test_codex_workspace_routing_refuses_invalid_unrelated_account_fields(self):
        invalid_accounts = (
            None,
            {},
            {'id': 7},
            {'id': UNRELATED_CHATGPT_ACCOUNT, 'plan_type': 7},
            {'id': UNRELATED_CHATGPT_ACCOUNT, 'workspace_backend_origin': 7},
            {'id': UNRELATED_CHATGPT_ACCOUNT, 'account_routing_override': 7},
            {'id': UNRELATED_CHATGPT_ACCOUNT, 'name': 7},
            {'id': UNRELATED_CHATGPT_ACCOUNT, 'profile_picture_url': 7},
            {'id': UNRELATED_CHATGPT_ACCOUNT, 'structure': 7},
        )
        self.assertGreater(len(invalid_accounts), 0)
        for invalid in invalid_accounts:
            with self.subTest(invalid=invalid):
                body = json.dumps({'accounts': [
                    {'id': SELECTED_CHATGPT_ACCOUNT,
                     'workspace_backend_origin': GOV_ORIGIN,
                     'account_routing_override': module.ROUTING_US},
                    invalid,
                ]}).encode()
                with self.assertRaises(ValueError):
                    module.proxied_workspace_routing_response(body, SELECTED_CHATGPT_ACCOUNT)

    def test_codex_workspace_routing_refuses_invalid_top_level_fields(self):
        invalid_fields = (
            {'account_ordering': None},
            {'account_ordering': [7]},
            {'default_account_id': 7},
        )
        self.assertGreater(len(invalid_fields), 0)
        for fields in invalid_fields:
            with self.subTest(fields=fields):
                body = json.dumps({'accounts': [
                    {'id': SELECTED_CHATGPT_ACCOUNT,
                     'workspace_backend_origin': GOV_ORIGIN,
                     'account_routing_override': module.ROUTING_US},
                ], **fields}).encode()
                with self.assertRaises(ValueError):
                    module.proxied_workspace_routing_response(body, SELECTED_CHATGPT_ACCOUNT)

    def test_codex_workspace_routing_refuses_expanded_response_above_limit(self):
        response = {'accounts': [{
            'id': SELECTED_CHATGPT_ACCOUNT,
            'workspace_backend_origin': 'https://chatgpt.com',
            'account_routing_override': module.ROUTING_US,
            'name': 'é' * 100,
        }]}
        body = json.dumps(response, separators=(',', ':'), ensure_ascii=False).encode()
        response['accounts'][0]['workspace_backend_origin'] = module.CHATGPT_PROXY_TLS_ORIGIN
        expanded = json.dumps(response, separators=(',', ':'), ensure_ascii=False).encode()
        self.assertGreater(len(expanded), len(body))
        with mock.patch.object(module, 'MAX_RESPONSE_BODY', len(body)):
            with self.assertRaises(ValueError):
                module.proxied_workspace_routing_response(body, SELECTED_CHATGPT_ACCOUNT)

    def test_codex_workspace_routing_refuses_json_codex_cannot_decode(self):
        prefix = json.dumps({'accounts': [{
            'id': SELECTED_CHATGPT_ACCOUNT,
            'workspace_backend_origin': GOV_ORIGIN,
            'account_routing_override': module.ROUTING_US,
        }]}).encode()[:-1]
        invalid_fields = (
            b',"value":1e999}',
            b',"value":18446744073709551616}',
            b',"value":NaN}',
            b',"value":"\\ud800"}',
            b',"accounts":[]}',
        )
        self.assertGreater(len(invalid_fields), 0)
        for field in invalid_fields:
            with self.subTest(field=field):
                with self.assertRaises(ValueError):
                    module.proxied_workspace_routing_response(
                        prefix + field, SELECTED_CHATGPT_ACCOUNT)

    def test_codex_refresh_route_forwards_only_token_post(self):
        account = '22222222-2222-2222-2222-222222222222'
        forwarded = []
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        module.write_message(connection, struct.pack('>HI', HTTP_OK, 2) + b'ok')

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        for method, suffix in (('GET', 'oauth/token'),
                                               ('POST', 'oauth/token?other=1'),
                                               ('POST', 'api/auth/session')):
                            client.request(method, f'/codex-auth/{account}/{suffix}')
                            denied = client.getresponse()
                            self.assertEqual(denied.status, 400)
                            denied.read()
                        client.request('POST', f'/codex-auth/{account}/oauth/token',
                                       b'{"grant_type":"refresh_token"}')
                        accepted = client.getresponse()
                        self.assertEqual(accepted.status, HTTP_OK)
                        self.assertEqual(accepted.read(), b'ok')
                        client.close()
                finally:
                    server.shutdown()
                    worker.join(1)
                    host.join(1)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())
                self.assertEqual(len(forwarded), 1)
                self.assertEqual(forwarded[0]['account_id'], account)
                self.assertEqual(forwarded[0]['url'], 'https://auth.openai.com/oauth/token')

    def test_websocket_upgrade_relays_masked_frames_in_both_directions(self):
        account = '22222222-2222-2222-2222-222222222222'
        key = 'dGhlIHNhbXBsZSBub25jZQ=='
        accept = b's3pPLMBiTxaQ9kYGzzhZRbK+xOo='
        client_frame = b'\x81\x82abcd\x09\x0b'
        server_frame = b'\x81\x02ok'
        forwarded = []
        observed = Counter()
        stop = threading.Event()
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)

                def answer():
                    for _ in range(BODYLESS_RESPONSE_ITERATIONS):
                        if stop.is_set():
                            return
                        with listener.accept()[0] as channel:
                            channel.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)
                            forwarded.append(json.loads(module.read_message(channel)))
                            module.write_message(channel, struct.pack('>HI',
                                module.HTTP_SWITCHING_PROTOCOLS, module.WEBSOCKET_LENGTH) + accept)
                            forwarded.append(module.read_message(channel))
                            module.write_message(channel, bytes((module.STREAM_DATA,)) + server_frame)
                            module.write_message(channel, bytes((module.STREAM_END,)))

                with mock.patch.object(module, 'SOCKET_PATH', path), \
                        ThreadPoolExecutor(max_workers=1) as executor:
                    host = executor.submit(answer)
                    worker = threading.Thread(target=server.serve_forever)
                    worker.start()
                    try:
                        for _ in range(BODYLESS_RESPONSE_ITERATIONS):
                            with socket.create_connection(server.server_address,
                                    timeout=HTTP_FIXTURE_DEADLINE_SECONDS) as client:
                                client.sendall((
                                    f'GET /chatgpt/{account}/backend-api/codex/responses HTTP/1.1\r\n'
                                    'Host: localhost\r\nConnection: keep-alive, Upgrade\r\n'
                                    f'Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n'
                                    f'Sec-WebSocket-Key: {key}\r\n'
                                    'OpenAI-Beta: responses_websockets=2026-02-06\r\n\r\n').encode())
                                with client.makefile('rb') as response:
                                    version, code, _reason = response.readline().split(b' ', 2)
                                    self.assertEqual(version, module.HTTP_PROTOCOL.encode())
                                    self.assertEqual(int(code), module.HTTP_SWITCHING_PROTOCOLS)
                                    headers = http.client.parse_headers(response)
                                    self.assertEqual(headers['Sec-WebSocket-Accept'], accept.decode())
                                    self.assertEqual(headers['Upgrade'], module.WEBSOCKET_PROTOCOL)
                                    self.assertEqual(headers['Connection'].lower(), 'upgrade')
                                    self.assertIsNone(headers.get('Content-Length'))
                                    self.assertIsNone(headers.get('Transfer-Encoding'))
                                    client.sendall(client_frame)
                                    self.assertEqual(response.read(len(server_frame)), server_frame)
                                    self.assertEqual(response.read(), b'')
                                    observed[int(code)] += 1
                    finally:
                        stop.set()
                        server.shutdown()
                        worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)
                        host.result(timeout=HTTP_FIXTURE_DEADLINE_SECONDS)
                    self.assertFalse(worker.is_alive())
        self.assertEqual(observed[module.HTTP_SWITCHING_PROTOCOLS], BODYLESS_RESPONSE_ITERATIONS)
        self.assertEqual(len(forwarded), BODYLESS_RESPONSE_ITERATIONS * 2)
        for request, frame in zip(forwarded[::2], forwarded[1::2]):
            self.assertEqual(request['url'], 'https://chatgpt.com/backend-api/codex/responses')
            self.assertIn(['upgrade', 'websocket'], request['headers'])
            self.assertIn(['openai-beta', 'responses_websockets=2026-02-06'], request['headers'])
            self.assertEqual(frame, client_frame)

    def test_websocket_upgrade_rejects_unapproved_route_without_contacting_host(self):
        account = '22222222-2222-2222-2222-222222222222'
        with module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port, timeout=1)
                client.request('GET', f'/chatgpt/{account}/backend-api/other',
                               headers={'Connection': 'Upgrade', 'Upgrade': 'websocket',
                                        'Sec-WebSocket-Version': '13',
                                        'Sec-WebSocket-Key': 'dGhlIHNhbXBsZSBub25jZQ=='})
                response = client.getresponse()
                self.assertEqual(response.status, module.HTTP_BAD_REQUEST)
                response.read()
                client.close()
            finally:
                server.shutdown()
                worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)

    def test_websocket_bridge_upload_preserves_request_identity_and_chunk_bound(self):
        host, remote = socket.socketpair()
        with host, remote:
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            sequence, _mailbox = bridge.submit(b'{}')
            module.read_message(remote)
            bridge.upload(sequence, b'client-frame')
            frame = module.read_message(remote)
            self.assertEqual(frame[:66], bytes((module.PROTOCOL_VERSION, module.EGRESS_CHANNEL)) + IDENTITY)
            self.assertEqual(frame[module.HEADER_BYTES:], bytes((module.EGRESS_DUPLEX_DATA,)) +
                             struct.pack('>Q', sequence) + b'client-frame')
            with self.assertRaises(ValueError):
                bridge.upload(sequence, bytes(module.DUPLEX_CHUNK_BYTES + 1))
            with self.assertRaises(ValueError):
                bridge.upload(sequence + 1, b'unowned')

    def test_websocket_shutdown_tolerates_closed_socket_and_propagates_other_errors(self):
        stream = mock.Mock()
        closed = 0
        for error_number in (module.errno.ENOTCONN, module.errno.EBADF):
            stream.shutdown.side_effect = OSError(error_number, 'already closed')
            module.shutdown_duplex(stream)
            closed += 1
        self.assertGreater(closed, 0)
        self.assertEqual(stream.shutdown.call_count, closed)
        stream.shutdown.side_effect = OSError(module.errno.EIO, 'unexpected failure')
        with self.assertRaises(OSError) as raised:
            module.shutdown_duplex(stream)
        self.assertEqual(raised.exception.errno, module.errno.EIO)

    def test_websocket_upload_credit_bounds_inflight_guest_frames(self):
        server, client = socket.socketpair()
        with server, client:
            client.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)
            server.settimeout(SOCKET_TIMEOUT_SECONDS)
            mailbox = module.ReplyMailbox()
            bridge = mock.Mock()
            bridge.upload.side_effect = lambda _sequence, _data: uploaded.set()
            uploaded = threading.Event()
            handshake = struct.pack('>HI', module.HTTP_SWITCHING_PROTOCOLS,
                                    module.WEBSOCKET_LENGTH) + b's3pPLMBiTxaQ9kYGzzhZRbK+xOo='
            worker = threading.Thread(target=module.serve_duplex_client,
                                      args=(server, bridge, 1, mailbox, handshake))
            worker.start()
            try:
                self.assertEqual(module.read_message(client), handshake)
                self.assertFalse(uploaded.wait(SOCKET_TIMEOUT_SECONDS * 2))
                module.write_message(client, b'first')
                self.assertTrue(uploaded.wait(HTTP_FIXTURE_DEADLINE_SECONDS))
                uploaded.clear()
                module.write_message(client, b'second')
                self.assertFalse(uploaded.wait(SOCKET_TIMEOUT_SECONDS))
                mailbox.deliver(bytes((module.STREAM_UPLOAD_CREDIT,)))
                self.assertTrue(uploaded.wait(HTTP_FIXTURE_DEADLINE_SECONDS))
                self.assertEqual(bridge.upload.call_args_list,
                                 [mock.call(1, b'first'), mock.call(1, b'second')])
                mailbox.deliver(bytes((module.STREAM_END,)))
                self.assertEqual(module.read_message(client), bytes((module.STREAM_END,)))
            finally:
                mailbox.deliver(bytes((module.STREAM_END,)))
                worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)
            self.assertFalse(worker.is_alive())

    def test_stream_response_requires_true_json_field(self):
        bodies = [
            b'{"stream":true}',
            b'{"stream" : true}',
            b'{"model":"test","stream": true}',
        ]
        self.assertGreater(len(bodies), 0)
        for body in bodies:
            with self.subTest(body=body):
                self.assertTrue(module.is_stream_request(body))
        self.assertFalse(module.is_stream_request(b'{"stream":false}'))
        self.assertFalse(module.is_stream_request(b'{"message":"\\"stream\\":true"}'))
        self.assertFalse(module.is_stream_request(b'not json'))

    def test_refusal_route_names_only_fixed_routes(self):
        account = '22222222-2222-2222-2222-222222222222'
        cases = (
            (f'/chatgpt/{account}/backend-api/wham/accounts/check',
             module.REFUSAL_ROUTE_CHATGPT_ROUTING),
            (f'/chatgpt/{account}/backend-api/wham/config/bundle', module.REFUSAL_ROUTE_CHATGPT_BUNDLE),
            (f'/chatgpt/{account}/backend-api/codex/models?client_version=0.157.0',
             module.REFUSAL_ROUTE_CHATGPT_MODEL),
            (f'/chatgpt/{account}/backend-api/other', module.REFUSAL_ROUTE_INVALID),
            (f'/anthropic/{account}/v1/messages', 'anthropic'),
            (f'/codex-auth/{account}/oauth/token', 'codex-auth'),
            ('/package/cache.nixos.org/nix-cache-info', module.REFUSAL_ROUTE_PACKAGE),
            (f'/{account}/{account}/backend-api/codex/models', module.REFUSAL_ROUTE_INVALID),
            ('/chatgpt', module.REFUSAL_ROUTE_INVALID),
        )
        observed_routes = set()
        for path, expected in cases:
            with self.subTest(path=path):
                route = module.refusal_route(path)
                self.assertEqual(route, expected)
                self.assertNotIn(account, route)
                observed_routes.add(route)
        self.assertGreater(len(observed_routes), 1)

    def test_refusal_detail_keeps_printable_ascii_and_bounds_length(self):
        detail = module.refusal_detail(ValueError('bad\r\n\u00e9' + 'x' * 400))
        self.assertEqual(len(detail), module.MAX_REFUSAL_DETAIL_CHARS)
        self.assertTrue(detail.startswith('bad???'))
        self.assertTrue(all(character.isascii() and character.isprintable()
                            for character in detail))

    def test_workspace_routing_refusal_logs_reason_without_account_or_origin(self):
        account = '22222222-2222-2222-2222-222222222222'
        origin = 'https://workspace.example'
        reply = json.dumps({'accounts': [{
            'id': SELECTED_CHATGPT_ACCOUNT, 'workspace_backend_origin': origin,
            'account_routing_override': module.ROUTING_US,
        }]}).encode()
        log = io.StringIO()
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(1)

                def answer():
                    with listener.accept()[0] as connection:
                        module.read_message(connection)
                        module.write_message(connection,
                                             struct.pack('>HI', HTTP_OK, len(reply)) + reply)

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path), \
                            mock.patch.object(module.sys, 'stderr', log):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=1)
                        client.request('GET', f'/chatgpt/{account}/backend-api/wham/accounts/check',
                                       headers={module.CHATGPT_ACCOUNT_HEADER:
                                                SELECTED_CHATGPT_ACCOUNT})
                        response = client.getresponse()
                        self.assertEqual(response.status, module.HTTP_SERVICE_UNAVAILABLE)
                        response.read()
                        client.close()
                finally:
                    server.shutdown()
                    worker.join(1)
                    host.join(1)
                self.assertFalse(worker.is_alive())
                self.assertFalse(host.is_alive())
        lines = [line for line in log.getvalue().splitlines()
                 if line.startswith(module.REFUSAL_LOG_PREFIX)]
        self.assertEqual(len(lines), 1)
        self.assertIn(f'route={module.REFUSAL_ROUTE_CHATGPT_ROUTING}', lines[0])
        self.assertIn('error=ValueError: workspace backend origin not allowed', lines[0])
        for secret in (account, SELECTED_CHATGPT_ACCOUNT, origin):
            self.assertNotIn(secret, lines[0])

    def test_bridge_refusal_logs_reason_and_releases_slot(self):
        def unavailable(_encoded):
            raise ValueError('egress host unavailable')

        bridge = SimpleNamespace(capability=CAPABILITY, submit=unavailable)
        slots = threading.BoundedSemaphore(1)
        self.assertTrue(slots.acquire(blocking=False))
        log = io.StringIO()
        local, remote = socket.socketpair()
        with remote:
            module.write_message(remote, json.dumps({
                'account_id': ACCOUNT_ID, 'url': f'https://{HOST}/v1', 'method': 'GET', 'body': [],
            }).encode())
            with mock.patch.object(module.sys, 'stderr', log):
                module.serve_local_client(local, bridge, slots)
        self.assertTrue(slots.acquire(blocking=False))
        lines = [line for line in log.getvalue().splitlines()
                 if line.startswith(module.REFUSAL_LOG_PREFIX)]
        self.assertEqual(len(lines), 1)
        self.assertIn(f'route={module.REFUSAL_ROUTE_BRIDGE}', lines[0])
        self.assertIn('error=ValueError: egress host unavailable', lines[0])
        self.assertNotIn(HOST, lines[0])

    def test_http_error_statuses_use_named_constants(self):
        methods = ast.walk(ast.parse(MODULE_PATH.read_text()))
        calls = [node for node in methods if isinstance(node, ast.Call) and
                 isinstance(node.func, ast.Attribute) and node.func.attr == 'send_error']
        self.assertGreaterEqual(len(calls), 3)
        names = {'HTTP_BAD_REQUEST', 'HTTP_REQUEST_TOO_LARGE', 'HTTP_SERVICE_UNAVAILABLE'}
        self.assertEqual({call.args[0].id for call in calls
                          if len(call.args) == 1 and isinstance(call.args[0], ast.Name)}, names)
        self.assertTrue(all(len(call.args) == 1 and isinstance(call.args[0], ast.Name)
                            for call in calls))
