use super::{copy_checkout, remove_snapshot_checkout, verify_snapshot_checkout};

#[test]
fn staged_delete_removes_files_created_after_the_snapshot() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    let backup = root.path().join("backup");
    std::fs::create_dir(&staged).expect("staged checkout");
    std::fs::write(staged.join("tracked"), b"tracked").expect("tracked file");
    let entries = copy_checkout(&staged, &backup).expect("snapshot");
    assert_eq!(entries.len(), 1);
    verify_snapshot_checkout(&staged, &backup, &entries, "finished")
        .expect("snapshot matches before late write");
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let writer = std::thread::spawn({
        let staged = staged.clone();
        move || {
            ready_rx.recv().expect("snapshot ready");
            std::fs::write(staged.join(".DS_Store"), b"finder").expect("late file");
            done_tx.send(()).expect("writer done");
        }
    });
    ready_tx.send(()).expect("release writer");
    done_rx.recv().expect("late file created");

    remove_snapshot_checkout(&staged).expect("staged checkout removed");
    writer.join().expect("writer joined");

    assert!(!staged.exists());
    assert!(backup.join("tracked").is_file());
}
