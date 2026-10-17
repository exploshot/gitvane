use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;

use git2::{Repository, Signature};
use shared_types::DiffTarget;

const FIRST_PATH: &[u8] = b"invalid-\xff.txt";
const SECOND_PATH: &[u8] = b"invalid-\xfe.txt";
const PREFIX_COLLISION_PATH: &[u8] = b"git-raw-path:696e76616c69642dff2e747874";
const CONTROL_PATH: &[u8] = b"invalid-\x1f\xff.txt";
const GLOB_PATH: &[u8] = b"invalid-\xff[1].txt";
const GLOB_NEIGHBOR: &[u8] = b"invalid-\xff1.txt";
const ORIGINAL: &[u8] = b"before\n";
const CHANGED: &[u8] = b"after\n";
const EXPECTED_CHANGED_PATHS: usize = 3;
const EXPECTED_GLOB_STATUS_ENTRIES: usize = 3;
const PORCELAIN_STATUS_PREFIX_BYTES: usize = 3;

#[test]
fn status_and_diff_paths_select_distinct_non_utf8_files() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    let mut index = repo.index().unwrap();
    for bytes in [FIRST_PATH, SECOND_PATH, PREFIX_COLLISION_PATH] {
        let relative = Path::new(std::ffi::OsStr::from_bytes(bytes));
        std::fs::write(temp.path().join(relative), ORIGINAL).unwrap();
        index.add_path(relative).unwrap();
    }
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Raw path test", "raw@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    for bytes in [FIRST_PATH, SECOND_PATH, PREFIX_COLLISION_PATH] {
        std::fs::write(temp.path().join(std::ffi::OsStr::from_bytes(bytes)), CHANGED).unwrap();
    }

    let repo_path = temp.path().to_str().unwrap();
    let status = git_engine::get_repository_status(repo_path).unwrap();
    assert_eq!(status.entries.len(), EXPECTED_CHANGED_PATHS);
    let target = DiffTarget::WorkdirToIndex;
    let summaries = git_engine::list_diff_files(repo_path, &target).unwrap();
    assert_eq!(summaries.len(), EXPECTED_CHANGED_PATHS);
    let full = git_engine::get_diff(repo_path, &target).unwrap();
    assert_eq!(full.len(), EXPECTED_CHANGED_PATHS);

    let git = Command::new("git")
        .arg("-C")
        .arg(temp.path())
        .args(["diff", "--name-only", "-z"])
        .output()
        .unwrap();
    assert!(git.status.success());
    let git_paths: Vec<_> =
        git.stdout.split(|byte| *byte == 0).filter(|path| !path.is_empty()).collect();
    assert_eq!(git_paths.len(), EXPECTED_CHANGED_PATHS);
    assert!(git_paths.contains(&FIRST_PATH));
    assert!(git_paths.contains(&SECOND_PATH));
    assert!(git_paths.contains(&PREFIX_COLLISION_PATH));
    let git_status = Command::new("git")
        .arg("-C")
        .arg(temp.path())
        .args(["status", "--porcelain=v1", "-z"])
        .output()
        .unwrap();
    assert!(git_status.status.success());
    let status_paths: Vec<_> = git_status
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| &entry[PORCELAIN_STATUS_PREFIX_BYTES..])
        .collect();
    assert_eq!(status_paths.len(), EXPECTED_CHANGED_PATHS);
    assert!(status_paths.contains(&FIRST_PATH));
    assert!(status_paths.contains(&SECOND_PATH));
    assert!(status_paths.contains(&PREFIX_COLLISION_PATH));

    let first = summaries[0].new_path.as_deref().unwrap();
    let second = summaries[1].new_path.as_deref().unwrap();
    assert_ne!(first, second);
    assert_eq!(
        summaries
            .iter()
            .filter_map(|summary| summary.new_path.as_ref())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        EXPECTED_CHANGED_PATHS
    );
    for summary in &summaries {
        let path = summary.new_path.as_deref().unwrap();
        assert!(status.entries.iter().any(|entry| entry.path == path));
        assert!(full.iter().any(|file| file.new_path.as_deref() == Some(path)));
        let selected = git_engine::get_diff_file(repo_path, &target, path).unwrap();
        assert_eq!(selected.new_path.as_deref(), Some(path));
        assert!(!selected.hunks.is_empty());
        let stats =
            git_engine::get_diff_file_stats(repo_path, &target, &[path.to_owned()]).unwrap();
        assert!(
            matches!(stats.as_slice(), [shared_types::DiffFileStats::Ready { path: selected_path, .. }] if selected_path == path)
        );
    }
    git_engine::stage_file(repo_path, first).unwrap();
    let staged = git_engine::list_diff_files(repo_path, &DiffTarget::IndexToHead).unwrap();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].new_path.as_deref(), Some(first));
}

