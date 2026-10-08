#[cfg(unix)]
mod tests {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use shared_errors::Error;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    use crate::secure_fs::create_missing_sqlite_file;
    use crate::secure_fs::prepare_private_file_parent;
    #[cfg(target_os = "linux")]
    use crate::secure_fs::restrict_sqlite_handle;
    #[cfg(not(target_os = "linux"))]
    use crate::secure_fs::restrict_sqlite_path;

    const DIRECTORY_MODE: u32 = 0o755;
    const SUBSTITUTE_MODE: u32 = 0o640;
    const MODE_MASK: u32 = 0o777;
    const SOURCE_BYTES: &[u8] = b"private staged backup";
    const SUBSTITUTE_BYTES: &[u8] = b"substitute";
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    const CREATE_RACE_LOCK_PROBE: &str = "NGG1631_CREATE_RACE_LOCK_PROBE";
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    const CREATE_RACE_LOCK_START: libc::off_t = 0;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    const CREATE_RACE_LOCK_LENGTH: libc::off_t = 1;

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

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn create_race_lock_request() -> libc::flock {
        libc::flock {
            l_start: CREATE_RACE_LOCK_START,
            l_len: CREATE_RACE_LOCK_LENGTH,
            l_pid: 0,
            l_type: libc::F_WRLCK as libc::c_short,
            l_whence: libc::SEEK_SET as libc::c_short,
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn probe_create_race_lock(path: &Path) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("secure_fs_tests::tests::a_file_appearing_during_sqlite_creation_keeps_its_lock")
            .arg("--exact")
            .env(CREATE_RACE_LOCK_PROBE, path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stdout: {} stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_file_appearing_during_sqlite_creation_keeps_its_lock() {
        use std::os::fd::AsRawFd;

        if let Some(path) = std::env::var_os(CREATE_RACE_LOCK_PROBE) {
            let file = std::fs::File::open(Path::new(path.as_os_str())).unwrap();
            let mut request = create_race_lock_request();
            let status = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut request) };
            assert_eq!(status, 0);
            assert_eq!(request.l_type, libc::F_WRLCK as libc::c_short);
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.sqlite3");
        std::fs::write(&path, SOURCE_BYTES).unwrap();
        set_mode(&path, SUBSTITUTE_MODE);
        let file = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let mut request = create_race_lock_request();
        let status = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &mut request) };
        assert_eq!(status, 0);
        probe_create_race_lock(&path);

        create_missing_sqlite_file(&path).unwrap();

        probe_create_race_lock(&path);
        assert_eq!(mode_of(&path), crate::secure_fs::PRIVATE_FILE_MODE);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_pinned_sqlite_file_is_restricted_without_following_a_replacement_symlink() {
        use rustix::fs::{Mode, OFlags, open};

        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("state.sqlite3");
        let displaced = root.path().join("displaced.sqlite3");
        let target = root.path().join("target.sqlite3");
        std::fs::write(&original, SOURCE_BYTES).unwrap();
        std::fs::write(&target, SUBSTITUTE_BYTES).unwrap();
        set_mode(&original, SUBSTITUTE_MODE);
        set_mode(&target, SUBSTITUTE_MODE);
        let file = std::fs::File::from(
            open(&original, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
                .unwrap(),
        );
        std::fs::rename(&original, &displaced).unwrap();
        std::os::unix::fs::symlink(&target, &original).unwrap();

        restrict_sqlite_handle(&file).unwrap();

        assert_eq!(mode_of(&displaced), crate::secure_fs::PRIVATE_FILE_MODE);
        assert_eq!(mode_of(&target), SUBSTITUTE_MODE);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_replaced_sqlite_path_does_not_restrict_a_symlink_target() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("state.sqlite3");
        let displaced = root.path().join("displaced.sqlite3");
        let target = root.path().join("target.sqlite3");
        std::fs::write(&original, SOURCE_BYTES).unwrap();
        std::fs::write(&target, SUBSTITUTE_BYTES).unwrap();
        set_mode(&target, SUBSTITUTE_MODE);
        assert!(std::fs::symlink_metadata(&original).unwrap().is_file());
        std::fs::rename(&original, &displaced).unwrap();
        std::os::unix::fs::symlink(&target, &original).unwrap();

        let _ = restrict_sqlite_path(&original);

        assert_eq!(mode_of(&target), SUBSTITUTE_MODE);
    }
}
