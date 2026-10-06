import json
import os
import socket
import struct
import sys

PORT = 1026
SOCKET_PATH = "/run/gitvane/egress.sock"
MAX_PAYLOAD = 65536
HEADER_BYTES = 74
EGRESS_CHANNEL = 6
CONTROL_CHANNEL = 4
PROTOCOL_VERSION = 1
STATUS_BYTES = 2
MAX_BODY = 16384


def exact(stream, length):
    result = bytearray()
    while len(result) < length:
        chunk = stream.recv(length - len(result))
        if not chunk:
            raise ValueError("egress channel closed")
        result.extend(chunk)
    return bytes(result)


def read_message(stream):
    length = struct.unpack(">I", exact(stream, 4))[0]
    if length > MAX_PAYLOAD + HEADER_BYTES:
        raise ValueError("egress frame too large")
    return exact(stream, length)


def write_message(stream, payload):
    stream.sendall(struct.pack(">I", len(payload)) + payload)


def serve():
    with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as listener:
        listener.bind((socket.VMADDR_CID_ANY, PORT))
        listener.listen(1)
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as local:
            if os.path.exists(SOCKET_PATH):
                os.unlink(SOCKET_PATH)
            local.bind(SOCKET_PATH)
            os.chmod(SOCKET_PATH, 0o600)
            local.listen(8)
            with listener.accept()[0] as host:
                bootstrap = read_message(host)
                if len(bootstrap) < HEADER_BYTES:
                    raise ValueError("invalid egress bootstrap")
                if bootstrap[0] != PROTOCOL_VERSION or bootstrap[1] != CONTROL_CHANNEL:
                    raise ValueError("invalid egress bootstrap")
                identity = bootstrap[2:66]
                capability = list(bootstrap[HEADER_BYTES:])
                sequence = 0
                while True:
                    with local.accept()[0] as client:
                        request = json.loads(read_message(client))
                        if not isinstance(request, dict) or set(request) != {"url", "method", "body"}:
                            raise ValueError("invalid egress request")
                        request["capability"] = capability
                        encoded = json.dumps(request, separators=(",", ":")).encode()
                        if len(encoded) > MAX_PAYLOAD:
                            raise ValueError("egress request too large")
                        sequence += 1
                        frame = bytes((PROTOCOL_VERSION, EGRESS_CHANNEL)) + identity
                        frame += struct.pack(">Q", sequence) + encoded
                        write_message(host, frame)
                        reply = read_message(host)
                        if len(reply) < HEADER_BYTES + STATUS_BYTES:
                            raise ValueError("invalid egress response")
                        if reply[:2] != bytes((PROTOCOL_VERSION, EGRESS_CHANNEL)) or reply[2:66] != identity:
                            raise ValueError("invalid egress response")
                        write_message(client, reply[HEADER_BYTES:])


def request():
    if len(sys.argv) != 4 or sys.argv[2] not in ("GET", "POST"):
        return 2
    body = b"" if sys.argv[2] == "GET" else sys.stdin.buffer.read(MAX_BODY + 1)
    if len(body) > MAX_BODY:
        return 2
    payload = json.dumps({
        "url": sys.argv[3],
        "method": sys.argv[2],
        "body": list(body),
    }, separators=(",", ":")).encode()
    if len(payload) > MAX_PAYLOAD:
        return 2
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as channel:
        channel.connect(SOCKET_PATH)
        write_message(channel, payload)
        reply = read_message(channel)
    if len(reply) < STATUS_BYTES:
        return 1
    status = struct.unpack(">H", reply[:STATUS_BYTES])[0]
    sys.stdout.buffer.write(reply[STATUS_BYTES:])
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
