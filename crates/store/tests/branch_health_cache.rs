#[test]
fn branch_health_cache_rebuilds_on_tip_change_and_keeps_repositories_isolated() {
    let db = store::open_in_memory().expect("cache");
    assert!(store::get_branch_health_cache(&db, "/one", "base-a").expect("miss").is_none());
    store::put_branch_health_cache(&db, "/one", "base-a", &snapshot(vec![(2, 3)])).expect("put");
    assert_eq!(
        store::get_branch_health_cache(&db, "/one", "base-a").expect("hit"),
        Some(snapshot(vec![(2, 3)]))
    );
    assert!(store::get_branch_health_cache(&db, "/one", "base-b").expect("changed tip").is_none());
    assert!(store::get_branch_health_cache(&db, "/two", "base-a").expect("other repo").is_none());
    store::put_branch_health_cache(&db, "/one", "base-b", &snapshot(vec![(0, 1)]))
        .expect("rebuild");
    assert_eq!(
        store::get_branch_health_cache(&db, "/one", "base-b").expect("new hit"),
        Some(snapshot(vec![(0, 1)]))
    );
    assert!(
        store::put_branch_health_cache(&db, "/one", "too-many", &snapshot(vec![(0, 0); 5_001]))
            .is_err()
    );
}

fn snapshot(divergences: Vec<(usize, usize)>) -> store::BranchHealthSnapshot {
    store::BranchHealthSnapshot { divergences, classifications: Vec::new() }
}
