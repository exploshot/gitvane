use git_engine::search_history;
use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::{HistorySearchMode, HistorySearchRequest};
use std::cell::Cell;
use std::path::Path;

const FILE: &str = "code.txt";
const OTHER: &str = "other.txt";
const NEEDLE: &str = "needle";
const EXPECTED_COMMITS: u32 = 4;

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
    assert_eq!(regex.hits.len(), 3);
    assert_eq!(
        regex.hits.iter().map(|hit| hit.sha.clone()).collect::<Vec<_>>(),
        [removed.to_string(), moved.to_string(), add.to_string()]
    );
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
