import re
import struct
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
INPUT = b'Review the changes'
SESSION = b'550e8400-e29b-41d4-a716-446655440000'
RUNTIME_MS = 1000
OUTPUT_UPDATES = int(re.search(
    r'^#define MIN_OUTPUT_UPDATES (\d+)$', SERVICE.read_text(), re.MULTILINE,
).group(1))
PROCESS_CAP = 64
WORKSPACE_NONE = 0
WORKSPACE_AGENT_GIT = 4


def field(value):
    return struct.pack('>H', len(value)) + value


def cli_request(command_index, arguments, bundle=None, workspace=WORKSPACE_NONE):
    header = (b'GVT3' if bundle is not None else b'GVT2') + bytes([command_index, len(arguments), 0])
    header += struct.pack('>IIHHBH', len(INPUT), RUNTIME_MS, OUTPUT_UPDATES, PROCESS_CAP, workspace, len(SESSION))
    if bundle is not None:
        header += struct.pack('>Q', bundle[0]) + bundle[1]
    return header + b''.join(field(argument.encode()) for argument in arguments) + SESSION + INPUT
