#[cfg(unix)]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use shared_errors::Error;

    use crate::secure_fs::{PRIVATE_DIRECTORY_MODE, create_private_staging_file};

    const DIRECTORY_MODE: u32 = 0o755;
    const SUBSTITUTE_MODE: u32 = 0o640;
    const MODE_MASK: u32 = 0o777;
    const SOURCE_BYTES: &[u8] = b"private staged artifact";
    const SUBSTITUTE_BYTES: &[u8] = b"substitute";
    const STAGING_NAME: &str = "artifact.staging";
    const DESTINATION_NAME: &str = "artifact";

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & MODE_MASK
    }

    #[test]
    fn a_substituted_destination_is_not_replaced_by_publication() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("exports");
        std::fs::create_dir(&parent).unwrap();
        set_mode(&parent, DIRECTORY_MODE);
        let destination_path = parent.join(DESTINATION_NAME);
        let mut staging = create_private_staging_file(&parent.join(STAGING_NAME)).unwrap();
        staging.file_mut().write_all(SOURCE_BYTES).unwrap();
        std::fs::write(&destination_path, SUBSTITUTE_BYTES).unwrap();
        set_mode(&destination_path, SUBSTITUTE_MODE);

        let error = staging.publish_as(&destination_path).unwrap_err();

        assert!(matches!(error, Error::Store { .. }));
        assert_eq!(std::fs::read(&destination_path).unwrap(), SUBSTITUTE_BYTES);
        assert_eq!(mode_of(&destination_path), SUBSTITUTE_MODE);
        assert_eq!(mode_of(&parent), PRIVATE_DIRECTORY_MODE);
    }

    #[test]
    fn a_substituted_parent_is_not_used_for_publication() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("exports");
        let displaced_parent = root.path().join("retained-exports");
        std::fs::create_dir(&parent).unwrap();
        let destination_path = parent.join(DESTINATION_NAME);
        let mut staging = create_private_staging_file(&parent.join(STAGING_NAME)).unwrap();
        staging.file_mut().write_all(SOURCE_BYTES).unwrap();
        std::fs::rename(&parent, &displaced_parent).unwrap();
        std::fs::create_dir(&parent).unwrap();
        set_mode(&parent, DIRECTORY_MODE);

        let error = staging.publish_as(&destination_path).unwrap_err();

        assert!(matches!(error, Error::Store { .. }));
        assert!(!destination_path.exists());
        assert!(!displaced_parent.join(DESTINATION_NAME).exists());
        assert_eq!(std::fs::read(displaced_parent.join(STAGING_NAME)).unwrap(), SOURCE_BYTES);
        assert_eq!(mode_of(&parent), DIRECTORY_MODE);
    }
}
