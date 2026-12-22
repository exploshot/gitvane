#![cfg(target_os = "linux")]

use agents::microvm::linux::{
    CHILD_APPARMOR_FAILURE_ERRNO, CHILD_SIDECAR_FAILURE_ERRNO, CHILD_USER_NAMESPACE_FAILURE_ERRNO,
    ChildSetupStep, LinuxSidecars, RealLinuxHost, check_apparmor, child_setup_steps,
    child_spawn_error,
};
use agents::microvm::session::{SessionArtifactFiles, SessionArtifacts};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::GuestArchitecture;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

const CLOUD_CHILD_PROFILE: &[u8] = b"changeprofile gitvane-cloud-hypervisor";
const VIRTIO_CHILD_PROFILE: &[u8] = b"changeprofile gitvane-virtiofsd";

#[test]
fn child_profile_switch_precedes_namespace_setup() {
    let virtio = child_setup_steps(true, Some(VIRTIO_CHILD_PROFILE));
    assert_eq!(
        virtio,
        [ChildSetupStep::ChangeProfile(VIRTIO_CHILD_PROFILE), ChildSetupStep::UserNamespace]
    );
    let cloud = child_setup_steps(false, Some(CLOUD_CHILD_PROFILE));
    assert_eq!(cloud, [ChildSetupStep::ChangeProfile(CLOUD_CHILD_PROFILE)]);
    let without_apparmor = child_setup_steps(true, None);
    assert_eq!(without_apparmor, [ChildSetupStep::UserNamespace]);
}

#[test]
fn user_owned_read_only_sidecar_is_refused() {
    const READ_ONLY_EXECUTABLE_MODE: u32 = 0o555;
    let fixture = tempfile::tempdir().expect("sidecar directory");
    for name in ["cloud-hypervisor", "virtiofsd"] {
        let path = fixture.path().join(name);
        std::fs::write(&path, b"untrusted executable").expect("sidecar");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(READ_ONLY_EXECUTABLE_MODE))
            .expect("read-only sidecar");
    }
    let error = LinuxSidecars::resolve(fixture.path(), GuestArchitecture::X86_64)
        .err()
        .expect("untrusted ancestor refusal");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::SidecarDigestMismatch
        }
    ));
}

fn refusal<T>(result: Result<T>) -> (MicroVmStage, MicroVmRefusal) {
    match result {
        Err(Error::MicroVmRefused { stage, reason }) => (stage, reason),
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("isolation was accepted"),
    }
}

fn caller_can_trust_root_ownership() -> bool {
    let uid_map = std::fs::read_to_string("/proc/self/uid_map").expect("caller id map");
    std::fs::metadata("/proc/self").expect("caller").uid() != 0
        && uid_map.split_ascii_whitespace().eq(["0", "0", "4294967295"])
}

#[test]
fn missing_or_relative_sidecars_are_refused() {
    let absent = if caller_can_trust_root_ownership() {
        MicroVmRefusal::MissingSidecar
    } else {
        MicroVmRefusal::SidecarDigestMismatch
    };
    for (directory, reason) in [
        ("sidecars", MicroVmRefusal::MissingSidecar),
        ("/usr", absent),
        ("/usr/gitvane-missing-sidecars", absent),
    ] {
        let result = LinuxSidecars::resolve(Path::new(directory), GuestArchitecture::X86_64);
        assert_eq!(refusal(result), (MicroVmStage::Artifact, reason), "{directory}");
    }
}

#[test]
fn intact_guest_files_without_a_sidecar_directory_are_refused() {
    const GUEST_FILE_BYTES: &[u8] = b"guest file";
    let directory = tempfile::tempdir().expect("guest directory");
    let root = directory.path().canonicalize().expect("guest directory path");
    let [manifest, kernel, base_disk] = ["manifest", "kernel", "disk"].map(|name| {
        let path = root.join(name);
        std::fs::write(&path, GUEST_FILE_BYTES).expect("guest file");
        path
    });
    let bytes = GUEST_FILE_BYTES.len() as u64;
    let digest: [u8; 32] = Sha256::digest(GUEST_FILE_BYTES).into();
    let files = SessionArtifactFiles {
        manifest,
        manifest_bytes: bytes,
        kernel,
        kernel_sha256: digest,
        kernel_bytes: bytes,
        base_disk,
        base_disk_sha256: digest,
        base_disk_bytes: bytes,
    };
    let artifacts = SessionArtifacts::new(files, None, root).expect("guest artifacts");
    let manifest_digest = format!("{:x}", Sha256::digest(GUEST_FILE_BYTES));
    let result = artifacts.verify(GuestArchitecture::X86_64, &manifest_digest);
    assert_eq!(refusal(result), (MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar));
}

#[test]
fn a_process_outside_the_enforced_parent_profile_is_refused() {
    let refused = (MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation);
    assert_eq!(refusal(check_apparmor(&RealLinuxHost)), refused);
    let unknown = b"changeprofile gitvane-unknown";
    assert_eq!(refusal(RealLinuxHost.require_apparmor_profile(unknown)), refused);
}

#[test]
fn a_child_that_fails_its_isolation_setup_is_a_typed_refusal() {
    let session = MicroVmSessionId::try_from("a1".repeat(16)).expect("session id");
    let isolation = (MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation);
    for (errno, expected) in [
        (
            CHILD_SIDECAR_FAILURE_ERRNO,
            (MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch),
        ),
        (CHILD_APPARMOR_FAILURE_ERRNO, isolation),
        (
            CHILD_USER_NAMESPACE_FAILURE_ERRNO,
            (MicroVmStage::Preflight, MicroVmRefusal::UserNamespaceDenied),
        ),
        (libc::EACCES, isolation),
        (libc::EPERM, isolation),
    ] {
        let error = std::io::Error::from_raw_os_error(errno);
        let result = Err::<(), _>(child_spawn_error(&error, MicroVmStage::Boot, &session));
        assert_eq!(refusal(result), expected, "errno {errno}");
    }
    let other = std::io::Error::from_raw_os_error(libc::ENOENT);
    let error = child_spawn_error(&other, MicroVmStage::Boot, &session);
    assert!(matches!(error, Error::MicroVmFailed { .. }), "{error}");
}
