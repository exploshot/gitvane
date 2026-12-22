use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn unchanged_directory_identity_does_not_hide_permission_changes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(
        path.join(CONFIG_NAME),
        br#"{"version":1,"repositories":[{"label":"Fixture","path":"/fixture"}]}"#,
    )
    .unwrap();
    std::fs::write(path.join(TOKEN_NAME), [71; TOKEN_BYTES]).unwrap();
    for name in [CONFIG_NAME, TOKEN_NAME] {
        std::fs::set_permissions(path.join(name), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config = load(&path).unwrap();
    verify_directory(&config).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(verify_directory(&config).is_err());
}
