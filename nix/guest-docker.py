#!/bin/python3 -I
"""The docker command of a preview: a project's start script asks the services supervisor."""
import base64
import json
import os
import re
import selectors
import socket
import subprocess
import sys
from pathlib import Path

sys.path.append("/etc/gitvane")

from egress import read_message, write_message

SOCKET = "/run/gitvane/docker.sock"
WORKSPACE = Path("/run/gitvane/workspace")
MAX_INPUT_BYTES = 1024 * 1024
MAX_ENVIRONMENT_BYTES = 256 * 1024
SCRIPT_FLAG = "--script"
SHELL = "bash"
CHUNK_BYTES = 16384
POLL_SECONDS = 0.2
VERSION = "Docker version 27.0.0 (GitVane preview)"
COMPOSE_VERSION = "Docker Compose version v2.29.0 (GitVane preview)"
ASSIGNMENT = re.compile(r"\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)")
ESCAPES = {"n": "\n", "r": "\r", "t": "\t", '"': '"', "\\": "\\", "$": "$"}
QUIET = {"-q": "quiet", "--quiet": "quiet"}
BUILD_VALUES = {"-f": "file", "--file": "file", "-t": "tag", "--tag": "tag",
                "--target": "other", "--build-arg": "other", "--platform": "other"}
BUILD_FLAGS = {**QUIET, "--pull": "other", "--no-cache": "other"}
COMPOSE_VALUES = {"-f": "file", "--file": "file", "--env-file": "env",
                  "-p": "other", "--project-name": "other"}


class Refused(Exception):
    pass


def unavailable(words):
    raise Refused(f"docker {' '.join(words)} is not available in a preview")


def options(command, arguments, values=(), flags=(), mixed=True):
    """Splits off the options; without mixed they end at the first other word."""
    values, flags, found, words = dict(values), dict(flags), {}, []
    rest = list(arguments)
    while rest:
        word = rest.pop(0)
        if not word.startswith("-") or word == "-":
            words.append(word)
            if not mixed:
                break
            continue
        name, separator, value = word.partition("=")
        if name in values:
            if not separator and not rest:
                raise Refused(f"docker {command}: {name} needs a value")
            found.setdefault(values[name], []).append(value if separator else rest.pop(0))
            continue
        short = [f"-{letter}" for letter in word[1:]] if not word.startswith("--") else [word]
        for flag in short:
            if flag not in flags:
                unavailable([command, flag])
            found[flags[flag]] = True
    return found, words if mixed else words + rest


def inside(path):
    resolved = Path(path).resolve()
    if not resolved.is_relative_to(WORKSPACE.resolve()):
        raise Refused(f"{path} is outside the workspace")
    if not resolved.exists():
        raise Refused(f"{path} does not exist")
    return resolved


def unquoted(value):
    if value.startswith("'"):
        return value[1:].partition("'")[0]
    if value.startswith('"'):
        result, rest = [], iter(value[1:])
        for letter in rest:
            if letter == '"':
                break
            if letter == "\\":
                following = next(rest, "")
                letter = ESCAPES.get(following, f"\\{following}")
            result.append(letter)
        return "".join(result)
    return re.split(r"\s+#", value, maxsplit=1)[0].rstrip()


def environment_file(path):
    resolved = inside(path)
    if not resolved.is_file() or resolved.stat().st_size > MAX_ENVIRONMENT_BYTES:
        raise Refused(f"{path} is not an environment file of a usable size")
    found = {}
    for line in resolved.read_text(errors="strict").splitlines():
        match = ASSIGNMENT.fullmatch(line)
        if match:
            found[match[1]] = unquoted(match[2])
    return found


def environment(files, compose_files):
    if not files:
        beside = Path(compose_files[0]).parent if compose_files else Path()
        files = [beside / ".env"] if (beside / ".env").is_file() else []
    found = {}
    for path in files:
        found.update(environment_file(path))
    # the shell wins over the files, as with compose
    found.update(os.environ)
    if sum(len(name) + len(value) for name, value in found.items()) > MAX_ENVIRONMENT_BYTES:
        raise Refused("the environment is too large")
    return found


def standard_input():
    if sys.stdin is None or sys.stdin.isatty():
        return b""
    data = sys.stdin.buffer.read(MAX_INPUT_BYTES + 1)
    if len(data) > MAX_INPUT_BYTES:
        raise Refused("the input of docker compose exec is too large")
    return data


