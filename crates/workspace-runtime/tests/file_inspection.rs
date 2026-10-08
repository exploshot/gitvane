use std::path::Path;
use std::sync::Arc;

use git2::{Oid, Repository, Signature};
use shared_types::FileHistoryEntry;
use workspace_runtime::{file_inspection, graph_cache::GraphCacheService, reads::ReadOperation};

const FILE: &str = "tracked.txt";
const INITIAL_HISTORY: usize = 1;
const UPDATED_HISTORY: usize = 2;

fn commit(repo: &Repository, parent: Option<Oid>, message: &str) -> Oid {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Runtime", "runtime@example.invalid").unwrap();
    let parent = parent.map(|oid| repo.find_commit(oid).unwrap());
    let parents = parent.iter().collect::<Vec<_>>();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parents).unwrap()
}

#[test]
fn runtime_file_history_writes_and_invalidates_derived_cache_by_revision() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let path = directory.path().to_str().unwrap();
    std::fs::write(directory.path().join(FILE), "first\n").unwrap();
    let first = commit(&repo, None, "first");
    let database = Arc::new(store::open_in_memory().unwrap());
    let cache = GraphCacheService::new(Arc::clone(&database)).unwrap();
    let initial = file_inspection::history(path, FILE, None, Some(&cache), &|| Ok(())).unwrap();
    assert_eq!(initial.len(), INITIAL_HISTORY);
    let first_key = store::file_inspection_cache_key(path, &first.to_string(), FILE, "history");
    let stored: Option<Vec<FileHistoryEntry>> =
        store::get_file_inspection_cache(&database, &first_key).unwrap();
    assert_eq!(stored.as_ref().map(Vec::len), Some(INITIAL_HISTORY));
    std::fs::write(directory.path().join(FILE), "second\n").unwrap();
    let second = commit(&repo, Some(first), "second");
    let updated = file_inspection::history(path, FILE, None, Some(&cache), &|| Ok(())).unwrap();
    assert_eq!(updated.len(), UPDATED_HISTORY);
    assert_eq!(updated[0].sha, second.to_string());
    cache.shutdown().unwrap();
}

#[test]
fn file_inspection_read_rejects_parent_path_before_cache_lookup() {
    for operation in [
        ReadOperation::FileHistory { path: "../secret".to_owned(), revision: None },
        ReadOperation::FileBlame { path: "../secret".to_owned(), revision: None },
    ] {
        assert!(operation.validate_indexed_history().is_err());
    }
}
