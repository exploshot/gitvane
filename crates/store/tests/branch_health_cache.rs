use std::collections::BTreeMap;

use shared_types::{BranchClassification, BranchHygieneVerdict};

#[test]
fn branch_classification_rows_are_keyed_by_repository_and_material() {
    let db = store::open_in_memory().expect("cache");
    let materials = BTreeMap::from([
        ("one".to_owned(), b"one-tip".to_vec()),
        ("two".to_owned(), b"two-tip".to_vec()),
    ]);
    assert_eq!(materials.len(), 2);
    let read = |repository: &str, materials: &BTreeMap<String, Vec<u8>>| {
        store::get_branch_classification_cache(&db, repository, materials).expect("read")
    };
    assert!(read("/one", &materials).is_empty());
    let row = store::CachedBranch {
        classification: BranchClassification {
            branch_name: "one".to_owned(),
            verdict: BranchHygieneVerdict::Fresh,
            commits_since_fork: Some(2),
        },
        divergence: None,
    };
    store::put_branch_classification_cache(&db, "/one", &[(b"one-tip", row.clone())]).expect("put");
    assert_eq!(read("/one", &materials), BTreeMap::from([("one".to_owned(), row)]));
    assert!(read("/two", &materials).is_empty());
    let moved = BTreeMap::from([("one".to_owned(), b"one-moved".to_vec())]);
    assert!(read("/one", &moved).is_empty());
}
