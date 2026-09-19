#[cfg(unix)]
mod tests {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use shared_errors::Error;

    use crate::secure_fs::prepare_private_file_parent;

    const DIRECTORY_MODE: u32 = 0o755;
    const SUBSTITUTE_MODE: u32 = 0o640;
    const MODE_MASK: u32 = 0o777;
    const SOURCE_BYTES: &[u8] = b"private staged backup";
    const SUBSTITUTE_BYTES: &[u8] = b"substitute";

    struct FailingReader {
        delivered: bool,
    }

    impl Read for FailingReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.delivered {
                return Err(std::io::Error::other("induced copy failure"));
            }
            let count = buffer.len().min(SOURCE_BYTES.len());
            buffer[..count].copy_from_slice(&SOURCE_BYTES[..count]);
            self.delivered = true;
            Ok(count)
        }
    }

    impl Seek for FailingReader {
        fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
            assert_eq!(position, SeekFrom::Start(0));
            self.delivered = false;
            Ok(0)
        }
    }

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & MODE_MASK
    }

    fn source_file(root: &Path) -> std::fs::File {
        let path = root.join("source.sqlite3");
        std::fs::write(&path, SOURCE_BYTES).unwrap();
        std::fs::File::open(path).unwrap()
    }

    #[test]
    fn a_substituted_destination_is_not_written_or_restricted() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("exports");
        std::fs::create_dir(&parent).unwrap();
        set_mode(&parent, DIRECTORY_MODE);
        let destination_path = parent.join("backup.sqlite3");
        let destination = prepare_private_file_parent(&destination_path).unwrap().create().unwrap();
        std::fs::write(&destination_path, SUBSTITUTE_BYTES).unwrap();
        set_mode(&destination_path, SUBSTITUTE_MODE);

        let error = destination.copy_from(&mut source_file(root.path())).unwrap_err();

        assert!(matches!(error, Error::Store { .. }));
        assert_eq!(std::fs::read(&destination_path).unwrap(), SUBSTITUTE_BYTES);
        assert_eq!(mode_of(&destination_path), SUBSTITUTE_MODE);
        assert_eq!(mode_of(&parent), DIRECTORY_MODE);
    }

    #[test]
    fn a_substituted_parent_is_not_used_for_destination_creation() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("exports");
        let displaced_parent = root.path().join("retained-exports");
        std::fs::create_dir(&parent).unwrap();
        set_mode(&parent, DIRECTORY_MODE);
        let destination_path = parent.join("backup.sqlite3");
        let prepared = prepare_private_file_parent(&destination_path).unwrap();
        std::fs::rename(&parent, &displaced_parent).unwrap();
        std::fs::create_dir(&parent).unwrap();
        set_mode(&parent, DIRECTORY_MODE);
        std::fs::write(&destination_path, SUBSTITUTE_BYTES).unwrap();
        set_mode(&destination_path, SUBSTITUTE_MODE);

        let destination = prepared.create().unwrap();
        let error = destination.copy_from(&mut source_file(root.path())).unwrap_err();

        assert!(matches!(error, Error::Store { .. }));
        assert_eq!(std::fs::read(&destination_path).unwrap(), SUBSTITUTE_BYTES);
        assert_eq!(mode_of(&destination_path), SUBSTITUTE_MODE);
        assert_eq!(mode_of(&parent), DIRECTORY_MODE);
        assert!(!displaced_parent.join("backup.sqlite3").exists());
    }

    #[test]
    fn a_failed_copy_leaves_the_destination_absent_and_retryable() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("exports");
        std::fs::create_dir(&parent).unwrap();
        set_mode(&parent, DIRECTORY_MODE);
        let destination_path = parent.join("backup.sqlite3");
        let destination = prepare_private_file_parent(&destination_path).unwrap().create().unwrap();
        let mut failing = FailingReader { delivered: false };

        let error = destination.copy_from(&mut failing).unwrap_err();

        assert!(matches!(error, Error::Store { .. }));
        assert!(!destination_path.exists());
        assert_eq!(mode_of(&parent), DIRECTORY_MODE);

        let destination = prepare_private_file_parent(&destination_path).unwrap().create().unwrap();
        destination.copy_from(&mut source_file(root.path())).unwrap();
        assert_eq!(std::fs::read(&destination_path).unwrap(), SOURCE_BYTES);
        assert_eq!(mode_of(&destination_path), crate::secure_fs::PRIVATE_FILE_MODE);
        assert_eq!(mode_of(&parent), DIRECTORY_MODE);
    }
}
