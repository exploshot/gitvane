use git_engine::search_history;
use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::{HistorySearchMode, HistorySearchRequest};
use std::cell::Cell;
use std::path::Path;

const FILE: &str = "code.txt";
const OTHER: &str = "other.txt";
const RENAMED_FILE: &str = "renamed.txt";
const COPIED_FILE: &str = "copied.txt";
const NEEDLE: &str = "needle";
const EXPECTED_COMMITS: u32 = 4;
const RENAME_COMMITS: u32 = 2;
const RENAME_CONTEXT_LINES: usize = 20;
const WIDE_HISTORY_COMMITS: u32 = 2;
const REPLACED_SOURCE_COMMITS: u32 = 2;
const REPLACED_SOURCE_FILES: usize = 2;
const FILE_LIMIT: usize = 1024;
const UNRELATED_FILES: usize = FILE_LIMIT + 1;
const BLOB_FILE_MODE: i32 = 0o100644;

fn commit(
    repo: &Repository,
    path: &Path,
    parent: Option<Oid>,
    message: &str,
    content: &str,
) -> Oid {
    std::fs::write(path.join(FILE), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Search", "search@example.test").unwrap();
    let previous = parent.map(|oid| repo.find_commit(oid).unwrap());
    let parents: Vec<_> = previous.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parents).unwrap()
}

#[test]
fn occurrences_find_add_and_remove_but_not_a_move_within_one_file() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit(&repo, directory.path(), None, "root", "first\nlast\n");
    let add = commit(&repo, directory.path(), Some(root), "add", "first\nneedle\nlast\n");
    let moved = commit(&repo, directory.path(), Some(add), "move", "needle\nfirst\nlast\n");
    let removed = commit(&repo, directory.path(), Some(moved), "remove", "first\nlast\n");
    let path = directory.path().to_str().unwrap();
    let request = HistorySearchRequest {
        mode: HistorySearchMode::Occurrences,
        pattern: NEEDLE.into(),
        path: None,
    };
    let result = search_history(path, &request, |_| Ok(())).unwrap();
    assert_eq!(result.examined, EXPECTED_COMMITS);
    assert_eq!(result.hits.len(), 2);
    assert_eq!(
        result.hits.iter().map(|hit| hit.sha.clone()).collect::<Vec<_>>(),
        [removed.to_string(), add.to_string()]
    );
    assert!(!result.truncated);
    let regex = search_history(
        path,
        &HistorySearchRequest { mode: HistorySearchMode::ChangedLines, ..request },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(regex.examined, EXPECTED_COMMITS);
    assert_eq!(regex.hits.len(), 2);
    assert_eq!(
        regex.hits.iter().map(|hit| hit.sha.clone()).collect::<Vec<_>>(),
        [removed.to_string(), add.to_string()]
    );
}

