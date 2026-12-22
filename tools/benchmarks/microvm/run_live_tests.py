import hashlib
import os
from pathlib import Path
import plistlib
import re
import stat
import subprocess
import sys


LIVE_TESTS = (
    'backend::live_template_scratch_launch_preallocation_matches_system_and_external_volumes',
    'session::live_microvm_subscription_reaches_ready',
    'session::live_guest_reads_embedded_manifest_from_base_image',
    'session::live_guest_delivers_inbox_doorbell_during_running_task',
    'session::live_guest_allocation_past_memory_ceiling_is_refused_and_vm_survives',
    'session::live_guest_large_stdout_survives_delayed_reader_in_order',
    'session::live_guest_selected_cli_profile_stays_in_tmpfs_and_is_revoked',
    'session::live_guest_codex_layer_runs_with_tmpfs_profile_and_refused_egress',
    'session::live_guest_egress_selected_model_package_and_denials_reach_run_stream',
    'session::live_guest_egress_dns_rebinding_refusal_reaches_run_stream',
    'session::live_guest_agent_reads_file_written_by_setup_overlay',
    'session::live_guest_agent_with_environment_overlay_cannot_change_staged_conflict_bundle',
    'session::live_guest_agent_with_git_overlay_cannot_change_staged_conflict_bundle',
    'session::live_guest_bundle_verification_has_bounded_memory',
    'session::live_guest_bundle_memory_controls_reject_retained_content',
    'share::live_guest_share_preserves_bytes_mode_and_mtime_and_refuses_escape_after_removal',
    'share::live_guest_share_transfer_times_real_repository_fixture',
    'overlay::live_guest_installed_package_is_absent_after_restart_and_layers_are_discarded',
    'overlay::live_failed_native_session_boot_reaps_the_retained_actor_before_discarding_scratch',
    'overlay::live_failed_preview_launch_reaps_actor_before_discarding_scratch',
    'overlay::live_preview_recovery_reaps_retained_actor_before_reclaiming_layer',
    'overlay::live_failed_worker_launch_reaps_actor_before_discarding_scratch',
    'overlay::live_guest_refuses_writes_beyond_scratch_quota_without_growing_host_file',
    'overlay::killed_native_guest_reconciles_layer_and_inventories_files',
    'session::live_guest_codex_exec_replies_through_the_subscription_account',
)
MACOS_ONLY_TESTS = (
    'backend::live_template_scratch_launch_preallocation_matches_system_and_external_volumes',
    'overlay::live_failed_native_session_boot_reaps_the_retained_actor_before_discarding_scratch',
    'overlay::live_failed_preview_launch_reaps_actor_before_discarding_scratch',
    'overlay::live_preview_recovery_reaps_retained_actor_before_reclaiming_layer',
    'overlay::live_failed_worker_launch_reaps_actor_before_discarding_scratch',
)

ARTIFACTS = (
    ('NGG_MICROVM_BENCH_MANIFEST', 'NGG_MICROVM_BENCH_MANIFEST_SHA256'),
    ('NGG_MICROVM_BENCH_KERNEL', 'NGG_MICROVM_BENCH_KERNEL_SHA256'),
    ('NGG_MICROVM_BENCH_ROOTFS', 'NGG_MICROVM_BENCH_ROOTFS_SHA256'),
    ('NGG_MICROVM_BENCH_CODEX_LAYER', 'NGG_MICROVM_BENCH_CODEX_LAYER_SHA256'),
)
READ_ONLY_FILE_MODE = 0o444
WRITABLE_MODE_BITS = 0o222
RUN_LABEL = re.compile(r'[A-Za-z0-9-]+\Z')
DIGEST = re.compile(r'[0-9a-f]{64}\Z')
ONE_PASSED_TEST = re.compile(
    r'test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; '
    r'\d+ filtered out; finished in \d+(?:\.\d+)?s\Z'
)
TEST_RESULT_PREFIX = 'test result: '
HASH_BYTES = 1024 * 1024
MAX_BASE_IMAGE_BYTES = 16 * 1024 * 1024 * 1024
SINGLE_LINK = 1
PRIVATE_DIRECTORY_MODE = 0o700
SYSTEM_VOLUME = Path('/')


def required(environment, name):
    value = environment.get(name)
    if not value:
        raise ValueError(f'{name} must be set and nonempty')
    return value


def absolute_path(environment, name):
    path = Path(required(environment, name))
    if not path.is_absolute():
        raise ValueError(f'{name} must be an absolute path: {path}')
    return path


def digest(environment, name):
    value = required(environment, name)
    if DIGEST.fullmatch(value) is None:
        raise ValueError(f'{name} must be 64 lowercase hexadecimal characters')
    return value