def build(arguments):
    values, found = options("build", arguments, BUILD_VALUES, BUILD_FLAGS)
    if len(found) != 1 or not values.get("tag"):
        raise Refused("docker build needs one directory and a tag in a preview")
    for path in (found[0], *values.get("file", ())):
        inside(path)
    return {"command": "build", "tags": values["tag"]}


def compose(arguments):
    common, rest = options("compose", arguments, COMPOSE_VALUES, mixed=False)
    if not rest:
        unavailable(["compose"])
    command, rest = rest[0], rest[1:]
    for path in common.get("file", ()):
        inside(path)
    if command == "version":
        return COMPOSE_VERSION
    if command == "up":
        found, services = options("compose up", rest, {"--wait-timeout": "other"},
                                  {"-d": "other", "--detach": "other", "--wait": "wait", **QUIET})
        return {"command": "up", "services": services, "wait": "wait" in found,
                "environment": environment(common.get("env", []), common.get("file", []))}
    if command == "exec":
        _, rest = options("compose exec", rest, flags={"-T": "other", "--no-TTY": "other"},
                          mixed=False)
        if len(rest) < 2:
            raise Refused("docker compose exec needs a service and a command")
        return {"command": "exec", "services": rest[:1], "arguments": rest[1:],
                "input": base64.b64encode(standard_input()).decode()}
    if command == "ps":
        found, services = options("compose ps", rest, {"--format": "format"},
                                  {"-a": "all", "--all": "all", **QUIET})
        request = {"command": "ps", "services": services, "all": "all" in found,
                   "quiet": "quiet" in found}
        if "format" in found:
            request["format"] = found["format"][-1]
        return request
    if command == "config":
        found, services = options("compose config", rest, flags={"--services": "services"})
        if "services" not in found or services:
            raise Refused("docker compose config only lists services in a preview")
        return {"command": "config"}
    if command == "logs":
        found, services = options("compose logs", rest, {"--tail": "tail", "-n": "tail"},
                                  {"--no-color": "other", "--no-log-prefix": "other"})
        request = {"command": "logs", "services": services}
        if "tail" in found and found["tail"][-1] != "all":
            if not found["tail"][-1].isdecimal():
                raise Refused("docker compose logs: --tail needs a number")
            request["tail"] = int(found["tail"][-1])
        return request
    if command == "pull":
        _, services = options("compose pull", rest,
                              flags={**QUIET, "--ignore-pull-failures": "other"})
        return {"command": "pull", "services": services}
    unavailable(["compose", command])


def parse(arguments):
    """Returns the text to print, or the request for the supervisor."""
    if not arguments:
        unavailable([])
    command, rest = arguments[0], arguments[1:]
    if command in ("version", "--version", "-v"):
        return VERSION
    if command == "info":
        return "Server Version: GitVane preview"
    if command == "build":
        return build(rest)
    if command == "compose":
        return compose(rest)
    unavailable([command])


def ask(request):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
        connection.connect(SOCKET)
        write_message(connection, json.dumps(request).encode())
        while True:
            reply = json.loads(read_message(connection))
            if "exit" in reply:
                return reply["exit"]
            for name, stream in (("out", sys.stdout), ("err", sys.stderr)):
                if name in reply:
                    stream.buffer.write(base64.b64decode(reply[name]))
                    stream.flush()


def script(path):
    """Runs the start script; its output leaves the machine only through the supervisor."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
        connection.connect(SOCKET)
        write_message(connection, json.dumps({"command": "mask"}).encode())

        def forward(data):
            encoded = base64.b64encode(data).decode()
            write_message(connection, json.dumps({"data": encoded}).encode())
            shown = json.loads(read_message(connection))["out"]
            sys.stdout.buffer.write(base64.b64decode(shown))
            sys.stdout.flush()

        with subprocess.Popen((SHELL, path), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT) as process:
            with selectors.DefaultSelector() as ready:
                ready.register(process.stdout, selectors.EVENT_READ)
                while True:
                    if ready.select(POLL_SECONDS):
                        data = os.read(process.stdout.fileno(), CHUNK_BYTES)
                        if not data:
                            break
                        forward(data)
                    elif process.poll() is not None:
                        # what the script left running keeps the pipe open
                        break
            forward(b"")
            code = process.wait()
    return code if code >= 0 else 128 - code


def main(arguments):
    try:
        if arguments[:1] == [SCRIPT_FLAG] and len(arguments) == 2:
            return script(arguments[1])
        request = parse(arguments)
        if isinstance(request, str):
            print(request)
            return 0
        return ask(request)
    except Refused as error:
        print(error, file=sys.stderr)
    except (OSError, ValueError) as error:
        print(f"docker: the preview did not answer: {error}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