#[test]
fn listed_control_byte_identity_can_be_selected_and_staged() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    let relative = Path::new(std::ffi::OsStr::from_bytes(CONTROL_PATH));
    std::fs::write(temp.path().join(relative), ORIGINAL).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(relative).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Raw path test", "raw@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    std::fs::write(temp.path().join(relative), CHANGED).unwrap();

    let repo_path = temp.path().to_str().unwrap();
    let status = git_engine::get_repository_status(repo_path).unwrap();
    assert_eq!(status.entries.len(), 1);
    let identity = &status.entries[0].path;
    assert!(identity.starts_with("git-raw-path:"));
    let target = DiffTarget::WorkdirToIndex;
    let listed = git_engine::list_diff_files(repo_path, &target).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].new_path.as_deref(), Some(identity.as_str()));
    let selected =
        git_engine::get_diff_path_with_checkpoint(repo_path, &target, identity, &|| Ok(()))
            .unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].new_path.as_deref(), Some(identity.as_str()));
    git_engine::stage_file(repo_path, identity).unwrap();
    let staged = git_engine::list_diff_files(repo_path, &DiffTarget::IndexToHead).unwrap();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].new_path.as_deref(), Some(identity.as_str()));
}

#[test]
fn non_utf8_hunk_selection_can_be_applied() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    let relative = Path::new(std::ffi::OsStr::from_bytes(FIRST_PATH));
    std::fs::write(temp.path().join(relative), ORIGINAL).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(relative).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Raw path test", "raw@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    std::fs::write(temp.path().join(relative), CHANGED).unwrap();

    let repo_path = temp.path().to_str().unwrap();
    let target = DiffTarget::WorkdirToIndex;
    let listed = git_engine::list_diff_files(repo_path, &target).unwrap();
    assert_eq!(listed.len(), 1);
    let identity = listed[0].new_path.as_deref().unwrap();
    let selected =
        git_engine::get_diff_path_with_checkpoint(repo_path, &target, identity, &|| Ok(()))
            .unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].hunks.len(), 1);
    let selection = selected[0].hunks[0].selection.as_ref().unwrap();
    git_engine::stage_hunk(repo_path, selection).unwrap();
    let staged = git_engine::get_diff_file(repo_path, &DiffTarget::IndexToHead, identity).unwrap();
    assert_eq!(staged.hunks.len(), 1);
    let staged_selection = git_engine::get_diff_path_with_checkpoint(
        repo_path,
        &DiffTarget::IndexToHead,
        identity,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(staged_selection.len(), 1);
    assert_eq!(staged_selection[0].hunks.len(), 1);
    git_engine::unstage_hunk(repo_path, staged_selection[0].hunks[0].selection.as_ref().unwrap())
        .unwrap();
    let discard_selection =
        git_engine::get_diff_path_with_checkpoint(repo_path, &target, identity, &|| Ok(()))
            .unwrap();
    assert_eq!(discard_selection.len(), 1);
    assert_eq!(discard_selection[0].hunks.len(), 1);
    assert_eq!(std::fs::read(temp.path().join(relative)).unwrap(), CHANGED);
    git_engine::discard_hunk(repo_path, discard_selection[0].hunks[0].selection.as_ref().unwrap())
        .unwrap();
    assert_eq!(std::fs::read(temp.path().join(relative)).unwrap(), ORIGINAL);
}

