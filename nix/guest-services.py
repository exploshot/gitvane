import base64
import ctypes
import graphlib
import json
import os
import re
import selectors
import shutil
import socket
import socketserver
import stat
import struct
import subprocess
import threading
import time
from pathlib import Path, PurePosixPath

from egress import read_message, write_message

CONTRACT = 2
CHANNEL_DESCRIPTOR = 3
PLAN_DESCRIPTOR = 4
IMAGES = Path("/run/gitvane/layers/user/services")
RUNTIME = Path("/run/gitvane/services")
BUNDLES = RUNTIME / "bundles"
STATE = Path("/run/gitvane/services-state")
STATE_NAME = "services"
SCRATCH = Path("/scratch")
WORKSPACE = Path("/run/gitvane/workspace")
CGROUP = Path("/sys/fs/cgroup/gitvane-services")
CRUN = ("/bin/crun", "--root", str(RUNTIME / "crun"), "--cgroup-manager=disabled")
# the group is joined first, so every process of a container starts inside it
JOIN = ("/bin/sh", "-c", 'echo $$ > "$0/cgroup.procs" && exec "$@"')
BRIDGE = "gvservices"
NETWORK = "10.87.0."
NETWORK_BITS = 24
FIRST_ADDRESS = 2
MAPPED_IDS = 65536
MAX_SERVICES = 32
MAX_RESTARTS = 3
MAX_LOG_BYTES = 4 * 1024 * 1024
LOG_CHUNK_BYTES = 16384
RELAY_CHUNK_BYTES = 65536
SEND_SECONDS = 10
POLL_SECONDS = 0.2
STARTUP_PROBE_SECONDS = 1
PORT_SECONDS = 60
CONNECT_SECONDS = 5
FREEZE_SECONDS = 30
# uid 1000 runs the project's start script; nix/agent-guest-image.nix
TASK_UID = 1000
REQUEST_SOCKET = Path("/run/gitvane/docker.sock")
REQUEST_SECONDS = 30
# the log of the start script holds one of them
MAX_CONNECTIONS = 9
MAX_ARGUMENTS = 256
MAX_FORMAT_CHARS = 256
MAX_ANSWER_BYTES = 4 * 1024 * 1024
KEPT_LOG_BYTES = 64 * 1024
UP_SECONDS = 15 * 60
EXEC_SECONDS = 10 * 60
MASKED_CHARS = 8
MASK = b"***"
IMAGE_TAG = re.compile(r"[A-Za-z0-9][A-Za-z0-9_./:@-]{0,254}")
NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,62}")
SIGNAL = re.compile(r"SIG[A-Z0-9]{2,8}")
VARIABLE = re.compile(r"[^=\0]{1,256}")
SEARCH_PATH = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
CAPABILITIES = ["CAP_" + name for name in (
    "CHOWN", "DAC_OVERRIDE", "FOWNER", "FSETID", "KILL", "NET_BIND_SERVICE",
    "SETGID", "SETPCAP", "SETUID", "SYS_CHROOT")]
REFUSED_CALLS = [
    "acct", "add_key", "bpf", "fsconfig", "fsmount", "fsopen", "fspick", "init_module",
    "finit_module", "delete_module", "io_uring_enter", "io_uring_register", "io_uring_setup",
    "kexec_file_load", "kexec_load", "keyctl", "mount", "mount_setattr", "move_mount",
    "open_by_handle_at", "open_tree", "perf_event_open", "pivot_root", "quotactl", "reboot",
    "request_key", "setns", "swapoff", "swapon", "syslog", "umount2", "unshare", "userfaultfd"]
CLONE_NEW_USER = 0x10000000
VSOCK_FAMILY = 40
ERRNO_PERMISSION = 1
ERRNO_NO_CALL = 38
MASKED_PATHS = ["/proc/acpi", "/proc/kcore", "/proc/keys", "/proc/latency_stats",
                "/proc/sched_debug", "/proc/timer_list", "/sys/firmware"]
READ_ONLY_PATHS = ["/proc/bus", "/proc/fs", "/proc/irq", "/proc/sys", "/proc/sysrq-trigger"]
MOUNT_NOSUID, MOUNT_NODEV, MOUNT_BIND = 2, 4, 4096
OPEN_FILES = 65536
CONDITIONS = {"started": ("running", "ready", "completed"), "healthy": ("ready",),
              "completed": ("completed",)}
ENDED = ("completed", "failed", "stopped")
UP_STATES = ("running", "ready")
FORMAT_FIELD = re.compile(r"\{\{\s*\.(\w+)\s*\}\}")
LIBC = ctypes.CDLL(None, use_errno=True)


def text(value, pattern=None):
    if not isinstance(value, str) or "\0" in value or pattern and not pattern.fullmatch(value):
        raise ValueError("invalid text in the service plan")
    return value


def number(value, lowest, highest):
    if type(value) is not int or not lowest <= value <= highest:
        raise ValueError(f"invalid number in the service plan: {value!r}")
    return value


def below(value):
    path = PurePosixPath(text(value))
    if ".." in path.parts:
        raise ValueError(f"path leaves its root: {value}")
    return path


