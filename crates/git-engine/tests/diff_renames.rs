use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{Oid, Repository, Signature};
use shared_types::{DiffFileStatus, DiffLineOrigin, DiffTarget};
use test_support::stage;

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
const CORRUPT_OLD_PATH: &str = "rename-source.txt";
const CORRUPT_NEW_PATH: &str = "rename-destination.txt";
const CORRUPT_BODY: &str = "rename candidate body\nwith another line\n";
const CORRUPT_EDITED_BODY: &str = "rename candidate body\nwith another line\nand an edit\n";
const OBJECT_DIRECTORY: &str = "objects";
const OBJECT_PREFIX_HEX_LEN: usize = 2;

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
        let files = git_engine::get_diff_path_whitespace_with_checkpoint(
            path,
            target,
            selected,
            false,
            &|| Ok(()),
        )
        .unwrap();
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
    let files = git_engine::get_diff_path_whitespace_with_checkpoint(
        temp.path().to_str().unwrap(),
        &target,
        OLD_DIRECTORY_SELECTION,
        false,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(files.len(), EXPECTED_RENAME_FILES);
    assert_eq!(files[0].status, DiffFileStatus::Renamed);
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