#[test]
fn stage_pathspec_accepts_listed_non_utf8_identity() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    let relative = Path::new(std::ffi::OsStr::from_bytes(FIRST_PATH));
    std::fs::write(temp.path().join(relative), ORIGINAL).unwrap();
    let repo_path = temp.path().to_str().unwrap();
    let status = git_engine::get_repository_status(repo_path).unwrap();
    assert_eq!(status.entries.len(), 1);
    let identity = status.entries[0].path.clone();
    assert!(identity.starts_with("git-raw-path:"));

    let touched = git_engine::stage_pathspec_with_retry(
        repo_path,
        std::slice::from_ref(&identity),
        false,
        &mut git_engine::SystemIndexLockWait,
        || Ok(()),
    )
    .unwrap();

    assert_eq!(touched.paths, [identity]);
    assert!(touched.warnings.is_empty());
    assert!(repo.index().unwrap().get_path(relative, 0).is_some());

    let glob = Path::new(std::ffi::OsStr::from_bytes(GLOB_PATH));
    let neighbor = Path::new(std::ffi::OsStr::from_bytes(GLOB_NEIGHBOR));
    std::fs::write(temp.path().join(glob), ORIGINAL).unwrap();
    std::fs::write(temp.path().join(neighbor), ORIGINAL).unwrap();
    let glob_identity = format!(
        "git-raw-path:{}",
        GLOB_PATH.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
    );
    let status = git_engine::get_repository_status(repo_path).unwrap();
    assert_eq!(status.entries.len(), EXPECTED_GLOB_STATUS_ENTRIES);
    assert!(status.entries.iter().any(|entry| entry.path == glob_identity));
    let touched = git_engine::stage_pathspec_with_retry(
        repo_path,
        std::slice::from_ref(&glob_identity),
        false,
        &mut git_engine::SystemIndexLockWait,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(touched.paths, [glob_identity]);
    assert!(touched.warnings.is_empty());
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(glob, 0).is_some());
    assert!(index.get_path(neighbor, 0).is_none());
}

#[test]
fn encoded_directory_selection_includes_renamed_child() {
    const DIRECTORY: &[u8] = b"raw-\xff";
    const OLD_CHILD: &[u8] = b"raw-\xff/old.txt";
    const NEW_CHILD: &[u8] = b"moved.txt";
    const OLD_IDENTITY: &str = "git-raw-path:7261772dff2f6f6c642e747874";
    const NEW_IDENTITY: &str = "moved.txt";
    const DIRECTORY_IDENTITY: &str = "git-raw-path:7261772dff";

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::create_dir(temp.path().join(std::ffi::OsStr::from_bytes(DIRECTORY))).unwrap();
    let old_path = Path::new(std::ffi::OsStr::from_bytes(OLD_CHILD));
    let new_path = Path::new(std::ffi::OsStr::from_bytes(NEW_CHILD));
    std::fs::write(temp.path().join(old_path), ORIGINAL).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(old_path).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Raw path test", "raw@example.invalid").unwrap();
    let old = repo.commit(Some("HEAD"), &signature, &signature, "old", &tree, &[]).unwrap();
    std::fs::rename(temp.path().join(old_path), temp.path().join(new_path)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(old_path).unwrap();
    index.add_path(new_path).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repo.find_commit(old).unwrap();
    let new = repo.commit(Some("HEAD"), &signature, &signature, "new", &tree, &[&parent]).unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let selected = git_engine::get_diff_path_with_checkpoint(
        temp.path().to_str().unwrap(),
        &target,
        DIRECTORY_IDENTITY,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].status, shared_types::DiffFileStatus::Renamed);
    assert_eq!(selected[0].old_path.as_deref(), Some(OLD_IDENTITY));
    assert_eq!(selected[0].new_path.as_deref(), Some(NEW_IDENTITY));
}
