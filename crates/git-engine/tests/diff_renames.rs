use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use git2::{Oid, Repository, Signature};
use shared_types::{DiffFileStatus, DiffLineOrigin, DiffTarget};

const OLD_PATH: &str = "a.txt";
const NEW_PATH: &str = "a_renamed.txt";
const ORIGINAL: &str = "line1\nline2\nline3\nextra line\n";
const EDITED: &str = "line1\nline2\nline3\nextra line\nfeature line\n";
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
        assert_eq!(files.len(), EXPECTED_RENAME_FILES);
        if matches!(target, DiffTarget::TreeToWorkdir { .. }) {
            assert_rename(&files);
        } else {
            assert_eq!(
                files[0].status,
                if selected == OLD_PATH { DiffFileStatus::Deleted } else { DiffFileStatus::Added }
            );
        }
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
fn selected_paths_match_path_limited_git_diff_while_full_files_detect_renames() {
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
