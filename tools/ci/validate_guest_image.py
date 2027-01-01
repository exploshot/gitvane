import hashlib
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

REPOSITORY = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPOSITORY))
from tools.ci.guest_licence_coverage import VERSIONED, uncovered


BASE_ROOTFS_BYTES_CEILING = 1024 * 1024 * 1024
BASE_SHIPPED_BYTES_CEILING = 1024 * 1024 * 1024
CODEX_UNCOMPRESSED_BYTES_CEILING = 1024 * 1024 * 1024
CODEX_SHIPPED_BYTES_CEILING = 1024 * 1024 * 1024
CLAUDE_CODE_UNCOMPRESSED_BYTES_CEILING = 64 * 1024
CLAUDE_CODE_SHIPPED_BYTES_CEILING = 64 * 1024
ANTIGRAVITY_UNCOMPRESSED_BYTES_CEILING = 4 * 1024 * 1024
ANTIGRAVITY_SHIPPED_BYTES_CEILING = 4 * 1024 * 1024
RUST_TOOLCHAIN_UNCOMPRESSED_BYTES_CEILING = 2 * 1024 * 1024 * 1024
RUST_TOOLCHAIN_SHIPPED_BYTES_CEILING = 2 * 1024 * 1024 * 1024
LAYER_CEILINGS = {
    'antigravity': (ANTIGRAVITY_UNCOMPRESSED_BYTES_CEILING, ANTIGRAVITY_SHIPPED_BYTES_CEILING),
    'codex': (CODEX_UNCOMPRESSED_BYTES_CEILING, CODEX_SHIPPED_BYTES_CEILING),
    'claude-code': (CLAUDE_CODE_UNCOMPRESSED_BYTES_CEILING, CLAUDE_CODE_SHIPPED_BYTES_CEILING),
    'rust-toolchain': (RUST_TOOLCHAIN_UNCOMPRESSED_BYTES_CEILING, RUST_TOOLCHAIN_SHIPPED_BYTES_CEILING),
}
UNBOUNDED_LAYERS = {'nix-builder'}
ARCHITECTURES = {'x86_64-linux', 'aarch64-linux'}
BASE_FILES = {'kernel', 'kernel.config', 'kernel.required.config', 'rootfs.squashfs', 'manifest.json', 'size-report.json'}
LAYER_FILES = {'layer.squashfs', 'manifest.json', 'size-report.json'}
KERNEL_COMMON_OPTIONS = {
    '64BIT', 'ADVISE_SYSCALLS', 'BINFMT_ELF', 'BINFMT_SCRIPT', 'BLK_DEV', 'BLOCK', 'CGROUPS', 'CGROUP_PIDS',
    'DEVTMPFS', 'EPOLL', 'EVENTFD', 'EXT4_FS', 'FILE_LOCKING', 'FUSE_FS', 'FUTEX',
    'HW_RANDOM', 'HW_RANDOM_VIRTIO', 'IKCONFIG', 'INET', 'INOTIFY_USER', 'IPC_NS', 'MEMCG',
    'MEMFD_CREATE', 'MISC_FILESYSTEMS', 'MULTIUSER', 'NAMESPACES', 'NET', 'NETDEVICES',
    'NET_NS', 'OVERLAY_FS', 'PCI', 'PID_NS', 'POSIX_MQUEUE', 'POSIX_TIMERS', 'PRINTK',
    'PROC_FS', 'SECCOMP', 'SECCOMP_FILTER', 'SHMEM', 'SIGNALFD', 'SQUASHFS', 'SQUASHFS_XZ',
    'SYSFS', 'SYSVIPC', 'TIMERFD', 'TMPFS', 'TTY', 'UNIX', 'UNIX98_PTYS', 'USER_NS', 'UTS_NS',
    'VIRTIO', 'VIRTIO_BLK', 'VIRTIO_CONSOLE', 'VIRTIO_FS', 'VIRTIO_MENU', 'VIRTIO_MMIO',
    'VIRTIO_PCI', 'VSOCKETS', 'VIRTIO_VSOCKETS',
    'NET_CORE', 'VETH', 'BRIDGE', 'SQUASHFS_ZSTD',
}
KERNEL_ARCH_OPTIONS = {
    'x86_64-linux': {'HYPERVISOR_GUEST', 'PARAVIRT', 'KVM_GUEST', 'PVH', 'ACPI',
                     'HOTPLUG_PCI', 'HOTPLUG_PCI_ACPI', 'PCI_MSI', 'SMP',
                     'SERIAL_8250', 'SERIAL_8250_CONSOLE'},
    'aarch64-linux': {'OF', 'ARM_GIC', 'ARM_GIC_V3', 'ARM_GIC_V3_ITS',
                      'ARM_PSCI_FW', 'PCI_MSI', 'SMP', 'PCI_HOST_GENERIC',
                      'SERIAL_AMBA_PL011', 'SERIAL_AMBA_PL011_CONSOLE'},
}
SQUASHFS_MAGIC = b'hsqs'
SHA256_PATTERN = re.compile(r'[0-9a-f]{64}')
NIXPKGS_REVISION_PATTERN = re.compile(r'[0-9a-f]{40}')
CONTRIBUTOR_SIZE_FIELDS = ('narBytes', 'closureBytes')
LAYER_DEVICES = {'codex': '/dev/vdc', 'claude-code': '/dev/vdd', 'rust-toolchain': '/dev/vde',
                 'nix-builder': '/dev/vdf', 'antigravity': '/dev/vdh'}