def validate_mount(mount):
    kind = mount["kind"]
    if kind not in ("volume", "workspace", "temporary"):
        raise ValueError(f"unknown mount: {kind}")
    if not below(mount["target"]).is_absolute() or mount["target"] == "/":
        raise ValueError(f"invalid mount target: {mount['target']}")
    if kind == "volume":
        text(mount["source"], NAME)
    elif kind == "workspace" and below(mount["source"]).is_absolute():
        raise ValueError(f"path leaves the repository: {mount['source']}")


def validate_open(value):
    for name, parts in value.items():
        text(name, VARIABLE)
        for part in parts:
            if isinstance(part, str):
                text(part)
                continue
            text(part["name"], VARIABLE)
            if type(part.get("secret", False)) is not bool:
                raise ValueError("invalid open value in the service plan")


def requests(plan):
    on_request = plan.get("onRequest", False)
    if type(on_request) is not bool:
        raise ValueError("invalid start mode in the service plan")
    if not on_request and any(service.get("open") for service in plan["services"]):
        raise ValueError("open values need a start script")
    tags = tuple(tagged(text(tag, IMAGE_TAG)) for tag in plan.get("tags", ()))
    return on_request, tags, tuple(text(value) for value in plan.get("secrets", ()))


def tagged(image):
    return image if ":" in image.rsplit("/", 1)[-1] or "@" in image else f"{image}:latest"


def validate(plan):
    if plan["version"] != CONTRACT:
        raise ValueError("unknown service plan version")
    services = {text(service["name"], NAME): service for service in plan["services"]}
    if not services or len(services) != len(plan["services"]) or len(services) > MAX_SERVICES:
        raise ValueError("invalid service count")
    for service in services.values():
        if not service["arguments"]:
            raise ValueError(f"{service['name']} has no command")
        for value in (*service["arguments"], *service["environment"].values(),
                      service["user"]):
            text(value)
        for name in service["environment"]:
            text(name, VARIABLE)
        validate_open(service.get("open", {}))
        for alias in service["aliases"]:
            text(alias, NAME)
        if not below(service["directory"]).is_absolute():
            raise ValueError(f"invalid directory: {service['directory']}")
        for port in service["ports"]:
            number(port["container"], 1, 65535)
            number(port["published"], 0, 65535)
        for mount in service["mounts"]:
            validate_mount(mount)
        for dependency in service["after"]:
            if dependency["service"] not in services or dependency["condition"] not in CONDITIONS:
                raise ValueError(f"invalid dependency of {service['name']}")
        health = service.get("health")
        if health is not None:
            for value in health["arguments"]:
                text(value)
            for field in ("interval", "timeout", "retries"):
                number(health[field], 1, 3600)
            number(health["startPeriod"], 0, 3600)
        if service.get("memory") is not None:
            number(service["memory"], 1024 * 1024, 1 << 40)
        text(service["stopSignal"], SIGNAL)
        number(service["stopSeconds"], 0, 600)
        number(service["restarts"], 0, MAX_RESTARTS)
    order = graphlib.TopologicalSorter({
        name: [dependency["service"] for dependency in service["after"]]
        for name, service in services.items()}).static_order()
    return {name: services[name] for name in order}


def attach(source, target, kind=None, flags=MOUNT_BIND, options=None):
    encoded = [None if value is None else os.fsencode(value)
               for value in (source, target, kind, options)]
    if LIBC.mount(encoded[0], encoded[1], encoded[2], ctypes.c_ulong(flags), encoded[3]) != 0:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), str(target))


def beneath(root, relative, owner=None):
    descriptor = os.open(root, os.O_PATH | os.O_DIRECTORY | os.O_CLOEXEC)
    try:
        for part in below(relative).parts:
            if part == "/":
                continue
            if owner is not None:
                try:
                    os.mkdir(part, 0o755, dir_fd=descriptor)
                    os.chown(part, owner, owner, dir_fd=descriptor, follow_symlinks=False)
                except FileExistsError:
                    pass
            following = os.open(part, os.O_PATH | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=descriptor)
            os.close(descriptor)
            descriptor = following
            if stat.S_ISLNK(os.fstat(descriptor).st_mode):
                raise ValueError(f"{relative} goes through a symbolic link")
        return descriptor
    except BaseException:
        os.close(descriptor)
        raise


def through(descriptor):
    return f"/proc/{os.getpid()}/fd/{descriptor}"


def database(root, name):
    try:
        descriptor = beneath(root, f"etc/{name}")
    except FileNotFoundError:
        return []
    try:
        if not stat.S_ISREG(os.fstat(descriptor).st_mode):
            raise ValueError(f"/etc/{name} is not a file")
        lines = Path(through(descriptor)).read_text(errors="replace").splitlines()
    finally:
        os.close(descriptor)
    return [line.split(":") for line in lines if line.count(":") >= 3]


