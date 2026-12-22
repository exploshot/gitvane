#[path = "../src/atomic_write.rs"]
mod atomic_write;

const ORIGINAL: &[u8] = b"old working text\n";
const SELECTED: &[u8] = b"selected hunk output\n";
const EDITOR: &[u8] = b"editor's newer text\n";
const FILE_NAME: &str = "selected.txt";
const PREFIX: &str = "gitvane-test-";

#[test]
fn editor_change_after_preparation_preserves_newer_bytes() -> std::io::Result<()> {
    let directory = tempfile::tempdir()?;
    let target = directory.path().join(FILE_NAME);
    atomic_write::publish(&target, ORIGINAL, true)?;

    let result = atomic_write::publish_inner(&target, SELECTED, false, Some(ORIGINAL), || {
        assert!(std::fs::write(&target, EDITOR).is_ok());
    })?;

    assert!(!result);
    assert_eq!(std::fs::read(&target)?, EDITOR);
    assert!(atomic_write::publish_if_matches(&target, SELECTED, EDITOR)?);
    assert_eq!(std::fs::read(&target)?, SELECTED);

    let prefixed = directory.path().join("prefixed.txt");
    let mut temporary_path = None;
    atomic_write::publish_prefixed(&prefixed, ORIGINAL, true, PREFIX, |temporary| {
        let valid_name = temporary
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(PREFIX))
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            });
        assert!(valid_name);
        assert_eq!(temporary.parent(), prefixed.parent());
        assert!(std::fs::read(temporary).is_ok_and(|bytes| bytes.as_slice() == ORIGINAL));
        assert!(!prefixed.exists());
        temporary_path = Some(temporary.to_path_buf());
    })?;
    assert!(temporary_path.is_some_and(|path| !path.exists()));
    assert_eq!(std::fs::read(prefixed)?, ORIGINAL);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let created = directory.path().join("created.txt");
        let permissions = std::fs::Permissions::from_mode(0o640);
        atomic_write::publish_new_with(&created, ORIGINAL, permissions)?;
        assert_eq!(std::fs::read(&created)?, ORIGINAL);
        assert_eq!(std::fs::metadata(&created)?.permissions().mode() & 0o777, 0o640);
        let collision = atomic_write::publish_new_with(
            &created,
            SELECTED,
            std::fs::Permissions::from_mode(0o640),
        );
        assert_eq!(collision.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&created)?, ORIGINAL);
    }
    Ok(())
}
