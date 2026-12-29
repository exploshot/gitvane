import importlib.util
import http.client
import io
import json
import re
import socket
import struct
import threading
import unittest
import tempfile
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[3] / 'nix' / 'guest-egress.py'
EGRESS_SOURCE = MODULE_PATH.parents[1] / 'crates' / 'providers' / 'src' / 'egress.rs'
SPEC = importlib.util.spec_from_file_location('guest_egress', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)

IDENTITY = b'1' * 64
CAPABILITY = [7] * 32
SOCKET_TIMEOUT_SECONDS = 0.05
ROUTING_DEADLINE_SECONDS = 1
HTTP_FIXTURE_DEADLINE_SECONDS = 5
HTTP_OK = 200
TUNNEL_HOST = 'daily-cloudcode-pa.googleapis.com'
LARGE_REPLY_BYTES = 128 * 1024
LARGE_REQUEST_BYTES = 3 * 1024 * 1024 + 7
EGRESS_CONTENT_OFFSET = module.HEADER_BYTES
HOST_SEND_BUFFER_BYTES = 4096
SELECTED_CHATGPT_ACCOUNT = 'acct-subscription'
UNRELATED_CHATGPT_ACCOUNT = 'acct-unrelated'
GOV_ORIGIN = 'https://gov.chatgpt.com'