def identity(root, wanted):
    user, _, group = wanted.partition(":")
    user = user or "0"
    users, groups = database(root, "passwd"), database(root, "group")
    entry = next((line for line in users if user in (line[0], line[2])), None)
    if entry is None and not user.isdecimal():
        raise ValueError(f"the image has no user {user}")
    uid = int(entry[2] if entry else user)
    gid = int(entry[3]) if entry else 0
    others = [int(line[2]) for line in groups if entry and entry[0] in line[3].split(",")]
    if group:
        found = next((line for line in groups if group in (line[0], line[2])), None)
        if found is None and not group.isdecimal():
            raise ValueError(f"the image has no group {group}")
        gid, others = int(found[2] if found else group), []
    home = entry[5] if entry and len(entry) > 5 and entry[5] else "/"
    return uid, gid, others, home


def refused_calls():
    refuse = {"action": "SCMP_ACT_ERRNO", "errnoRet": ERRNO_PERMISSION}
    return {"defaultAction": "SCMP_ACT_ALLOW", "syscalls": [
        {"names": REFUSED_CALLS, **refuse},
        {"names": ["clone3"], "action": "SCMP_ACT_ERRNO", "errnoRet": ERRNO_NO_CALL},
        {"names": ["clone"], **refuse, "args": [{
            "index": 0, "value": CLONE_NEW_USER, "valueTwo": CLONE_NEW_USER,
            "op": "SCMP_CMP_MASKED_EQ"}]},
        {"names": ["socket", "socketpair"], **refuse, "args": [{
            "index": 0, "value": VSOCK_FAMILY, "op": "SCMP_CMP_EQ"}]}]}


def container(service, base, user, mounts, network):
    uid, gid, others, home = user
    granted = CAPABILITIES if uid == 0 else []
    environment = {"PATH": SEARCH_PATH, "HOME": home, "HOSTNAME": service["name"],
                   **service["environment"]}
    mapping = [{"containerID": 0, "hostID": base, "size": MAPPED_IDS}]
    safe = ["nosuid", "noexec", "nodev"]
    return {
        "ociVersion": "1.0.2",
        "hostname": service["name"],
        "root": {"path": "rootfs"},
        "process": {
            "terminal": False,
            "args": service["arguments"],
            "env": [f"{name}={value}" for name, value in environment.items()],
            "cwd": service["directory"],
            "user": {"uid": uid, "gid": gid, "additionalGids": others},
            "noNewPrivileges": True,
            "capabilities": {"bounding": CAPABILITIES, "effective": granted, "permitted": granted},
            "rlimits": [{"type": "RLIMIT_NOFILE", "soft": OPEN_FILES, "hard": OPEN_FILES}]},
        "mounts": [
            {"destination": "/proc", "type": "proc", "source": "proc", "options": safe},
            {"destination": "/dev", "type": "tmpfs", "source": "tmpfs",
             "options": ["nosuid", "strictatime", "mode=755", "size=65536k"]},
            {"destination": "/dev/pts", "type": "devpts", "source": "devpts",
             "options": ["nosuid", "noexec", "newinstance", "ptmxmode=0666", "mode=0620", "gid=5"]},
            {"destination": "/dev/shm", "type": "tmpfs", "source": "shm",
             "options": [*safe, "mode=1777", "size=268435456"]},
            {"destination": "/dev/mqueue", "type": "mqueue", "source": "mqueue", "options": safe},
            {"destination": "/sys", "type": "bind", "source": "/sys",
             "options": ["rbind", "ro", *safe]},
            *mounts],
        "linux": {
            "uidMappings": mapping, "gidMappings": mapping,
            "namespaces": [{"type": kind} for kind in ("user", "pid", "ipc", "uts", "mount")]
                          + [{"type": "network", "path": str(network)}],
            "seccomp": refused_calls(),
            "maskedPaths": MASKED_PATHS, "readonlyPaths": READ_ONLY_PATHS}}


def ip(*arguments):
    done = subprocess.run(("ip", *arguments), capture_output=True, text=True)
    if done.returncode != 0:
        raise OSError(f"ip {' '.join(arguments)}: {done.stderr.strip()}")


def create_bridge():
    ip("link", "add", "name", BRIDGE, "type", "bridge")
    ip("addr", "add", f"{NETWORK}1/{NETWORK_BITS}", "dev", BRIDGE)
    ip("link", "set", BRIDGE, "up")


def create_network(place, index):
    outside = f"service{index}"
    failure = []

    def inside():
        try:
            os.unshare(os.CLONE_NEWNET)
            place.touch()
            attach(f"/proc/self/task/{threading.get_native_id()}/ns/net", place)
            with open("/proc/sys/net/ipv4/ip_unprivileged_port_start", "w") as start:
                start.write("0")
            ip("link", "set", "lo", "up")
            # the kernel names the other end veth0
            ip("link", "add", "name", "eth0", "type", "veth")
            ip("link", "set", "veth0", "name", outside)
            ip("link", "set", outside, "netns", "1")
            ip("addr", "add", f"{NETWORK}{index + FIRST_ADDRESS}/{NETWORK_BITS}", "dev", "eth0")
            ip("link", "set", "eth0", "up")
        except OSError as error:
            failure.append(error)

    # only the calling thread changes its network
    worker = threading.Thread(target=inside)
    worker.start()
    worker.join()
    if failure:
        raise failure[0]
    ip("link", "set", outside, "master", BRIDGE)
    ip("link", "set", outside, "up")


