use shared_types::preview::PreviewUnavailable;
use workspace_runtime::preview_preflight::{PreviewHostPaths, preview_preflight};

#[test]
fn preflight_checks_real_paths_without_requiring_an_installed_image() {
    let root = tempfile::tempdir().unwrap();
    let host = PreviewHostPaths { app_data: root.path().to_path_buf(), resources: None };
    let failures = preview_preflight(&host);
    assert!(!failures.is_empty());
    assert!(failures.contains(&PreviewUnavailable::Sidecars));
    assert!(!failures.contains(&PreviewUnavailable::GuestImage));
    assert!(!failures.contains(&PreviewUnavailable::GuestImageInvalid));
}

#[cfg(target_os = "linux")]
#[test]
fn apparmor_preflight_checks_enforcement_for_both_real_profiles() {
    use agents::microvm::linux::{LinuxHost, RealLinuxHost};
    for (profile, expected) in [
        (b"changeprofile gitvane-virtiofsd".as_slice(), "gitvane-virtiofsd (enforce)"),
        (
            b"changeprofile gitvane-cloud-hypervisor".as_slice(),
            "gitvane-cloud-hypervisor (enforce)",
        ),
    ] {
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg("printf '%s' \"$1\" > /proc/self/attr/current && cat /proc/self/attr/current")
            .arg("apparmor-check")
            .arg(std::str::from_utf8(profile).unwrap())
            .output()
            .unwrap();
        let enforced =
            output.status.success() && String::from_utf8(output.stdout).unwrap().trim() == expected;
        assert_eq!(RealLinuxHost.require_apparmor_profile(profile).is_ok(), enforced);
    }
}
