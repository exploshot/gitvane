use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{Oid, Repository, Signature};
use shared_types::{DiffFileStatus, DiffLineOrigin, DiffTarget};

const OLD_PATH: &str = "a.txt";
const NEW_PATH: &str = "a_renamed.txt";
const ORIGINAL: &str = "line1\nline2\nline3\nextra line\n";
const EDITED: &str = "line1\nline2\nline3\nextra line\nfeature line\n";
const UNRELATED_ADDED_BODY: &str = "unrelated selected addition\n";
const EXPECTED_RENAME_FILES: usize = 1;
const EXPECTED_UNDETECTED_FILES: usize = 2;
const EXPECTED_CHANGED_FILES_WITH_SIBLING: usize = 2;
const EXPECTED_ADDITIONS: usize = 1;
const OTHER_PATH: &str = "z_other.txt";
const OTHER_ORIGINAL: &str = "before\n";
const OTHER_EDITED: &str = "after\n";
const SCOPED_PATH: &str = "selected.txt";
const CORRUPT_OLD_PATH: &str = "rename-source.txt";
const CORRUPT_NEW_PATH: &str = "rename-destination.txt";
const CORRUPT_BODY: &str = "rename candidate body\nwith another line\n";
const CORRUPT_EDITED_BODY: &str = "rename candidate body\nwith another line\nand an edit\n";
const OBJECT_DIRECTORY: &str = "objects";
const OBJECT_PREFIX_HEX_LEN: usize = 2;
const SCOPED_ADDED_PATH: &str = "selected-added.txt";
const SCOPED_DELETED_PATH: &str = "selected-deleted.txt";
const SECOND_SCOPED_ADDED_PATH: &str = "second-selected-added.txt";
const UNRELATED_UNREADABLE_PATH: &str = "unrelated-unreadable.txt";

fn stage(repo: &Repository, path: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

fn commit(repo: &Repository, parent: Option<Oid>) -> Oid {
    let mut index = repo.index().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Diff rename test", "rename@example.invalid").unwrap();
    let parent_commit = parent.map(|oid| repo.find_commit(oid).unwrap());
    let parents: Vec<_> = parent_commit.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parents).unwrap()
}

fn rename(repo: &Repository, path: &Path) {
    std::fs::rename(path.join(OLD_PATH), path.join(NEW_PATH)).unwrap();
    std::fs::write(path.join(NEW_PATH), EDITED).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(OLD_PATH)).unwrap();
    index.add_path(Path::new(NEW_PATH)).unwrap();
    index.write().unwrap();
}

fn rename_without_edit(repo: &Repository, path: &Path) {
    std::fs::rename(path.join(OLD_PATH), path.join(NEW_PATH)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(OLD_PATH)).unwrap();
    index.add_path(Path::new(NEW_PATH)).unwrap();
    index.write().unwrap();
}

fn assert_rename(files: &[shared_types::DiffFile]) {
    assert_eq!(files.len(), EXPECTED_RENAME_FILES);
    let file = &files[0];
    assert_eq!(file.status, DiffFileStatus::Renamed);
    assert_eq!(file.old_path.as_deref(), Some(OLD_PATH));
    assert_eq!(file.new_path.as_deref(), Some(NEW_PATH));
    let lines: Vec<_> = file.hunks.iter().flat_map(|hunk| &hunk.lines).collect();
    assert!(lines.len() >= EXPECTED_ADDITIONS);
    assert_eq!(
        lines.iter().filter(|line| line.origin == DiffLineOrigin::Addition).count(),
        EXPECTED_ADDITIONS
    );
    assert_eq!(lines.iter().filter(|line| line.origin == DiffLineOrigin::Deletion).count(), 0);
}

