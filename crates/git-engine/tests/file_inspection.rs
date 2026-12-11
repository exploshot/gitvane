use std::os::unix::fs::symlink;
use std::path::Path;

use git2::{ObjectType, Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::DiffFileStatus;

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
const SPARSE_ANCESTORS: usize = 10_001;
const INVALID_COMMIT_SUMMARY: &[u8] = &[0xff, 0xfe];
const INVALID_TEXT_REASON: &str = "file is not UTF-8 text";

fn commit(repo: &Repository, parents: &[Oid], subject: &str) -> Oid {
    let mut index = repo.index().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("File history", "file@example.invalid").unwrap();
    let parents = parents.iter().map(|oid| repo.find_commit(*oid).unwrap()).collect::<Vec<_>>();
    let borrowed = parents.iter().collect::<Vec<_>>();
    repo.commit(Some("HEAD"), &signature, &signature, subject, &tree, &borrowed).unwrap()
}

fn stage(repo: &Repository, path: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

#[test]
fn file_at_revision_uses_tree_without_resolving_checkout_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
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
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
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
fn file_history_includes_deletion_after_many_unchanged_ancestors() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), CONTENT).unwrap();
    stage(&repo, OLD_PATH);
    let original = commit(&repo, &[], "original");
    std::fs::remove_file(temp.path().join(OLD_PATH)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(OLD_PATH)).unwrap();
    index.write().unwrap();
    let deleted = commit(&repo, &[original], "deleted");
    let tree = repo.find_commit(deleted).unwrap().tree().unwrap();
    let signature = Signature::now("File history", "file@example.invalid").unwrap();
    let mut previous = deleted;
    for _ in 0..SPARSE_ANCESTORS {
        let parent = repo.find_commit(previous).unwrap();
        previous = repo
            .commit(Some("HEAD"), &signature, &signature, "unrelated", &tree, &[&parent])
            .unwrap();
    }
    let path = temp.path().to_str().unwrap();
    let history = git_engine::file_history(path, OLD_PATH, None, &|| Ok(())).unwrap();
    assert_eq!(history.len(), EXPECTED_RENAME_HISTORY);
    assert_eq!(history[0].sha, deleted.to_string());
    assert_eq!(history[1].sha, original.to_string());
    let target = shared_types::DiffTarget::TreeToTree {
        old_sha: original.to_string(),
        new_sha: deleted.to_string(),
    };
    let file = git_engine::get_diff_file(path, &target, OLD_PATH).unwrap();
    assert_eq!(file.old_path.as_deref(), Some(OLD_PATH));
}

#[test]
fn history_and_blame_over_merge_include_contributing_commits() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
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
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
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
fn invalid_commit_summary_refuses_history_and_blame() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join(OLD_PATH), CONTENT).unwrap();
    stage(&repo, OLD_PATH);
    let original = commit(&repo, &[], "original");
    let tree = repo.find_commit(original).unwrap().tree().unwrap();
    let signature = Signature::now("File history", "file@example.invalid").unwrap();
    let buffer = repo.commit_create_buffer(&signature, &signature, "valid", &tree, &[]).unwrap();
    let separator = b"\n\n";
    let position = buffer
        .windows(separator.len())
        .position(|window| window == separator)
        .expect("commit buffer carries a header/message separator");
    let mut bytes = buffer[..position + separator.len()].to_vec();
    bytes.extend_from_slice(INVALID_COMMIT_SUMMARY);
    let invalid = repo.odb().unwrap().write(ObjectType::Commit, &bytes).unwrap();
    let head_name = repo.head().unwrap().name().unwrap().to_owned();
    repo.reference(&head_name, invalid, true, "invalid summary").unwrap();
    assert!(repo.find_commit(invalid).unwrap().summary().is_err());

    let path = temp.path().to_str().unwrap();
    let history = git_engine::file_history(path, OLD_PATH, None, &|| Ok(()));
    assert!(matches!(
        history,
        Err(Error::FileInspectionRefused { path, reason })
            if path == OLD_PATH && reason == INVALID_TEXT_REASON
    ));
    let blame = git_engine::file_blame(path, OLD_PATH, None, &|| Ok(()));
    assert!(matches!(
        blame,
        Err(Error::FileInspectionRefused { path, reason })
            if path == OLD_PATH && reason == INVALID_TEXT_REASON
    ));
}