class Relay(socketserver.BaseRequestHandler):
    def handle(self):
        try:
            with socket.create_connection(self.server.destination, CONNECT_SECONDS) as service:
                service.settimeout(None)
                back = threading.Thread(target=self.copy, args=(service, self.request))
                back.start()
                self.copy(self.request, service)
                back.join()
        except OSError:
            return

    @staticmethod
    def copy(source, destination):
        try:
            while data := source.recv(RELAY_CHUNK_BYTES):
                destination.sendall(data)
            destination.shutdown(socket.SHUT_WR)
        except OSError:
            for end in (source, destination):
                try:
                    end.shutdown(socket.SHUT_RDWR)
                except OSError:
                    continue


class RelayServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def __init__(self, port, destination):
        super().__init__(("127.0.0.1", port), Relay)
        self.destination = destination


def spans(data, values):
    found = []
    for value in values:
        start = data.find(value)
        while start >= 0:
            found.append((start, start + len(value)))
            start = data.find(value, start + 1)
    merged = []
    for start, end in sorted(found):
        if merged and start <= merged[-1][1]:
            merged[-1][1] = max(merged[-1][1], end)
        else:
            merged.append([start, end])
    return merged


def hidden(line, values):
    # replacing every occurrence of a short value would give it away
    if any(len(value) < MASKED_CHARS and value in line for value in values):
        return MASK
    shown, done = [], 0
    for start, end in spans(line, values):
        shown += [line[done:start], MASK]
        done = end
    return b"".join(shown) + line[done:]


class Mask:
    """Hides values in a stream; with values it lets only whole or very long lines pass."""

    def __init__(self, secrets):
        self.secrets = secrets
        self.held = b""
        self.dropping = False

    def feed(self, data):
        """Returns what may be shown; empty data ends the stream."""
        rest = self.held + data
        values = sorted((secret.encode() for secret in self.secrets.copy()), key=len, reverse=True)
        if not values:
            self.held = b""
            return rest
        *lines, rest = rest.split(b"\n")
        shown = []
        for line in lines:
            shown.append(b"\n" if self.dropping else hidden(line, values) + b"\n")
            self.dropping = False
        if self.dropping:
            rest = b""
        elif not data:
            shown.append(hidden(rest, values))
            rest = b""
        elif len(rest) > LOG_CHUNK_BYTES:
            if len(values[-1]) < MASKED_CHARS:
                # a short value may still follow in this line
                shown.append(MASK)
                self.dropping = True
                rest = b""
            else:
                cut = len(rest) - len(values[0]) + 1
                cut = next((end for start, end in spans(rest, values) if start < cut < end), cut)
                shown.append(hidden(rest[:cut], values))
                rest = rest[cut:]
        self.held = rest
        return b"".join(shown)


def peer_user(connection):
    credentials = connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED,
                                        struct.calcsize("3i"))
    return struct.unpack("3i", credentials)[1]


def words(value, limit=MAX_ARGUMENTS):
    if not isinstance(value, list) or len(value) > limit:
        raise ValueError("invalid list in the request")
    return [text(word) for word in value]


class Answer:
    def __init__(self, connection):
        self.connection = connection
        self.left = MAX_ANSWER_BYTES

    def send(self, **message):
        write_message(self.connection, json.dumps(message).encode(),
                      time.monotonic() + REQUEST_SECONDS)

    def write(self, stream, data):
        kept = data[:self.left]
        self.left -= len(kept)
        for start in range(0, len(kept), RELAY_CHUNK_BYTES):
            chunk = kept[start:start + RELAY_CHUNK_BYTES]
            self.send(**{stream: base64.b64encode(chunk).decode()})

    def lines(self, lines, stream="out"):
        self.write(stream, "".join(f"{line}\n" for line in lines).encode())


class Request(socketserver.BaseRequestHandler):
    def handle(self):
        if peer_user(self.request) not in (0, TASK_UID):
            return
        if not self.server.free.acquire(blocking=False):
            return
        answer = Answer(self.request)
        try:
            request = json.loads(read_message(self.request, time.monotonic() + REQUEST_SECONDS))
            code = self.server.supervisor.answer(request, answer)
        except (OSError, ValueError, KeyError, TypeError, AttributeError,
                subprocess.SubprocessError) as error:
            code = 1
            answer.left = MAX_ANSWER_BYTES
            try:
                answer.lines([str(error)], "err")
            except OSError:
                return
        finally:
            self.server.free.release()
        try:
            answer.send(exit=code)
        except OSError:
            return


class RequestServer(socketserver.ThreadingUnixStreamServer):
    daemon_threads = True

    def __init__(self, path, supervisor):
        previous = os.umask(0o177)
        try:
            super().__init__(str(path), Request)
        finally:
            os.umask(previous)
        self.supervisor = supervisor
        self.free = threading.BoundedSemaphore(MAX_CONNECTIONS)