fn assert_selected_rename(path: &str, target: &DiffTarget) {
    let listed = git_engine::list_diff_files(path, target).unwrap();
    assert_eq!(listed.len(), EXPECTED_CHANGED_FILES_WITH_SIBLING);
    for selected in [OLD_PATH, NEW_PATH] {
        let files =
            git_engine::get_diff_path_with_checkpoint(path, target, selected, &|| Ok(())).unwrap();
        assert_rename(&files);
        let file = git_engine::get_diff_file(path, target, selected).unwrap();
        assert_rename(&[file]);
        let stats = git_engine::get_diff_file_stats(path, target, &[selected.to_string()]).unwrap();
        assert_eq!(stats.len(), EXPECTED_RENAME_FILES);
        assert!(matches!(
            stats.as_slice(),
            [shared_types::DiffFileStats::Ready {
                path,
                additions: 1,
                deletions: 0,
                ..
            }] if path == selected
        ));
    }
}

#[test]
fn selected_rename_matches_both_paths_after_similarity_detection() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    std::fs::write(temp.path().join(OTHER_PATH), OTHER_ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    stage(&repo, OTHER_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    std::fs::write(temp.path().join(OTHER_PATH), OTHER_EDITED).unwrap();
    let path = temp.path().to_str().unwrap();
    assert_selected_rename(path, &DiffTarget::TreeToWorkdir { sha: old.to_string() });
    stage(&repo, OTHER_PATH);
    assert_selected_rename(path, &DiffTarget::IndexToHead);
    let new = commit(&repo, Some(old));
    assert_selected_rename(
        path,
        &DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() },
    );
}

#[test]
fn selected_modified_file_does_not_read_unrelated_rename_candidate() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(SCOPED_PATH), ORIGINAL).unwrap();
    std::fs::write(temp.path().join(CORRUPT_OLD_PATH), CORRUPT_BODY).unwrap();
    stage(&repo, SCOPED_PATH);
    stage(&repo, CORRUPT_OLD_PATH);
    let old = commit(&repo, None);
    std::fs::write(temp.path().join(SCOPED_PATH), EDITED).unwrap();
    std::fs::rename(temp.path().join(CORRUPT_OLD_PATH), temp.path().join(CORRUPT_NEW_PATH))
        .unwrap();
    std::fs::write(temp.path().join(CORRUPT_NEW_PATH), CORRUPT_EDITED_BODY).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(CORRUPT_OLD_PATH)).unwrap();
    index.add_path(Path::new(CORRUPT_NEW_PATH)).unwrap();
    index.add_path(Path::new(SCOPED_PATH)).unwrap();
    let missing_oid = index.get_path(Path::new(CORRUPT_NEW_PATH), 0).unwrap().id;
    index.write().unwrap();
    let new = commit(&repo, Some(old));
    let object_id = missing_oid.to_string();
    let object_path = repo
        .path()
        .join(OBJECT_DIRECTORY)
        .join(&object_id[..OBJECT_PREFIX_HEX_LEN])
        .join(&object_id[OBJECT_PREFIX_HEX_LEN..]);
    std::fs::remove_file(object_path).unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let repo_path = temp.path().to_str().unwrap();
    assert!(git_engine::get_diff(repo_path, &target).is_err());
    let selected =
        git_engine::get_diff_path_with_checkpoint(repo_path, &target, SCOPED_PATH, &|| Ok(()))
            .unwrap();
    assert_eq!(selected.len(), EXPECTED_RENAME_FILES);
    assert_eq!(selected[0].new_path.as_deref(), Some(SCOPED_PATH));
    let file = git_engine::get_diff_file(repo_path, &target, SCOPED_PATH).unwrap();
    assert_eq!(file.new_path.as_deref(), Some(SCOPED_PATH));
}

