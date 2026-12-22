#![cfg(target_os = "linux")]

use agents::microvm::linux::{ChildSetupStep, LinuxSidecars, child_setup_steps};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::microvm::GuestArchitecture;
use std::os::unix::fs::PermissionsExt;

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
