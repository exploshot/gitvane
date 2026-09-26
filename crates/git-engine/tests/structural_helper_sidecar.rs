#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;

use git_engine::structural_helper::resolve_helper_path_for_executable;
use shared_errors::Error;

const HELPER_NAME: &str = "gitvane-structural-helper";

#[test]
fn sidecar_resolution_requires_an_executable_sibling() {
    assert!(matches!(
        resolve_helper_path_for_executable(std::path::Path::new("ngg")),
        Err(Error::StructuralHelperUnavailable { reason: "running executable is unavailable", .. })
    ));
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("ngg");
    let helper = directory.path().join(HELPER_NAME);

    assert!(matches!(
        resolve_helper_path_for_executable(&executable),
        Err(Error::StructuralHelperUnavailable { path, reason: "missing" }) if path == helper
    ));

    fs::write(&helper, b"fixture").expect("write helper");
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o644)).expect("remove execute bit");
    assert!(matches!(
        resolve_helper_path_for_executable(&executable),
        Err(Error::StructuralHelperUnavailable { path, reason: "not executable" }) if path == helper
    ));

    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).expect("mark executable");
    assert_eq!(resolve_helper_path_for_executable(&executable).expect("resolve sidecar"), helper);
}