#[test]
fn selected_addition_and_deletion_reuse_rename_lookup_for_the_same_tree_pair() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(SCOPED_DELETED_PATH), ORIGINAL).unwrap();
    std::fs::write(temp.path().join(CORRUPT_OLD_PATH), CORRUPT_BODY).unwrap();
    stage(&repo, SCOPED_DELETED_PATH);
    stage(&repo, CORRUPT_OLD_PATH);
    let old = commit(&repo, None);
    std::fs::remove_file(temp.path().join(SCOPED_DELETED_PATH)).unwrap();
    std::fs::write(temp.path().join(SCOPED_ADDED_PATH), UNRELATED_ADDED_BODY).unwrap();
    std::fs::rename(temp.path().join(CORRUPT_OLD_PATH), temp.path().join(CORRUPT_NEW_PATH))
        .unwrap();
    std::fs::write(temp.path().join(CORRUPT_NEW_PATH), CORRUPT_EDITED_BODY).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(SCOPED_DELETED_PATH)).unwrap();
    index.remove_path(Path::new(CORRUPT_OLD_PATH)).unwrap();
    index.add_path(Path::new(SCOPED_ADDED_PATH)).unwrap();
    index.add_path(Path::new(CORRUPT_NEW_PATH)).unwrap();
    let missing_oid = index.get_path(Path::new(CORRUPT_NEW_PATH), 0).unwrap().id;
    index.write().unwrap();
    let new = commit(&repo, Some(old));
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let repo_path = temp.path().to_str().unwrap();
    let first = git_engine::get_diff_file(repo_path, &target, SCOPED_ADDED_PATH).unwrap();
    assert_eq!(first.status, DiffFileStatus::Added);
    let object_id = missing_oid.to_string();
    let object_path = repo
        .path()
        .join(OBJECT_DIRECTORY)
        .join(&object_id[..OBJECT_PREFIX_HEX_LEN])
        .join(&object_id[OBJECT_PREFIX_HEX_LEN..]);
    std::fs::remove_file(object_path).unwrap();
    assert!(git_engine::get_diff(repo_path, &target).is_err());
    let added = git_engine::get_diff_file(repo_path, &target, SCOPED_ADDED_PATH).unwrap();
    let deleted = git_engine::get_diff_file(repo_path, &target, SCOPED_DELETED_PATH).unwrap();
    assert_eq!(added.status, DiffFileStatus::Added);
    assert_eq!(deleted.status, DiffFileStatus::Deleted);
}

#[cfg(unix)]
#[test]
fn selected_tree_to_workdir_addition_does_not_read_unrelated_file_content() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let head = commit(&repo, None);
    std::fs::write(temp.path().join(SCOPED_ADDED_PATH), EDITED).unwrap();
    stage(&repo, SCOPED_ADDED_PATH);
    std::fs::write(temp.path().join(SECOND_SCOPED_ADDED_PATH), EDITED).unwrap();
    stage(&repo, SECOND_SCOPED_ADDED_PATH);
    let unrelated = temp.path().join(UNRELATED_UNREADABLE_PATH);
    std::fs::write(&unrelated, CORRUPT_BODY).unwrap();
    std::fs::set_permissions(&unrelated, std::fs::Permissions::from_mode(0o000)).unwrap();
    let path = temp.path().to_str().unwrap();
    let target = DiffTarget::TreeToWorkdir { sha: head.to_string() };
    for selected_path in [SCOPED_ADDED_PATH, SECOND_SCOPED_ADDED_PATH] {
        let selected = git_engine::get_diff_file(path, &target, selected_path).unwrap();
        assert_eq!(selected.status, DiffFileStatus::Added);
        assert_eq!(selected.new_path.as_deref(), Some(selected_path));
    }
    std::fs::set_permissions(&unrelated, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn range_rename_flows_through_full_list_and_stats() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let new = commit(&repo, Some(old));
    let path = temp.path().to_str().unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };

    let files = git_engine::get_diff(path, &target).unwrap();
    assert_rename(&files);
    let listed = git_engine::list_diff_files(path, &target).unwrap();
    assert_eq!(listed.len(), EXPECTED_RENAME_FILES);
    assert_eq!(listed[0].status, DiffFileStatus::Renamed);
    assert_eq!(listed[0].old_path.as_deref(), Some(OLD_PATH));
    assert_eq!(listed[0].new_path.as_deref(), Some(NEW_PATH));
    let stats = git_engine::get_diff_file_stats(path, &target, &[]).unwrap();
    assert_eq!(stats.len(), EXPECTED_RENAME_FILES);
    assert!(matches!(
        stats[0],
        shared_types::DiffFileStats::Ready { additions: 1, deletions: 0, .. }
    ));
}