USER_LAYER_DEVICE = {'name': 'user', 'device': '/dev/vdg',
                     'mountPoint': '/run/gitvane/layers/user'}
GUEST_RECIPE = REPOSITORY / 'nix/agent-guest-image.nix'
PREVIEW_SERVICES_PATTERN = re.compile(r'^ *previewServicesContract = (\d+);$', re.MULTILINE)
BASE_IMAGE_NAME = 'base'
STORE_PARTS = ('nix', 'store')
STORE_ENTRY_PATTERN = re.compile(r'[0-9a-z]{32}-(.+)')
REFUSED_STORE_NAMES = re.compile(r'(claude-code|antigravity)(-|$)')
PROGRAM_FILE_NAMES = {'claude', 'claude.exe', 'agy', 'antigravity'}
LAUNCHER_BYTES_CEILING = 16 * 1024
# no licence text is demanded for these entries, so no large program may hide
UNLISTED_STORE_PREFIXES = ('gitvane-', 'gcc-wrapper-', 'binutils-wrapper-')
UNLISTED_PROGRAM_BYTES_CEILING = 4 * 1024 * 1024
ELF_MAGIC = b'\x7fELF'
CLOSURE_FREE_LAYER = 'claude-code'
HOST_PROGRAM_PINS = REPOSITORY / 'crates/shared-types/src/host_program.rs'
PROGRAM_PIN_PATTERN = re.compile(r'^pub fn \w+_pin\(.*?^}', re.MULTILINE | re.DOTALL)
PROGRAM_DIGEST_PATTERN = re.compile(r'"([0-9a-f]{64})"')
PROGRAM_DIGEST_COUNT = 2
STORE_REGISTRATION = 'etc/gitvane/store-registration'
DECLARED_COPIES = {
    BASE_IMAGE_NAME: {
        'init', 'bin/docker', 'etc/inittab', 'etc/hosts', 'etc/passwd', 'etc/group', STORE_REGISTRATION,
        *(f'etc/gitvane/{name}' for name in (
            'egress.py', 'services.py', 'account-launch.py', 'conflict-bundle-reader.py',
            'egress-timeouts.json', 'egress-openssl.cnf', 'runtime-mount', 'workspace-mount',
            'start-service', 'guest-manifest.json')),
    },
    'codex': {STORE_REGISTRATION},
    'claude-code': {'bin/claude', 'etc/gitvane/LICENSES.md'},
    'rust-toolchain': {STORE_REGISTRATION},
    'nix-builder': {STORE_REGISTRATION},
    'antigravity': {STORE_REGISTRATION},
}


def positive_integer(document, field):
    value = document[field]
    if type(value) is not int or value <= 0:
        raise ValueError(f'{field} must be a positive integer')
    return value


def digest(path):
    with path.open('rb') as artifact:
        return hashlib.file_digest(artifact, 'sha256').hexdigest()


def validate_report(path, architecture):
    report = json.loads(path.read_text())
    if report['arch'] != architecture:
        raise ValueError('guest architecture mismatch')
    contributors = report['topContributors']
    if not isinstance(contributors, list) or not contributors:
        raise ValueError('topContributors must be nonempty')
    for contributor in contributors:
        for field in CONTRIBUTOR_SIZE_FIELDS:
            positive_integer(contributor, field)
    return report


def validate_image(path, expected_digest, expected_bytes):
    with path.open('rb') as artifact:
        magic = artifact.read(len(SQUASHFS_MAGIC))
    if magic != SQUASHFS_MAGIC:
        raise ValueError(f'{path.name} is not squashfs')
    if SHA256_PATTERN.fullmatch(expected_digest) is None or digest(path) != expected_digest:
        raise ValueError(f'{path.name} digest mismatch')
    if path.stat().st_size != expected_bytes:
        raise ValueError(f'{path.name} size mismatch')