def open_state():
    place = SCRATCH / STATE_NAME
    try:
        os.mkdir(place, 0o711)
    except FileExistsError:
        pass
    descriptor = os.open(place, os.O_PATH | os.O_NOFOLLOW | os.O_DIRECTORY | os.O_CLOEXEC)
    try:
        if os.fstat(descriptor).st_uid != 0:
            raise ValueError("the service state belongs to another user")
        STATE.mkdir()
        # bound by descriptor: the task user can rename entries of /scratch
        attach(through(descriptor), STATE)
    finally:
        os.close(descriptor)
    (STATE / "volumes").mkdir(exist_ok=True)


class Supervisor:
    def __init__(self, channel, services, on_request=False, tags=(), secrets=()):
        self.channel = channel
        self.services = services
        self.addresses = {name: f"{NETWORK}{index + FIRST_ADDRESS}"
                          for index, name in enumerate(services)}
        self.on_request = on_request
        self.tags = tags
        self.states = {}
        self.codes = {}
        self.workers = {}
        self.tails = {}
        self.secrets = {line for value in secrets for line in value.splitlines() if line}
        self.processes = {}
        self.changed = threading.Condition()
        self.sending = threading.Lock()
        self.stopping = threading.Event()

    def shown(self, line):
        """The text as it may leave the machine."""
        mask = Mask(self.secrets)
        return (mask.feed(line.encode()) + mask.feed(b"")).decode(errors="replace")

    def send(self, **message):
        if "detail" in message:
            message["detail"] = self.shown(message["detail"])
        try:
            with self.sending:
                write_message(self.channel, json.dumps(message).encode(),
                              time.monotonic() + SEND_SECONDS)
        except OSError:
            # the task service ends every container with this process
            os._exit(1)

    def enter(self, name, state, **detail):
        with self.changed:
            self.states[name] = state
            self.codes[name] = detail.get("code", 0)
            self.changed.notify_all()
        self.send(service=name, state=state, **detail)

    def wait_for(self, service):
        for dependency in service["after"]:
            other = dependency["service"]
            wanted = CONDITIONS[dependency["condition"]]
            with self.changed:
                self.changed.wait_for(lambda: self.stopping.is_set()
                                      or self.states.get(other) in (*wanted, *ENDED))
                if self.states.get(other) not in wanted:
                    raise ValueError(f"{other} is {self.states.get(other, 'not started')}")

    def volume(self, name, root, target, base):
        place = STATE / "volumes" / name
        if place.exists():
            return place
        fresh = STATE / "unfinished" / name
        subprocess.run(("rm", "-rf", str(fresh)), check=True)
        fresh.mkdir(parents=True)
        try:
            source = beneath(root, target)
        except (FileNotFoundError, NotADirectoryError, ValueError):
            os.chown(fresh, base, base)
        else:
            try:
                origin = os.fstat(source)
                if stat.S_ISDIR(origin.st_mode):
                    subprocess.run(("cp", "-a", f"{through(source)}/.", str(fresh)), check=True)
                os.chown(fresh, origin.st_uid, origin.st_gid)
                os.chmod(fresh, stat.S_IMODE(origin.st_mode))
            finally:
                os.close(source)
        return fresh.rename(place)

    def hosts(self):
        return "\n".join(["127.0.0.1 localhost"] + [
            " ".join((self.addresses[name], name, *other["aliases"]))
            for name, other in self.services.items()])

    def name_services(self):
        # the frontend runs beside the containers and finds them by the same names
        names = RUNTIME / "hosts"
        names.write_text(self.hosts() + "\n")
        attach(names, "/etc/hosts")

    def mounts(self, service, bundle, root, base):
        result = []
        for index, mount in enumerate(service["mounts"]):
            target = mount["target"]
            if mount["kind"] == "temporary":
                result.append({"destination": target, "type": "tmpfs", "source": "tmpfs",
                               "options": ["nosuid", "nodev", "mode=1777"]})
                continue
            writable = mount.get("writable", True)
            if mount["kind"] == "volume":
                source = str(self.volume(mount["source"], root, target, base))
            else:
                source = str(bundle / f"mount-{index}")
                descriptor = beneath(WORKSPACE, mount["source"], base if writable else None)
                try:
                    if stat.S_ISDIR(os.fstat(descriptor).st_mode):
                        os.mkdir(source)
                    else:
                        Path(source).touch()
                    attach(through(descriptor), source)
                finally:
                    os.close(descriptor)
            result.append({"destination": target, "type": "bind", "source": source,
                           "options": ["bind", "nosuid", "nodev", "rw" if writable else "ro"]})
        for name, content in (("hosts", self.hosts()), ("hostname", service["name"]),
                              ("resolv.conf", "")):
            (bundle / name).write_text(content + "\n")
            result.append({"destination": f"/etc/{name}", "type": "bind",
                           "source": str(bundle / name),
                           "options": ["bind", "nosuid", "nodev", "ro"]})
        return result

    def prepare(self, name, index):
        service = self.services[name]
        image = IMAGES / name
        base = image.stat().st_uid
        if base < MAPPED_IDS:
            raise ValueError("the service disk was built with unmapped owners")
        bundle = BUNDLES / name
        root = bundle / "rootfs"
        root.mkdir(parents=True)
        # a restored state brings what the container wrote; any other scratch is empty
        writable = STATE / "containers" / name
        if service.get("built") and writable.exists():
            # what the last revision wrote must not hide the code of this one
            shutil.rmtree(writable)
        lower = os.stat(image / "rootfs")
        for part in ("upper", "work"):
            (writable / part).mkdir(parents=True, exist_ok=True)
        os.chown(writable / "upper", lower.st_uid, lower.st_gid)
        os.chmod(writable / "upper", stat.S_IMODE(lower.st_mode))
        attach("overlay", root, "overlay", MOUNT_NOSUID | MOUNT_NODEV,
               f"lowerdir={image / 'rootfs'},upperdir={writable / 'upper'},"
               f"workdir={writable / 'work'}")
        user = identity(root, service["user"])
        mounts = self.mounts(service, bundle, root, base)
        network = RUNTIME / f"network-{index}"
        create_network(network, index)
        (bundle / "config.json").write_text(
            json.dumps(container(service, base, user, mounts, network)))
        for kind in ("service", "probe"):
            (CGROUP / f"{kind}-{name}").mkdir()
        if service.get("memory") is not None:
            (CGROUP / f"service-{name}/memory.max").write_text(str(service["memory"]))
        for port in service["ports"]:
            if port["published"]:
                relay = RelayServer(port["published"], (self.addresses[name], port["container"]))
                threading.Thread(target=relay.serve_forever, daemon=True).start()

    def forward_log(self, name, stream):
        remaining = MAX_LOG_BYTES
        tail = self.tails.setdefault(name, bytearray())
        mask = Mask(self.secrets)
        while True:
            data = os.read(stream.fileno(), LOG_CHUNK_BYTES)
            shown = mask.feed(data)
            tail += data
            del tail[:-KEPT_LOG_BYTES]
            if shown and remaining > 0:
                self.send(service=name, log=shown[:remaining].decode(errors="replace"))
                remaining -= len(shown)
                if remaining <= 0:
                    self.send(service=name, state="log-ended")
            if not data:
                return

    def probe(self, name, health):
        group = CGROUP / f"probe-{name}"
        try:
            return subprocess.run((*JOIN, str(group), *CRUN, "exec", name, *health["arguments"]),
                                  stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL,
                                  timeout=health["timeout"]).returncode == 0
        except subprocess.TimeoutExpired:
            (group / "cgroup.kill").write_text("1")
            return False

    def listens(self, name, port):
        try:
            socket.create_connection((self.addresses[name], port), STARTUP_PROBE_SECONDS).close()
            return True
        except OSError:
            return False

    def settle(self, name, process):
        service = self.services[name]
        health = service.get("health")
        ports = service["ports"]
        started = time.monotonic()
        limit = PORT_SECONDS if health is None else health["startPeriod"] \
            + health["retries"] * (health["interval"] + health["timeout"])
        while process.poll() is None and not self.stopping.is_set():
            if self.probe(name, health) if health is not None \
                    else not ports or self.listens(name, ports[0]["container"]):
                self.enter(name, "ready", seconds=round(time.monotonic() - started, 1))
                return
            if time.monotonic() - started > limit:
                if health is not None:
                    raise ValueError("the health check did not pass")
                self.enter(name, "ready", unanswered=ports[0]["container"])
                return
            self.stopping.wait(STARTUP_PROBE_SECONDS)

    def start(self, name):
        with self.changed:
            if self.stopping.is_set():
                raise ValueError("the services are stopping")
            self.processes[name] = subprocess.Popen(
                (*JOIN, str(CGROUP / f"service-{name}"), *CRUN, "run", "--no-new-keyring",
                 "--bundle", str(BUNDLES / name), name),
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            return self.processes[name]

    def one_shot(self, name):
        return any(dependency == {"service": name, "condition": "completed"}
                   for service in self.services.values() for dependency in service["after"])

    def freeze(self, frozen):
        groups = [group for group in (CGROUP / f"service-{name}" for name in self.services)
                  if group.is_dir()]
        for group in groups:
            (group / "cgroup.freeze").write_text("1" if frozen else "0")
        deadline = time.monotonic() + FREEZE_SECONDS
        for group in groups:
            wanted = f"frozen {int(frozen)}"
            while wanted not in (group / "cgroup.events").read_text().splitlines():
                if time.monotonic() > deadline:
                    raise ValueError("the services could not be held still")
                time.sleep(POLL_SECONDS)

    def closure(self, names):
        wanted = set()
        pending = list(names)
        while pending:
            name = pending.pop()
            if name not in wanted:
                wanted.add(name)
                pending.extend(item["service"] for item in self.services[name]["after"])
        return [name for name in self.services if name in wanted]

    def filled(self, name, environment):
        service = self.services[name]
        values, missing = {}, set()
        for variable, parts in service.get("open", {}).items():
            pieces = []
            for part in parts:
                if isinstance(part, str):
                    pieces.append(part)
                    continue
                value = environment.get(part["name"])
                if value is None:
                    missing.add(part["name"])
                    continue
                if part.get("secret"):
                    self.secrets.update(line for line in value.splitlines() if line)
                pieces.append(value)
            values[variable] = "".join(pieces)
        return {**service, "environment": {**service["environment"], **values}}, missing

    def launch(self, name):
        if name not in self.workers:
            index = list(self.services).index(name)
            self.workers[name] = threading.Thread(target=self.run, args=(name, index))
            self.workers[name].start()

    def up(self, names, environment, wait, answer):
        wanted = self.closure(names or self.services)
        missing = set()
        with self.changed:
            if self.stopping.is_set():
                raise ValueError("the services are stopping")
            for name in wanted:
                if name not in self.workers:
                    self.services[name], unset = self.filled(name, environment)
                    missing |= unset
                    self.launch(name)
        answer.lines([f"The {name} variable is not set, using a blank string"
                      for name in sorted(missing)], "err")
        reached = ("ready", "completed") if wait else (*UP_STATES, "completed")
        with self.changed:
            done = self.changed.wait_for(
                lambda: self.stopping.is_set()
                or all(self.states.get(name) in (*reached, *ENDED) for name in wanted),
                UP_SECONDS)
            failed = [f"service {name} is {self.states.get(name, 'not started')}"
                      for name in wanted if self.states.get(name) not in reached]
        if not done:
            failed.insert(0, "the services did not start in time")
        answer.lines(failed, "err")
        return 1 if failed else 0

    def health(self, name):
        if self.services[name].get("health") is None:
            return ""
        return {"ready": "healthy", "running": "starting", "starting": "starting",
                "failed": "unhealthy"}.get(self.states[name], "")

    def status(self, name):
        state, health = self.states[name], self.health(name)
        if state == "starting":
            return "Created"
        if state in UP_STATES:
            note = {"healthy": " (healthy)", "starting": " (health: starting)"}.get(health, "")
            return f"Up{note}"
        word = "Restarting" if state == "restarting" else "Exited"
        return f"{word} ({self.codes.get(name, 0)})"

    def listing(self, request, names):
        with self.changed:
            listed = [name for name in self.services
                      if name in self.states and (not names or name in names)
                      and (request.get("all") or self.states[name] not in (*ENDED, "starting"))]
            if request.get("quiet"):
                return listed
            wanted = request.get("format")
            if wanted is None:
                return ["NAME\tSTATUS", *(f"{name}\t{self.status(name)}" for name in listed)]
            wanted = text(wanted)[:MAX_FORMAT_CHARS].replace("\\t", "\t").replace("\\n", "\n")
            if "{{" in FORMAT_FIELD.sub("", wanted):
                raise ValueError("docker compose ps cannot show this format in a preview")
            lines = []
            for name in listed:
                fields = {"Service": name, "Name": name, "Health": self.health(name),
                          "Status": self.status(name), "State": self.states[name]}
                unknown = set(FORMAT_FIELD.findall(wanted)) - set(fields)
                if unknown:
                    raise ValueError(f"docker compose ps has no {sorted(unknown)[0]} here")
                lines.append(FORMAT_FIELD.sub(lambda match: fields[match[1]], wanted))
            return lines

    def execute(self, name, arguments, data, answer):
        if self.states.get(name) not in UP_STATES:
            raise ValueError(f"service {name} is not running")
        if not arguments or not arguments[0] or arguments[0].startswith("-"):
            raise ValueError("docker compose exec needs a command")
        process = subprocess.Popen(
            (*JOIN, str(CGROUP / f"service-{name}"), *CRUN, "exec", name, *arguments),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

        def feed():
            try:
                process.stdin.write(data)
                process.stdin.close()
            except (OSError, ValueError):
                return

        threading.Thread(target=feed, daemon=True).start()
        deadline = time.monotonic() + EXEC_SECONDS
        try:
            with selectors.DefaultSelector() as ready:
                for kind, stream in (("out", process.stdout), ("err", process.stderr)):
                    ready.register(stream, selectors.EVENT_READ, kind)
                while ready.get_map():
                    if time.monotonic() > deadline or self.stopping.is_set():
                        raise ValueError(f"the command in {name} did not end in time")
                    for key, _ in ready.select(POLL_SECONDS):
                        chunk = os.read(key.fd, LOG_CHUNK_BYTES)
                        answer.write(key.data, chunk)
                        if not chunk:
                            ready.unregister(key.fileobj)
            return process.wait(max(0, deadline - time.monotonic()))
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            for stream in (process.stdout, process.stderr):
                stream.close()

    def mask(self, answer):
        """Takes the output of the start script piece by piece and returns what may leave."""
        mask = Mask(self.secrets)
        data = True
        while data:
            message = json.loads(read_message(answer.connection))
            data = base64.b64decode(message["data"], validate=True)
            answer.send(out=base64.b64encode(mask.feed(data)).decode())

    def answer(self, request, answer):
        command = request["command"]
        names = words(request.get("services", []), MAX_SERVICES)
        unknown = [name for name in names if name not in self.services]
        if unknown:
            raise ValueError(f"no such service: {unknown[0]}")
        if command == "mask":
            self.mask(answer)
        elif command == "build":
            for tag in map(tagged, words(request["tags"])):
                if tag not in self.tags:
                    raise ValueError(f"this preview has no image {tag}")
                answer.lines([f"{tag} is already built"])
        elif command == "up":
            environment = request.get("environment", {})
            for name, value in environment.items():
                text(name)
                text(value)
            return self.up(names, environment, bool(request.get("wait")), answer)
        elif command == "exec":
            if len(names) != 1:
                raise ValueError("docker compose exec needs one service")
            data = base64.b64decode(request.get("input", ""), validate=True)
            return self.execute(names[0], words(request["arguments"]), data, answer)
        elif command == "ps":
            answer.lines(self.listing(request, names))
        elif command == "config":
            answer.lines(self.services)
        elif command == "logs":
            tail = request.get("tail")
            if tail is not None:
                number(tail, 0, KEPT_LOG_BYTES)
            for name in names or self.services:
                lines = bytes(self.tails.get(name, b"")).decode(errors="replace").splitlines()
                if tail is not None:
                    lines = lines[max(0, len(lines) - tail):]
                answer.lines(f"{name}  | {line}" for line in lines)
        elif command == "pull":
            answer.lines(["the images are already in the preview"], "err")
        else:
            raise ValueError("this command is not available in a preview")
        return 0

    def accept_requests(self):
        server = RequestServer(REQUEST_SOCKET, self)
        os.chown(REQUEST_SOCKET, TASK_UID, 0)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.send(state="listening")
        return server

    def follow(self):
        while True:
            action = json.loads(read_message(self.channel))
            if action == {"action": "freeze"}:
                self.freeze(True)
                os.sync()
                self.send(state="frozen")
            elif action == {"action": "thaw"}:
                self.freeze(False)
            elif action == {"action": "stop"}:
                return
            else:
                raise ValueError("unknown services request")

    def run(self, name, index):
        service = self.services[name]
        finished = STATE / "completed" / name
        try:
            self.wait_for(service)
            if self.one_shot(name) and finished.exists():
                self.enter(name, "completed")
                return
            self.enter(name, "starting")
            self.prepare(name, index)
            for attempt in range(service["restarts"] + 1):
                process = self.start(name)
                threading.Thread(target=self.forward_log, args=(name, process.stdout),
                                 daemon=True).start()
                self.enter(name, "running")
                self.settle(name, process)
                while process.poll() is None:
                    time.sleep(POLL_SECONDS)
                if self.stopping.is_set():
                    self.enter(name, "stopped", code=process.returncode)
                    return
                if process.returncode == 0:
                    finished.parent.mkdir(exist_ok=True)
                    finished.touch()
                    self.enter(name, "completed")
                    return
                subprocess.run((*CRUN, "delete", "--force", name), capture_output=True)
                self.enter(name, "restarting" if attempt < service["restarts"] else "failed",
                           code=process.returncode, memory=self.out_of_memory(name))
                self.stopping.wait(1 << attempt)
        except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
            self.end(name)
            self.enter(name, "stopped" if self.stopping.is_set() else "failed",
                       detail=str(error))

    def out_of_memory(self, name):
        events = (CGROUP / f"service-{name}/memory.events").read_text().split()
        return events[events.index("oom_kill") + 1] != "0"

    def end(self, name):
        process = self.processes.get(name)
        if process is None or process.poll() is not None:
            return
        service = self.services[name]
        subprocess.run((*CRUN, "kill", name, service["stopSignal"]), capture_output=True)
        try:
            process.wait(service["stopSeconds"])
        except subprocess.TimeoutExpired:
            (CGROUP / f"service-{name}/cgroup.kill").write_text("1")
            process.wait()
        subprocess.run((*CRUN, "delete", "--force", name), capture_output=True)

    def serve(self):
        os.umask(0o022)
        RUNTIME.mkdir()
        open_state()
        create_bridge()
        self.name_services()
        server = None
        if self.on_request:
            server = self.accept_requests()
        else:
            for name in self.services:
                self.launch(name)
        self.follow()
        with self.changed:
            self.stopping.set()
            self.changed.notify_all()
        if server is not None:
            server.shutdown()
            server.server_close()
        for name in reversed(self.services):
            self.end(name)
        for worker in self.workers.values():
            worker.join()
        os.sync()
        self.send(state="stopped")


def main():
    channel = socket.socket(fileno=CHANNEL_DESCRIPTOR)
    supervisor = Supervisor(channel, {})
    try:
        with open(PLAN_DESCRIPTOR, "rb") as plan:
            document = json.load(plan)
            supervisor = Supervisor(channel, validate(document), *requests(document))
        supervisor.serve()
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        supervisor.send(state="failed", detail=str(error))
        os._exit(1)


if __name__ == "__main__":
    main()
