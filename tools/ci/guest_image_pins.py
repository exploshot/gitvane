import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.ci.guest_image_registry import dev_registry


ARCHITECTURES = ('x86_64-linux', 'aarch64-linux')
ARTIFACTS = ('base', 'codex', 'claude-code', 'rust-toolchain', 'nix-builder', 'antigravity')
OCI_REPOSITORY = 'ghcr.io/exploshot/gitvane-agent-guest'
SHA256_HEX_LENGTH = 64
MAX_MANIFEST_BYTES = 1024 * 1024
SHA256_HEX = rf'[0-9a-f]{{{SHA256_HEX_LENGTH}}}'
DIGEST_PATTERN = re.compile(SHA256_HEX)
FIELDS_PER_LINE = 5
CLI_ARGUMENT_COUNT = 3
ARCHITECTURE_ARGUMENT_COUNT = 5
EMIT_ARGUMENT_COUNT = 7


def format_record(architecture, artifact, reference, manifest_digest, manifest_bytes,
                  repository=OCI_REPOSITORY):
    if architecture not in ARCHITECTURES:
        raise ValueError(f'unsupported architecture: {architecture}')
    if artifact not in ARTIFACTS:
        raise ValueError(f'unsupported artifact: {artifact}')
    if re.fullmatch(rf'{re.escape(repository)}@sha256:{SHA256_HEX}', reference) is None:
        raise ValueError(f'malformed OCI reference: {reference}')
    if DIGEST_PATTERN.fullmatch(manifest_digest) is None:
        raise ValueError(f'malformed manifest digest: {manifest_digest}')
    if (not manifest_bytes.isdecimal() or not 0 < int(manifest_bytes) <= MAX_MANIFEST_BYTES):
        raise ValueError(f'malformed manifest size: {manifest_bytes}')
    return f'{architecture} {artifact} {reference} {manifest_digest} {manifest_bytes}\n'


def convert(source, architectures=ARCHITECTURES, repository=OCI_REPOSITORY):
    if not architectures or len(set(architectures)) != len(architectures):
        raise ValueError('invalid architecture selection')
    if any(architecture not in ARCHITECTURES for architecture in architectures):
        raise ValueError('unsupported architecture selection')
    pins = {}
    lines = source.splitlines()
    if not lines:
        raise ValueError('pins artifact is empty')
    for line in lines:
        fields = line.split()
        if len(fields) != FIELDS_PER_LINE or ' '.join(fields) != line:
            raise ValueError('malformed pins artifact line')
        architecture, artifact, reference, manifest_digest, manifest_bytes = fields
        format_record(architecture, artifact, reference, manifest_digest, manifest_bytes,
                      repository)
        key = (architecture, artifact)
        if key in pins:
            raise ValueError(f'duplicate artifact: {architecture}/{artifact}')
        pins[key] = (reference, manifest_digest, manifest_bytes)
    expected = {(architecture, artifact) for architecture in architectures for artifact in ARTIFACTS}
    if not expected or set(pins) != expected:
        raise ValueError('missing architecture or artifact')
    return ''.join(f'{architecture}/{artifact}={pins[architecture, artifact][0]} {pins[architecture, artifact][1]} {pins[architecture, artifact][2]}\n'
                   for architecture in architectures for artifact in ARTIFACTS)


def main():
    arguments = sys.argv[1:]
    dev = bool(arguments and arguments[0] == '--dev')
    if dev:
        arguments = arguments[1:]
    repository = dev_registry()[1] if dev else OCI_REPOSITORY
    if len(arguments) == EMIT_ARGUMENT_COUNT - 1 and arguments[0] == 'emit':
        try:
            sys.stdout.write(format_record(*arguments[1:], repository=repository))
        except ValueError as error:
            raise SystemExit(f'guest image pins: {error}') from error
        return
    if len(arguments) == CLI_ARGUMENT_COUNT - 1:
        architectures = ARCHITECTURES
    elif len(arguments) == ARCHITECTURE_ARGUMENT_COUNT - 1 and arguments[2] == '--architecture':
        architectures = (arguments[3],)
    else:
        raise SystemExit('usage: guest_image_pins.py PINS_ARTIFACT OUTPUT [--architecture ARCH]')
    try:
        converted = convert(Path(arguments[0]).read_text(), architectures, repository)
        Path(arguments[1]).write_text(converted)
    except (OSError, ValueError) as error:
        raise SystemExit(f'guest image pins: {error}') from error


if __name__ == '__main__':
    main()