class GuestEgressTests(unittest.TestCase):
    def test_the_clock_is_set_only_to_a_plausible_time_of_the_host(self):
        def bootstrap(host_time):
            return bytes((1, 0)) + IDENTITY + struct.pack(">Q", host_time)

        with mock.patch.object(module.time, 'clock_settime', create=True) as clock:
            for refused in (0, 1, module.HOST_TIME_FLOOR - 1, module.HOST_TIME_CEILING, 2**64 - 1):
                module.set_guest_clock(bootstrap(refused))
            clock.assert_not_called()
            module.set_guest_clock(bootstrap(module.HOST_TIME_FLOOR))
            clock.assert_called_once_with(module.time.CLOCK_REALTIME, module.HOST_TIME_FLOOR)

    def test_service_binds_https_loopback_with_guest_certificate(self):
        addresses = []
        server_type = module.ThreadingHTTPServer
        context = mock.Mock()
        context.wrap_socket.side_effect = lambda connection, server_side: connection

        def server(address, handler):
            addresses.append(address)
            return server_type((address[0], 0), handler)

        with tempfile.TemporaryDirectory() as directory, tempfile.TemporaryFile() as held:
            key, authority_key = (Path(directory) / name for name in ('key.pem', 'ca-key.pem'))
            key.write_bytes(b'leaf key')
            authority_key.write_bytes(b'authority key')
            with mock.patch.object(module, 'ThreadingHTTPServer', side_effect=server), \
                    mock.patch.object(module.ssl, 'SSLContext', return_value=context), \
                    mock.patch.object(module, 'TLS_KEY_PATH', str(key)), \
                    mock.patch.object(module, 'TLS_CA_KEY_PATH', str(authority_key)), \
                    mock.patch.object(module.os, 'memfd_create', return_value=held.fileno(),
                                      create=True), \
                    mock.patch.object(module, 'serve_vsock'):
                module.serve()
            context.load_cert_chain.assert_called_once_with(module.TLS_CERT_PATH, str(key))
            self.assertEqual(list(Path(directory).iterdir()), [])
            held.seek(0)
            self.assertEqual(held.read(), b'authority key')
        self.assertEqual(addresses, [(module.HTTP_HOST, module.HTTP_PORT),
                                     (module.HTTP_HOST, module.HTTPS_PORT),
                                     (module.HTTP_HOST, module.TUNNEL_PORT)])
        self.assertEqual(context.wrap_socket.call_args.kwargs, {'server_side': True})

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

    def post_to_model(self, body, status, reply):
        received = []
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)

                def answer():
                    with listener.accept()[0] as connection:
                        request = json.loads(module.read_message(connection))
                        staged = request.get('staged', 0)
                        raw = module.exact(connection, staged) if staged <= module.MAX_BODY else b''
                        received.append((request, raw))
                        module.write_message(connection, struct.pack('>HI', status, len(reply)) + reply)

                host = threading.Thread(target=answer)
                http_worker = threading.Thread(target=server.serve_forever)
                host.start()
                http_worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path):
                        client = http.client.HTTPConnection(module.HTTP_HOST, server.server_port,
                                                            timeout=HTTP_FIXTURE_DEADLINE_SECONDS)
                        client.request('POST', '/anthropic/00000000-0000-4000-8000-000000000001/v1/messages', body=body)
                        response = client.getresponse()
                        result = response.status, response.read()
                        client.close()
                finally:
                    server.shutdown()
                    http_worker.join(1)
                    host.join(HTTP_FIXTURE_DEADLINE_SECONDS)
        return result, received[0]

    def test_a_long_session_passes_the_model_path_beside_its_header(self):
        body = b'a' * LARGE_REQUEST_BYTES
        result, (request, raw) = self.post_to_model(body, HTTP_OK, b'{}')
        self.assertEqual(result, (HTTP_OK, b'{}'))
        self.assertEqual((request['body'], request['staged']), ([], len(body)))
        self.assertEqual(raw, body)

    def test_a_request_above_the_bound_is_refused_with_a_reason(self):
        size = module.MAX_BODY + 1
        (status, reply), (request, raw) = self.post_to_model(b'a' * size, 403, b'')
        self.assertEqual(status, module.HTTP_REQUEST_TOO_LARGE)
        self.assertIn('32 MiB', json.loads(reply)['error']['message'])
        self.assertEqual((request['staged'], raw), (size, b''))

    def staged_frames(self, staged, body):
        frames = []
        client, service = socket.socketpair()
        host, remote = socket.socketpair()
        with client, host, remote:
            remote.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)
            bridge = module.EgressBridge(host, IDENTITY, CAPABILITY)
            slots = threading.BoundedSemaphore(1)
            slots.acquire()
            worker = threading.Thread(target=module.serve_local_client,
                                      args=(service, bridge, slots))
            worker.start()
            module.write_message(client, json.dumps({
                'account_id': 'account', 'url': 'https://api.anthropic.com/v1/messages',
                'method': 'POST', 'body': [], 'headers': [], 'staged': staged}).encode())
            client.sendall(body)
            while not frames or frames[-1][1] != module.EGRESS_REQUEST:
                frame = module.read_message(remote)
                sequence = struct.unpack('>Q', frame[66:EGRESS_CONTENT_OFFSET])[0]
                frames.append((sequence, frame[EGRESS_CONTENT_OFFSET],
                               frame[EGRESS_CONTENT_OFFSET + 1:]))
            client.close()
            worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)
        return frames

    def test_a_large_body_reaches_the_host_in_bounded_frames_before_its_request(self):
        body = bytes(range(256)) * (LARGE_REQUEST_BYTES // 256)
        frames = self.staged_frames(len(body), body)
        chunks = frames[:-1]
        self.assertEqual([frame[0] for frame in frames], list(range(1, len(frames) + 1)))
        self.assertEqual({opcode for _, opcode, _ in chunks}, {module.EGRESS_BODY})
        self.assertEqual(max(len(content) for _, _, content in chunks), module.BODY_CHUNK_BYTES)
        self.assertEqual(b''.join(content for _, _, content in chunks), body)

    def test_an_oversized_body_is_reported_to_the_host_without_its_bytes(self):
        frames = self.staged_frames(module.MAX_BODY + 1, b'')
        self.assertEqual([(opcode, len(content)) for _, opcode, content in frames[:-1]],
                         [(module.EGRESS_BODY, 0)])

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

    def test_registry_tunnel_forwards_only_bare_gets_for_its_host(self):
        body = b'packument'
        forwarded = []
        contexts = []

        def certificate(host):
            contexts.append(host)
            context = mock.Mock()
            context.wrap_socket.side_effect = lambda connection, server_side: connection.dup()
            return context

        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.ModelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)

                def answer():
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        module.write_message(connection, struct.pack('>HI', HTTP_OK, len(body)) + body)

                def tunnel(authority, method):
                    with socket.create_connection(server.server_address,
                                                  HTTP_FIXTURE_DEADLINE_SECONDS) as client, \
                            client.makefile('rb') as reader:
                        client.sendall(f'CONNECT {authority} HTTP/1.1\r\n\r\n'.encode())
                        status = int(reader.readline().split()[1])
                        if status != HTTP_OK:
                            return status, b''
                        self.assertEqual(reader.readline(), b'\r\n')
                        client.sendall(f'{method} /@scope%2fname?write=true HTTP/1.1\r\n'
                                       'Host: other.example\r\nAuthorization: Bearer secret\r\n'
                                       'Content-Length: 0\r\n\r\n'.encode())
                        response = http.client.HTTPResponse(client, method=method)
                        response.begin()
                        return response.status, response.read()

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path), \
                            mock.patch.object(module.REGISTRY_CERTIFICATES, 'context',
                                              side_effect=certificate):
                        self.assertEqual(tunnel('registry.npmjs.org:443', 'GET'), (HTTP_OK, body))
                        self.assertEqual(tunnel('registry.npmjs.org:443', 'POST')[0],
                                         module.HTTP_BAD_REQUEST)
                        for authority in ('registry.npmjs.org:22', '127.0.0.1:443', 'localhost:443',
                                          'a/b.example:443', 'registry.npmjs.org'):
                            with self.subTest(authority=authority):
                                self.assertEqual(tunnel(authority, 'GET')[0], module.HTTP_FORBIDDEN)
                finally:
                    server.shutdown()
                    worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)
                    host.join(HTTP_FIXTURE_DEADLINE_SECONDS)
        self.assertEqual(contexts, ['registry.npmjs.org'] * 2)
        self.assertEqual(len(forwarded), 1)
        self.assertEqual(forwarded[0]['url'],
                         'https://registry.npmjs.org/@scope%2fname?write=true')
        self.assertEqual(forwarded[0]['headers'], [])
        self.assertEqual(forwarded[0]['account_id'], '')

    def test_a_tunnel_carries_bytes_unchanged_and_ends_when_the_host_ends_it(self):
        opening = bytes(range(256))
        answer_bytes = opening[::-1]
        forwarded = []
        uploaded = bytearray()

        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0),
                                               module.TunnelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)

                def answer():
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        module.write_message(connection, struct.pack(
                            '>HI', HTTP_OK, module.TUNNEL_LENGTH))
                        uploaded.extend(module.read_message(connection))
                        module.write_message(
                            connection, bytes((module.STREAM_DATA,)) + answer_bytes)
                        module.write_message(connection, bytes((module.STREAM_END,)))

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path), \
                            socket.create_connection(server.server_address,
                                                     HTTP_FIXTURE_DEADLINE_SECONDS) as client, \
                            client.makefile('rb') as reader:
                        client.sendall(f'CONNECT {TUNNEL_HOST}:443 HTTP/1.1\r\n\r\n'.encode())
                        self.assertEqual(int(reader.readline().split()[1]), HTTP_OK)
                        self.assertEqual(reader.readline(), b'\r\n')
                        client.sendall(opening)
                        self.assertEqual(reader.read(), answer_bytes)
                finally:
                    server.shutdown()
                    worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)
                    host.join(HTTP_FIXTURE_DEADLINE_SECONDS)
        self.assertEqual(bytes(uploaded), opening)
        self.assertEqual(forwarded, [{
            'account_id': '', 'url': f'https://{TUNNEL_HOST}', 'method': 'CONNECT',
            'body': [], 'headers': [],
        }])

    def test_a_tunnel_the_host_denies_is_never_opened_or_decrypted(self):
        forwarded = []

        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / 'egress.sock')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                    module.ThreadingHTTPServer((module.HTTP_HOST, 0),
                                               module.TunnelHttpHandler) as server:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)

                def answer():
                    with listener.accept()[0] as connection:
                        forwarded.append(json.loads(module.read_message(connection)))
                        module.write_message(connection, struct.pack(
                            '>HI', module.HTTP_FORBIDDEN, 0))

                def status(request):
                    with socket.create_connection(server.server_address,
                                                  HTTP_FIXTURE_DEADLINE_SECONDS) as client, \
                            client.makefile('rb') as reader:
                        client.sendall(f'{request} HTTP/1.1\r\n\r\n'.encode())
                        return int(reader.readline().split()[1])

                host = threading.Thread(target=answer)
                worker = threading.Thread(target=server.serve_forever)
                host.start()
                worker.start()
                try:
                    with mock.patch.object(module, 'SOCKET_PATH', path), \
                            mock.patch.object(module.REGISTRY_CERTIFICATES, 'context') as context:
                        refused = (f'CONNECT {TUNNEL_HOST}:22', 'CONNECT 127.0.0.1:443',
                                   'CONNECT [::1]:443', f'CONNECT {TUNNEL_HOST}',
                                   f'GET https://{TUNNEL_HOST}/')
                        for request in refused:
                            with self.subTest(request=request):
                                self.assertEqual(status(request), module.HTTP_FORBIDDEN)
                        self.assertEqual(status('CONNECT storage.googleapis.com:443'),
                                         module.HTTP_FORBIDDEN)
                    context.assert_not_called()
                finally:
                    server.shutdown()
                    worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)
                    host.join(HTTP_FIXTURE_DEADLINE_SECONDS)
        self.assertEqual([request['url'] for request in forwarded],
                         ['https://storage.googleapis.com'])

    def test_a_tunnel_above_the_limit_is_refused_without_reaching_the_host(self):
        with module.ThreadingHTTPServer((module.HTTP_HOST, 0), module.TunnelHttpHandler) as server, \
                mock.patch.object(module, 'TUNNEL_SLOTS', threading.Semaphore(0)), \
                mock.patch.object(module, 'CLIENT_TIMEOUT_SECONDS', SOCKET_TIMEOUT_SECONDS):
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                with socket.create_connection(server.server_address,
                                              HTTP_FIXTURE_DEADLINE_SECONDS) as client, \
                        client.makefile('rb') as reader:
                    client.sendall(f'CONNECT {TUNNEL_HOST}:443 HTTP/1.1\r\n\r\n'.encode())
                    self.assertEqual(int(reader.readline().split()[1]),
                                     module.HTTP_SERVICE_UNAVAILABLE)
            finally:
                server.shutdown()
                worker.join(HTTP_FIXTURE_DEADLINE_SECONDS)

    def test_the_bridge_relays_a_tunnel_without_the_websocket_size_limit(self):
        mailbox = module.ReplyMailbox()
        bridge = mock.Mock()
        client, remote = socket.socketpair()
        with client, remote:
            client.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)
            remote.settimeout(HTTP_FIXTURE_DEADLINE_SECONDS)
            handshake = struct.pack('>HI', HTTP_OK, module.TUNNEL_LENGTH)
            mailbox.deliver(bytes((module.STREAM_DATA,)) + b'down')
            mailbox.deliver(bytes((module.STREAM_END,)))
            with mock.patch.object(module, 'MAX_RESPONSE_BODY', 1):
                module.serve_duplex_client(client, bridge, 1, mailbox, handshake)
            self.assertEqual(module.read_message(remote), handshake)
            self.assertEqual(module.read_message(remote), bytes((module.STREAM_DATA,)) + b'down')
            self.assertEqual(module.read_message(remote), bytes((module.STREAM_END,)))

    def test_the_antigravity_guest_part_carries_the_mark_the_app_asks_for(self):
        app = (MODULE_PATH.parents[1] / 'crates/workspace-runtime/src/guest_layers.rs').read_text(encoding='utf-8')
        marks = re.findall(r'const ANTIGRAVITY_TUNNEL_MARK: &str = "([^"]+)";', app)
        image = (MODULE_PATH.parents[1] / 'nix/agent-guest-image.nix').read_text(encoding='utf-8')
        versions = re.findall(r'name = "antigravity";[^}]*version = "([^"]+)";', image)
        self.assertEqual((len(marks), len(versions)), (1, 1))
        self.assertTrue(versions[0].endswith(marks[0]))

    def test_the_guest_limit_of_tunnels_matches_the_host_limit(self):
        source = EGRESS_SOURCE.read_text(encoding='utf-8')
        listed = re.findall(r'const MAX_OPEN_TUNNELS: usize = (\d+);', source)
        self.assertEqual(listed, [str(module.MAX_OPEN_TUNNELS)])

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
