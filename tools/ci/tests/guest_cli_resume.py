import json
import re
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
SERVICE = ROOT / 'nix/guest-task-service.c'
COMMANDS = ROOT / 'nix/guest-commands.json'
INPUT = b'Review the changes'
SESSION = b'550e8400-e29b-41d4-a716-446655440000'
RUNTIME_MS = 1000
OUTPUT_UPDATES = int(re.search(
    r'^#define MIN_OUTPUT_UPDATES (\d+)$', SERVICE.read_text(), re.MULTILINE,
).group(1))
PROCESS_CAP = 64
MAX_REQUEST_BYTES = 524288
SHA256_BYTES = 32
OLD_STAGED_CONFLICT_BUNDLE_BYTES = 32 * 1024 * 1024
MAX_SHARED_BLOB_BYTES = 64 * 1024 * 1024
MAX_ENCODED_SHARED_BLOB_BYTES = (MAX_SHARED_BLOB_BYTES + 2) // 3 * 4
WORKSPACE_NONE = 0
WORKSPACE_PREVIEW = 1
WORKSPACE_SETUP = 2
WORKSPACE_AGENT_OVERLAY = 3
WORKSPACE_AGENT_GIT = 4
WORKSPACE_INVALID = 5


def section(source, start, end):
    return source[source.index(start):source.index(end, source.index(start))]


def field(value):
    return struct.pack('>H', len(value)) + value


def cli_request(command_index, arguments, bundle=None, workspace=WORKSPACE_NONE):
    header = (b'GVT3' if bundle is not None else b'GVT2') + bytes([command_index, len(arguments), 0])
    header += struct.pack('>IIHHBH', len(INPUT), RUNTIME_MS, OUTPUT_UPDATES, PROCESS_CAP, workspace, len(SESSION))
    if bundle is not None:
        header += struct.pack('>Q', bundle[0]) + bundle[1]
    return header + b''.join(field(argument.encode()) for argument in arguments) + SESSION + INPUT


