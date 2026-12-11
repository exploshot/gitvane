use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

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
const SECOND_OLD_PATH: &str = "other_old.txt";
const SECOND_NEW_PATH: &str = "other_new.txt";
const SECOND_ORIGINAL: &str = "another1\nanother2\nanother3\nother line\n";
const SECOND_EDITED: &str = "another1\nanother2\nanother3\nother line\nmore text\n";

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
const RENAME_CANDIDATE_LIMIT: usize = 64;
const RENAME_DECOY_COUNT: usize = RENAME_CANDIDATE_LIMIT + 1;

#[test]
fn selected_staged_rename_ranks_same_name_beyond_candidate_limit() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::create_dir_all(temp.path().join("a")).unwrap();
    std::fs::create_dir_all(temp.path().join("z")).unwrap();
    std::fs::create_dir_all(temp.path().join("new")).unwrap();
    let old_path = "z/target.txt";
    let new_path = "new/target.txt";
    for number in 0..RENAME_DECOY_COUNT {
        let path = format!("a/decoy-{number:03}.bin");
        std::fs::write(temp.path().join(&path), format!("decoy body {number}\n")).unwrap();
        stage(&repo, &path);
    }
    std::fs::write(temp.path().join(old_path), ORIGINAL).unwrap();
    stage(&repo, old_path);
    commit(&repo, None);
    let mut index = repo.index().unwrap();
    for number in 0..RENAME_DECOY_COUNT {
        index.remove_path(Path::new(&format!("a/decoy-{number:03}.bin"))).unwrap();
    }
    index.remove_path(Path::new(old_path)).unwrap();
    std::fs::write(temp.path().join(new_path), EDITED).unwrap();
    index.add_path(Path::new(new_path)).unwrap();
    index.write().unwrap();
    let mut options = git2::StatusOptions::new();
    let statuses = repo.statuses(Some(&mut options)).unwrap();
    let deleted: Vec<_> = statuses
        .iter()
        .filter(|entry| entry.status().contains(git2::Status::INDEX_DELETED))
        .map(|entry| entry.path().unwrap().to_owned())
        .collect();
    assert!(deleted.len() > RENAME_CANDIDATE_LIMIT);
    assert!(deleted.iter().position(|path| path == old_path).unwrap() >= RENAME_CANDIDATE_LIMIT);
    let selected = git_engine::get_diff_file(
        temp.path().to_str().unwrap(),
        &DiffTarget::IndexToHead,
        new_path,
    )
    .unwrap();
    assert_eq!(selected.status, DiffFileStatus::Renamed);
    assert_eq!(selected.old_path.as_deref(), Some(old_path));
    assert_eq!(selected.new_path.as_deref(), Some(new_path));
}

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
fn selected_staged_rename_retains_edited_hunk_from_either_path() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let path = temp.path().to_str().unwrap();
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };

    for selected in [OLD_PATH, NEW_PATH] {
        let files =
            git_engine::get_diff_path_with_checkpoint(path, &target, selected, &|| Ok(())).unwrap();
        assert_rename(&files);
    }
}

#[test]
fn first_selected_workdir_rename_crosses_directories() {
    const SOURCE: &str = "src/a.txt";
    const DESTINATION: &str = "docs/a.txt";

    for selected in [SOURCE, DESTINATION] {
        let temp = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp.path()).unwrap();
        std::fs::create_dir(temp.path().join("src")).unwrap();
        std::fs::create_dir(temp.path().join("docs")).unwrap();
        std::fs::write(temp.path().join(SOURCE), ORIGINAL).unwrap();
        stage(&repo, SOURCE);
        let old = commit(&repo, None);
        std::fs::rename(temp.path().join(SOURCE), temp.path().join(DESTINATION)).unwrap();
        std::fs::write(temp.path().join(DESTINATION), EDITED).unwrap();
        let mut index = repo.index().unwrap();
        index.remove_path(Path::new(SOURCE)).unwrap();
        index.add_path(Path::new(DESTINATION)).unwrap();
        index.write().unwrap();
        let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
        let path = temp.path().to_str().unwrap();
        let file = git_engine::get_diff_file(path, &target, selected).unwrap();
        assert_eq!(file.status, DiffFileStatus::Renamed);
        assert_eq!(file.old_path.as_deref(), Some(SOURCE));
        assert_eq!(file.new_path.as_deref(), Some(DESTINATION));
    }
}

#[test]
fn selected_deletion_becomes_cross_directory_rename_after_partner_appears() {
    const SOURCE: &str = "src/source.txt";
    const DESTINATION: &str = "docs/source.txt";

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::create_dir(temp.path().join("src")).unwrap();
    std::fs::write(temp.path().join(SOURCE), ORIGINAL).unwrap();
    stage(&repo, SOURCE);
    let old = commit(&repo, None);
    std::fs::remove_file(temp.path().join(SOURCE)).unwrap();
    std::fs::create_dir(temp.path().join("docs")).unwrap();
    std::fs::write(temp.path().join(DESTINATION), OTHER_ORIGINAL).unwrap();
    stage(&repo, DESTINATION);
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
    let path = temp.path().to_str().unwrap();
    let first = git_engine::get_diff_file(path, &target, SOURCE).unwrap();
    assert_eq!(first.status, DiffFileStatus::Deleted);

    std::fs::write(temp.path().join(DESTINATION), ORIGINAL).unwrap();
    let second = git_engine::get_diff_file(path, &target, SOURCE).unwrap();
    assert_eq!(second.status, DiffFileStatus::Renamed);
    assert_eq!(second.new_path.as_deref(), Some(DESTINATION));
}

