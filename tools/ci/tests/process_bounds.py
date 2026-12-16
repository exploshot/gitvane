import subprocess
import sys
import time

PROCESS_START_SECONDS = 120
LOAD_MARGIN_SECONDS = 10
STARTUP_HEADROOM_FACTOR = 10


def ceiling(bound_seconds):
    return bound_seconds + LOAD_MARGIN_SECONDS


def outlasting(bound_seconds):
    return ceiling(bound_seconds) + LOAD_MARGIN_SECONDS


def interpreter_start_seconds():
    started = time.monotonic()
    subprocess.run([sys.executable, '-c', 'pass'], timeout=PROCESS_START_SECONDS, check=True)
    return time.monotonic() - started


def startup_proven_silence(floor_seconds):
    return max(floor_seconds, interpreter_start_seconds() * STARTUP_HEADROOM_FACTOR)
