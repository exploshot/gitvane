import hashlib
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

from validate_guest_image import validate


HOST_ARCHITECTURES = {'x86_64-linux': 'x86_64', 'aarch64-linux': 'aarch64'}
ARTIFACTS = ('manifest.json', 'kernel', 'rootfs.squashfs')
SIDECAR_NAMES = ('cloud-hypervisor', 'virtiofsd')
SIDECAR_SCHEMA = 1
TEST_NAME = 'session::live_guest_reads_embedded_manifest_from_base_image'
APPARMOR_EXEC = 'aa-exec'
APPARMOR_PROFILE = 'gitvane'
BOOT_METRIC = re.compile(r'GITVANE_LAUNCH_TO_READY_NS=(\d+)')
PASSED_RESULT = re.compile(
    r'test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; '
    r'\d+ filtered out; finished in \d+(?:\.\d+)?s'
)
TEST_TIMEOUT_SECONDS = 300
READ_ONLY_FILE_MODE = 0o444
READ_ONLY_DIRECTORY_MODE = 0o555
PRIVATE_DIRECTORY_MODE = 0o700


def digest(path):
    with path.open('rb') as artifact:
        return hashlib.file_digest(artifact, 'sha256').hexdigest()


def boot_duration(output):
    metrics = BOOT_METRIC.findall(output)
    results = [line for line in output.splitlines() if line.startswith('test result: ')]
    if len(metrics) != 1 or len(results) != 1 or PASSED_RESULT.fullmatch(results[0]) is None:
        raise ValueError('guest manifest test did not pass exactly once with one boot measurement')
    duration = int(metrics[0])
    if duration <= 0:
        raise ValueError('guest boot duration must be positive')
    return duration


def require_host(arch):
    if arch not in HOST_ARCHITECTURES or platform.machine().lower() != HOST_ARCHITECTURES[arch]:
        raise ValueError(f'guest architecture does not match native host: {arch}')
    kvm = Path('/dev/kvm')
    if not stat.S_ISCHR(kvm.stat().st_mode) or not os.access(kvm, os.R_OK | os.W_OK):
        raise ValueError('readable and writable /dev/kvm is required')


def validate_sidecars(directory, arch):
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError('native sidecar directory is missing')
    path = directory / 'manifest.json'
    if path.is_symlink() or not path.is_file():
        raise ValueError('native sidecar manifest is missing')
    manifest = json.loads(path.read_text())
    if not isinstance(manifest, dict) or manifest.get('schemaVersion') != SIDECAR_SCHEMA or manifest.get('arch') != arch:
        raise ValueError('native sidecar manifest mismatch')
    binaries = manifest.get('binaries')
    if not isinstance(binaries, list) or len(binaries) != len(SIDECAR_NAMES):
        raise ValueError('native sidecar inventory mismatch')
    if any(not isinstance(binary, dict) for binary in binaries):
        raise ValueError('native sidecar entry is not an object')
    if [binary.get('name') for binary in binaries] != list(SIDECAR_NAMES):
        raise ValueError('native sidecar names mismatch')
    for binary in binaries:
        artifact = directory / binary['name']
        if artifact.is_symlink() or not artifact.is_file() or not os.access(artifact, os.X_OK):
            raise ValueError(f'native sidecar missing: {binary["name"]}')
        if artifact.stat().st_size != binary.get('byteLength') or digest(artifact) != binary.get('sha256'):
            raise ValueError(f'native sidecar digest mismatch: {binary["name"]}')


