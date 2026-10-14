use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use shared_types::DiffTarget;

const FILES: [&str; 2] = ["first.txt", "second.txt"];
const FILE_HUNK_AND_LINE_CALLBACKS: usize = 3;

#[test]
fn full_diff_and_gui_listing_report_each_file() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let mut index = repo.index().unwrap();
    for file in FILES {
        std::fs::write(root.path().join(file), "before\n").unwrap();
        index.add_path(Path::new(file)).unwrap();
    }
    assert_eq!(index.len(), FILES.len());
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("HEAD"), &author, &author, "initial", &tree, &[]).unwrap();
    for file in FILES {
        std::fs::write(root.path().join(file), "after\n").unwrap();
    }
    let path = root.path().to_str().unwrap();
    let target = DiffTarget::WorkdirToIndex;
    let full_progress = RefCell::new(Vec::new());
    let full = git_engine::get_diff_with_progress(path, &target, &|| Ok(()), &|done, total| {
        full_progress.borrow_mut().push((done, total));
        Ok(())
    })
    .unwrap();
    assert_eq!(full.len(), FILES.len());
    assert_eq!(*full_progress.borrow(), [(0, 2), (1, 2), (2, 2)]);
    let listing_progress = RefCell::new(Vec::new());
    let listing = git_engine::list_diff_files_filtered_with_progress(
        path,
        &target,
        false,
        &|| Ok(()),
        &|done, total| {
            listing_progress.borrow_mut().push((done, total));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(listing.len(), FILES.len());
    assert_eq!(*listing_progress.borrow(), [(0, 2), (1, 2), (2, 2)]);
}

#[test]
fn full_diff_reports_completion_after_last_line_callback() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join(FILES[0]), "before\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FILES[0])).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("HEAD"), &author, &author, "initial", &tree, &[]).unwrap();
    std::fs::write(root.path().join(FILES[0]), "after\n").unwrap();
    let checkpoints = AtomicUsize::new(0);
    let initial = RefCell::new(None);
    let completed = RefCell::new(None);
    let files = git_engine::get_diff_with_progress(
        root.path().to_str().unwrap(),
        &DiffTarget::WorkdirToIndex,
        &|| {
            checkpoints.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
        &|done, total| {
            if done == 0 {
                *initial.borrow_mut() = Some(checkpoints.load(Ordering::SeqCst));
            }
            if done == total {
                *completed.borrow_mut() = Some(checkpoints.load(Ordering::SeqCst));
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].hunks.iter().any(|hunk| !hunk.lines.is_empty()));
    assert!(initial.borrow().is_some());
    assert!(completed.borrow().is_some());
    assert!(
        completed.borrow().unwrap() >= initial.borrow().unwrap() + FILE_HUNK_AND_LINE_CALLBACKS
    );
}
