#[path = "support/raw_records.rs"]
mod raw_records;
use raw_records::{count_blobs, write_blobs};

use shared_types::{RepositoryIdentity, RepositoryTrackerBinding, TrackerConnection};
use store::engine::{RecordKey, TRACKER_BINDINGS};
use store::{
    DURABLE_RECORD_LIST_LIMIT, SqlStore, get_repository_tracker_bindings, open_app_sql_store,
    put_repository_tracker_binding, put_tracker_connection,
};
const SEEDED_DURABLE_ROWS: usize = 5_000;
const KEY_PREFIX: &str = "target-";
const OTHER_CONNECTION: &str = "other";
const LIST_OPERATION: &str = "durable_list";

fn seed_durable_rows(store: &SqlStore, repository_identity: &str) -> usize {
    let entries: Vec<(RecordKey, String, Vec<u8>)> = (0..SEEDED_DURABLE_ROWS)
        .map(|number| {
            let key = format!("{KEY_PREFIX}{number:05}");
            (RecordKey::new().text(repository_identity).text(&key), key, vec![1])
        })
        .collect();
    write_blobs(store, &TRACKER_BINDINGS, &entries).expect("durable rows seeded");
    count_blobs(store, &TRACKER_BINDINGS).expect("durable population read")
}

#[test]
fn durable_prefix_list_is_refused_beyond_its_row_limit_and_isolates_other_prefixes() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("store");
    let target = root.path().join("target");
    let other = root.path().join("other");
    std::fs::create_dir(&target).expect("target directory");
    std::fs::create_dir(&other).expect("other directory");
    put_tracker_connection(
        &store,
        &TrackerConnection {
            connection_id: OTHER_CONNECTION.to_owned(),
            base_url: "https://tracker.example/youtrack/".to_owned(),
            label: "Other".to_owned(),
            source: Default::default(),
        },
    )
    .expect("connection");
    put_repository_tracker_binding(
        &store,
        &RepositoryTrackerBinding {
            repository_path: other.to_str().expect("other path").to_owned(),
            connection_id: OTHER_CONNECTION.to_owned(),
            prefixes: vec!["OTHER".to_owned()],
        },
    )
    .expect("other repository binding");
    let identity = RepositoryIdentity::from_directory(&target).expect("target identity");
    let population = seed_durable_rows(&store, identity.as_str());
    assert!(population > usize::try_from(DURABLE_RECORD_LIST_LIMIT).expect("row limit"));

    let refused = get_repository_tracker_bindings(&store, &target)
        .expect_err("an overfull prefix list is refused");
    assert!(matches!(refused, shared_errors::Error::Store { operation: LIST_OPERATION, .. }));
    let others = get_repository_tracker_bindings(&store, &other).expect("other prefix listed");
    assert_eq!(others.len(), 1);
    assert!(others.iter().all(|binding| binding.connection_id == OTHER_CONNECTION));
}
