// see NGG-329

use shared_errors::Error;
use shared_types::{PrInboxFilter, PrQuery, PrQueryState};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, RecordKey, SAVED_PR_INBOX_FILTERS, WriteSet};
use store::{
    RecordId, SavedPrInboxFilterRecord, SqlStore, StoredSavedPrInboxFilter, durable_engine_path,
};

use crate::sql_support::{BASE_TIMESTAMP, scratch, seeded_id};

const FIRST_FILTER_SEED: &str = "21";
const SECOND_FILTER_SEED: &str = "22";
const THIRD_FILTER_SEED: &str = "23";
const UNDECODABLE_FILTER_SEED: &str = "24";
const UNSUPPORTED_FILTER_SEED: &str = "25";
const FIRST_FILTER_NAME: &str = "open needles";
const SECOND_FILTER_NAME: &str = "everything";
const RENAMED_FILTER_NAME: &str = "renamed";
const UNDECODABLE_JSON: &str = "not json";
const UNSUPPORTED_JSON: &str = r#"{"unsupported":"octocat"}"#;

fn open(directory: &std::path::Path) -> SqlStore {
    store::open_app_sql_store(directory).expect("open store")
}

fn close(store: SqlStore) {
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close store");
}

fn needle_filter(id_seed: &str, name: &str, sort_order: i32) -> SavedPrInboxFilterRecord {
    SavedPrInboxFilterRecord {
        id: seeded_id(id_seed),
        name: name.to_string(),
        filter: PrInboxFilter {
            query: Some(PrQuery::And(vec![
                PrQuery::State(PrQueryState::Open),
                PrQuery::TitleContains("needle".to_string()),
            ])),
            include_drafts: true,
        },
        sort_order,
        updated_at: BASE_TIMESTAMP,
    }
}

fn unfiltered(id_seed: &str, name: &str, sort_order: i32) -> SavedPrInboxFilterRecord {
    SavedPrInboxFilterRecord {
        filter: PrInboxFilter { query: None, include_drafts: false },
        ..needle_filter(id_seed, name, sort_order)
    }
}

fn saved_ids(store: &SqlStore) -> Vec<RecordId> {
    store::load_saved_pr_inbox_filters(store)
        .expect("saved inbox filters loaded")
        .filters
        .into_iter()
        .map(|record| record.id)
        .collect()
}

fn put_raw_saved_filters(directory: &std::path::Path, raw: &[(&str, &str, i32, Option<&str>)]) {
    let engine = Engine::open(&durable_engine_path(directory), DEFAULT_COMMIT_LIMITS)
        .expect("engine opened");
    let mut writes = WriteSet::new();
    for (id_seed, name, sort_order, filter_json) in raw {
        let id = seeded_id(id_seed);
        let stored = StoredSavedPrInboxFilter {
            id: id.as_str().to_owned(),
            name: (*name).to_owned(),
            filter_json: filter_json.map(str::to_owned),
            include_drafts: false,
            sort_order: *sort_order,
            updated_at: 0,
        };
        writes
            .put(&SAVED_PR_INBOX_FILTERS, &RecordKey::new().text(id.as_str()), &stored)
            .expect("raw filter staged");
    }
    engine.submit(writes).expect("submitted").wait().expect("committed");
    engine.close().expect("engine closed");
}

#[test]
fn saved_inbox_filters_round_trip_update_and_delete() {
    let directory = scratch();
    let store = open(directory.path());
    let first = needle_filter(FIRST_FILTER_SEED, FIRST_FILTER_NAME, 0);
    let second = unfiltered(SECOND_FILTER_SEED, SECOND_FILTER_NAME, 1);

    store::upsert_saved_pr_inbox_filter(&store, &first).expect("first saved");
    store::upsert_saved_pr_inbox_filter(&store, &second).expect("second saved");
    let loaded = store::load_saved_pr_inbox_filters(&store).expect("loaded");
    assert_eq!(loaded.filters.len(), 2);
    assert!(loaded.rejected.is_empty());
    assert!(!loaded.truncated);
    assert_eq!(loaded.filters, vec![first.clone(), second.clone()]);

    let renamed = SavedPrInboxFilterRecord {
        name: RENAMED_FILTER_NAME.to_string(),
        updated_at: BASE_TIMESTAMP + 1,
        ..first.clone()
    };
    store::upsert_saved_pr_inbox_filter(&store, &renamed).expect("renamed");
    let reloaded = store::load_saved_pr_inbox_filters(&store).expect("reloaded");
    assert_eq!(reloaded.filters.len(), 2);
    assert_eq!(reloaded.filters[0], renamed);

    let conflicting = unfiltered(THIRD_FILTER_SEED, SECOND_FILTER_NAME, 2);
    assert!(matches!(
        store::upsert_saved_pr_inbox_filter(&store, &conflicting),
        Err(Error::Validation { .. })
    ));
    let negative = SavedPrInboxFilterRecord { updated_at: -1, ..first.clone() };
    assert!(store::upsert_saved_pr_inbox_filter(&store, &negative).is_err());
    let unsupported = SavedPrInboxFilterRecord {
        filter: PrInboxFilter {
            query: Some(PrQuery::Assignee("octocat".to_string())),
            include_drafts: false,
        },
        ..unfiltered(THIRD_FILTER_SEED, RENAMED_FILTER_NAME, 2)
    };
    assert!(store::upsert_saved_pr_inbox_filter(&store, &unsupported).is_err());
    assert_eq!(saved_ids(&store).len(), 2);

    store::delete_saved_pr_inbox_filter(&store, &first.id).expect("first deleted");
    let remaining = saved_ids(&store);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining, vec![second.id.clone()]);
    assert!(store::delete_saved_pr_inbox_filter(&store, &first.id).is_err());
}

#[test]
fn undecodable_or_unsupported_saved_inbox_filters_are_reported_not_dropped() {
    let directory = scratch();
    let store = open(directory.path());
    store::upsert_saved_pr_inbox_filter(
        &store,
        &needle_filter(FIRST_FILTER_SEED, FIRST_FILTER_NAME, 0),
    )
    .expect("valid filter saved");
    close(store);
    put_raw_saved_filters(
        directory.path(),
        &[
            (UNDECODABLE_FILTER_SEED, "raw undecodable", 1, Some(UNDECODABLE_JSON)),
            (UNSUPPORTED_FILTER_SEED, "raw unsupported", 2, Some(UNSUPPORTED_JSON)),
        ],
    );

    let store = open(directory.path());
    let loaded = store::load_saved_pr_inbox_filters(&store).expect("loaded");
    assert_eq!(loaded.filters.len(), 1);
    assert_eq!(loaded.rejected.len(), 2);
    let rejected_ids: Vec<&str> =
        loaded.rejected.iter().map(|failure| failure.id.as_str()).collect();
    assert_eq!(
        rejected_ids,
        vec![
            seeded_id(UNDECODABLE_FILTER_SEED).as_str(),
            seeded_id(UNSUPPORTED_FILTER_SEED).as_str()
        ]
    );
}
