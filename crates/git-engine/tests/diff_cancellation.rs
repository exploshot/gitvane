use shared_errors::Error;
use shared_types::DiffTarget;
use std::cell::Cell;

fn cancelled() -> Error {
    Error::JobCancelled {
        query_key: "diff-fixture".into(),
        sequence: 7,
        reason: "requested".into(),
    }
}

#[test]
fn callback_cancellation_returns_original_typed_error_and_uncancelled_output_is_identical() {
    let root = tempfile::tempdir().expect("repo");
    let repo = git2::Repository::init(root.path()).expect("init");
    let path = root.path().to_str().expect("path");
    std::fs::write(root.path().join("file.txt"), "initial\n").expect("file");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("file.txt")).expect("add");
    index.write().expect("write index");
    let changed: String = (0..100).map(|line| format!("changed {line}\n")).collect();
    std::fs::write(root.path().join("file.txt"), changed).expect("modify");
    let target = DiffTarget::WorkdirToIndex;
    let expected = git_engine::get_diff(path, &target).expect("baseline");
    assert_eq!(expected.len(), 1);
    assert!(!expected[0].hunks.is_empty());
    let calls = Cell::new(0);
    let actual = git_engine::get_diff_with_checkpoint(path, &target, &|| {
        calls.set(calls.get() + 1);
        Ok(())
    })
    .expect("uncancelled");
    assert!(calls.get() > 100);
    assert_eq!(
        serde_json::to_value(&actual).expect("actual"),
        serde_json::to_value(&expected).expect("expected")
    );
    let interrupted = Cell::new(0);
    let result = git_engine::get_diff_with_checkpoint(path, &target, &|| {
        interrupted.set(interrupted.get() + 1);
        if interrupted.get() == 5 {
            Err(cancelled())
        } else {
            Ok(())
        }
    });
    assert_eq!(interrupted.get(), 5);
    assert!(interrupted.get() < calls.get());
    assert!(
        matches!(result, Err(Error::JobCancelled { query_key, sequence: 7, .. }) if query_key == "diff-fixture")
    );
    let selected = Cell::new(0);
    let result = git_engine::get_diff_file_with_checkpoint(path, &target, "file.txt", &|| {
        selected.set(selected.get() + 1);
        if selected.get() == 6 {
            Err(cancelled())
        } else {
            Ok(())
        }
    });
    assert_eq!(selected.get(), 6);
    assert!(matches!(result, Err(Error::JobCancelled { sequence: 7, .. })));
}