def program_digests():
    # an archive pin names the download, which no file on a disk matches
    digests = {value for pin in PROGRAM_PIN_PATTERN.findall(HOST_PROGRAM_PINS.read_text())
               if 'archive_entry: None' in pin for value in PROGRAM_DIGEST_PATTERN.findall(pin)}
    if len(digests) != PROGRAM_DIGEST_COUNT:
        raise ValueError('host program pins could not be read')
    return digests


def preview_services_contract():
    versions = PREVIEW_SERVICES_PATTERN.findall(GUEST_RECIPE.read_text())
    if len(versions) != 1:
        raise ValueError('guest preview services contract could not be read')
    return int(versions[0])


def extract(image, destination):
    subprocess.run(['unsquashfs', '-no-progress', '-no-xattrs', '-d', str(destination), str(image)],
                   check=True, stdout=subprocess.DEVNULL)


def is_launcher(path):
    if path.stat().st_size > LAUNCHER_BYTES_CEILING:
        return False
    with path.open('rb') as program:
        return program.read(2) == b'#!'


def is_large_program(path):
    if path.stat().st_size <= UNLISTED_PROGRAM_BYTES_CEILING:
        return False
    with path.open('rb') as program:
        return program.read(len(ELF_MAGIC)) == ELF_MAGIC


def stop_walk(error):
    raise error


def is_refused_program(path, refused):
    return digest(path) in refused


def inspect_tree(image_name, root, refused):
    store_names = set()
    copies = set()
    problems = []
    for directory, directories, files in os.walk(root, onerror=stop_walk):
        for name in directories + files:
            path = Path(directory, name)
            relative = path.relative_to(root)
            stored = relative.parts[:2] == STORE_PARTS
            entry = STORE_ENTRY_PATTERN.fullmatch(relative.parts[2]) if stored and len(relative.parts) > 2 else None
            entry_name = entry[1] if entry else None
            where = f'{image_name}: {relative.as_posix()}'
            if stored and len(relative.parts) == 3:
                if entry is None:
                    problems.append(f'{where} is not a store path')
                else:
                    store_names.add(entry_name)
                    if REFUSED_STORE_NAMES.match(entry_name):
                        problems.append(f'{where} is a refused program')
            mode = path.lstat().st_mode
            if stat.S_ISDIR(mode):
                continue
            if stat.S_ISLNK(mode):
                if not stored:
                    copies.add(relative.as_posix())
                continue
            if not stat.S_ISREG(mode):
                problems.append(f'{where} is a special file')
                continue
            if not stored:
                copies.add(relative.as_posix())
                if relative.as_posix() not in DECLARED_COPIES[image_name]:
                    problems.append(f'{where} was copied in without a store path')
            if {name, entry_name} & PROGRAM_FILE_NAMES and not is_launcher(path):
                problems.append(f'{where} is a refused program by name')
            unlisted = entry_name is not None and (not VERSIONED.search(entry_name)
                                                   or entry_name.startswith(UNLISTED_STORE_PREFIXES))
            if unlisted and is_large_program(path):
                problems.append(f'{where} is a large program in a store entry without a licence check')
            if is_refused_program(path, refused):
                problems.append(f'{where} is a refused program by hash')
    if image_name != CLOSURE_FREE_LAYER and not store_names:
        problems.append(f'{image_name}: no store entry')
    problems.extend(f'{image_name}: {missing} is declared but missing'
                    for missing in sorted(DECLARED_COPIES[image_name] - copies))
    return store_names, problems


def validate_contents(images, components):
    refused = program_digests()
    store_names = set()
    problems = []
    for name, image in images.items():
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / 'root'
            extract(image, root)
            names, found = inspect_tree(name, root, refused)
        store_names |= names
        problems += found
    missing = uncovered(store_names, components)
    if missing:
        problems.append('no licence text collected for: ' + ', '.join(missing))
    if problems:
        raise ValueError('; '.join(problems))


def validate_kernel_config(path, architecture):
    lines = set(path.read_text().splitlines())
    required = KERNEL_COMMON_OPTIONS | KERNEL_ARCH_OPTIONS[architecture]
    missing = sorted(option for option in required if f'CONFIG_{option}=y' not in lines)
    if missing:
        raise ValueError(f'kernel config missing enabled options: {", ".join(missing)}')
    if '# CONFIG_MODULES is not set' not in lines or any(
            line.startswith('CONFIG_MODULES=') for line in lines):
        raise ValueError('kernel config enables modules')


