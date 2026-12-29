use gitvane_core::agent_run_setup::{guest_image_installed, locate_installed_bundle};
#[cfg(target_os = "linux")]
use gitvane_core::agent_run_setup::{
    packaged_cli_resource_directory, packaged_gui_resource_directory,
};
use shared_errors::{Error, MicroVmStage};

#[cfg(target_os = "linux")]
#[test]
fn cli_and_gui_resources_do_not_fall_back_to_another_linux_installation() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("relocated/usr/bin/ngg");
    let other_resources = directory.path().join("other/usr/lib/GitVane");
    std::fs::create_dir_all(executable.parent().expect("relocated bin directory"))
        .expect("relocated bin directory");
    std::fs::create_dir_all(&other_resources).expect("other resources");
    let missing_resources = directory.path().join("relocated/usr/lib/GitVane");
    assert_eq!(packaged_cli_resource_directory(&executable).expect("CLI resources missing"), None);
    assert!(other_resources.exists());
    assert_eq!(packaged_gui_resource_directory(&executable).expect("GUI resources missing"), None);
    assert_eq!(
        packaged_gui_resource_directory(std::path::Path::new("ngg"))
            .expect("GUI executable unavailable"),
        None
    );
    std::fs::create_dir_all(&missing_resources).expect("current resources");
    assert_eq!(
        packaged_gui_resource_directory(&executable).expect("GUI resources present"),
        Some(missing_resources.clone())
    );
    assert_eq!(
        packaged_cli_resource_directory(&executable).expect("CLI resources present"),
        packaged_gui_resource_directory(&executable).expect("GUI resources present")
    );
}

#[test]
fn installed_invalid_guest_bundle_reports_typed_refusal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let resources = directory.path().join("resources");
    std::fs::create_dir_all(directory.path().join("guest-image")).expect("guest directory");
    std::fs::write(directory.path().join("guest-image/manifest.json"), b"fixture")
        .expect("guest manifest");
    assert!(guest_image_installed(directory.path()).expect("installed guest image"));
    assert!(matches!(
        locate_installed_bundle(&resources, directory.path()),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Artifact, .. })
    ));
}
