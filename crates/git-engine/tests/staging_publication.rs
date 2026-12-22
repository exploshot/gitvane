#[path = "../src/atomic_write.rs"]
mod atomic_write;

const ORIGINAL: &[u8] = b"old working text\n";
const SELECTED: &[u8] = b"selected hunk output\n";
const EDITOR: &[u8] = b"editor's newer text\n";
const FILE_NAME: &str = "selected.txt";
const PREFIX: &str = "gitvane-test-";

#[test]
fn editor_change_before_publication_preserves_newer_bytes() -> std::io::Result<()> {
    let directory = tempfile::tempdir()?;
    let target = directory.path().join(FILE_NAME);
    atomic_write::publish(&target, ORIGINAL, true)?;

    std::fs::write(&target, EDITOR)?;
    let result = atomic_write::publish_if_matches(&target, SELECTED, ORIGINAL)?;

    assert!(!result);
    assert_eq!(std::fs::read(&target)?, EDITOR);
    assert!(atomic_write::publish_if_matches(&target, SELECTED, EDITOR)?);
    assert_eq!(std::fs::read(&target)?, SELECTED);

    let prefixed = directory.path().join("prefixed.txt");
    atomic_write::publish_prefixed(&prefixed, ORIGINAL, true, PREFIX)?;
    assert_eq!(std::fs::read(prefixed)?, ORIGINAL);

    let entries = std::fs::read_dir(directory.path())?.collect::<Result<Vec<_>, _>>()?;
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .all(|entry| !entry.file_name().as_encoded_bytes().starts_with(PREFIX.as_bytes()))
    );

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
