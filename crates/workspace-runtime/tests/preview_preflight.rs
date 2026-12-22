use std::path::PathBuf;

use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::preview::PreviewPrecondition;
use workspace_runtime::preview_preflight::{
    PreviewHostPaths, PreviewPreflightHost, preview_preflight,
};

struct FixtureHost {
    root: PathBuf,
}

impl PreviewPreflightHost for FixtureHost {
    fn checks(&self) -> Vec<(PreviewPrecondition, Result<()>)> {
        [
            (PreviewPrecondition::Kvm, "kvm", MicroVmRefusal::MissingKvm),
            (PreviewPrecondition::UserNamespaces, "userns", MicroVmRefusal::UserNamespaceDenied),
            (PreviewPrecondition::AppArmor, "apparmor", MicroVmRefusal::InsufficientIsolation),
            (PreviewPrecondition::Entitlement, "entitlement", MicroVmRefusal::MissingEntitlement),
            (PreviewPrecondition::ScratchDisk, "scratch", MicroVmRefusal::ScratchRootMissing),
            (PreviewPrecondition::GuestImage, "image", MicroVmRefusal::GuestLayerUnavailable),
            (PreviewPrecondition::Sidecars, "sidecars", MicroVmRefusal::MissingSidecar),
            (PreviewPrecondition::Isolation, "pidfd", MicroVmRefusal::InsufficientIsolation),
            (PreviewPrecondition::Hypervisor, "hypervisor", MicroVmRefusal::HypervisorUnavailable),
        ]
        .into_iter()
        .map(|(condition, path, reason)| {
            let result = std::fs::File::open(self.root.join(path))
                .map(|_| ())
                .map_err(|_| Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason });
            (condition, result)
        })
        .collect()
    }
}

#[test]
fn preflight_reports_every_missing_boot_requirement_and_recovers_independently() {
    let root = tempfile::tempdir().unwrap();
    let host = FixtureHost { root: root.path().to_path_buf() };
    let failures = preview_preflight(&host).unwrap();
    assert_eq!(failures.len(), 9);
    for (condition, path) in [
        (PreviewPrecondition::Kvm, "kvm"),
        (PreviewPrecondition::UserNamespaces, "userns"),
        (PreviewPrecondition::AppArmor, "apparmor"),
        (PreviewPrecondition::Entitlement, "entitlement"),
        (PreviewPrecondition::ScratchDisk, "scratch"),
        (PreviewPrecondition::GuestImage, "image"),
        (PreviewPrecondition::Sidecars, "sidecars"),
        (PreviewPrecondition::Isolation, "pidfd"),
        (PreviewPrecondition::Hypervisor, "hypervisor"),
    ] {
        assert!(failures.contains(&condition));
        std::fs::write(root.path().join(path), b"available").unwrap();
        let current = preview_preflight(&host).unwrap();
        assert!(!current.contains(&condition));
    }
    assert!(preview_preflight(&host).unwrap().is_empty());
}

#[test]
fn preflight_distinguishes_a_corrupt_guest_image_from_a_missing_image() {
    let root = tempfile::tempdir().unwrap();
    let host = PreviewHostPaths { app_data: root.path().to_path_buf(), resources: None };
    let missing = preview_preflight(&host).unwrap();
    assert!(missing.contains(&PreviewPrecondition::GuestImage));
    assert!(missing.contains(&PreviewPrecondition::Sidecars));
    std::fs::create_dir_all(root.path().join("guest-image")).unwrap();
    std::fs::write(root.path().join("guest-image/manifest.json"), b"corrupt").unwrap();
    let corrupt = preview_preflight(&host).unwrap();
    assert!(corrupt.contains(&PreviewPrecondition::GuestImageInvalid));
    assert!(!corrupt.contains(&PreviewPrecondition::GuestImage));
}

#[cfg(target_os = "linux")]
#[test]
fn apparmor_preflight_refuses_a_profile_it_cannot_enforce() {
    use agents::microvm::linux::{LinuxHost, RealLinuxHost};
    assert!(matches!(
        RealLinuxHost
            .require_apparmor_profile(b"changeprofile gitvane-nonexistent-preview-profile"),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InsufficientIsolation, .. })
    ));
}