def validate(image, architecture, components):
    if architecture not in ARCHITECTURES:
        raise ValueError(f'unsupported guest architecture: {architecture}')
    if {entry.name for entry in image.iterdir()} != {'base', 'layers'}:
        raise ValueError('unexpected guest artifact layout')
    base = image / 'base'
    if {entry.name for entry in base.iterdir()} != BASE_FILES:
        raise ValueError('unexpected base files')
    manifest = json.loads((base / 'manifest.json').read_text())
    report = validate_report(base / 'size-report.json', architecture)
    if manifest['arch'] != architecture or manifest['format'] != 'squashfs':
        raise ValueError('guest architecture or format mismatch')
    revision = manifest.get('nixpkgsRevision')
    if not isinstance(revision, str) or NIXPKGS_REVISION_PATTERN.fullmatch(revision) is None:
        raise ValueError('guest nixpkgs revision mismatch')
    if digest(base / 'kernel') != manifest['kernelSha256']:
        raise ValueError('kernel digest mismatch')
    validate_kernel_config(base / 'kernel.config', architecture)
    base_bytes = positive_integer(manifest, 'rootfsUncompressedBytes')
    shipped = positive_integer(manifest, 'rootfsShippedBytes')
    validate_image(base / 'rootfs.squashfs', manifest['rootfsSha256'], shipped)
    if report['rootfsBytes'] != base_bytes or report['shippedBytes'] != shipped:
        raise ValueError('base size report mismatch')
    if base_bytes > BASE_ROOTFS_BYTES_CEILING or shipped > BASE_SHIPPED_BYTES_CEILING:
        raise ValueError('base rootfs size exceeds ceiling')
    layers = manifest['layers']
    if not isinstance(layers, list) or len(LAYER_DEVICES) == 0:
        raise ValueError('expected layer set is empty or invalid')
    names = [layer['name'] for layer in layers]
    expected = set(LAYER_DEVICES)
    actual = {entry.name for entry in (image / 'layers').iterdir()}
    if len(names) != len(expected) or set(names) != expected or actual != expected:
        raise ValueError('guest layer set mismatch')
    devices = {entry['name']: entry['device'] for entry in manifest['layerDevices']}
    if devices != LAYER_DEVICES:
        raise ValueError('guest layer device contract mismatch')
    if manifest.get('userLayerDevice') != USER_LAYER_DEVICE:
        raise ValueError('guest user layer device contract mismatch')
    if manifest.get('previewServices') != preview_services_contract():
        raise ValueError('guest preview services contract mismatch')
    if set(LAYER_CEILINGS) | UNBOUNDED_LAYERS != expected:
        raise ValueError('guest layer size policy mismatch')
    for layer in layers:
        name = layer['name']
        directory = image / 'layers' / name
        if {entry.name for entry in directory.iterdir()} != LAYER_FILES:
            raise ValueError(f'{name} files mismatch')
        layer_manifest = json.loads((directory / 'manifest.json').read_text())
        packages = layer_manifest.pop('packages', None)
        if layer_manifest != layer:
            raise ValueError(f'{name} manifest mismatch')
        if layer['format'] != 'squashfs' or layer['device'] != LAYER_DEVICES[name]:
            raise ValueError(f'{name} format or device mismatch')
        if layer['mountPoint'] != f'/run/gitvane/layers/{name}':
            raise ValueError(f'{name} mount point mismatch')
        if name == 'nix-builder' and layer.get('nixpkgsRevision') != revision:
            raise ValueError('nix-builder revision mismatch')
        if not layer['version'] or not isinstance(packages, list) or not packages:
            raise ValueError(f'{name} package metadata missing')
        uncompressed = positive_integer(layer, 'uncompressedBytes')
        layer_shipped = positive_integer(layer, 'shippedBytes')
        if layer_shipped > uncompressed:
            raise ValueError(f'{name} is larger packed than unpacked, GitVane refuses that')
        validate_image(directory / 'layer.squashfs', layer['sha256'], layer_shipped)
        layer_report = validate_report(directory / 'size-report.json', architecture)
        if layer_report['uncompressedBytes'] != uncompressed or layer_report['shippedBytes'] != layer_shipped:
            raise ValueError(f'{name} size report mismatch')
        if name in LAYER_CEILINGS:
            uncompressed_ceiling, shipped_ceiling = LAYER_CEILINGS[name]
            if uncompressed > uncompressed_ceiling or layer_shipped > shipped_ceiling:
                raise ValueError(f'{name} size exceeds ceiling')
    validate_contents({BASE_IMAGE_NAME: base / 'rootfs.squashfs',
                       **{name: image / 'layers' / name / 'layer.squashfs' for name in names}},
                      components)
    print(f'{architecture}: base {base_bytes}/{shipped} bytes; '
          + ', '.join(f'{layer["name"]} {layer["uncompressedBytes"]}/{layer["shippedBytes"]} bytes'
                      for layer in layers))


if __name__ == '__main__':
    architecture, directory, components = sys.argv[1:]
    try:
        validate(Path(directory), architecture, Path(components).read_text().split())
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f'guest image validation failed: {error}') from error
