import json
import os
from pathlib import Path
import select
import subprocess
import sys
import time

from gate import export_sizes

HEARTBEAT_SECONDS = 30
PIPE_READ_BYTES = 4096
PROC_ROOT = Path('/proc')
PROC_STATE = 0
PROC_PARENT = 1
PROC_USER_TICKS = 11
PROC_SYSTEM_TICKS = 12
PROC_START_TICKS = 19
DEAD_STATES = frozenset(('Z', 'X', 'x'))
COMPILER_NAME = 'rustc'
PEAK_MEMORY_FIELD = 'VmHWM'
PACKAGE_ENTRY = b'CARGO_PKG_NAME='
KIB = 1024


def process_ticks(pid, proc_root=PROC_ROOT):
    try:
        entries = tuple(proc_root.iterdir())
    except FileNotFoundError:
        return {}
    records = {}
    for entry in entries:
        if not entry.name.isdecimal():
            continue
        try:
            source = (entry / 'stat').read_text()
        except (FileNotFoundError, ProcessLookupError):
            continue
        _, separator, fields = source.rpartition(') ')
        fields = fields.split()
        if not separator or len(fields) <= PROC_START_TICKS:
            raise ValueError(f'Invalid process stat for PID {entry.name}')
        if fields[PROC_STATE] in DEAD_STATES:
            continue
        records[int(entry.name)] = (
            int(fields[PROC_PARENT]), int(fields[PROC_START_TICKS]),
            int(fields[PROC_USER_TICKS]) + int(fields[PROC_SYSTEM_TICKS]),
        )
    owned = {}
    pending = [pid]
    children = {}
    for child, (parent, _, _) in records.items():
        children.setdefault(parent, []).append(child)
    while pending:
        current = pending.pop()
        if current not in records:
            continue
        _, started, ticks = records[current]
        identity = (current, started)
        if identity in owned:
            continue
        owned[identity] = ticks
        pending.extend(children.get(current, ()))
    return owned


def rustc_peaks(identities, proc_root=PROC_ROOT):
    peaks = {}
    for pid, _ in identities:
        try:
            status = (proc_root / str(pid) / 'status').read_text()
            fields = dict(line.split(':', 1) for line in status.splitlines())
            if fields['Name'].strip() != COMPILER_NAME or PEAK_MEMORY_FIELD not in fields:
                continue
            environment = (proc_root / str(pid) / 'environ').read_bytes()
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
        for entry in environment.split(b'\0'):
            if entry.startswith(PACKAGE_ENTRY):
                package = entry.removeprefix(PACKAGE_ENTRY).decode()
                peak = int(fields[PEAK_MEMORY_FIELD].split()[0]) * KIB
                peaks[package] = max(peak, peaks.get(package, 0))
    return peaks


def progress_delta(previous_cpu, current_cpu, previous_files, current_files):
    cpu_ticks = sum(max(0, ticks - previous_cpu[identity])
                    for identity, ticks in current_cpu.items() if identity in previous_cpu)
    target_bytes = sum(max(0, size - previous_files.get(path, 0))
                       for path, size in current_files.items())
    return cpu_ticks, target_bytes


def run_build(command, target, output=None, merge_stderr=True):
    previous_files = export_sizes(target)
    with subprocess.Popen(command, stdout=subprocess.PIPE if output is not None else None,
                          stderr=subprocess.STDOUT if output is not None and merge_stderr else None) as process:
        previous_cpu = process_ticks(process.pid)
        next_sample = time.monotonic() + HEARTBEAT_SECONDS
        pipe_open = output is not None
        while pipe_open or process.poll() is None:
            timeout = max(0, next_sample - time.monotonic())
            if pipe_open:
                ready, _, _ = select.select([process.stdout], [], [], timeout)
                if ready:
                    chunk = os.read(process.stdout.fileno(), PIPE_READ_BYTES)
                    if chunk:
                        output(chunk)
                    else:
                        pipe_open = False
            else:
                try:
                    process.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    pass
            if time.monotonic() < next_sample:
                continue
            if process.poll() is not None:
                next_sample = time.monotonic() + HEARTBEAT_SECONDS
                continue
            current_cpu = process_ticks(process.pid)
            current_files = export_sizes(target)
            cpu_ticks, target_bytes = progress_delta(
                previous_cpu, current_cpu, previous_files, current_files)
            previous_cpu, previous_files = current_cpu, current_files
            if (cpu_ticks or target_bytes) and process.poll() is None:
                print('cargo snapshot: ' + json.dumps({
                    'event': 'build_progress', 'cpu_ticks': cpu_ticks,
                    'target_bytes': target_bytes, 'rustc_peak_bytes': rustc_peaks(current_cpu),
                }, sort_keys=True), file=sys.stderr, flush=True)
            next_sample = time.monotonic() + HEARTBEAT_SECONDS
        status = process.wait()
    if status:
        raise subprocess.CalledProcessError(status, command)
