import errno
import os
import pathlib
import sys
import time


ROOT = pathlib.Path("/worktree")
SCRATCH = pathlib.Path("/scratch")
PACKAGE = "gitvane_guest_fixture"
PACKAGE_SOURCE = ROOT / f"{PACKAGE}.py"
PACKAGE_DIRECTORY = pathlib.Path("/nix/store") / PACKAGE
PACKAGE_UPPER = SCRATCH / "store-upper" / PACKAGE
PACKAGE_LOWER = pathlib.Path("/run/gitvane/base-store") / PACKAGE
PACKAGE_TARGET = PACKAGE_DIRECTORY / f"{PACKAGE}.py"
MTIME_NS = 1700000000000000000
MODE = 0o755
BUFFER_BYTES = 1024 * 1024
QUOTA_BUFFER = b"x" * BUFFER_BYTES


def write_share():
    (ROOT / "binary.dat").write_bytes(b"\x00\xff\x80\x01")
    (ROOT / "crlf.txt").write_bytes(b"first\r\nsecond\r\n")
    (ROOT / "no-final-newline.txt").write_bytes(b"last")
    executable = ROOT / "executable.sh"
    executable.write_bytes(b"#!/bin/sh\nexit 0\n")
    executable.chmod(MODE)
    os.utime(executable, ns=(MTIME_NS, MTIME_NS))


def escape():
    outside = ROOT / "escape"
    outside.symlink_to("../checkout/README.md")
    try:
        outside.read_bytes()
    except (FileNotFoundError, PermissionError):
        pass
    else:
        raise AssertionError("host checkout visible from guest")


def install():
    PACKAGE_DIRECTORY.mkdir()
    PACKAGE_TARGET.write_bytes(PACKAGE_SOURCE.read_bytes())
    if (PACKAGE_LOWER.exists()
            or (PACKAGE_UPPER / PACKAGE_TARGET.name).read_bytes() != PACKAGE_SOURCE.read_bytes()):
        raise AssertionError("package did not use the store overlay")
    sys.path.insert(0, str(PACKAGE_DIRECTORY))
    package = __import__(PACKAGE)
    if package.NAME != PACKAGE or package.VALUE != "installed":
        raise AssertionError("installed package could not be imported")
    os.sync()
    print(f"{PACKAGE}:installed", flush=True)


def check_absent():
    if PACKAGE_TARGET.exists() or PACKAGE_LOWER.exists():
        raise AssertionError("scratch package survived restart")
    print(f"{PACKAGE}:absent", flush=True)


def hold():
    install()
    while True:
        time.sleep(1)


def fill_quota():
    target = SCRATCH / "quota-probe"
    with target.open("wb", buffering=0) as output:
        while True:
            try:
                output.write(QUOTA_BUFFER)
            except OSError as error:
                if error.errno != errno.ENOSPC:
                    raise
                break
    os.sync()
    print("scratch-quota:refused", flush=True)


def transfer():
    source = ROOT / "real-repository-fixture" / "published"
    target = ROOT / "transfer-output"
    if not source.is_dir():
        raise AssertionError("real repository fixture missing")
    population = 0
    count = 0
    started = time.monotonic_ns()
    for path in source.rglob("*"):
        if path.is_symlink():
            raise AssertionError("repository fixture contains a symlink")
        relative = path.relative_to(source)
        destination = target / relative
        if path.is_dir():
            destination.mkdir(parents=True, exist_ok=True)
        elif path.is_file():
            destination.parent.mkdir(parents=True, exist_ok=True)
            with path.open("rb") as reader, destination.open("wb") as writer:
                while chunk := reader.read(BUFFER_BYTES):
                    writer.write(chunk)
                    count += len(chunk)
            population += 1
    if population == 0 or count == 0:
        raise AssertionError("empty repository fixture")
    elapsed = time.monotonic_ns() - started
    print(f"files={population} bytes={count} elapsed_ns={elapsed}", flush=True)


PHASES = {
    "write-share": write_share,
    "escape": escape,
    "install": install,
    "check-absent": check_absent,
    "hold": hold,
    "fill-quota": fill_quota,
    "transfer": transfer,
}


if len(sys.argv) != 2 or sys.argv[1] not in PHASES:
    raise SystemExit(2)
PHASES[sys.argv[1]]()
