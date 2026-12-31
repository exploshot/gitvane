use std::path::Path;

use git_engine::open_change_source;
use shared_types::{FitTarget, LocalChange};

fn object_files(directory: &Path) -> usize {
    std::fs::read_dir(directory)
        .expect("objects")
        .map(|entry| entry.expect("entry").path())
        .map(|path| if path.is_dir() { object_files(&path) } else { 1 })
        .sum()
}

#[test]
fn viewing_unfinished_work_writes_no_object() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let author = git2::Signature::now("Test", "test@example.invalid").expect("author");
    std::fs::write(directory.path().join("kept.txt"), "one\n").expect("write");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("kept.txt")).expect("add");
    index.write().expect("index write");
    let tree = repository.find_tree(index.write_tree().expect("tree")).expect("tree");
    repository.commit(Some("HEAD"), &author, &author, "first", &tree, &[]).expect("commit");
    std::fs::write(directory.path().join("kept.txt"), "two\n").expect("write");
    std::fs::write(directory.path().join("new.txt"), "three\n").expect("write");
    let objects = repository.path().join("objects");
    let before = object_files(&objects);
    assert!(before >= 3);
    let index_before = std::fs::read(repository.path().join("index")).expect("index");

    let path = directory.path().to_str().expect("utf-8 path");
    let target = FitTarget::Local(LocalChange::Unfinished);
    let change = open_change_source(path, &target).expect("change");
    let head = change.source.revision(&change.head_oid).expect("head");

    assert_eq!(head.read_blob_text("new.txt").expect("read").as_deref(), Some("three\n"));
    assert_eq!(object_files(&objects), before);
    assert_eq!(std::fs::read(repository.path().join("index")).expect("index"), index_before);
    let again = open_change_source(path, &target).expect("again");
    assert_eq!(again.head_oid, change.head_oid);
}