#[test]
fn staged_outside_symlink_can_be_listed_and_opened() {
    use std::os::unix::fs::symlink;

    const LINK: &str = "external-link";

    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    symlink(outside.path(), temp.path().join(LINK)).unwrap();
    stage(&repo, LINK);
    let path = temp.path().to_str().unwrap();
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
    let listed = git_engine::list_diff_files(path, &target).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, DiffFileStatus::Added);
    let file = git_engine::get_diff_file(path, &target, LINK).unwrap();
    assert_eq!(file.status, DiffFileStatus::Added);
    assert_eq!(file.new_path.as_deref(), Some(LINK));
}

#[test]
fn cached_selected_rename_ignores_unrelated_worktree_socket() {
    use std::os::unix::net::UnixListener;

    const SOCKET: &str = "unrelated.socket";

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
    let path = temp.path().to_str().unwrap();
    let first = git_engine::get_diff_file(path, &target, OLD_PATH).unwrap();
    assert_eq!(first.status, DiffFileStatus::Renamed);
    let _socket = UnixListener::bind(temp.path().join(SOCKET)).unwrap();
    let second = git_engine::get_diff_file(path, &target, OLD_PATH).unwrap();
    assert_eq!(second.status, DiffFileStatus::Renamed);
    assert_eq!(second.new_path.as_deref(), Some(NEW_PATH));
}

#[test]
fn selected_added_rename_does_not_open_unrelated_subtree() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    std::fs::create_dir(temp.path().join("unrelated")).unwrap();
    std::fs::write(temp.path().join("unrelated/file.txt"), OTHER_ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    stage(&repo, "unrelated/file.txt");
    let old = commit(&repo, None);
    let tree = repo.find_commit(old).unwrap().tree().unwrap();
    let unrelated = tree.get_name("unrelated").unwrap().id().to_string();
    rename(&repo, temp.path());
    let object_path = temp.path().join(".git/objects").join(&unrelated[..2]).join(&unrelated[2..]);
    std::fs::remove_file(object_path).unwrap();

    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
    let selected =
        git_engine::get_diff_file(temp.path().to_str().unwrap(), &target, NEW_PATH).unwrap();
    assert_rename(&[selected]);
}

#[test]
fn selected_deleted_rename_checks_only_its_directory() {
    const UNRELATED_FILES: usize = 64;
    const MAX_CHECKPOINTS: usize = 20;

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    std::fs::create_dir(temp.path().join("unrelated")).unwrap();
    for number in 0..UNRELATED_FILES {
        let path = format!("unrelated/{number}.txt");
        std::fs::write(temp.path().join(&path), OTHER_ORIGINAL).unwrap();
        stage(&repo, &path);
    }
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let checkpoints = AtomicUsize::new(0);
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
    let selected = git_engine::get_diff_path_with_checkpoint(
        temp.path().to_str().unwrap(),
        &target,
        OLD_PATH,
        &|| {
            let count = checkpoints.fetch_add(1, Ordering::Relaxed) + 1;
            assert!(count <= MAX_CHECKPOINTS);
            Ok(())
        },
    )
    .unwrap();
    assert_rename(&selected);
}

#[test]
fn cached_workdir_rename_is_refreshed_after_partner_changes() {
    const REPLACEMENT_PATH: &str = "a_replacement.txt";
    const REPLACEMENT_EDIT: &str = "line1\nline2\nline3\nextra line\nreplacement line\n";

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
    let repo_path = temp.path().to_str().unwrap();
    let listed = git_engine::list_diff_files(repo_path, &target).unwrap();
    assert_eq!(listed.len(), EXPECTED_RENAME_FILES);
    std::fs::rename(temp.path().join(NEW_PATH), temp.path().join(REPLACEMENT_PATH)).unwrap();
    std::fs::write(temp.path().join(REPLACEMENT_PATH), REPLACEMENT_EDIT).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(NEW_PATH)).unwrap();
    index.add_path(Path::new(REPLACEMENT_PATH)).unwrap();
    index.write().unwrap();

    let selected = git_engine::get_diff_file(repo_path, &target, OLD_PATH).unwrap();
    assert_eq!(selected.status, DiffFileStatus::Renamed);
    assert_eq!(selected.old_path.as_deref(), Some(OLD_PATH));
    assert_eq!(selected.new_path.as_deref(), Some(REPLACEMENT_PATH));
    let additions = selected
        .hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .filter(|line| line.origin == DiffLineOrigin::Addition)
        .count();
    assert_eq!(additions, EXPECTED_ADDITIONS);
}

