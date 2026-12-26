use std::os::unix::fs::symlink;
use std::path::Path;
use test_support::commit_staged_to;

use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::DiffFileStatus;
use test_support::stage;

const OLD_PATH: &str = "before.txt";
const NEW_PATH: &str = "after.txt";
const CONTENT: &str = "alpha\nbeta\ngamma\n";
const CHANGED: &str = "alpha\nbeta changed\ngamma\n";
const BINARY_PATH: &str = "bytes.bin";
const BINARY_CONTENT: &[u8] = b"alpha\0beta";
const LARGE_PATH: &str = "large.txt";
const LARGE_BYTES: usize = 1024 * 1024 + 1;
const EXPECTED_RENAME_HISTORY: usize = 2;
const EXPECTED_MERGE_LINES: usize = 2;

fn commit(repo: &Repository, parents: &[Oid], subject: &str) -> Oid {
    let signature = Signature::now("File history", "file@example.invalid").unwrap();
    commit_staged_to(repo, Some("HEAD"), parents, subject, &signature)
}

#[test]
fn file_at_revision_uses_tree_without_resolving_checkout_symlinks() {
    let (temp, repo) = test_support::repository();
    std::fs::write(temp.path().join(OLD_PATH), CONTENT).unwrap();
    stage(&repo, OLD_PATH);
    let revision = commit(&repo, &[], "original").to_string();
    std::fs::remove_file(temp.path().join(OLD_PATH)).unwrap();
    let outside = temp.path().join("outside.txt");
    std::fs::write(&outside, CHANGED).unwrap();
    symlink(&outside, temp.path().join(OLD_PATH)).unwrap();

    let path = temp.path().to_str().unwrap();
    let content = git_engine::file_at_revision(path, &revision, OLD_PATH).unwrap();
    assert_eq!(content, CONTENT.as_bytes());
    let missing = git_engine::file_at_revision(path, &revision, NEW_PATH);
    assert!(matches!(missing, Err(Error::RevisionFileNotFound { .. })));
    for invalid in ["/outside.txt", "../outside.txt", "bad\0path"] {
        let result = git_engine::file_at_revision(path, &revision, invalid);
        assert!(matches!(result, Err(Error::Validation { .. })));
    }
}

#[test]
fn file_history_follows_rename_and_opens_rename_preview_with_diff_renames_disabled() {
    let (temp, repo) = test_support::repository();
    std::fs::write(temp.path().join(OLD_PATH), CONTENT).unwrap();
    stage(&repo, OLD_PATH);
    let original = commit(&repo, &[], "original");
    std::fs::rename(temp.path().join(OLD_PATH), temp.path().join(NEW_PATH)).unwrap();
    std::fs::write(temp.path().join(NEW_PATH), CHANGED).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(OLD_PATH)).unwrap();
    index.add_path(Path::new(NEW_PATH)).unwrap();
    index.write().unwrap();
    let renamed = commit(&repo, &[original], "renamed");
    repo.config().unwrap().set_bool("diff.renames", false).unwrap();
    let path = temp.path().to_str().unwrap();
    let history = git_engine::file_history(path, NEW_PATH, None, &|| Ok(())).unwrap();
    assert_eq!(history.len(), EXPECTED_RENAME_HISTORY);
    assert_eq!(history[0].sha, renamed.to_string());
    assert_eq!(history[0].previous_path.as_deref(), Some(OLD_PATH));
    assert_eq!(history[1].sha, original.to_string());
    assert_eq!(history[1].path, OLD_PATH);
    for item in &history {
        let target = match &item.parent_sha {
            Some(parent) => shared_types::DiffTarget::TreeToTree {
                old_sha: parent.clone(),
                new_sha: item.sha.clone(),
            },
            None => shared_types::DiffTarget::EmptyTreeToTree { new_sha: item.sha.clone() },
        };
        let file = git_engine::get_diff_file(path, &target, &item.path).unwrap();
        assert_eq!(file.new_path.as_deref(), Some(item.path.as_str()));
    }
    let preview = git_engine::get_diff_file(
        path,
        &shared_types::DiffTarget::TreeToTree {
            old_sha: original.to_string(),
            new_sha: renamed.to_string(),
        },
        NEW_PATH,
    )
    .unwrap();
    assert_eq!(preview.status, DiffFileStatus::Renamed);
    assert_eq!(preview.old_path.as_deref(), Some(OLD_PATH));
    assert_eq!(preview.new_path.as_deref(), Some(NEW_PATH));
    let blame = git_engine::file_blame(path, NEW_PATH, None, &|| Ok(())).unwrap();
    assert_eq!(blame.lines[1].sha, renamed.to_string());
    assert_eq!(blame.lines[1].parent_path.as_deref(), Some(OLD_PATH));
    let historical_path = git_engine::file_history(path, OLD_PATH, None, &|| Ok(())).unwrap();
    assert_eq!(historical_path.len(), EXPECTED_RENAME_HISTORY);
    assert_eq!(historical_path[0].sha, renamed.to_string());
    assert_eq!(historical_path[1].sha, original.to_string());
    let target = shared_types::DiffTarget::TreeToTree {
        old_sha: original.to_string(),
        new_sha: renamed.to_string(),
    };
    let file = git_engine::get_diff_file(path, &target, OLD_PATH).unwrap();
    assert_eq!(file.old_path.as_deref(), Some(OLD_PATH));
}