#[test]
fn pure_range_rename_has_no_content_hunks() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename_without_edit(&repo, temp.path());
    let new = commit(&repo, Some(old));
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let files = git_engine::get_diff(temp.path().to_str().unwrap(), &target).unwrap();

    assert_eq!(files.len(), EXPECTED_RENAME_FILES);
    assert_eq!(files[0].status, DiffFileStatus::Renamed);
    assert_eq!(files[0].old_path.as_deref(), Some(OLD_PATH));
    assert_eq!(files[0].new_path.as_deref(), Some(NEW_PATH));
    assert!(files[0].hunks.is_empty());
    let path = temp.path().to_str().unwrap();
    for selected in [OLD_PATH, NEW_PATH] {
        let file = git_engine::get_diff_file(path, &target, selected).unwrap();
        assert_eq!(file.status, DiffFileStatus::Renamed);
        assert!(file.hunks.is_empty());
        let stats =
            git_engine::get_diff_file_stats(path, &target, &[selected.to_string()]).unwrap();
        assert_eq!(stats.len(), EXPECTED_RENAME_FILES);
        assert!(matches!(
            stats.as_slice(),
            [shared_types::DiffFileStats::Ready { additions: 0, deletions: 0, .. }]
        ));
    }
}

#[test]
fn staged_and_workdir_rename_use_the_same_detection() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let path = temp.path().to_str().unwrap();

    assert_rename(&git_engine::get_diff(path, &DiffTarget::IndexToHead).unwrap());
    assert_rename(
        &git_engine::get_diff(path, &DiffTarget::TreeToWorkdir { sha: old.to_string() }).unwrap(),
    );
}

#[test]
fn rename_detection_honors_diff_renames_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let new = commit(&repo, Some(old));
    repo.config().unwrap().set_bool("diff.renames", false).unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let files = git_engine::get_diff(temp.path().to_str().unwrap(), &target).unwrap();

    assert_eq!(files.len(), EXPECTED_UNDETECTED_FILES);
    assert_eq!(files.iter().filter(|file| file.status == DiffFileStatus::Added).count(), 1);
    assert_eq!(files.iter().filter(|file| file.status == DiffFileStatus::Deleted).count(), 1);
    let old_file =
        git_engine::get_diff_file(temp.path().to_str().unwrap(), &target, OLD_PATH).unwrap();
    let new_file =
        git_engine::get_diff_file(temp.path().to_str().unwrap(), &target, NEW_PATH).unwrap();
    assert_eq!(old_file.status, DiffFileStatus::Deleted);
    assert_eq!(new_file.status, DiffFileStatus::Added);
}

#[test]
fn path_selection_includes_file_and_new_descendant_in_a_range() {
    const DIRECTORY_FILE: &str = "dir";
    const CHILD: &str = "dir/child";

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(DIRECTORY_FILE), "old content\n").unwrap();
    stage(&repo, DIRECTORY_FILE);
    let old = commit(&repo, None);
    std::fs::remove_file(temp.path().join(DIRECTORY_FILE)).unwrap();
    std::fs::create_dir(temp.path().join(DIRECTORY_FILE)).unwrap();
    std::fs::write(temp.path().join(CHILD), "different child content\n").unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(DIRECTORY_FILE)).unwrap();
    index.add_path(Path::new(CHILD)).unwrap();
    index.write().unwrap();
    let new = commit(&repo, Some(old));
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let files = git_engine::get_diff_path_with_checkpoint(
        temp.path().to_str().unwrap(),
        &target,
        DIRECTORY_FILE,
        &|| Ok(()),
    )
    .unwrap();

    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|file| {
        file.status == DiffFileStatus::Deleted && file.old_path.as_deref() == Some(DIRECTORY_FILE)
    }));
    assert!(files.iter().any(|file| {
        file.status == DiffFileStatus::Added && file.new_path.as_deref() == Some(CHILD)
    }));
}