#[test]
fn selected_workdir_rename_does_not_read_unrelated_blob_after_listing() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    std::fs::write(temp.path().join(SECOND_OLD_PATH), SECOND_ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    stage(&repo, SECOND_OLD_PATH);
    let unrelated_blob = repo.index().unwrap().get_path(Path::new(SECOND_OLD_PATH), 0).unwrap().id;
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    std::fs::rename(temp.path().join(SECOND_OLD_PATH), temp.path().join(SECOND_NEW_PATH)).unwrap();
    std::fs::write(temp.path().join(SECOND_NEW_PATH), SECOND_EDITED).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(SECOND_OLD_PATH)).unwrap();
    index.add_path(Path::new(SECOND_NEW_PATH)).unwrap();
    index.write().unwrap();
    let path = temp.path().to_str().unwrap();
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
    let listed = git_engine::list_diff_files(path, &target).unwrap();
    assert_eq!(listed.len(), 2);
    let object_id = unrelated_blob.to_string();
    let object_path = temp.path().join(".git/objects").join(&object_id[..2]).join(&object_id[2..]);
    std::fs::remove_file(object_path).unwrap();

    let selected = git_engine::get_diff_file(path, &target, OLD_PATH).unwrap();
    assert_rename(&[selected]);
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
fn selected_workdir_rename_retains_edited_hunk_without_listing_first() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    let path = temp.path().to_str().unwrap();
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };

    for selected in [OLD_PATH, NEW_PATH] {
        let files =
            git_engine::get_diff_path_with_checkpoint(path, &target, selected, &|| Ok(())).unwrap();
        assert_rename(&files);
    }
}

#[test]
fn selected_unstaged_rename_retains_edited_hunk_from_either_path() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    commit(&repo, None);
    std::fs::rename(temp.path().join(OLD_PATH), temp.path().join(NEW_PATH)).unwrap();
    std::fs::write(temp.path().join(NEW_PATH), EDITED).unwrap();
    let path = temp.path().to_str().unwrap();

    assert_rename(&git_engine::get_diff(path, &DiffTarget::WorkdirToIndex).unwrap());
    for selected in [OLD_PATH, NEW_PATH] {
        let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, selected).unwrap();
        assert_rename(&[file]);
    }

    repo.config().unwrap().set_bool("diff.renames", false).unwrap();
    let old_file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, OLD_PATH).unwrap();
    let new_file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, NEW_PATH).unwrap();
    assert_eq!(old_file.status, DiffFileStatus::Deleted);
    assert_eq!(new_file.status, DiffFileStatus::Added);
}

#[test]
fn tree_rename_detection_ignores_diff_renames_disabled_while_live_diff_honors_it() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    stage(&repo, OLD_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    repo.config().unwrap().set_bool("diff.renames", false).unwrap();
    let path = temp.path().to_str().unwrap();
    let live = git_engine::get_diff(path, &DiffTarget::IndexToHead).unwrap();
    assert_eq!(live.len(), EXPECTED_UNDETECTED_FILES);
    assert!(live.iter().any(|file| file.status == DiffFileStatus::Added));
    assert!(live.iter().any(|file| file.status == DiffFileStatus::Deleted));
    let new = commit(&repo, Some(old));
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let files = git_engine::get_diff(path, &target).unwrap();
    assert_rename(&files);
    let old_file = git_engine::get_diff_file(path, &target, OLD_PATH).unwrap();
    let new_file = git_engine::get_diff_file(path, &target, NEW_PATH).unwrap();
    assert_rename(&[old_file]);
    assert_rename(&[new_file]);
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

#[test]
fn summary_reports_rename_score_below_hundred_and_typechange() {
    use std::os::unix::fs::symlink;

    const TYPE_CHANGED_PATH: &str = "became-link.txt";
    const TYPE_CHANGED_BODY: &str = "regular file\n";
    const EXPECTED_SUMMARIES: usize = 2;

    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), ORIGINAL).unwrap();
    std::fs::write(temp.path().join(TYPE_CHANGED_PATH), TYPE_CHANGED_BODY).unwrap();
    stage(&repo, OLD_PATH);
    stage(&repo, TYPE_CHANGED_PATH);
    let old = commit(&repo, None);
    rename(&repo, temp.path());
    std::fs::remove_file(temp.path().join(TYPE_CHANGED_PATH)).unwrap();
    symlink(OLD_PATH, temp.path().join(TYPE_CHANGED_PATH)).unwrap();
    stage(&repo, TYPE_CHANGED_PATH);
    let path = temp.path().to_str().unwrap();
    let target = DiffTarget::TreeToWorkdir { sha: old.to_string() };
    let listed = git_engine::list_diff_files(path, &target).unwrap();
    assert_eq!(listed.len(), EXPECTED_SUMMARIES);
    let renamed = listed.iter().find(|file| file.status == DiffFileStatus::Renamed).unwrap();
    assert!(renamed.similarity.is_some_and(|score| score > 0 && score < 100));
    let changed = listed.iter().find(|file| file.status == DiffFileStatus::TypeChanged).unwrap();
    assert_eq!(changed.similarity, None);
}
