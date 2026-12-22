use git_engine::search_history;
use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::{HistorySearchMode, HistorySearchRequest};
use std::cell::Cell;
use std::path::Path;

const FILE: &str = "code.txt";
const RENAMED_FILE: &str = "renamed.txt";
const NEEDLE: &str = "needle";
const EXPECTED_COMMITS: u32 = 4;
const RENAME_COMMITS: u32 = 2;
const RENAME_CONTEXT_LINES: usize = 20;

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
