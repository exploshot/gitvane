#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sys


CONTRACT_VERSION = 1
EXPECTED_COMMAND_COUNT = 315
MIN_BINDINGS_BYTES = 100_000
SHA256_PATTERN = re.compile(r"[0-9a-f]{64}")
COMMIT_PATTERN = re.compile(r"[0-9a-f]{40}")
COMMAND_PATTERN = re.compile(r"[a-z][a-z0-9_]*")
TICKET_PATTERN = re.compile(r"NGG-[1-9][0-9]*")
INVOKE_PATTERN = re.compile(rb'TAURI_INVOKE\("([a-z][a-z0-9_]*)"')
MANIFEST_FIELDS = {
    "version",
    "baselineCommit",
    "commandCount",
    "commands",
    "byteLength",
    "sha256",
}
COMPARED_FIELDS = ("commandCount", "commands", "byteLength", "sha256")
GENERATED_SUBJECT = "generated bindings"
BASELINE_SUBJECT = "baseline bindings"
REBASELINE_HINT = "an intentional change requires IPC_REBASELINE_TICKET=NGG-<id>"


class ContractError(Exception):
    pass


def read_regular_file(path: Path, subject: str) -> bytes:
    if path.is_symlink():
        raise ContractError(f"{subject} must not be a symlink: {path}")
    if not path.is_file():
        raise ContractError(f"{subject} is missing or not a regular file: {path}")
    content = path.read_bytes()
    if not content:
        raise ContractError(f"{subject} is empty: {path}")
    return content


def bindings_content(path: Path, subject: str) -> bytes:
    content = read_regular_file(path, subject)
    if len(content) < MIN_BINDINGS_BYTES:
        raise ContractError(
            f"{subject} have {len(content)} bytes; expected at least {MIN_BINDINGS_BYTES}"
        )
    return content


def command_inventory(content: bytes, subject: str) -> list[str]:
    commands = [match.decode("ascii") for match in INVOKE_PATTERN.findall(content)]
    if not commands:
        raise ContractError(f"{subject} contain no Tauri command invocations")
    unique = set(commands)
    if len(unique) != len(commands):
        duplicates = sorted(name for name in unique if commands.count(name) > 1)
        raise ContractError(f"{subject} contain duplicate commands: {duplicates}")
    return commands


def facts(content: bytes, commands: list[str]) -> dict[str, object]:
    return {
        "commandCount": len(commands),
        "commands": commands,
        "byteLength": len(content),
        "sha256": hashlib.sha256(content).hexdigest(),
    }


def binding_facts(path: Path) -> dict[str, object]:
    content = bindings_content(path, GENERATED_SUBJECT)
    commands = command_inventory(content, GENERATED_SUBJECT)
    if len(commands) != EXPECTED_COMMAND_COUNT:
        raise ContractError(
            f"{GENERATED_SUBJECT} contain {len(commands)} commands; expected {EXPECTED_COMMAND_COUNT}"
        )
    return facts(content, commands)


def baseline_facts(path: Path) -> dict[str, object]:
    content = bindings_content(path, BASELINE_SUBJECT)
    return facts(content, command_inventory(content, BASELINE_SUBJECT))


def differences(expected: dict[str, object], actual: dict[str, object]) -> list[str]:
    return [field for field in COMPARED_FIELDS if expected[field] != actual[field]]


def unique_object(pairs: list[tuple[str, object]]) -> dict[str, object]:
    value: dict[str, object] = {}
    for key, item in pairs:
        if key in value:
            raise ContractError(f"binding contract repeats field: {key}")
        value[key] = item
    return value


def manifest(path: Path) -> dict[str, object]:
    content = read_regular_file(path, "binding contract")
    try:
        value = json.loads(content.decode("utf-8"), object_pairs_hook=unique_object)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ContractError(f"binding contract is malformed: {error}") from error
    if type(value) is not dict:
        raise ContractError("binding contract must be a JSON object")
    fields = set(value)
    if fields != MANIFEST_FIELDS:
        missing = sorted(MANIFEST_FIELDS - fields)
        unknown = sorted(fields - MANIFEST_FIELDS)
        raise ContractError(f"binding contract fields differ; missing={missing}, unknown={unknown}")
    if type(value["version"]) is not int or value["version"] != CONTRACT_VERSION:
        raise ContractError(f"binding contract version must be {CONTRACT_VERSION}")
    baseline = value["baselineCommit"]
    if type(baseline) is not str or COMMIT_PATTERN.fullmatch(baseline) is None:
        raise ContractError(
            "binding contract baselineCommit metadata must be a full lowercase commit SHA"
        )
    command_count = value["commandCount"]
    if type(command_count) is not int or command_count != EXPECTED_COMMAND_COUNT:
        raise ContractError(f"binding contract commandCount must be {EXPECTED_COMMAND_COUNT}")
    commands = value["commands"]
    if type(commands) is not list or any(type(name) is not str for name in commands):
        raise ContractError("binding contract commands must be a string array")
    if len(commands) != EXPECTED_COMMAND_COUNT:
        raise ContractError(
            f"binding contract contains {len(commands)} commands; expected {EXPECTED_COMMAND_COUNT}"
        )
    if len(set(commands)) != len(commands):
        raise ContractError("binding contract commands must be unique")
    if any(COMMAND_PATTERN.fullmatch(name) is None for name in commands):
        raise ContractError("binding contract contains an invalid command name")
    byte_length = value["byteLength"]
    if type(byte_length) is not int or byte_length < MIN_BINDINGS_BYTES:
        raise ContractError(
            f"binding contract byteLength must be at least {MIN_BINDINGS_BYTES}"
        )
    digest = value["sha256"]
    if type(digest) is not str or SHA256_PATTERN.fullmatch(digest) is None:
        raise ContractError("binding contract sha256 must be a lowercase SHA-256 digest")
    return value