def check_guest_cli_resume(test_case):
    compiler = shutil.which('cc')
    test_case.assertIsNotNone(compiler)
    source = SERVICE.read_text()
    commands = json.loads(COMMANDS.read_text())
    test_case.assertGreaterEqual(len(commands), 2)
    paths = [command['path'] for command in commands]
    command_array = ', '.join(['NULL'] + [json.dumps(path) for path in paths])
    harness = '\n'.join([
        '#define _GNU_SOURCE',
        '#include <stdint.h>',
        '#include <stddef.h>',
        '#include <stdio.h>',
        '#include <stdlib.h>',
        '#include <string.h>',
        '#define MAX_ARGUMENTS 64',
        '#define MAX_ENVIRONMENT 64',
        '#define MAX_VALUE_BYTES 4096',
        '#define MAX_INPUT_BYTES 262144',
        '#define HEADER_BYTES 20',
        '#define CLI_HEADER_BYTES 22',
        '#define MOUNT_SHA256_BYTES 32',
        '#define BUNDLE_LENGTH_BYTES 8',
        '#define BUNDLE_HEADER_BYTES (CLI_HEADER_BYTES + BUNDLE_LENGTH_BYTES + MOUNT_SHA256_BYTES)',
        section(source, '#define BUNDLE_COPY_BYTES', '#define MAX_PROCESS_CAP'),
        '#define MAX_PROCESS_CAP 4096',
        '#define PROCESS_CAP_OFFSET 17',
        '#define PREVIEW_FLAG_OFFSET 19',
        section(source, '#define WORKSPACE_PREVIEW', '#define PREVIEW_ROOT'),
        '#define MAX_RESUME_SESSION_BYTES 256',
        '#define RESUME_ARGUMENTS 2',
        section(source, '#define MAX_OUTPUT_UPDATES', '#define MAX_RUNTIME_MS'),
        '#define MAX_RUNTIME_MS 86400000U',
        '#define CLI_CLAUDE_PROGRAM "/bin/claude"',
        '#define CLI_CODEX_PROGRAM "/bin/codex"',
        f'static const char *const commands[] = {{ {command_array} }};',
        section(source, 'struct task {', 'static uint16_t number16('),
        section(source, 'static uint16_t number16(', 'static void put32('),
        section(source, 'static int valid_environment(', 'static int residue('),
        'int main(void) {',
        f'    uint8_t bytes[{MAX_REQUEST_BYTES}];',
        '    size_t length = fread(bytes, 1, sizeof(bytes), stdin);',
        '    struct task task = {0};',
        '    if (ferror(stdin) || parse_task(bytes, length, &task) != 0) { return 2; }',
        '    for (size_t index = 0; index < MAX_ARGUMENTS + 2 && task.arguments[index] != NULL; index++) {',
        '        puts(task.arguments[index]);',
        '    }',
        '    if (task.bundle_present) {',
        '        printf("bundle=%llu\\n", (unsigned long long)task.bundle_expected_bytes);',
        '        for (size_t index = 0; index < MOUNT_SHA256_BYTES; index++) {',
        '            printf("%02x", task.bundle_expected_sha256[index]);',
        '        }',
        '        putchar(\'\\n\');',
        '    }',
        '    free_task(&task);',
        '    return 0;',
        '}',
    ])
    with tempfile.TemporaryDirectory() as directory:
        program = Path(directory) / 'guest-cli-parser'
        built = subprocess.run(
            [compiler, '-std=c11', '-Werror', '-x', 'c', '-', '-o', str(program)],
            input=harness, text=True, capture_output=True, check=False,
        )
        test_case.assertEqual(built.returncode, 0, built.stderr)
        cases = [
            ('/bin/codex', ['exec', '-'], ['exec', 'resume', SESSION.decode(), '-']),
            ('/bin/claude', ['-p'], ['-p', '--resume', SESSION.decode()]),
        ]
        checked_cli = 0
        for path, original, rewritten in cases:
            with test_case.subTest(path=path):
                request = cli_request(paths.index(path) + 1, original)
                parsed = subprocess.run([str(program)], input=request, capture_output=True, check=False)
                test_case.assertEqual(parsed.returncode, 0, parsed.stderr)
                output = parsed.stdout.decode().splitlines()
                test_case.assertGreaterEqual(len(output), 4)
                test_case.assertEqual(output, [path, *rewritten])
                checked_cli += 1
        test_case.assertGreaterEqual(checked_cli, 2)
        digest = bytes(range(SHA256_BYTES))
        workspaces = (
            WORKSPACE_NONE, WORKSPACE_PREVIEW, WORKSPACE_SETUP,
            WORKSPACE_AGENT_OVERLAY, WORKSPACE_AGENT_GIT, WORKSPACE_INVALID,
        )
        protected_workspaces = (WORKSPACE_AGENT_OVERLAY, WORKSPACE_AGENT_GIT)
        checked = 0
        for path, original, rewritten in cases:
            for workspace in workspaces:
                with test_case.subTest(path=path, workspace=workspace):
                    request = cli_request(
                        paths.index(path) + 1, original, (len(INPUT), digest), workspace,
                    )
                    parsed = subprocess.run(
                        [str(program)], input=request, capture_output=True, check=False,
                    )
                    checked += 1
                    if workspace in protected_workspaces:
                        test_case.assertEqual(parsed.returncode, 0, parsed.stderr)
                        test_case.assertEqual(parsed.stdout.decode().splitlines(), [
                            path, *rewritten, f'bundle={len(INPUT)}', digest.hex(),
                        ])
                    else:
                        test_case.assertEqual(parsed.returncode, 2, parsed.stderr)
        test_case.assertGreaterEqual(checked, 12)
        test_case.assertEqual(checked, len(cases) * len(workspaces))
        large_bundle = cli_request(
            paths.index('/bin/codex') + 1, ['exec', '-'],
            (OLD_STAGED_CONFLICT_BUNDLE_BYTES + 1, digest), WORKSPACE_AGENT_GIT,
        )
        accepted = subprocess.run([str(program)], input=large_bundle, capture_output=True, check=False)
        test_case.assertEqual(accepted.returncode, 0, accepted.stderr)
        test_case.assertEqual(accepted.stdout.decode().splitlines(), [
            '/bin/codex', 'exec', 'resume', SESSION.decode(), '-',
            f'bundle={OLD_STAGED_CONFLICT_BUNDLE_BYTES + 1}', digest.hex(),
        ])

        shared_limit = cli_request(
            paths.index('/bin/codex') + 1, ['exec', '-'],
            (MAX_ENCODED_SHARED_BLOB_BYTES, digest), WORKSPACE_AGENT_GIT,
        )
        accepted = subprocess.run([str(program)], input=shared_limit,
                                  capture_output=True, check=False)
        test_case.assertEqual(accepted.returncode, 0, accepted.stderr)
        test_case.assertIn(f'bundle={MAX_ENCODED_SHARED_BLOB_BYTES}',
                           accepted.stdout.decode().splitlines())
