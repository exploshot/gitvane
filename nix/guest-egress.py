import base64
import errno
import hashlib
import json
import math
import os
import re
import select
import socket
import ssl
import struct
import subprocess
import sys
import threading
import time
from collections import deque
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path, PurePosixPath
from urllib.parse import unquote, urlsplit

PORT = 1026
SOCKET_PATH = "/run/gitvane/egress.sock"
HTTP_HOST = "127.0.0.1"
HTTP_PORT = 43175
HTTPS_PORT = 43176
TUNNEL_PORT = 43177
TLS_CERT_PATH = "/run/gitvane/egress-cert.pem"
TLS_KEY_PATH = "/run/gitvane/egress-key.pem"
TLS_CA_PATH = "/run/gitvane/egress-ca.pem"
TLS_CA_KEY_PATH = "/run/gitvane/egress-ca-key.pem"
CA_KEY_DESCRIPTOR_NAME = "gitvane-egress-ca"
LEAF_DESCRIPTOR_NAME = "gitvane-egress-leaf"
DESCRIPTOR_PATH = "/proc/self/fd/{}"
OPENSSL_PATH = "/etc/gitvane/openssl"
OPENSSL_CONFIG_PATH = "/etc/gitvane/egress-openssl.cnf"
OPENSSL_TIMEOUT_SECONDS = 10
MAX_REGISTRY_CERTIFICATES = 32
MAX_PENDING_REGISTRY_REQUESTS = 6
MAX_OPEN_TUNNELS = 6
MAX_DNS_NAME_CHARS = 253
REGISTRY_HOST_PATTERN = re.compile(
    r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?")
REGISTRY_INDEX_SEGMENT = "/simple/"
ACCOUNT_PATTERN = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
CHATGPT_ROUTE = "chatgpt"
MODEL_ORIGINS = {
    "anthropic": "api.anthropic.com",
    "openai": "api.openai.com",
    CHATGPT_ROUTE: "chatgpt.com",
    "codex-auth": "auth.openai.com",
}
CHATGPT_MODEL_PATH = "backend-api/codex/"
CHATGPT_ROUTING_PATH = "backend-api/wham/accounts/check"
CHATGPT_BUNDLE_PATH = "backend-api/wham/config/bundle"
CHATGPT_PROXY_TLS_ORIGIN = f"https://{HTTP_HOST}:{HTTPS_PORT}"
CHATGPT_WORKSPACE_HOSTS = frozenset((MODEL_ORIGINS[CHATGPT_ROUTE], "gov.chatgpt.com"))
HTTPS_SCHEME = "https"
HTTPS_DEFAULT_PORT = 443
ORIGIN_ROOT_PATHS = ("", "/")
PARENT_SEGMENT = ".."
ROUTING_NO_CONSTRAINT = "NO_CONSTRAINT"
ROUTING_US = "us"
ROUTING_US_CR = "us_cr"
ROUTING_OVERRIDES = frozenset((ROUTING_NO_CONSTRAINT, ROUTING_US, ROUTING_US_CR))
ROUTING_HEADER_OVERRIDES = frozenset((ROUTING_US, ROUTING_US_CR))
CHATGPT_ACCOUNT_HEADER = "chatgpt-account-id"
ACCOUNT_ROUTING_HEADER = "x-openai-account-routing-override"
FEDRAMP_HEADER = "x-openai-fedramp"
FEDRAMP_TRUE = "true"
PACKAGE_HOST = "cache.nixos.org"
PACKAGE_PATH_PATTERN = re.compile(r"/[A-Za-z0-9._/-]+")
FORWARDED_HEADERS = frozenset((
    "authorization", "x-api-key", "anthropic-version", "anthropic-beta", "accept",
    CHATGPT_ACCOUNT_HEADER, "content-encoding", ACCOUNT_ROUTING_HEADER, FEDRAMP_HEADER,
    "openai-beta",
))
MAX_PAYLOAD = 4 * 1024 * 1024
HEADER_BYTES = 74
HOST_TIME_OFFSET = 66
HOST_TIME_FLOOR = 1767225600
HOST_TIME_CEILING = 4102444800
EGRESS_CHANNEL = 6
CONTROL_CHANNEL = 4
PROTOCOL_VERSION = 1
STATUS_BYTES = 2
LENGTH_BYTES = 4
REQUEST_ID_BYTES = 8
BITS_PER_BYTE = 8
MAX_INLINE_BODY = 512 * 1024
MAX_BODY = 32 * 1024 * 1024
BODY_CHUNK_BYTES = 1024 * 1024
OVERSIZED_BODY = (b"",)
MAX_RESPONSE_BODY = 64 * 1024 * 1024
MIN_JSON_INTEGER = -(1 << 63)
MAX_JSON_INTEGER = (1 << 64) - 1
CLIENT_TIMEOUT_SECONDS = 2
HOST_WRITE_TIMEOUT_SECONDS = 2
EGRESS_TIMEOUTS = json.loads(Path(__file__).with_name("egress-timeouts.json").read_text())
FIRST_REPLY_TIMEOUT_SECONDS = EGRESS_TIMEOUTS["first_reply_seconds"]
INTER_CHUNK_TIMEOUT_SECONDS = EGRESS_TIMEOUTS["inter_chunk_seconds"]
TOTAL_TIMEOUT_SECONDS = EGRESS_TIMEOUTS["total_seconds"]
ALLOWED_CHUNK_COUNT = EGRESS_TIMEOUTS["allowed_chunk_count"]
if INTER_CHUNK_TIMEOUT_SECONDS <= 0 or ALLOWED_CHUNK_COUNT <= 1 \
        or FIRST_REPLY_TIMEOUT_SECONDS <= INTER_CHUNK_TIMEOUT_SECONDS + TOTAL_TIMEOUT_SECONDS \
        or TOTAL_TIMEOUT_SECONDS != INTER_CHUNK_TIMEOUT_SECONDS * (ALLOWED_CHUNK_COUNT - 1):
    raise ValueError("invalid egress timeout contract")
GUEST_INTER_CHUNK_TIMEOUT_SECONDS = FIRST_REPLY_TIMEOUT_SECONDS - TOTAL_TIMEOUT_SECONDS
TUNNEL_REPLY_TIMEOUT_SECONDS = EGRESS_TIMEOUTS["tunnel_idle_seconds"] \
    + GUEST_INTER_CHUNK_TIMEOUT_SECONDS
MAX_PENDING_REQUESTS = 8
MAX_QUEUED_REPLY_FRAMES = 64
CLIENT_POLL_SECONDS = 0.1
EGRESS_REQUEST = 0
EGRESS_CREDIT = 1
EGRESS_CANCEL = 2
EGRESS_DUPLEX_DATA = 3
EGRESS_BODY = 4
DUPLEX_CHUNK_BYTES = 64 * 1024
INVALID_EGRESS_REQUEST = b"{}"
EGRESS_OPCODE_BYTES = 1
EGRESS_REQUEST_HEADER_BYTES = EGRESS_OPCODE_BYTES + LENGTH_BYTES
MAX_REQUEST_PAYLOAD = MAX_PAYLOAD - EGRESS_REQUEST_HEADER_BYTES
CREDIT_PER_FRAME = 1
DISCONNECT_PEEK_BYTES = 1
HTTP_OK = 200
HTTP_BAD_REQUEST = 400
HTTP_FORBIDDEN = 403
HTTP_REQUEST_TOO_LARGE = 413
REQUEST_TOO_LARGE_BODY = json.dumps({"type": "error", "error": {
    "type": "request_too_large",
    "message": "GitVane lets requests of up to %d MiB through to a model. This one is larger."
    % (MAX_BODY // (1024 * 1024)),
}}).encode()
HTTP_SWITCHING_PROTOCOLS = 101
HTTP_SERVICE_UNAVAILABLE = 503
HTTP_NO_CONTENT = 204
HTTP_NOT_MODIFIED = 304
BODYLESS_RESPONSE_STATUSES = frozenset((HTTP_NO_CONTENT, HTTP_NOT_MODIFIED))
STREAM_LENGTH = (1 << (LENGTH_BYTES * BITS_PER_BYTE)) - 1
CHUNKED_LENGTH = STREAM_LENGTH - 1
WEBSOCKET_LENGTH = STREAM_LENGTH - 2
TUNNEL_LENGTH = STREAM_LENGTH - 3
STREAM_DATA = 1
STREAM_END = 0
STREAM_FAILED = 2
STREAM_UPLOAD_CREDIT = 3
MAX_PENDING_DUPLEX_UPLOADS = 1
DUPLEX_CLOSED_ERRNOS = frozenset((errno.ENOTCONN, errno.EBADF))
HTTP_PROTOCOL = "HTTP/1.1"
WEBSOCKET_PROTOCOL = "websocket"
WEBSOCKET_VERSION = "13"
WEBSOCKET_KEY_BYTES = 16
WEBSOCKET_ACCEPT_BYTES = 28
WEBSOCKET_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
WEBSOCKET_HEADERS = frozenset((
    "upgrade", "connection", "sec-websocket-key", "sec-websocket-version",
))
HTTP_CHUNKED = "chunked"
HTTP_CHUNK_END = b"0\r\n\r\n"
HTTP_CRLF = b"\r\n"
REFUSAL_LOG_PREFIX = "gitvane-egress: refused"
MAX_REFUSAL_DETAIL_CHARS = 160
REFUSAL_REPLACEMENT = "?"
REFUSAL_ROUTE_INVALID = "invalid"
REFUSAL_ROUTE_BRIDGE = "bridge"
REFUSAL_ROUTE_PACKAGE = "package"
REFUSAL_ROUTE_REGISTRY = "registry"
REFUSAL_ROUTE_TUNNEL = "tunnel"
REFUSAL_ROUTE_CHATGPT_ROUTING = "chatgpt-routing"
REFUSAL_ROUTE_CHATGPT_BUNDLE = "chatgpt-bundle"
REFUSAL_ROUTE_CHATGPT_MODEL = "chatgpt-model"
SSE_LINE_END = b"\n"
SSE_CARRIAGE_RETURN = b"\r"
SSE_EVENT_FIELD = b"event:"
SSE_TERMINAL_EVENTS = frozenset((b"response.completed", b"response.failed", b"response.incomplete"))
MAX_SSE_FIELD_BYTES = 128


def exact(stream, length, deadline=None):
    result = bytearray()
    while len(result) < length:
        remaining = None
        if deadline is not None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("egress client deadline elapsed")
            stream.settimeout(remaining)
        try:
            chunk = stream.recv(length - len(result))
        except BlockingIOError:
            if not select.select((stream,), (), (), remaining)[0]:
                raise TimeoutError("egress client deadline elapsed")
            continue
        if not chunk:
            raise ValueError("egress channel closed")
        result.extend(chunk)
    return bytes(result)


def read_message(stream, deadline=None):
    length = struct.unpack(">I", exact(stream, 4, deadline))[0]
    if length > MAX_PAYLOAD + HEADER_BYTES:
        raise ValueError("egress frame too large")
    return exact(stream, length, deadline)


class ClientDisconnected(ConnectionError):
    pass


class SseCompletion:
    def __init__(self):
        self.line = b""
        self.event = None
        self.completed = False

    def feed(self, data):
        lines = (self.line + data).split(SSE_LINE_END)
        self.line = lines.pop()[:MAX_SSE_FIELD_BYTES]
        for line in lines:
            line = line.rstrip(SSE_CARRIAGE_RETURN)
            if not line:
                self.completed = self.completed or self.event in SSE_TERMINAL_EVENTS
                self.event = None
            elif line.startswith(SSE_EVENT_FIELD):
                self.event = line[len(SSE_EVENT_FIELD):].strip()


def read_message_while_connected(stream, client, timeout=FIRST_REPLY_TIMEOUT_SECONDS):
    deadline = time.monotonic() + timeout

    def receive(length):
        result = bytearray()
        while len(result) < length:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("egress response deadline elapsed")
            readable, _, _ = select.select((client, stream), (), (),
                                           min(remaining, CLIENT_POLL_SECONDS))
            if client in readable:
                client.settimeout(CLIENT_POLL_SECONDS)
                if client.recv(DISCONNECT_PEEK_BYTES):
                    raise ValueError("egress client sent unexpected data")
                raise ClientDisconnected("egress client disconnected")
            if stream in readable:
                chunk = stream.recv(length - len(result))
                if not chunk:
                    raise ValueError("egress channel closed")
                result.extend(chunk)
        return bytes(result)

    length = struct.unpack(">I", receive(LENGTH_BYTES))[0]
    if length > MAX_PAYLOAD + HEADER_BYTES:
        raise ValueError("egress frame too large")
    return receive(length)


def write_message(stream, payload, deadline=None):
    encoded = struct.pack(">I", len(payload)) + payload
    if deadline is None:
        stream.sendall(encoded)
        return
    pending = memoryview(encoded)
    while pending:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select((), (stream,), (), remaining)[1]:
            raise TimeoutError("egress host write deadline elapsed")
        try:
            written = stream.send(pending, socket.MSG_DONTWAIT)
        except BlockingIOError:
            continue
        if written == 0:
            raise ConnectionError("egress channel closed")
        pending = pending[written:]


def refusal_route(path):
    parts = urlsplit(path).path.split("/", 3)
    if len(parts) != 4 or parts[0]:
        return REFUSAL_ROUTE_INVALID
    if parts[1] == REFUSAL_ROUTE_PACKAGE:
        return REFUSAL_ROUTE_PACKAGE
    if parts[1] != CHATGPT_ROUTE:
        return parts[1] if parts[1] in MODEL_ORIGINS else REFUSAL_ROUTE_INVALID
    if parts[3] == CHATGPT_ROUTING_PATH:
        return REFUSAL_ROUTE_CHATGPT_ROUTING
    if parts[3] == CHATGPT_BUNDLE_PATH:
        return REFUSAL_ROUTE_CHATGPT_BUNDLE
    if parts[3].startswith(CHATGPT_MODEL_PATH):
        return REFUSAL_ROUTE_CHATGPT_MODEL
    return REFUSAL_ROUTE_INVALID


def refusal_detail(error):
    return "".join(character if character.isascii() and character.isprintable()
                   else REFUSAL_REPLACEMENT
                   for character in str(error)[:MAX_REFUSAL_DETAIL_CHARS])


def log_refusal(route, error):
    sys.stderr.write(f"{REFUSAL_LOG_PREFIX} route={route} "
                     f"error={type(error).__name__}: {refusal_detail(error)}\n")
    sys.stderr.flush()


def is_stream_request(body):
    try:
        request = json.loads(body)
    except (UnicodeDecodeError, json.JSONDecodeError):
        return False
    return isinstance(request, dict) and request.get("stream") is True


def workspace_backend_host(origin):
    if not isinstance(origin, str) or origin.strip() != origin \
            or any(character.isspace() or character == "\\" for character in origin):
        raise ValueError("invalid workspace backend origin")
    try:
        parsed = urlsplit(origin)
        port = parsed.port
    except ValueError as error:
        raise ValueError("invalid workspace backend origin") from error
    host = parsed.hostname
    if parsed.scheme != HTTPS_SCHEME or parsed.username is not None or parsed.password is not None \
            or parsed.path not in ORIGIN_ROOT_PATHS or parsed.query or parsed.fragment \
            or "?" in origin or "#" in origin or port not in (None, HTTPS_DEFAULT_PORT) \
            or host not in CHATGPT_WORKSPACE_HOSTS:
        raise ValueError("workspace backend origin not allowed")
    return host


def invalid_routing_json_constant(_value):
    raise ValueError("invalid workspace routing response")


def bounded_routing_json_integer(value):
    number = int(value)
    if number < MIN_JSON_INTEGER or number > MAX_JSON_INTEGER:
        raise ValueError("invalid workspace routing response")
    return number


def finite_routing_json_float(value):
    number = float(value)
    if not math.isfinite(number):
        raise ValueError("invalid workspace routing response")
    return number


def unique_routing_json_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("invalid workspace routing response")
        result[key] = value
    return result


def validate_workspace_routing_response(response, accounts):
    ordering = response.get("account_ordering", [])
    if not isinstance(ordering, list) or any(not isinstance(value, str) for value in ordering) \
            or not isinstance(response.get("default_account_id"), (str, type(None))):
        raise ValueError("invalid workspace routing response")
    for account in accounts:
        if not isinstance(account, dict) or not isinstance(account.get("id"), str) \
                or not isinstance(account.get("structure", ""), str) \
                or any(not isinstance(account.get(key), (str, type(None))) for key in (
                    "plan_type", "workspace_backend_origin", "account_routing_override",
                    "name", "profile_picture_url",
                )):
            raise ValueError("invalid workspace routing response")


def proxied_workspace_routing_response(body, selected_account_id):
    response = json.loads(body, parse_constant=invalid_routing_json_constant,
                          parse_int=bounded_routing_json_integer,
                          parse_float=finite_routing_json_float,
                          object_pairs_hook=unique_routing_json_object)
    if not isinstance(response, dict):
        raise ValueError("invalid workspace routing response")
    accounts = response.get("accounts")
    if not isinstance(accounts, list):
        return body, None
    selected = [account for account in accounts
                if isinstance(account, dict) and account.get("id") == selected_account_id]
    if len(selected) != 1:
        return body, None
    account = selected[0]
    origin = account.get("workspace_backend_origin")
    if origin is None:
        return body, None
    validate_workspace_routing_response(response, accounts)
    if account.get("account_routing_override") not in ROUTING_OVERRIDES:
        raise ValueError("invalid workspace routing override")
    if origin == ROUTING_NO_CONSTRAINT:
        return body, MODEL_ORIGINS[CHATGPT_ROUTE]
    host = workspace_backend_host(origin)
    account["workspace_backend_origin"] = CHATGPT_PROXY_TLS_ORIGIN
    rewritten = json.dumps(response, separators=(",", ":"), ensure_ascii=False).encode()
    if len(rewritten) > MAX_RESPONSE_BODY:
        raise ValueError("workspace routing response too large")
    return rewritten, host


class WorkspaceRoutes:
    def __init__(self):
        self.lock = threading.Lock()
        self.hosts = {}

    def get(self, account_id, chatgpt_account_id):
        with self.lock:
            return self.hosts.get((account_id, chatgpt_account_id), MODEL_ORIGINS[CHATGPT_ROUTE])

    def set(self, account_id, chatgpt_account_id, host):
        with self.lock:
            key = (account_id, chatgpt_account_id)
            if host is None:
                self.hosts.pop(key, None)
            else:
                self.hosts[key] = host


WORKSPACE_ROUTES = WorkspaceRoutes()


class RegistryCertificates:
    def __init__(self):
        self.lock = threading.Lock()
        self.contexts = {}
        self.authority = None

    def hold_authority(self):
        self.authority = os.memfd_create(CA_KEY_DESCRIPTOR_NAME)
        os.write(self.authority, Path(TLS_CA_KEY_PATH).read_bytes())
        os.unlink(TLS_CA_KEY_PATH)

    def context(self, host):
        with self.lock:
            context = self.contexts.get(host)
            if context is None:
                context = self.issue(host)
                if len(self.contexts) == MAX_REGISTRY_CERTIFICATES:
                    del self.contexts[next(iter(self.contexts))]
                self.contexts[host] = context
            return context

    def issue(self, host):
        with open(os.memfd_create(LEAF_DESCRIPTOR_NAME), "wb") as leaf:
            subprocess.run(
                (OPENSSL_PATH, "req", "-x509", "-newkey", "ec",
                 "-pkeyopt", "ec_paramgen_curve:P-256", "-sha256", "-nodes", "-batch",
                 "-config", OPENSSL_CONFIG_PATH, "-extensions", "egress_registry",
                 "-addext", f"subjectAltName=DNS:{host}",
                 "-CA", TLS_CA_PATH, "-CAkey", DESCRIPTOR_PATH.format(self.authority),
                 "-days", "365", "-subj", "/CN=gitvane-egress"),
                check=True, timeout=OPENSSL_TIMEOUT_SECONDS, stdin=subprocess.DEVNULL,
                stdout=leaf, stderr=subprocess.DEVNULL, pass_fds=(self.authority,))
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.set_alpn_protocols([HTTP_PROTOCOL.lower()])
            context.load_cert_chain(DESCRIPTOR_PATH.format(leaf.fileno()))
            return context


REGISTRY_CERTIFICATES = RegistryCertificates()
REGISTRY_SLOTS = threading.BoundedSemaphore(MAX_PENDING_REGISTRY_REQUESTS)
TUNNEL_SLOTS = threading.BoundedSemaphore(MAX_OPEN_TUNNELS)


class ReplyMailbox:
    def __init__(self):
        self.condition = threading.Condition()
        self.frames = deque()
        self.failure = None

    def deliver(self, frame):
        with self.condition:
            if self.failure is not None:
                return
            if len(self.frames) >= MAX_QUEUED_REPLY_FRAMES:
                self.failure = ValueError("egress reply mailbox full")
                self.condition.notify_all()
                return
            self.frames.append(frame)
            self.condition.notify()

    def fail(self):
        with self.condition:
            if self.failure is None:
                self.failure = ValueError("egress host unavailable")
            self.condition.notify_all()

    def receive(self, client=None, timeout=FIRST_REPLY_TIMEOUT_SECONDS):
        deadline = time.monotonic() + timeout
        while True:
            with self.condition:
                if self.failure is not None:
                    raise self.failure
                if self.frames:
                    return self.frames.popleft()
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError("egress response deadline elapsed")
                self.condition.wait(min(remaining, CLIENT_POLL_SECONDS))
            if client is not None and select.select([client], [], [], 0)[0] \
                    and not client.recv(DISCONNECT_PEEK_BYTES, socket.MSG_PEEK | socket.MSG_DONTWAIT):
                raise ConnectionError("egress client disconnected")


class EgressBridge:
    def __init__(self, host, identity, capability):
        self.host = host
        self.host.setblocking(False)
        self.identity = identity
        self.capability = capability
        self.lock = threading.Lock()
        self.sequence = 0
        self.last_reply_sequence = 0
        self.mailboxes = {}
        self.failed = False

    def write_host_message(self, frame):
        try:
            write_message(self.host, frame, time.monotonic() + HOST_WRITE_TIMEOUT_SECONDS)
        except OSError:
            self.failed = True
            self.host.shutdown(socket.SHUT_RDWR)
            raise

    def write_egress(self, content):
        sequence = self.sequence + 1
        frame = bytes((PROTOCOL_VERSION, EGRESS_CHANNEL)) + self.identity
        self.write_host_message(frame + struct.pack(">Q", sequence) + content)
        self.sequence = sequence
        return sequence

    def submit(self, encoded, chunks=()):
        if len(encoded) > MAX_REQUEST_PAYLOAD:
            raise ValueError("egress request too large")
        mailbox = ReplyMailbox()
        try:
            with self.lock:
                if self.failed:
                    raise ValueError("egress host unavailable")
                for chunk in chunks:
                    self.write_egress(bytes((EGRESS_BODY,)) + chunk)
                sequence = self.sequence + 1
                self.mailboxes[sequence] = mailbox
                self.write_egress(bytes((EGRESS_REQUEST,))
                                  + struct.pack(">I", MAX_QUEUED_REPLY_FRAMES) + encoded)
        except (OSError, ValueError, struct.error):
            self.fail()
            raise
        return sequence, mailbox

    def report_refusal(self):
        try:
            with self.lock:
                if self.failed:
                    raise ValueError("egress host unavailable")
                self.write_egress(bytes((EGRESS_REQUEST,))
                                  + struct.pack(">I", CREDIT_PER_FRAME) + INVALID_EGRESS_REQUEST)
        except (OSError, ValueError, struct.error):
            self.fail()
            raise

    def finish(self, sequence, cancelled):
        host_failed = False
        with self.lock:
            self.mailboxes.pop(sequence, None)
            if cancelled and not self.failed:
                frame = bytes((PROTOCOL_VERSION, EGRESS_CHANNEL)) + self.identity
                frame += struct.pack(">Q", self.sequence + 1)
                frame += bytes((EGRESS_CANCEL,)) + struct.pack(">Q", sequence)
                try:
                    self.write_host_message(frame)
                    self.sequence += 1
                except OSError:
                    host_failed = True
        if host_failed:
            self.fail()

    def credit(self, sequence):
        try:
            with self.lock:
                if self.failed:
                    raise ValueError("egress host unavailable")
                frame = bytes((PROTOCOL_VERSION, EGRESS_CHANNEL)) + self.identity
                frame += struct.pack(">Q", self.sequence + 1)
                frame += bytes((EGRESS_CREDIT,)) + struct.pack(">QI", sequence, CREDIT_PER_FRAME)
                self.write_host_message(frame)
                self.sequence += 1
        except OSError:
            self.fail()
            raise

    def upload(self, sequence, data):
        if not data or len(data) > DUPLEX_CHUNK_BYTES:
            raise ValueError("invalid egress duplex chunk")
        with self.lock:
            if self.failed or sequence not in self.mailboxes:
                raise ValueError("egress host unavailable")
            frame = bytes((PROTOCOL_VERSION, EGRESS_CHANNEL)) + self.identity
            frame += struct.pack(">Q", self.sequence + 1)
            frame += bytes((EGRESS_DUPLEX_DATA,)) + struct.pack(">Q", sequence) + data
            self.write_host_message(frame)
            self.sequence += 1

    def fail(self):
        with self.lock:
            self.failed = True
            mailboxes = list(self.mailboxes.values())
        for mailbox in mailboxes:
            mailbox.fail()

    def read_responses(self):
        try:
            while True:
                reply = read_message(self.host)
                if len(reply) < HEADER_BYTES + REQUEST_ID_BYTES:
                    raise ValueError("invalid egress response")
                if reply[:2] != bytes((PROTOCOL_VERSION, EGRESS_CHANNEL)) \
                        or reply[2:66] != self.identity:
                    raise ValueError("invalid egress response")
                reply_sequence = struct.unpack(">Q", reply[66:HEADER_BYTES])[0]
                if reply_sequence <= self.last_reply_sequence:
                    raise ValueError("invalid egress response sequence")
                self.last_reply_sequence = reply_sequence
                request_id = struct.unpack(">Q", reply[HEADER_BYTES:HEADER_BYTES + REQUEST_ID_BYTES])[0]
                with self.lock:
                    mailbox = self.mailboxes.get(request_id)
                if mailbox is not None:
                    mailbox.deliver(reply[HEADER_BYTES + REQUEST_ID_BYTES:])
        except (OSError, ValueError):
            self.fail()


def serve_client(client, bridge):
    client.settimeout(CLIENT_TIMEOUT_SECONDS)
    try:
        request = json.loads(read_message(client, time.monotonic() + CLIENT_TIMEOUT_SECONDS))
        chunks = ()
        staged = request.pop("staged", None) if isinstance(request, dict) else None
        if not isinstance(request, dict) or set(request) not in (
            {"account_id", "url", "method", "body"},
            {"account_id", "url", "method", "body", "headers"},
        ):
            raise ValueError("invalid egress request")
        if staged is not None:
            if type(staged) is not int or staged <= 0 or request["body"] != []:
                raise ValueError("invalid egress request")
            chunks = OVERSIZED_BODY
            if staged <= MAX_BODY:
                body = memoryview(exact(client, staged, time.monotonic() + CLIENT_TIMEOUT_SECONDS))
                chunks = tuple(bytes(body[start:start + BODY_CHUNK_BYTES])
                               for start in range(0, staged, BODY_CHUNK_BYTES))
        request["capability"] = bridge.capability
        encoded = json.dumps(request, separators=(",", ":")).encode()
        if len(encoded) > MAX_REQUEST_PAYLOAD:
            raise ValueError("egress request too large")
    except (OSError, ValueError, json.JSONDecodeError):
        bridge.report_refusal()
        return
    sequence, mailbox = bridge.submit(encoded, chunks)
    client.settimeout(FIRST_REPLY_TIMEOUT_SECONDS)
    remaining = None
    streaming = False
    streamed = 0
    completed = False
    try:
        while remaining is None or streaming or remaining > 0:
            chunk = mailbox.receive(client, FIRST_REPLY_TIMEOUT_SECONDS if remaining is None
                                    else GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
            if remaining is None:
                if len(chunk) < STATUS_BYTES + LENGTH_BYTES:
                    raise ValueError("invalid egress response")
                remaining = struct.unpack(">I", chunk[STATUS_BYTES:STATUS_BYTES + LENGTH_BYTES])[0]
                client.settimeout(GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
                if remaining in (WEBSOCKET_LENGTH, TUNNEL_LENGTH):
                    serve_duplex_client(client, bridge, sequence, mailbox, chunk)
                    completed = True
                    return
                streaming = remaining in (STREAM_LENGTH, CHUNKED_LENGTH)
                if not streaming and remaining > MAX_RESPONSE_BODY:
                    raise ValueError("egress response too large")
                content = chunk[STATUS_BYTES + LENGTH_BYTES:]
                if streaming and content:
                    raise ValueError("invalid egress stream header")
            elif streaming:
                if chunk == bytes((STREAM_END,)) or chunk == bytes((STREAM_FAILED,)):
                    write_message(client, chunk)
                    completed = True
                    return
                if len(chunk) < 2 or chunk[0] != STREAM_DATA:
                    raise ValueError("invalid egress stream chunk")
                streamed += len(chunk) - 1
                if streamed > MAX_RESPONSE_BODY:
                    raise ValueError("egress response too large")
                write_message(client, chunk)
                bridge.credit(sequence)
                continue
            else:
                content = chunk
            if len(content) > remaining:
                raise ValueError("invalid egress response length")
            write_message(client, chunk)
            remaining -= len(content)
            if remaining > 0 or streaming:
                bridge.credit(sequence)
        completed = True
    except OSError:
        return
    finally:
        bridge.finish(sequence, not completed)


def shutdown_duplex(stream):
    try:
        stream.shutdown(socket.SHUT_RDWR)
    except OSError as error:
        if error.errno not in DUPLEX_CLOSED_ERRNOS:
            raise


def serve_duplex_client(client, bridge, sequence, mailbox, handshake):
    status = struct.unpack(">H", handshake[:STATUS_BYTES])[0]
    tunnel = struct.unpack(
        ">I", handshake[STATUS_BYTES:STATUS_BYTES + LENGTH_BYTES])[0] == TUNNEL_LENGTH
    expected_status, expected_bytes, total_limit, reply_timeout = (
        (HTTP_OK, STATUS_BYTES + LENGTH_BYTES, math.inf, TUNNEL_REPLY_TIMEOUT_SECONDS)
        if tunnel else
        (HTTP_SWITCHING_PROTOCOLS, STATUS_BYTES + LENGTH_BYTES + WEBSOCKET_ACCEPT_BYTES,
         MAX_RESPONSE_BODY, GUEST_INTER_CHUNK_TIMEOUT_SECONDS))
    if status != expected_status or len(handshake) != expected_bytes:
        raise ValueError("invalid duplex handshake")
    write_message(client, handshake)
    bridge.credit(sequence)
    upload_credit = threading.BoundedSemaphore(MAX_PENDING_DUPLEX_UPLOADS)
    stopped = threading.Event()

    def upload():
        total = 0
        try:
            while not stopped.is_set():
                if not upload_credit.acquire(timeout=CLIENT_POLL_SECONDS):
                    continue
                while not stopped.is_set() and not select.select(
                        (client,), (), (), CLIENT_POLL_SECONDS)[0]:
                    continue
                if stopped.is_set():
                    return
                data = read_message(client, time.monotonic() + GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
                total += len(data)
                if total > total_limit:
                    raise ValueError("egress websocket upload too large")
                bridge.upload(sequence, data)
        except (OSError, ValueError):
            mailbox.fail()

    worker = threading.Thread(target=upload, daemon=True)
    worker.start()
    total = 0
    try:
        while True:
            chunk = mailbox.receive(timeout=reply_timeout)
            if chunk == bytes((STREAM_UPLOAD_CREDIT,)):
                upload_credit.release()
                bridge.credit(sequence)
                continue
            if chunk in (bytes((STREAM_END,)), bytes((STREAM_FAILED,))):
                write_message(client, chunk)
                return
            if len(chunk) < 2 or chunk[0] != STREAM_DATA:
                raise ValueError("invalid websocket response chunk")
            total += len(chunk) - 1
            if total > total_limit:
                raise ValueError("egress websocket response too large")
            write_message(client, chunk)
            bridge.credit(sequence)
    finally:
        stopped.set()
        shutdown_duplex(client)
        worker.join(CLIENT_TIMEOUT_SECONDS)


def websocket_connection(value):
    tokens = [token.strip().lower() for token in value.split(",")]
    return tokens.count("upgrade") == 1 and all(
        token in ("upgrade", "keep-alive") for token in tokens)


def websocket_accept(headers):
    for name in WEBSOCKET_HEADERS:
        if len(headers.get_all(name, ())) != 1:
            raise ValueError("invalid websocket handshake headers")
    key = headers["sec-websocket-key"]
    if headers["upgrade"].lower() != WEBSOCKET_PROTOCOL \
            or not websocket_connection(headers["connection"]) \
            or headers["sec-websocket-version"] != WEBSOCKET_VERSION \
            or len(base64.b64decode(key, validate=True)) != WEBSOCKET_KEY_BYTES:
        raise ValueError("invalid websocket handshake")
    return base64.b64encode(hashlib.sha1((key + WEBSOCKET_GUID).encode()).digest())


class ModelHttpHandler(BaseHTTPRequestHandler):
    protocol_version = HTTP_PROTOCOL
    registry = None

    def do_GET(self):
        self.handle_model("GET")

    def do_POST(self):
        self.handle_model("POST")

    def do_CONNECT(self):
        self.close_connection = True
        host, _, port = self.path.rpartition(":")
        if self.registry is not None or isinstance(self.connection, ssl.SSLSocket) \
                or port != str(HTTPS_DEFAULT_PORT) or len(host) > MAX_DNS_NAME_CHARS \
                or REGISTRY_HOST_PATTERN.fullmatch(host) is None:
            self.send_error(HTTP_FORBIDDEN)
            return
        try:
            context = REGISTRY_CERTIFICATES.context(host)
        except (OSError, subprocess.SubprocessError) as error:
            log_refusal(REFUSAL_ROUTE_REGISTRY, error)
            self.send_error(HTTP_SERVICE_UNAVAILABLE)
            return
        try:
            self.send_response_only(HTTP_OK)
            self.end_headers()
            self.wfile.flush()
            self.connection.settimeout(GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
            with context.wrap_socket(self.connection, server_side=True) as tunnel:
                RegistryHttpHandler(host, tunnel, self.client_address, self.server)
        except OSError as error:
            log_refusal(REFUSAL_ROUTE_REGISTRY, error)

    def handle_model(self, method):
        self.response_started = False
        self.completion = SseCompletion()
        try:
            self.forward(method)
        except (OSError, ValueError) as error:
            if not (isinstance(error, (ClientDisconnected, BrokenPipeError,
                                       ConnectionResetError, ConnectionAbortedError))
                    and self.completion.completed):
                log_refusal(refusal_route(self.path) if self.registry is None
                            else REFUSAL_ROUTE_REGISTRY, error)
            if self.response_started:
                self.close_connection = True
            else:
                try:
                    self.send_error(HTTP_SERVICE_UNAVAILABLE)
                except OSError:
                    self.close_connection = True

    def forward(self, method):
        target = urlsplit(self.path)
        parts = target.path.split("/", 3)
        websocket = any(self.headers.get_all(name) for name in WEBSOCKET_HEADERS
                        if name != "connection")
        expected_accept = None
        if websocket:
            if method != "GET" or len(parts) != 4 or parts[1] != CHATGPT_ROUTE \
                    or not parts[3].startswith(CHATGPT_MODEL_PATH):
                self.send_error(HTTP_BAD_REQUEST)
                return
            expected_accept = websocket_accept(self.headers)
        fedramp_values = self.headers.get_all(FEDRAMP_HEADER, ())
        if fedramp_values and (len(parts) < 2 or parts[1] != CHATGPT_ROUTE
                               or any(value != FEDRAMP_TRUE for value in fedramp_values)):
            self.send_error(HTTP_BAD_REQUEST)
            return
        package_request = self.registry is not None \
            or (len(parts) == 4 and parts[1:3] == ["package", PACKAGE_HOST])
        if self.registry is not None:
            if method != "GET" or websocket or not self.path.startswith("/"):
                self.send_error(HTTP_BAD_REQUEST)
                return
            upstream = f"https://{self.registry}{self.path}"
            account_id = ""
        elif package_request:
            package_path = "/" + parts[3]
            if method != "GET" or target.query or PACKAGE_PATH_PATTERN.fullmatch(package_path) is None \
                    or ".." in PurePosixPath(package_path).parts:
                self.send_error(HTTP_BAD_REQUEST)
                return
            upstream = f"https://{PACKAGE_HOST}{package_path}"
            account_id = ""
        elif len(parts) != 4 or parts[0] or parts[1] not in MODEL_ORIGINS \
                or ACCOUNT_PATTERN.fullmatch(parts[2]) is None or not parts[3]:
            self.send_error(HTTP_BAD_REQUEST)
            return
        elif parts[1] == CHATGPT_ROUTE and (
                PARENT_SEGMENT in PurePosixPath("/" + unquote(parts[3])).parts
                or any(value not in ROUTING_HEADER_OVERRIDES
                       for value in self.headers.get_all(ACCOUNT_ROUTING_HEADER, ()))
                or not (parts[3].startswith(CHATGPT_MODEL_PATH) or
                        (parts[3] in (CHATGPT_ROUTING_PATH, CHATGPT_BUNDLE_PATH)
                         and method == "GET" and self.path == target.path))):
            self.send_error(HTTP_BAD_REQUEST)
            return
        elif parts[1] == "codex-auth" and (parts[3] != "oauth/token"
                                                or target.query or method != "POST"):
            self.send_error(HTTP_BAD_REQUEST)
            return
        else:
            host = MODEL_ORIGINS[parts[1]]
            if parts[1] == CHATGPT_ROUTE:
                chatgpt_account_id = self.headers.get(CHATGPT_ACCOUNT_HEADER)
                if parts[3] not in (CHATGPT_ROUTING_PATH, CHATGPT_BUNDLE_PATH):
                    host = WORKSPACE_ROUTES.get(parts[2], chatgpt_account_id)
            upstream = f"https://{host}/{parts[3]}"
            if target.query:
                upstream += f"?{target.query}"
            account_id = parts[2]
        length = self.headers.get("content-length")
        if method == "POST" and (length is None or not length.isascii() or not length.isdecimal()):
            self.send_error(HTTP_BAD_REQUEST)
            return
        size = int(length) if length is not None else 0
        if self.headers.get("transfer-encoding") is not None or (websocket and size != 0):
            self.send_error(HTTP_REQUEST_TOO_LARGE)
            return
        oversized = size > MAX_BODY
        if oversized:
            unread = size
            while unread and (discarded := self.rfile.read(min(unread, BODY_CHUNK_BYTES))):
                unread -= len(discarded)
            body = b""
        else:
            body = self.rfile.read(size)
            if len(body) != size:
                self.send_error(HTTP_BAD_REQUEST)
                return
        staged = size if size > MAX_INLINE_BODY else 0
        headers = [(name.lower(), value) for name, value in self.headers.items()
                   if self.registry is None and (
                       name.lower() in FORWARDED_HEADERS
                       or (websocket and name.lower() in WEBSOCKET_HEADERS))]
        request = {
            "account_id": account_id,
            "url": upstream,
            "method": method,
            "body": [] if staged else list(body),
            "headers": headers,
        }
        if staged:
            request["staged"] = staged
        payload = json.dumps(request, separators=(",", ":")).encode()
        if len(payload) > MAX_PAYLOAD:
            self.send_error(HTTP_REQUEST_TOO_LARGE)
            return
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as channel:
            channel.settimeout(FIRST_REPLY_TIMEOUT_SECONDS)
            channel.connect(SOCKET_PATH)
            write_message(channel, payload)
            if staged and not oversized:
                channel.sendall(body)
            reply = read_message_while_connected(channel, self.connection)
            if oversized:
                self.send_response(HTTP_REQUEST_TOO_LARGE)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(REQUEST_TOO_LARGE_BODY)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(REQUEST_TOO_LARGE_BODY)
                return
            channel.settimeout(GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
            if len(reply) < STATUS_BYTES + LENGTH_BYTES:
                raise ValueError("invalid egress response")
            status = struct.unpack(">H", reply[:STATUS_BYTES])[0]
            remaining = struct.unpack(">I", reply[STATUS_BYTES:STATUS_BYTES + LENGTH_BYTES])[0]
            content = reply[STATUS_BYTES + LENGTH_BYTES:]
            if remaining == WEBSOCKET_LENGTH:
                if not websocket or status != HTTP_SWITCHING_PROTOCOLS or content != expected_accept:
                    raise ValueError("invalid websocket upstream handshake")
                self.forward_websocket(channel, content)
                return
            if status == HTTP_SWITCHING_PROTOCOLS:
                raise ValueError("missing websocket upstream transport")
            event_stream = remaining == STREAM_LENGTH
            streaming = remaining in (STREAM_LENGTH, CHUNKED_LENGTH)
            if (not streaming and (remaining > MAX_RESPONSE_BODY or len(content) > remaining)) \
                    or (streaming and content):
                raise ValueError("invalid egress response length")
            routing_response = (self.registry is None and not package_request
                                and parts[1] == CHATGPT_ROUTE
                                and parts[3] == CHATGPT_ROUTING_PATH and status == 200)
            if routing_response:
                payload = bytearray(content)
                if streaming:
                    while True:
                        chunk = read_message_while_connected(
                            channel, self.connection, GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
                        if chunk == bytes((STREAM_END,)):
                            break
                        if chunk == bytes((STREAM_FAILED,)) or len(chunk) < 2 or chunk[0] != STREAM_DATA:
                            raise ValueError("invalid workspace routing response")
                        if len(payload) + len(chunk) - 1 > MAX_RESPONSE_BODY:
                            raise ValueError("invalid egress response length")
                        payload.extend(chunk[1:])
                else:
                    while len(payload) < remaining:
                        chunk = read_message_while_connected(
                            channel, self.connection, GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
                        if not chunk or len(payload) + len(chunk) > remaining:
                            raise ValueError("invalid egress response length")
                        payload.extend(chunk)
                selected_account_id = self.headers.get(CHATGPT_ACCOUNT_HEADER)
                if not selected_account_id:
                    raise ValueError("missing workspace routing account")
                content, host = proxied_workspace_routing_response(bytes(payload), selected_account_id)
                if host is not None:
                    WORKSPACE_ROUTES.set(account_id, selected_account_id, host)
                remaining = len(content)
                streaming = False
                event_stream = False
            self.send_response(status)
            if status not in BODYLESS_RESPONSE_STATUSES:
                if streaming:
                    self.send_header("Transfer-Encoding", HTTP_CHUNKED)
                else:
                    self.send_header("Content-Length", str(remaining))
            content_type = "application/octet-stream" if package_request else (
                "text/event-stream" if event_stream or is_stream_request(body) else "application/json")
            if package_request and self.registry is not None \
                    and REGISTRY_INDEX_SEGMENT in target.path:
                content_type = "text/html"
            self.send_header("Content-Type", content_type)
            self.send_header("Connection", "close")
            self.end_headers()
            self.response_started = True
            if status in BODYLESS_RESPONSE_STATUSES:
                return
            if streaming:
                streamed = 0
                while True:
                    chunk = read_message_while_connected(
                        channel, self.connection, GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
                    if chunk == bytes((STREAM_END,)):
                        self.wfile.write(HTTP_CHUNK_END)
                        self.wfile.flush()
                        return
                    if chunk == bytes((STREAM_FAILED,)):
                        raise ValueError("egress stream failed")
                    if len(chunk) < 2 or chunk[0] != STREAM_DATA:
                        raise ValueError("invalid egress stream chunk")
                    streamed += len(chunk) - 1
                    if streamed > MAX_RESPONSE_BODY:
                        raise ValueError("egress response too large")
                    size = f"{len(chunk) - 1:X}".encode()
                    self.wfile.write(size + HTTP_CRLF + chunk[1:] + HTTP_CRLF)
                    self.wfile.flush()
                    self.completion.feed(chunk[1:])
            self.wfile.write(content)
            remaining -= len(content)
            while remaining > 0:
                content = read_message_while_connected(
                    channel, self.connection, GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
                if not content or len(content) > remaining:
                    raise ValueError("invalid egress response length")
                self.wfile.write(content)
                remaining -= len(content)

    def forward_websocket(self, channel, accept):
        self.send_response(HTTP_SWITCHING_PROTOCOLS)
        self.send_header("Upgrade", WEBSOCKET_PROTOCOL)
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", accept.decode("ascii"))
        self.end_headers()
        self.forward_duplex(channel)

    def forward_duplex(self, channel, total_limit=MAX_RESPONSE_BODY):
        self.wfile.flush()
        self.response_started = True
        self.close_connection = True
        self.connection.settimeout(GUEST_INTER_CHUNK_TIMEOUT_SECONDS)

        def upload():
            total = 0
            try:
                while True:
                    try:
                        data = self.connection.recv(DUPLEX_CHUNK_BYTES)
                    except socket.timeout:
                        continue
                    if not data:
                        raise ClientDisconnected("websocket client disconnected")
                    total += len(data)
                    if total > total_limit:
                        raise ValueError("egress websocket upload too large")
                    write_message(channel, data)
            except (OSError, ValueError):
                shutdown_duplex(channel)

        worker = threading.Thread(target=upload, daemon=True)
        worker.start()
        total = 0
        try:
            while True:
                chunk = read_message(channel)
                if chunk == bytes((STREAM_END,)):
                    return
                if len(chunk) < 2 or chunk[0] != STREAM_DATA:
                    raise ValueError("egress websocket stream failed")
                total += len(chunk) - 1
                if total > total_limit:
                    raise ValueError("egress websocket response too large")
                self.wfile.write(chunk[1:])
                self.wfile.flush()
        finally:
            shutdown_duplex(self.connection)
            worker.join(CLIENT_TIMEOUT_SECONDS)

    def log_message(self, _format, *_args):
        return


class RegistryHttpHandler(ModelHttpHandler):
    def __init__(self, registry, *arguments):
        self.registry = registry
        super().__init__(*arguments)

    def forward(self, method):
        if not REGISTRY_SLOTS.acquire(timeout=FIRST_REPLY_TIMEOUT_SECONDS):
            raise TimeoutError("registry request queue is full")
        try:
            super().forward(method)
        finally:
            REGISTRY_SLOTS.release()


class TunnelHttpHandler(ModelHttpHandler):
    def do_GET(self):
        self.send_error(HTTP_FORBIDDEN)

    do_POST = do_GET

    def do_CONNECT(self):
        self.close_connection = True
        host, _, port = self.path.rpartition(":")
        if port != str(HTTPS_DEFAULT_PORT) or len(host) > MAX_DNS_NAME_CHARS \
                or REGISTRY_HOST_PATTERN.fullmatch(host) is None:
            self.send_error(HTTP_FORBIDDEN)
            return
        if not TUNNEL_SLOTS.acquire(timeout=CLIENT_TIMEOUT_SECONDS):
            self.send_error(HTTP_SERVICE_UNAVAILABLE)
            return
        try:
            self.tunnel(host)
        except (OSError, ValueError) as error:
            log_refusal(REFUSAL_ROUTE_TUNNEL, error)
        finally:
            TUNNEL_SLOTS.release()

    def tunnel(self, host):
        payload = json.dumps({
            "account_id": "", "url": f"https://{host}", "method": "CONNECT",
            "body": [], "headers": [],
        }, separators=(",", ":")).encode()
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as channel:
            channel.settimeout(FIRST_REPLY_TIMEOUT_SECONDS)
            channel.connect(SOCKET_PATH)
            write_message(channel, payload)
            reply = read_message_while_connected(channel, self.connection)
            if len(reply) < STATUS_BYTES + LENGTH_BYTES:
                raise ValueError("invalid egress response")
            status, length = struct.unpack(">HI", reply[:STATUS_BYTES + LENGTH_BYTES])
            if status != HTTP_OK or length != TUNNEL_LENGTH:
                self.send_error(HTTP_FORBIDDEN if status == HTTP_FORBIDDEN
                                else HTTP_SERVICE_UNAVAILABLE)
                return
            channel.settimeout(None)
            self.send_response_only(HTTP_OK)
            self.end_headers()
            self.forward_duplex(channel, math.inf)


def serve():
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.set_alpn_protocols([HTTP_PROTOCOL.lower()])
    context.load_cert_chain(TLS_CERT_PATH, TLS_KEY_PATH)
    os.unlink(TLS_KEY_PATH)
    REGISTRY_CERTIFICATES.hold_authority()
    with ThreadingHTTPServer((HTTP_HOST, HTTP_PORT), ModelHttpHandler) as http, \
            ThreadingHTTPServer((HTTP_HOST, HTTPS_PORT), ModelHttpHandler) as https, \
            ThreadingHTTPServer((HTTP_HOST, TUNNEL_PORT), TunnelHttpHandler) as tunnel:
        https.socket = context.wrap_socket(https.socket, server_side=True)
        workers = [threading.Thread(target=server.serve_forever, daemon=True)
                   for server in (http, https, tunnel)]
        for worker in workers:
            worker.start()
        try:
            serve_vsock()
        finally:
            for server in (http, https, tunnel):
                server.shutdown()
            for worker in workers:
                worker.join()


def serve_local_client(client, bridge, slots):
    with client:
        try:
            serve_client(client, bridge)
        except (OSError, ValueError) as error:
            log_refusal(REFUSAL_ROUTE_BRIDGE, error)
        finally:
            slots.release()


def serve_local_clients(local, bridge):
    reader = threading.Thread(target=bridge.read_responses, daemon=True)
    reader.start()
    slots = threading.BoundedSemaphore(MAX_PENDING_REQUESTS)
    while True:
        client = local.accept()[0]
        if not slots.acquire(blocking=False):
            with client:
                try:
                    client.settimeout(CLIENT_TIMEOUT_SECONDS)
                    write_message(client, struct.pack(">HI", HTTP_SERVICE_UNAVAILABLE, 0))
                except OSError:
                    pass
            continue
        worker = threading.Thread(target=serve_local_client, args=(client, bridge, slots), daemon=True)
        try:
            worker.start()
        except RuntimeError:
            client.close()
            slots.release()


def set_guest_clock(bootstrap):
    host_time = struct.unpack(">Q", bootstrap[HOST_TIME_OFFSET:HEADER_BYTES])[0]
    if HOST_TIME_FLOOR <= host_time < HOST_TIME_CEILING:
        time.clock_settime(time.CLOCK_REALTIME, host_time)


def serve_vsock():
    with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as listener:
        listener.bind((socket.VMADDR_CID_ANY, PORT))
        listener.listen(1)
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as local:
            if os.path.exists(SOCKET_PATH):
                os.unlink(SOCKET_PATH)
            local.bind(SOCKET_PATH)
            os.chmod(SOCKET_PATH, 0o600)
            local.listen(MAX_PENDING_REQUESTS)
            with listener.accept()[0] as host:
                host.settimeout(FIRST_REPLY_TIMEOUT_SECONDS)
                bootstrap = read_message(host)
                host.settimeout(None)
                if len(bootstrap) < HEADER_BYTES:
                    raise ValueError("invalid egress bootstrap")
                if bootstrap[0] != PROTOCOL_VERSION or bootstrap[1] != CONTROL_CHANNEL:
                    raise ValueError("invalid egress bootstrap")
                set_guest_clock(bootstrap)
                identity = bootstrap[2:66]
                capability = list(bootstrap[HEADER_BYTES:])
                serve_local_clients(local, EgressBridge(host, identity, capability))


def request():
    if len(sys.argv) != 5 or sys.argv[3] not in ("GET", "POST"):
        return 2
    body = b"" if sys.argv[3] == "GET" else sys.stdin.buffer.read(MAX_INLINE_BODY + 1)
    if len(body) > MAX_INLINE_BODY:
        return 2
    payload = json.dumps({
        "account_id": sys.argv[2],
        "url": sys.argv[4],
        "method": sys.argv[3],
        "body": list(body),
    }, separators=(",", ":")).encode()
    if len(payload) > MAX_PAYLOAD:
        return 2
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as channel:
        channel.settimeout(FIRST_REPLY_TIMEOUT_SECONDS)
        channel.connect(SOCKET_PATH)
        write_message(channel, payload)
        reply = read_message(channel)
        channel.settimeout(GUEST_INTER_CHUNK_TIMEOUT_SECONDS)
        if len(reply) < STATUS_BYTES + LENGTH_BYTES:
            return 1
        status = struct.unpack(">H", reply[:STATUS_BYTES])[0]
        remaining = struct.unpack(">I", reply[STATUS_BYTES:STATUS_BYTES + LENGTH_BYTES])[0]
        streaming = remaining in (STREAM_LENGTH, CHUNKED_LENGTH)
        if not streaming and remaining > MAX_RESPONSE_BODY:
            return 1
        content = reply[STATUS_BYTES + LENGTH_BYTES:]
        if (streaming and content) or (not streaming and len(content) > remaining):
            return 1
        if streaming:
            streamed = 0
            while True:
                chunk = read_message(channel)
                if chunk == bytes((STREAM_END,)):
                    return 0 if 200 <= status < 300 else 1
                if chunk == bytes((STREAM_FAILED,)):
                    return 1
                if len(chunk) < 2 or chunk[0] != STREAM_DATA:
                    return 1
                streamed += len(chunk) - 1
                if streamed > MAX_RESPONSE_BODY:
                    return 1
                sys.stdout.buffer.write(chunk[1:])
        sys.stdout.buffer.write(content)
        remaining -= len(content)
        while remaining > 0:
            content = read_message(channel)
            if not content or len(content) > remaining:
                return 1
            sys.stdout.buffer.write(content)
            remaining -= len(content)
    return 0 if 200 <= status < 300 else 1


if __name__ == "__main__":
    try:
        if len(sys.argv) == 2 and sys.argv[1] == "service":
            serve()
            sys.exit(0)
        if len(sys.argv) > 1 and sys.argv[1] == "request":
            sys.exit(request())
        sys.exit(2)
    except (OSError, ValueError, json.JSONDecodeError):
        sys.exit(1)