#[test]
fn git_log_s_needle_and_g_needle_match_pure_rename_path_filters() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit(&repo, directory.path(), None, "root", "needle\n");
    std::fs::rename(directory.path().join(FILE), directory.path().join(RENAMED_FILE)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(FILE)).unwrap();
    index.add_path(Path::new(RENAMED_FILE)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Search", "search@example.test").unwrap();
    let parent = repo.find_commit(root).unwrap();
    let renamed =
        repo.commit(Some("HEAD"), &signature, &signature, "rename", &tree, &[&parent]).unwrap();
    assert_ne!(renamed, root);
    let repo_path = directory.path().to_str().unwrap();

    for mode in [HistorySearchMode::Occurrences, HistorySearchMode::ChangedLines] {
        for selected_path in [None, Some(FILE), Some(RENAMED_FILE)] {
            let result = search_history(
                repo_path,
                &HistorySearchRequest {
                    mode,
                    pattern: NEEDLE.into(),
                    path: selected_path.map(str::to_owned),
                },
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(result.examined, RENAME_COMMITS);
            let expected = match selected_path {
                None => vec![root.to_string()],
                Some(FILE) => vec![renamed.to_string(), root.to_string()],
                Some(RENAMED_FILE) => vec![renamed.to_string()],
                Some(_) => unreachable!(),
            };
            assert_eq!(result.hits.len(), expected.len());
            assert_eq!(
                result.hits.iter().map(|hit| hit.sha.as_str()).collect::<Vec<_>>(),
                expected.iter().map(String::as_str).collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn git_log_s_needle_and_g_needle_match_edited_rename_path_filters() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let context =
        (0..RENAME_CONTEXT_LINES).map(|index| format!("context-{index}\n")).collect::<String>();
    let original = format!("needle\n{context}old\n");
    let root = commit(&repo, directory.path(), None, "root", &original);
    std::fs::rename(directory.path().join(FILE), directory.path().join(RENAMED_FILE)).unwrap();
    std::fs::write(directory.path().join(RENAMED_FILE), original.replace("old\n", "new\n"))
        .unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(FILE)).unwrap();
    index.add_path(Path::new(RENAMED_FILE)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Search", "search@example.test").unwrap();
    let parent = repo.find_commit(root).unwrap();
    let changed =
        repo.commit(Some("HEAD"), &signature, &signature, "change", &tree, &[&parent]).unwrap();
    let repo_path = directory.path().to_str().unwrap();

    for mode in [HistorySearchMode::Occurrences, HistorySearchMode::ChangedLines] {
        for selected_path in [None, Some(FILE), Some(RENAMED_FILE)] {
            let result = search_history(
                repo_path,
                &HistorySearchRequest {
                    mode,
                    pattern: NEEDLE.into(),
                    path: selected_path.map(str::to_owned),
                },
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(result.examined, RENAME_COMMITS);
            let expected = match selected_path {
                None => vec![root.to_string()],
                Some(FILE) => vec![changed.to_string(), root.to_string()],
                Some(RENAMED_FILE) => vec![changed.to_string()],
                Some(_) => unreachable!(),
            };
            assert_eq!(result.hits.len(), expected.len());
            assert_eq!(
                result.hits.iter().map(|hit| hit.sha.as_str()).collect::<Vec<_>>(),
                expected.iter().map(String::as_str).collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn git_log_s_needle_and_g_needle_match_deleted_source_with_two_identical_additions() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit(&repo, directory.path(), None, "root", "needle\n");
    std::fs::remove_file(directory.path().join(FILE)).unwrap();
    for added in [RENAMED_FILE, COPIED_FILE] {
        std::fs::write(directory.path().join(added), "needle\n").unwrap();
    }
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(FILE)).unwrap();
    for added in [RENAMED_FILE, COPIED_FILE] {
        index.add_path(Path::new(added)).unwrap();
    }
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Search", "search@example.test").unwrap();
    let parent = repo.find_commit(root).unwrap();
    let changed =
        repo.commit(Some("HEAD"), &signature, &signature, "change", &tree, &[&parent]).unwrap();
    let repo_path = directory.path().to_str().unwrap();

    for mode in [HistorySearchMode::Occurrences, HistorySearchMode::ChangedLines] {
        for selected_path in [None, Some(FILE), Some(RENAMED_FILE), Some(COPIED_FILE)] {
            let result = search_history(
                repo_path,
                &HistorySearchRequest {
                    mode,
                    pattern: NEEDLE.into(),
                    path: selected_path.map(str::to_owned),
                },
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(result.examined, RENAME_COMMITS);
            let expected = match selected_path {
                None | Some(FILE) => vec![changed.to_string(), root.to_string()],
                Some(RENAMED_FILE) | Some(COPIED_FILE) => vec![changed.to_string()],
                Some(_) => unreachable!(),
            };
            assert_eq!(result.hits.len(), expected.len());
            assert_eq!(
                result.hits.iter().map(|hit| hit.sha.as_str()).collect::<Vec<_>>(),
                expected.iter().map(String::as_str).collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn path_filter_ignores_unrelated_deltas_beyond_file_bound() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit(&repo, directory.path(), None, "root", "base\n");
    let root_commit = repo.find_commit(root).unwrap();
    let root_tree = root_commit.tree().unwrap();
    let mut builder = repo.treebuilder(Some(&root_tree)).unwrap();
    let changed_blob = repo.blob(b"needle\n").unwrap();
    let unrelated_blob = repo.blob(b"unrelated\n").unwrap();
    builder.insert(FILE, changed_blob, BLOB_FILE_MODE).unwrap();
    for index in 0..UNRELATED_FILES {
        builder.insert(format!("unrelated-{index}.txt"), unrelated_blob, BLOB_FILE_MODE).unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    assert!(tree.len() > FILE_LIMIT);
    let signature = Signature::now("Search", "search@example.test").unwrap();
    let changed = repo
        .commit(Some("HEAD"), &signature, &signature, "wide change", &tree, &[&root_commit])
        .unwrap();
    let repo_path = directory.path().to_str().unwrap();

    for mode in [HistorySearchMode::Occurrences, HistorySearchMode::ChangedLines] {
        let result = search_history(
            repo_path,
            &HistorySearchRequest { mode, pattern: NEEDLE.into(), path: Some(FILE.into()) },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(result.examined, WIDE_HISTORY_COMMITS);
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].sha, changed.to_string());
    }
}

#[test]
fn path_filter_counts_an_added_file_when_the_matching_source_path_changes() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit(&repo, directory.path(), None, "root", "needle\n");
    let root_commit = repo.find_commit(root).unwrap();
    let root_tree = root_commit.tree().unwrap();
    let mut builder = repo.treebuilder(Some(&root_tree)).unwrap();
    let changed_blob = repo.blob(b"base\n").unwrap();
    let original_blob = repo.blob(b"needle\n").unwrap();
    builder.insert(FILE, changed_blob, BLOB_FILE_MODE).unwrap();
    builder.insert(RENAMED_FILE, original_blob, BLOB_FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    assert_eq!(tree.len(), REPLACED_SOURCE_FILES);
    let signature = Signature::now("Search", "search@example.test").unwrap();
    let changed = repo
        .commit(Some("HEAD"), &signature, &signature, "source changed", &tree, &[&root_commit])
        .unwrap();
    let repo_path = directory.path().to_str().unwrap();

    for mode in [HistorySearchMode::Occurrences, HistorySearchMode::ChangedLines] {
        let result = search_history(
            repo_path,
            &HistorySearchRequest { mode, pattern: NEEDLE.into(), path: Some(RENAMED_FILE.into()) },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(result.examined, REPLACED_SOURCE_COMMITS);
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].sha, changed.to_string());
    }
}

#[test]
fn path_filter_and_invalid_regex_do_not_return_misleading_hits() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit(&repo, directory.path(), None, "root", "base\n");
    std::fs::write(directory.path().join(OTHER), "needle\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(OTHER)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Search", "search@example.test").unwrap();
    let parent = repo.find_commit(root).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "other", &tree, &[&parent]).unwrap();
    let path = directory.path().to_str().unwrap();
    let request = HistorySearchRequest {
        mode: HistorySearchMode::Occurrences,
        pattern: NEEDLE.into(),
        path: Some(FILE.into()),
    };
    let result = search_history(path, &request, |_| Ok(())).unwrap();
    assert_eq!(result.examined, 2);
    assert_eq!(result.hits.len(), 0);
    assert!(matches!(
        search_history(
            path,
            &HistorySearchRequest {
                mode: HistorySearchMode::ChangedLines,
                pattern: "[".into(),
                path: None
            },
            |_| Ok(())
        ),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        search_history(
            path,
            &HistorySearchRequest { path: Some("../escape".into()), ..request },
            |_| Ok(())
        ),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn progress_callback_cancels_before_scanning_more_commits() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit(&repo, directory.path(), None, "root", "needle\n");
    commit(&repo, directory.path(), Some(root), "later", "none\n");
    let path = directory.path().to_str().unwrap();
    let checkpoints = Cell::new(0);
    let result = search_history(
        path,
        &HistorySearchRequest {
            mode: HistorySearchMode::Occurrences,
            pattern: NEEDLE.into(),
            path: None,
        },
        |_| {
            checkpoints.set(checkpoints.get() + 1);
            Err(Error::Validation { reason: "cancelled".into() })
        },
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(checkpoints.get(), 1);
}

#[test]
fn oid_lookup_returns_full_ids_immediately_and_keeps_prefix_content_hits() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let direct = commit(&repo, directory.path(), None, "direct", "base\n");
    let prefix = &direct.to_string()[..12];
    let content = commit(&repo, directory.path(), Some(direct), "content", &direct.to_string());
    for mode in [HistorySearchMode::Occurrences, HistorySearchMode::ChangedLines] {
        let result = search_history(
            directory.path().to_str().unwrap(),
            &HistorySearchRequest { mode, pattern: prefix.into(), path: None },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(result.examined, 2);
        assert_eq!(result.hits.len(), 2);
        assert_eq!(result.hits[0].sha, direct.to_string());
        assert_eq!(result.hits[1].sha, content.to_string());
        assert!(!result.truncated);
        let full = search_history(
            directory.path().to_str().unwrap(),
            &HistorySearchRequest { mode, pattern: direct.to_string(), path: None },
            |_| panic!("a resolved full ID must not start a content walk"),
        )
        .unwrap();
        assert_eq!(full.examined, 1);
        assert_eq!(full.hits.len(), 1);
        assert_eq!(full.hits[0].sha, direct.to_string());
        assert!(!full.truncated);
    }
}

#[test]
fn oversized_delta_preserves_later_content_hits_and_truncation() {
    const OVERSIZED_BYTES: usize = 8 * 1024 * 1024 + 1;
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder
        .insert("a-large.txt", repo.blob(&vec![b'x'; OVERSIZED_BYTES]).unwrap(), BLOB_FILE_MODE)
        .unwrap();
    builder.insert("z-match.txt", repo.blob(b"needle\n").unwrap(), BLOB_FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    assert_eq!(tree.len(), 2);
    let signature = Signature::now("Search", "search@example.test").unwrap();
    let matching =
        repo.commit(Some("HEAD"), &signature, &signature, "large and small", &tree, &[]).unwrap();
    for mode in [HistorySearchMode::Occurrences, HistorySearchMode::ChangedLines] {
        let result = search_history(
            directory.path().to_str().unwrap(),
            &HistorySearchRequest { mode, pattern: NEEDLE.into(), path: None },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(result.examined, 1);
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].sha, matching.to_string());
        assert!(result.truncated);
    }
}