#[test]
fn history_and_blame_over_merge_include_contributing_commits() {
    let (temp, repo) = test_support::repository();
    std::fs::write(temp.path().join(OLD_PATH), "one\ntwo\n").unwrap();
    stage(&repo, OLD_PATH);
    let base = commit(&repo, &[], "base");
    std::fs::write(temp.path().join(OLD_PATH), "one side\ntwo\n").unwrap();
    stage(&repo, OLD_PATH);
    let side = commit(&repo, &[base], "side");
    repo.reference("refs/heads/side", side, true, "side").unwrap();
    repo.reference("refs/heads/main", base, true, "main").unwrap();
    repo.set_head("refs/heads/main").unwrap();
    std::fs::write(temp.path().join(OLD_PATH), "one\ntwo main\n").unwrap();
    stage(&repo, OLD_PATH);
    let main = commit(&repo, &[base], "main");
    std::fs::write(temp.path().join(OLD_PATH), "one side\ntwo main\n").unwrap();
    stage(&repo, OLD_PATH);
    let merge = commit(&repo, &[main, side], "merge");
    let path = temp.path().to_str().unwrap();
    let history =
        git_engine::file_history(path, OLD_PATH, Some(&merge.to_string()), &|| Ok(())).unwrap();
    assert!(history.len() >= EXPECTED_RENAME_HISTORY);
    assert!(history.iter().any(|entry| entry.sha == side.to_string()));
    let blame =
        git_engine::file_blame(path, OLD_PATH, Some(&merge.to_string()), &|| Ok(())).unwrap();
    assert_eq!(blame.lines.len(), EXPECTED_MERGE_LINES);
    assert_eq!(blame.lines[0].sha, side.to_string());
    assert_eq!(blame.lines[1].sha, main.to_string());
    assert_eq!(blame.lines[0].summary, "side");
    let before =
        git_engine::file_blame(path, OLD_PATH, blame.lines[1].parent_sha.as_deref(), &|| Ok(()))
            .unwrap();
    assert_eq!(before.lines[1].sha, base.to_string());
}

#[test]
fn binary_and_large_files_return_typed_refusals() {
    let (temp, repo) = test_support::repository();
    std::fs::write(temp.path().join(BINARY_PATH), BINARY_CONTENT).unwrap();
    std::fs::write(temp.path().join(LARGE_PATH), vec![b'x'; LARGE_BYTES]).unwrap();
    stage(&repo, BINARY_PATH);
    stage(&repo, LARGE_PATH);
    commit(&repo, &[], "files");
    let path = temp.path().to_str().unwrap();
    for selected in [BINARY_PATH, LARGE_PATH] {
        let result = git_engine::file_blame(path, selected, None, &|| Ok(()));
        assert!(
            matches!(result, Err(Error::FileInspectionRefused { path, .. }) if path == selected)
        );
        let result = git_engine::file_history(path, selected, None, &|| Ok(()));
        assert!(
            matches!(result, Err(Error::FileInspectionRefused { path, .. }) if path == selected)
        );
    }
}

#[test]
fn a_name_that_is_not_utf8_stays_in_the_file_list_under_its_identity() {
    let (temp, repo) = test_support::repository();
    let mut index = repo.index().unwrap();
    let mut entry = git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: 0o100_644,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: repo.blob(CONTENT.as_bytes()).unwrap(),
        flags: 0,
        flags_extended: 0,
        path: NEW_PATH.as_bytes().to_vec(),
    };
    index.add(&entry).unwrap();
    entry.path = b"bad\xff.txt".to_vec();
    index.add(&entry).unwrap();
    index.write().unwrap();

    let listed = git_engine::list_files(temp.path().to_str().unwrap(), None, &[]).unwrap();

    assert_eq!(listed, [NEW_PATH, "git-raw-path:626164ff2e747874"]);
    assert_eq!(git_engine::readable_path(&listed[1]).as_deref(), Some(r"bad\xff.txt"));
}

#[test]
fn blame_names_no_author_for_lines_from_before_a_shallow_cut() {
    let (temp, repo) = test_support::repository();
    let first = test_support::commit_blobs(&repo, Some("HEAD"), None, &[("a.txt", "one\n")], "one");
    let files = [("a.txt", "one\ntwo\n")];
    let cut = test_support::commit_blobs(&repo, Some("HEAD"), Some(first), &files, "two");
    let files = [("a.txt", "one\ntwo\nthree\n")];
    let tip = test_support::commit_blobs(&repo, Some("HEAD"), Some(cut), &files, "three");
    std::fs::write(repo.commondir().join("shallow"), format!("{cut}\n")).unwrap();
    let path = temp.path().to_str().unwrap();

    let blame = git_engine::file_blame(path, "a.txt", Some(&tip.to_string()), &|| Ok(())).unwrap();

    let marked: Vec<_> =
        blame.lines.iter().map(|line| (line.before_history, line.author.is_empty())).collect();
    assert_eq!(marked, [(true, true), (true, true), (false, false)]);
}

#[test]
fn a_utf8_name_like_an_identity_is_not_labelled_as_broken() {
    let identity = git_engine::literal_path_identity("git-raw-path:notes");

    assert_eq!(git_engine::shown_path(&identity), "git-raw-path:notes");
}