def verify_artifact(environment, path_name, digest_name):
    path = absolute_path(environment, path_name)
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode):
        raise ValueError(f'{path_name} must name a regular file, not a symlink: {path}')
    if metadata.st_nlink != SINGLE_LINK:
        raise ValueError(f'{path_name} must have one link: {path}')
    if not 0 < metadata.st_size <= MAX_BASE_IMAGE_BYTES:
        raise ValueError(f'{path_name} must be nonempty and at most {MAX_BASE_IMAGE_BYTES} bytes: {path}')
    mode = stat.S_IMODE(metadata.st_mode)
    if mode != READ_ONLY_FILE_MODE:
        raise ValueError(f'{path_name} must have mode 0444; found {mode:04o}: {path}')
    parent = path.parent
    if parent.is_symlink() or not parent.is_dir():
        raise ValueError(f'{path_name} parent must be a real directory: {parent}')
    parent_mode = stat.S_IMODE(parent.stat().st_mode)
    if parent_mode & WRITABLE_MODE_BITS:
        raise ValueError(f'{path_name} parent must be non-writable; found {parent_mode:04o}: {parent}')
    expected = digest(environment, digest_name)
    actual = hashlib.sha256()
    bytes_read = 0
    with path.open('rb') as source:
        for block in iter(lambda: source.read(HASH_BYTES), b''):
            bytes_read += len(block)
            if bytes_read > metadata.st_size:
                raise ValueError(f'{path_name} changed while hashing: {path}')
            actual.update(block)
    if bytes_read != metadata.st_size:
        raise ValueError(f'{path_name} changed while hashing: {path}')
    if actual.hexdigest() != expected:
        raise ValueError(f'{digest_name} does not match {path_name}: {path}')
    return path


def verify_scratch(environment):
    path = absolute_path(environment, 'GITVANE_MICROVM_SCRATCH_ROOT')
    metadata = path.lstat()
    if not stat.S_ISDIR(metadata.st_mode) or path.is_symlink():
        raise ValueError('GITVANE_MICROVM_SCRATCH_ROOT must be a real directory')
    if metadata.st_uid != os.geteuid() or stat.S_IMODE(metadata.st_mode) != PRIVATE_DIRECTORY_MODE:
        raise ValueError('GITVANE_MICROVM_SCRATCH_ROOT must be private and owned by this user')
    if sys.platform == 'darwin':
        if metadata.st_dev == SYSTEM_VOLUME.stat().st_dev:
            raise ValueError('GITVANE_MICROVM_SCRATCH_ROOT must be on an external volume')
        mount = scratch_mount_point(path, metadata.st_dev)
        details = plistlib.loads(subprocess.run(
            ['diskutil', 'info', '-plist', str(mount)],
            check=True,
            capture_output=True,
        ).stdout)
        if details.get('Internal') is not False:
            raise ValueError('GITVANE_MICROVM_SCRATCH_ROOT must be on an external volume')
    return path


def scratch_mount_point(path, device):
    while path.parent != path and path.parent.stat().st_dev == device:
        path = path.parent
    return path


def verify_repository(environment):
    path = absolute_path(environment, 'NGG_MICROVM_REAL_REPOSITORY')
    if path.is_symlink() or not path.is_dir() or not path.joinpath('.git').exists():
        raise ValueError('NGG_MICROVM_REAL_REPOSITORY must be a real repository')
    return path


def validate_environment(environment):
    binary = absolute_path(environment, 'MICROVM_TEST_BIN')
    if binary.is_symlink() or not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError(f'MICROVM_TEST_BIN must be an executable regular file: {binary}')
    label = required(environment, 'NGG_MICROVM_BENCH_RUN')
    if RUN_LABEL.fullmatch(label) is None:
        raise ValueError('NGG_MICROVM_BENCH_RUN must contain only letters, digits, and hyphens')
    paths = [verify_artifact(environment, name, sha) for name, sha in ARTIFACTS]
    if len({path.parent for path in paths}) != 1:
        raise ValueError('manifest, kernel, rootfs and Codex layer must share one non-writable staging directory')
    if sys.platform.startswith('linux'):
        sidecar = absolute_path(environment, 'NGG_MICROVM_BENCH_SIDECAR_DIR')
        if sidecar.is_symlink() or not sidecar.is_dir():
            raise ValueError(f'NGG_MICROVM_BENCH_SIDECAR_DIR must be a directory: {sidecar}')
        digest(environment, 'NGG_MICROVM_BENCH_SIDECAR_SHA256')
    if 'NGG_MICROVM_BENCH_KEEP_DIR' in environment:
        keep = absolute_path(environment, 'NGG_MICROVM_BENCH_KEEP_DIR')
        if keep.exists() and not keep.is_dir():
            raise ValueError(f'NGG_MICROVM_BENCH_KEEP_DIR must be a directory: {keep}')
    verify_scratch(environment)
    verify_repository(environment)
    return binary


def tests_for_platform(platform):
    if platform == 'darwin':
        return LIVE_TESTS
    if platform.startswith('linux'):
        return tuple(name for name in LIVE_TESTS if name not in MACOS_ONLY_TESTS)
    raise ValueError(f'unsupported live test platform: {platform}')


def run_live_tests(binary, platform):
    for name in tests_for_platform(platform):
        command = [str(binary), '--ignored', '--exact', name, '--nocapture']
        results = []
        with subprocess.Popen(
            command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1
        ) as process:
            if process.stdout is None:
                raise ValueError(f'live test output is unavailable: {name}')
            for line in process.stdout:
                sys.stdout.write(line)
                sys.stdout.flush()
                if line.startswith(TEST_RESULT_PREFIX):
                    results.append(line.rstrip('\r\n'))
            exit_code = process.wait()
        if exit_code != 0:
            raise subprocess.CalledProcessError(exit_code, command)
        if len(results) != 1 or ONE_PASSED_TEST.fullmatch(results[0]) is None:
            raise ValueError(f'live test did not execute exactly once: {name}; results: {results}')


if __name__ == '__main__':
    try:
        run_live_tests(validate_environment(os.environ), sys.platform)
    except (OSError, ValueError) as error:
        raise SystemExit(f'microVM live preflight: {error}') from error