def write_manifest(path: Path, value: dict[str, object]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(f".{path.name}.tmp.{os.getpid()}")
    temporary.unlink(missing_ok=True)
    try:
        with temporary.open("xb") as output:
            output.write((json.dumps(value, indent=2) + "\n").encode("utf-8"))
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def report_rebaseline(
    ticket: str, baseline: dict[str, object], actual: dict[str, object]
) -> None:
    added = sorted(set(actual["commands"]) - set(baseline["commands"]))
    removed = sorted(set(baseline["commands"]) - set(actual["commands"]))
    print(f"ipc-bindings-contract: rebaseline {ticket}")
    print(
        f"ipc-bindings-contract: baseline sha256 {baseline['sha256']} "
        f"bytes {baseline['byteLength']} commands {baseline['commandCount']}"
    )
    print(
        f"ipc-bindings-contract: captured sha256 {actual['sha256']} "
        f"bytes {actual['byteLength']} commands {actual['commandCount']}"
    )
    print(f"ipc-bindings-contract: commands added {added} removed {removed}")


def capture(
    bindings: Path,
    baseline_bindings: Path,
    baseline_commit_metadata: str,
    rebaseline_ticket: str,
    output: Path,
) -> None:
    if COMMIT_PATTERN.fullmatch(baseline_commit_metadata) is None:
        raise ContractError("baseline commit metadata must be a full lowercase commit SHA")
    if rebaseline_ticket and TICKET_PATTERN.fullmatch(rebaseline_ticket) is None:
        raise ContractError("rebaseline ticket must name a YouTrack issue such as NGG-323")
    actual = binding_facts(bindings)
    baseline = baseline_facts(baseline_bindings)
    drift = differences(baseline, actual)
    if rebaseline_ticket:
        if not drift:
            raise ContractError(
                f"rebaseline {rebaseline_ticket} declares an IPC change, "
                "but the generated bindings are identical to the baseline"
            )
        report_rebaseline(rebaseline_ticket, baseline, actual)
    elif drift:
        raise ContractError(
            f"{GENERATED_SUBJECT} differ from the baseline: {drift}; {REBASELINE_HINT}"
        )
    value = {
        "version": CONTRACT_VERSION,
        "baselineCommit": baseline_commit_metadata,
        **actual,
    }
    write_manifest(output, value)


def check(bindings: Path, contract: Path) -> None:
    expected = manifest(contract)
    actual = binding_facts(bindings)
    mismatches = differences(expected, actual)
    if mismatches:
        raise ContractError(f"{GENERATED_SUBJECT} differ from the contract: {mismatches}")


def parser() -> argparse.ArgumentParser:
    value = argparse.ArgumentParser()
    commands = value.add_subparsers(dest="command", required=True)
    capture_command = commands.add_parser("capture")
    capture_command.add_argument("--bindings", type=Path, required=True)
    capture_command.add_argument("--baseline-bindings", type=Path, required=True)
    capture_command.add_argument("--baseline-commit", required=True)
    capture_command.add_argument("--rebaseline-ticket", default="")
    capture_command.add_argument("--output", type=Path, required=True)
    check_command = commands.add_parser("check")
    check_command.add_argument("--bindings", type=Path, required=True)
    check_command.add_argument("--contract", type=Path, required=True)
    return value


def main() -> int:
    arguments = parser().parse_args()
    try:
        if arguments.command == "capture":
            capture(
                arguments.bindings,
                arguments.baseline_bindings,
                arguments.baseline_commit,
                arguments.rebaseline_ticket,
                arguments.output,
            )
        else:
            check(arguments.bindings, arguments.contract)
    except ContractError as error:
        print(f"ipc-bindings-contract: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