#[test]
fn directory_selection_preserves_rename_with_non_utf8_filename() {
    const OLD_DIRECTORY: &str = "old";
    const OLD_DIRECTORY_SELECTION: &str = "old/";
    const NEW_DIRECTORY: &str = "new";
    const RAW_NAME: &[u8] = b"non-utf8-\xff.txt";

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::create_dir(temp.path().join(OLD_DIRECTORY)).unwrap();
    let old_path = Path::new(OLD_DIRECTORY).join(std::ffi::OsStr::from_bytes(RAW_NAME));
    std::fs::write(temp.path().join(&old_path), ORIGINAL).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(&old_path).unwrap();
    index.write().unwrap();
    let old = commit(&repo, None);

    std::fs::create_dir(temp.path().join(NEW_DIRECTORY)).unwrap();
    let new_path = Path::new(NEW_DIRECTORY).join(std::ffi::OsStr::from_bytes(RAW_NAME));
    std::fs::rename(temp.path().join(&old_path), temp.path().join(&new_path)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(&old_path).unwrap();
    index.add_path(&new_path).unwrap();
    index.write().unwrap();
    let new = commit(&repo, Some(old));
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let files = git_engine::get_diff_path_with_checkpoint(
        temp.path().to_str().unwrap(),
        &target,
        OLD_DIRECTORY_SELECTION,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(files.len(), EXPECTED_RENAME_FILES);
    assert_eq!(files[0].status, DiffFileStatus::Renamed);
}

#[test]
fn cached_renames_keep_unrelated_missing_blob_out_of_selected_diff() {
    const SELECTED: &str = "selected.txt";
    const VANISHED: &str = "vanished.txt";
    const RENAMED: &str = "renamed.txt";
    const INDEX_STAGE: i32 = 0;
    const EXPECTED_CACHED_DIFF_FILES: usize = 2;

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(VANISHED), ORIGINAL).unwrap();
    stage(&repo, VANISHED);
    let old = commit(&repo, None);
    let blob = repo.index().unwrap().get_path(Path::new(VANISHED), INDEX_STAGE).unwrap().id;
    std::fs::rename(temp.path().join(VANISHED), temp.path().join(RENAMED)).unwrap();
    std::fs::write(temp.path().join(RENAMED), EDITED).unwrap();
    std::fs::write(temp.path().join(SELECTED), OTHER_ORIGINAL).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(VANISHED)).unwrap();
    index.add_path(Path::new(RENAMED)).unwrap();
    index.add_path(Path::new(SELECTED)).unwrap();
    index.write().unwrap();
    let new = commit(&repo, Some(old));
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let repo_path = temp.path().to_str().unwrap();
    let listed = git_engine::list_diff_files(repo_path, &target).unwrap();
    assert_eq!(listed.len(), EXPECTED_CACHED_DIFF_FILES);
    assert_eq!(
        listed.iter().filter(|file| file.status == DiffFileStatus::Renamed).count(),
        EXPECTED_RENAME_FILES
    );
    let seeded =
        git_engine::get_diff_path_with_checkpoint(repo_path, &target, SELECTED, &|| Ok(()))
            .unwrap();
    assert_eq!(seeded.len(), EXPECTED_RENAME_FILES);
    let object_id = blob.to_string();
    let object = repo
        .path()
        .join(OBJECT_DIRECTORY)
        .join(&object_id[..OBJECT_PREFIX_HEX_LEN])
        .join(&object_id[OBJECT_PREFIX_HEX_LEN..]);
    assert!(object.exists());
    std::fs::remove_file(object).unwrap();
    let selected =
        git_engine::get_diff_path_with_checkpoint(repo_path, &target, SELECTED, &|| Ok(()))
            .unwrap();
    assert_eq!(selected.len(), EXPECTED_RENAME_FILES);
    assert_eq!(selected[0].new_path.as_deref(), Some(SELECTED));
}