def acceptance_environment(root, arch, image, sidecars, binary, stage, scratch):
    base = image / 'base'
    manifest = json.loads((base / 'manifest.json').read_text())
    sidecar_manifest = sidecars / 'manifest.json'
    validate_sidecars(sidecars, arch)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError('native agents integration binary is missing or not executable')
    for name in ARTIFACTS:
        target = stage / name
        shutil.copyfile(base / name, target)
        target.chmod(READ_ONLY_FILE_MODE)
    stage.chmod(READ_ONLY_DIRECTORY_MODE)
    environment = os.environ.copy()
    environment.update({
        'GITVANE_MICROVM_SCRATCH_ROOT': str(scratch),
        'NGG_MICROVM_REAL_REPOSITORY': str(root),
        'NGG_MICROVM_BENCH_MANIFEST': str(stage / 'manifest.json'),
        'NGG_MICROVM_BENCH_MANIFEST_SHA256': digest(stage / 'manifest.json'),
        'NGG_MICROVM_BENCH_KERNEL': str(stage / 'kernel'),
        'NGG_MICROVM_BENCH_KERNEL_SHA256': manifest['kernelSha256'],
        'NGG_MICROVM_BENCH_ROOTFS': str(stage / 'rootfs.squashfs'),
        'NGG_MICROVM_BENCH_ROOTFS_SHA256': manifest['rootfsSha256'],
        'NGG_MICROVM_BENCH_SIDECAR_DIR': str(sidecars),
        'NGG_MICROVM_BENCH_SIDECAR_SHA256': digest(sidecar_manifest),
    })
    return environment, manifest


def accept(arch):
    require_host(arch)
    root = Path(__file__).resolve().parents[2]
    image = root / 'dist/guest-images' / arch
    sidecars = Path(os.environ['NGG_GUEST_CI_SIDECARS'])
    binary = Path(os.environ['NGG_GUEST_CI_TEST_BINARY'])
    validate(image, arch)
    with tempfile.TemporaryDirectory(prefix='gitvane-guest-accept-', dir=os.environ.get('RUNNER_TEMP')) as directory:
        temporary = Path(directory)
        stage = temporary / 'stage'
        scratch = temporary / 'scratch'
        stage.mkdir()
        scratch.mkdir(mode=PRIVATE_DIRECTORY_MODE)
        try:
            environment, manifest = acceptance_environment(root, arch, image, sidecars, binary, stage, scratch)
            result = subprocess.run(
                [APPARMOR_EXEC, '-p', APPARMOR_PROFILE, '--', str(binary),
                 '--ignored', '--exact', TEST_NAME, '--nocapture'],
                env=environment, cwd=root, capture_output=True, text=True,
                timeout=TEST_TIMEOUT_SECONDS, check=False,
            )
            output = result.stdout + result.stderr
            print(output, end='')
            if result.returncode != 0:
                raise ValueError(f'guest manifest test exited {result.returncode}')
            boot_ns = boot_duration(output)
        finally:
            stage.chmod(PRIVATE_DIRECTORY_MODE)
    record = {
        'arch': arch,
        'sourceRevision': os.environ['GITHUB_SHA'],
        'hostArchitecture': platform.machine(),
        'manifestSha256': digest(image / 'base/manifest.json'),
        'kernelSha256': manifest['kernelSha256'],
        'kernelBytes': (image / 'base/kernel').stat().st_size,
        'rootfsSha256': manifest['rootfsSha256'],
        'rootfsUncompressedBytes': manifest['rootfsUncompressedBytes'],
        'rootfsShippedBytes': manifest['rootfsShippedBytes'],
        'launchToReadyNs': boot_ns,
        'inGuestManifestRead': True,
    }
    destination = root / 'dist/guest-acceptance' / f'{arch}.json'
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_text(json.dumps(record, sort_keys=True, indent=2) + '\n')
    summary = os.environ.get('GITHUB_STEP_SUMMARY')
    if summary:
        with Path(summary).open('a') as report:
            report.write(f'{arch}: rootfs {record["rootfsUncompressedBytes"]} bytes, '
                         f'shipped {record["rootfsShippedBytes"]} bytes, '
                         f'launch to ready {boot_ns / 1_000_000_000:.3f} s, '
                         'in-guest manifest read passed\n')
    print(destination)


if __name__ == '__main__':
    try:
        accept(sys.argv[1])
    except (IndexError, KeyError, OSError, ValueError, subprocess.TimeoutExpired) as error:
        raise SystemExit(f'guest image live acceptance failed: {error}') from error
