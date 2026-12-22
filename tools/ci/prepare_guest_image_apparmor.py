import os
import re
import sys
from pathlib import Path


PROFILE = Path(__file__).resolve().parents[2] / 'packaging/linux/apparmor/gitvane'
PARENT_ATTACHMENT = '/usr/bin/{ngg,gv}'
SIDECAR_ATTACHMENT = '/usr/lib/GitVane/sidecars/'
TOOLS_RULE = '  /** Cx -> tools,\n'
SAFE_PATH = re.compile(r'/[A-Za-z0-9_./-]+')


def confined_path(path):
    resolved = path.resolve(strict=True)
    if not resolved.is_file() or SAFE_PATH.fullmatch(str(resolved)) is None:
        raise ValueError(f'unsupported AppArmor attachment path: {resolved}')
    return str(resolved)


def render_profile(source, binary, sidecars):
    attachments = {
        PARENT_ATTACHMENT: confined_path(binary),
        f'{SIDECAR_ATTACHMENT}cloud-hypervisor': confined_path(sidecars / 'cloud-hypervisor'),
        f'{SIDECAR_ATTACHMENT}virtiofsd': confined_path(sidecars / 'virtiofsd'),
    }
    for original, replacement in attachments.items():
        expected = 1 if original == PARENT_ATTACHMENT else 3
        actual = source.count(original)
        if actual != expected:
            raise ValueError(f'AppArmor attachment count: {original}: expected {expected}, actual {actual}')
        source = source.replace(original, replacement)
    if source.count(TOOLS_RULE) != 1:
        raise ValueError('AppArmor tools rule count: expected 1')
    return source.replace(TOOLS_RULE, f'  {confined_path(binary)} ix,\n{TOOLS_RULE}')


def main():
    output = Path(sys.argv[1])
    sidecars = Path(os.environ['NGG_GUEST_CI_SIDECARS'])
    binary = Path(os.environ['NGG_GUEST_CI_TEST_BINARY'])
    output.write_text(render_profile(PROFILE.read_text(), binary, sidecars))
    print(output)


if __name__ == '__main__':
    try:
        main()
    except (IndexError, KeyError, OSError, ValueError) as error:
        raise SystemExit(f'guest image AppArmor preparation failed: {error}') from error
