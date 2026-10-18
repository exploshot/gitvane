#[path = "../src/atomic_write.rs"]
mod atomic_write;

const ORIGINAL: &[u8] = b"old working text\n";
const SELECTED: &[u8] = b"selected hunk output\n";
const EDITOR: &[u8] = b"editor's newer text\n";
const FILE_NAME: &str = "selected.txt";

#[test]
fn editor_change_after_preparation_preserves_newer_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join(FILE_NAME);
    atomic_write::publish(&target, ORIGINAL, true).unwrap();

    let result = atomic_write::publish_inner(&target, SELECTED, false, Some(ORIGINAL), || {
        std::fs::write(&target, EDITOR).unwrap()
    })
    .unwrap();

    assert!(!result);
    assert_eq!(std::fs::read(&target).unwrap(), EDITOR);
    assert!(atomic_write::publish_if_matches(&target, SELECTED, EDITOR).unwrap());
    assert_eq!(std::fs::read(&target).unwrap(), SELECTED);

    let prefixed = directory.path().join("prefixed.txt");
    atomic_write::publish_prefixed(&prefixed, ORIGINAL, true, "gitvane-test-").unwrap();
    assert_eq!(std::fs::read(prefixed).unwrap(), ORIGINAL);
}