#[test]
fn uncached_rename_lookup_reports_unrelated_missing_blob() {
    const SELECTED: &str = "selected-addition.txt";
    const VANISHED: &str = "unrelated-source.txt";
    const RENAMED: &str = "unrelated-destination.txt";

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(VANISHED), ORIGINAL).unwrap();
    stage(&repo, VANISHED);
    let old = commit(&repo, None);
    let blob = repo.index().unwrap().get_path(Path::new(VANISHED), 0).unwrap().id;
    std::fs::rename(temp.path().join(VANISHED), temp.path().join(RENAMED)).unwrap();
    std::fs::write(temp.path().join(SELECTED), OTHER_ORIGINAL).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(VANISHED)).unwrap();
    index.add_path(Path::new(RENAMED)).unwrap();
    index.add_path(Path::new(SELECTED)).unwrap();
    index.write().unwrap();
    let new = commit(&repo, Some(old));
    let object = repo
        .path()
        .join(OBJECT_DIRECTORY)
        .join(&blob.to_string()[..OBJECT_PREFIX_HEX_LEN])
        .join(&blob.to_string()[OBJECT_PREFIX_HEX_LEN..]);
    assert!(object.exists());
    std::fs::remove_file(object).unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    assert!(matches!(
        git_engine::get_diff_file(temp.path().to_str().unwrap(), &target, SELECTED),
        Err(shared_errors::Error::Git { operation: "diff_find_similar", .. })
    ));
}

#[test]
fn selected_rename_reports_similarity_failure_instead_of_showing_an_addition() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    std::fs::write(temp.path().join(CORRUPT_OLD_PATH), CORRUPT_BODY).unwrap();
    stage(&repo, OLD_PATH);
    stage(&repo, CORRUPT_OLD_PATH);
    let old = commit(&repo, None);
    rename_without_edit(&repo, temp.path());
    std::fs::rename(temp.path().join(CORRUPT_OLD_PATH), temp.path().join(CORRUPT_NEW_PATH))
        .unwrap();
    std::fs::write(temp.path().join(CORRUPT_NEW_PATH), CORRUPT_EDITED_BODY).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(CORRUPT_OLD_PATH)).unwrap();
    index.add_path(Path::new(CORRUPT_NEW_PATH)).unwrap();
    let missing_oid = index.get_path(Path::new(CORRUPT_NEW_PATH), 0).unwrap().id;
    index.write().unwrap();
    let new = commit(&repo, Some(old));
    let object_id = missing_oid.to_string();
    let object_path = repo
        .path()
        .join(OBJECT_DIRECTORY)
        .join(&object_id[..OBJECT_PREFIX_HEX_LEN])
        .join(&object_id[OBJECT_PREFIX_HEX_LEN..]);
    std::fs::remove_file(object_path).unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let result = git_engine::get_diff_file(temp.path().to_str().unwrap(), &target, NEW_PATH);
    assert!(matches!(
        result,
        Err(shared_errors::Error::Git { operation: "diff_find_similar", .. })
    ));
}

#[test]
fn selected_rename_reports_missing_similarity_object() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    let missing = repo.index().unwrap().get_path(Path::new(OLD_PATH), 0).unwrap().id;
    rename(&repo, temp.path());
    let new = commit(&repo, Some(old));
    let object_id = missing.to_string();
    let object_path = repo
        .path()
        .join(OBJECT_DIRECTORY)
        .join(&object_id[..OBJECT_PREFIX_HEX_LEN])
        .join(&object_id[OBJECT_PREFIX_HEX_LEN..]);
    std::fs::remove_file(object_path).unwrap();
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let result = git_engine::get_diff_file(temp.path().to_str().unwrap(), &target, NEW_PATH);
    assert!(matches!(
        result,
        Err(shared_errors::Error::Git { operation: "diff_find_similar", .. })
    ));
}
