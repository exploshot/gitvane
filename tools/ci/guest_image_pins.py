import re
import sys
from pathlib import Path


ARCHITECTURES = ('x86_64-linux', 'aarch64-linux')
OCI_REPOSITORY = 'ghcr.io/exploshot/gitvane-agent-guest'
SHA256_HEX_LENGTH = 64
SHA256_HEX = rf'[0-9a-f]{{{SHA256_HEX_LENGTH}}}'
REFERENCE_PATTERN = re.compile(rf'{re.escape(OCI_REPOSITORY)}@sha256:{SHA256_HEX}')
DIGEST_PATTERN = re.compile(SHA256_HEX)
FIELDS_PER_LINE = 3


def convert(source):
    pins = {}
    lines = source.splitlines()
    if not lines:
        raise ValueError('pins artifact is empty')
    for line in lines:
        fields = line.split()
        if len(fields) != FIELDS_PER_LINE or ' '.join(fields) != line:
            raise ValueError('malformed pins artifact line')
        architecture, reference, manifest_digest = fields
        if architecture not in ARCHITECTURES:
            raise ValueError(f'unsupported architecture: {architecture}')
        if architecture in pins:
            raise ValueError(f'duplicate architecture: {architecture}')
        if REFERENCE_PATTERN.fullmatch(reference) is None:
            raise ValueError(f'malformed OCI reference: {reference}')
        if DIGEST_PATTERN.fullmatch(manifest_digest) is None:
            raise ValueError(f'malformed manifest digest: {manifest_digest}')
        pins[architecture] = manifest_digest
    if set(pins) != set(ARCHITECTURES):
        raise ValueError('missing architecture')
    return ''.join(f'{architecture}={pins[architecture]}\n' for architecture in ARCHITECTURES)


def main():
    if len(sys.argv) != FIELDS_PER_LINE:
        raise SystemExit('usage: guest_image_pins.py PINS_ARTIFACT OUTPUT')
    try:
        converted = convert(Path(sys.argv[1]).read_text())
        Path(sys.argv[2]).write_text(converted)
    except (OSError, ValueError) as error:
        raise SystemExit(f'guest image pins: {error}') from error


if __name__ == '__main__':
    main()
