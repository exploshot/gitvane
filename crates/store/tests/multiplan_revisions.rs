use crate::multiplan::fixture;
use crate::sql_support::scratch;
use shared_types::multiplan::MultiplanSnapshot;
use store::{
    delete_multiplan, list_multiplan_revision_numbers, load_multiplan_at_revision,
    open_app_sql_store, refresh_multiplan_content_hashes, save_multiplan_at_revision,
};

const MULTIPLAN_ID: &str = "multiplan-1";
const SAVED_REVISIONS: usize = 3;
const SECOND_SAVE_INDEX: usize = 1;

fn next_revision(previous: &MultiplanSnapshot, title: &str) -> MultiplanSnapshot {
    let mut next = previous.clone();
    next.multiplan.revision += 1;
    next.multiplan.title = title.to_owned();
    refresh_multiplan_content_hashes(&mut next).expect("hash");
    next
}

fn three_saves(store: &store::SqlStore) -> Vec<MultiplanSnapshot> {
    let first = fixture();
    save_multiplan_at_revision(store, first.clone(), None).expect("first save");
    let second = next_revision(&first, "second");
    save_multiplan_at_revision(store, second.clone(), first.multiplan.revision)
        .expect("second save");
    let third = next_revision(&second, "third");
    save_multiplan_at_revision(store, third.clone(), second.multiplan.revision)
        .expect("third save");
    vec![first, second, third]
}

#[test]
fn load_at_revision_returns_the_matching_save() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let saves = three_saves(&store);
    let second = &saves[SECOND_SAVE_INDEX];
    let loaded = load_multiplan_at_revision(&store, MULTIPLAN_ID, second.multiplan.revision)
        .expect("load")
        .expect("revision");
    assert_eq!(loaded.multiplan, second.multiplan);
    let missing = saves[SAVED_REVISIONS - 1].multiplan.revision + 1;
    assert!(load_multiplan_at_revision(&store, MULTIPLAN_ID, missing).expect("load").is_none());
}

#[test]
fn delete_leaves_zero_history_records() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    three_saves(&store);
    let population = list_multiplan_revision_numbers(&store, MULTIPLAN_ID).expect("list").len();
    assert_eq!(population, SAVED_REVISIONS);
    assert!(delete_multiplan(&store, MULTIPLAN_ID).expect("delete"));
    assert!(list_multiplan_revision_numbers(&store, MULTIPLAN_ID).expect("list").is_empty());
}
