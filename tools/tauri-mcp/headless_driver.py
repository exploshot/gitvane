import argparse
import base64
import hashlib
import json
import os
import secrets
import socket
import stat
import subprocess
import time
from pathlib import Path


HOST = "127.0.0.1"
PORT = 19323
TIMEOUT_SECONDS = 15
TOKEN_HEX_LENGTH = 64
GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
MAX_MESSAGE_BYTES = 8 * 1024 * 1024
MODULE_PATH = "/src/tests/harness/nativeMcpDriver.ts"
METHODS = {"snapshot", "click", "fill", "approveRemoteConsent", "invokeTyped"}


def read_token(repository):
    path = subprocess.check_output(
        ["git", "rev-parse", "--path-format=absolute", "--git-path", "gitvane-mcp.token"],
        cwd=repository,
        text=True,
    ).strip()
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        file_stat = os.fstat(descriptor)
        if not stat.S_ISREG(file_stat.st_mode) or file_stat.st_uid != os.getuid() or stat.S_IMODE(file_stat.st_mode) != 0o600:
            raise ValueError("MCP token must be an owned regular file with mode 0600")
        token = os.read(descriptor, TOKEN_HEX_LENGTH + 1).decode("ascii")
        if len(token) != TOKEN_HEX_LENGTH or any(character not in "0123456789abcdef" for character in token):
            raise ValueError("MCP token is invalid")
        return token
    finally:
        os.close(descriptor)


def remaining_timeout(deadline):
    if deadline is None:
        return TIMEOUT_SECONDS
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("MCP bridge request exceeded its deadline")
    return min(TIMEOUT_SECONDS, remaining)


def read_exact(connection, count, deadline=None):
    chunks = []
    remaining = count
    while remaining:
        if deadline is not None:
            connection.settimeout(remaining_timeout(deadline))
        chunk = connection.recv(remaining)
        if not chunk:
            raise ConnectionError("MCP bridge closed the connection")
        chunks.append(chunk)
        remaining -= len(chunk)
    return b"".join(chunks)


def frame(payload, opcode=1):
    if len(payload) > MAX_MESSAGE_BYTES:
        raise ValueError("MCP message exceeds size limit")
    mask = secrets.token_bytes(4)
    size = len(payload)
    if size < 126:
        header = bytes((0x80 | opcode, 0x80 | size))
    elif size < 65536:
        header = bytes((0x80 | opcode, 0x80 | 126)) + size.to_bytes(2, "big")
    else:
        header = bytes((0x80 | opcode, 0x80 | 127)) + size.to_bytes(8, "big")
    return header + mask + bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))


def read_frame(connection, deadline=None):
    first, second = read_exact(connection, 2, deadline)
    if first & 0x70 or not first & 0x80 or second & 0x80:
        raise ValueError("Unsupported MCP WebSocket frame")
    size = second & 0x7F
    if size == 126:
        size = int.from_bytes(read_exact(connection, 2, deadline), "big")
    elif size == 127:
        size = int.from_bytes(read_exact(connection, 8, deadline), "big")
    if size > MAX_MESSAGE_BYTES:
        raise ValueError("MCP response exceeds size limit")
    return first & 0x0F, read_exact(connection, size, deadline)


def connect(token, deadline=None):
    connection = socket.create_connection((HOST, PORT), remaining_timeout(deadline))
    connection.settimeout(remaining_timeout(deadline))
    key = base64.b64encode(secrets.token_bytes(16)).decode("ascii")
    request = (
        f"GET / HTTP/1.1\r\nHost: {HOST}:{PORT}\r\nUpgrade: websocket\r\n"
        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
        f"Authorization: Bearer {token}\r\n\r\n"
    )
    try:
        connection.sendall(request.encode("ascii"))
        response = bytearray()
        while not response.endswith(b"\r\n\r\n"):
            response.extend(read_exact(connection, 1, deadline))
            if len(response) > 8192:
                raise ValueError("MCP handshake exceeds size limit")
        lines = response.decode("ascii").split("\r\n")
        if lines[0] != "HTTP/1.1 101 Switching Protocols":
            raise ConnectionError("MCP bridge rejected the token or is unavailable")
        headers = {name.lower(): value for name, value in (line.split(": ", 1) for line in lines[1:] if ": " in line)}
        expected = base64.b64encode(hashlib.sha1((key + GUID).encode("ascii")).digest()).decode("ascii")
        if headers.get("sec-websocket-accept") != expected:
            raise ConnectionError("MCP bridge returned an invalid handshake")
        return connection
    except BaseException:
        connection.close()
        raise


class Driver:
    def __init__(self, connection):
        self.connection = connection
        self.next_id = 1

    def request(self, command, args=None, deadline=None):
        request_id = str(self.next_id)
        self.next_id += 1
        payload = json.dumps({"id": request_id, "command": command, "args": args or {}}, separators=(",", ":")).encode("utf8")
        if deadline is not None:
            self.connection.settimeout(remaining_timeout(deadline))
        self.connection.sendall(frame(payload))
        while True:
            opcode, response = read_frame(self.connection, deadline)
            if opcode == 9:
                if deadline is not None:
                    self.connection.settimeout(remaining_timeout(deadline))
                self.connection.sendall(frame(response, opcode=10))
                continue
            if opcode == 8:
                raise ConnectionError("MCP bridge closed the session")
            if opcode != 1:
                continue
            message = json.loads(response)
            if message.get("id") != request_id:
                continue
            if message.get("success") is not True:
                raise RuntimeError(str(message.get("error", "MCP command failed")))
            return message.get("data")

    def verify_repository(self, repository, deadline=None):
        state = self.request("invoke_tauri", {"command": "plugin:mcp-bridge|get_backend_state", "args": {}}, deadline=deadline)
        cwd = state.get("cwd") if isinstance(state, dict) else None
        if not isinstance(cwd, str) or not Path(cwd).is_absolute():
            raise RuntimeError("MCP bridge did not report an absolute backend directory")
        try:
            options = {"cwd": cwd, "text": True, "stderr": subprocess.DEVNULL}
            if deadline is not None:
                options["timeout"] = remaining_timeout(deadline)
            worktree = subprocess.check_output(["git", "rev-parse", "--show-toplevel"], **options).strip()
        except (OSError, subprocess.CalledProcessError) as error:
            raise RuntimeError("MCP bridge backend is outside a Git worktree") from error
        environment = state.get("environment")
        if Path(worktree).resolve() != Path(repository).resolve() or not isinstance(environment, dict) or environment.get("debug") is not True:
            raise RuntimeError("MCP bridge belongs to another worktree or a non-debug build")

    def step(self, step):
        method = step.get("method")
        arguments = step.get("args", [])
        if method not in METHODS or not isinstance(arguments, list):
            raise ValueError("Unknown MCP driver method or invalid arguments")
        script = f"return await import({json.dumps(MODULE_PATH)}).then(m => m[{json.dumps(method)}](...{json.dumps(arguments)}))"
        return self.request("execute_js", {"script": script, "windowLabel": "main"})


def run(plan_path):
    repository = Path(__file__).resolve().parents[2]
    plan = json.loads(plan_path.read_text(encoding="utf8"))
    if not isinstance(plan, list) or not plan:
        raise ValueError("Driver plan must contain at least one step")
    connection = connect(read_token(repository))
    try:
        driver = Driver(connection)
        driver.verify_repository(repository)
        for step in plan:
            if not isinstance(step, dict):
                raise ValueError("Driver steps must be objects")
            print(json.dumps(driver.step(step)))
    finally:
        connection.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("plan", type=Path)
    run(parser.parse_args().plan)
