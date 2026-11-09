// see NGG-329

use shared_errors::Error;
use shared_types::{PrInboxFilter, PrQuery, PrQueryState};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, RecordKey, SAVED_PR_INBOX_FILTERS, WriteSet};
use store::{
    PrInboxLastUsedFilterRecord, PullRequestInboxBucket, RecordId, SavedPrInboxFilterRecord,
    SqlStore, StoredSavedPrInboxFilter, durable_engine_path, sql_database_path,
};

use crate::sql_support::{BASE_TIMESTAMP, scratch, seeded_id};

const FIRST_FILTER_SEED: &str = "21";
const SECOND_FILTER_SEED: &str = "22";
const THIRD_FILTER_SEED: &str = "23";
const UNDECODABLE_FILTER_SEED: &str = "24";
const UNSUPPORTED_FILTER_SEED: &str = "25";
const MISSING_FILTER_SEED: &str = "26";
const FIRST_FILTER_NAME: &str = "open needles";
const SECOND_FILTER_NAME: &str = "everything";
const RENAMED_FILTER_NAME: &str = "renamed";
const UNDECODABLE_JSON: &str = "not json";
const UNSUPPORTED_JSON: &str = r#"{"unsupported":"octocat"}"#;
const CONTENDED_FILTER_NAME: &str = "contended";
const CONTENDING_FILTER_SEEDS: [&str; 8] = ["31", "32", "33", "34", "35", "36", "37", "38"];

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
    let engine =
        Engine::open(&durable_engine_path(&sql_database_path(directory)), DEFAULT_COMMIT_LIMITS)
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
fn saved_inbox_filters_survive_reopen_in_sort_order() {
    let directory = scratch();
    let later = unfiltered(FIRST_FILTER_SEED, FIRST_FILTER_NAME, 5);
    let earlier = unfiltered(SECOND_FILTER_SEED, SECOND_FILTER_NAME, 1);
    let store = open(directory.path());
    store::upsert_saved_pr_inbox_filter(&store, &later).expect("later saved");
    store::upsert_saved_pr_inbox_filter(&store, &earlier).expect("earlier saved");
    close(store);

    let reopened = open(directory.path());
    let loaded = store::load_saved_pr_inbox_filters(&reopened).expect("loaded");
    assert_eq!(loaded.filters.len(), 2);
    assert_eq!(loaded.filters, vec![earlier, later]);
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

#[test]
fn the_last_used_inbox_filter_is_absent_then_replaced_and_survives_its_saved_filter() {
    let directory = scratch();
    let store = open(directory.path());
    assert_eq!(store::get_pr_inbox_last_used_filter(&store).expect("empty get"), None);

    let saved = needle_filter(FIRST_FILTER_SEED, FIRST_FILTER_NAME, 0);
    store::upsert_saved_pr_inbox_filter(&store, &saved).expect("saved");
    let first = PrInboxLastUsedFilterRecord {
        bucket: PullRequestInboxBucket::Authored,
        filter: saved.filter.clone(),
        saved_filter_id: Some(saved.id.clone()),
        updated_at: BASE_TIMESTAMP,
    };
    store::set_pr_inbox_last_used_filter(&store, &first).expect("first set");
    assert_eq!(
        store::get_pr_inbox_last_used_filter(&store).expect("first get"),
        Some(first.clone())
    );

    let replaced = PrInboxLastUsedFilterRecord {
        bucket: PullRequestInboxBucket::ReviewRequested,
        filter: PrInboxFilter { query: None, include_drafts: true },
        saved_filter_id: None,
        updated_at: BASE_TIMESTAMP + 1,
    };
    store::set_pr_inbox_last_used_filter(&store, &replaced).expect("replaced");
    assert_eq!(
        store::get_pr_inbox_last_used_filter(&store).expect("replaced get"),
        Some(replaced.clone())
    );

    let dangling = PrInboxLastUsedFilterRecord {
        saved_filter_id: Some(seeded_id(MISSING_FILTER_SEED)),
        ..first.clone()
    };
    assert!(store::set_pr_inbox_last_used_filter(&store, &dangling).is_err());
    assert_eq!(
        store::get_pr_inbox_last_used_filter(&store).expect("unchanged get"),
        Some(replaced)
    );

    store::set_pr_inbox_last_used_filter(&store, &first).expect("re-linked");
    store::delete_saved_pr_inbox_filter(&store, &saved.id).expect("saved deleted");
    let unlinked = store::get_pr_inbox_last_used_filter(&store)
        .expect("unlinked get")
        .expect("last used survives its saved filter");
    assert_eq!(unlinked.saved_filter_id, None);
    assert_eq!(unlinked.filter, saved.filter);
}

#[test]
fn concurrent_upserts_from_peer_stores_claim_a_saved_filter_name_once() {
    let directory = scratch();
    let stores = [
        std::sync::Arc::new(open(directory.path())),
        std::sync::Arc::new(store::open_peer_sql_store(directory.path()).expect("open peer")),
    ];
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(CONTENDING_FILTER_SEEDS.len()));
    let writers: Vec<_> = CONTENDING_FILTER_SEEDS
        .iter()
        .enumerate()
        .map(|(position, seed)| {
            let store = std::sync::Arc::clone(&stores[position % stores.len()]);
            let barrier = std::sync::Arc::clone(&barrier);
            let record = unfiltered(seed, CONTENDED_FILTER_NAME, 0);
            std::thread::spawn(move || {
                barrier.wait();
                store::upsert_saved_pr_inbox_filter(&store, &record)
            })
        })
        .collect();
    let outcomes: Vec<_> =
        writers.into_iter().map(|writer| writer.join().expect("writer joined")).collect();
    assert_eq!(outcomes.len(), CONTENDING_FILTER_SEEDS.len());
    assert!(outcomes.len() > 1);
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    assert!(
        outcomes
            .iter()
            .filter_map(|outcome| outcome.as_ref().err())
            .all(|error| matches!(error, Error::Validation { .. }))
    );
    for store in &stores {
        let loaded = store::load_saved_pr_inbox_filters(store).expect("loaded");
        assert_eq!(loaded.filters.len(), 1);
        assert_eq!(loaded.filters[0].name, CONTENDED_FILTER_NAME);
    }
}
