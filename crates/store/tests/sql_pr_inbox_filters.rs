// see NGG-329
mod sql_support;

use diesel::prelude::*;
use shared_errors::{Error, SavedPrViewRejection};
use shared_types::{
    ConditionalValidatorRecord, PrInboxFilter, PrQuery, PrQueryState, MAX_CONDITIONAL_VALIDATORS,
};
use store::{
    PrInboxLastUsedFilterRecord, PullRequestInboxBucket, RecordId, SavedPrInboxFilterRecord,
};

use crate::sql_support::{open_in, scratch, seeded_id, BASE_TIMESTAMP};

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
const UNSUPPORTED_JSON: &str = r#"{"assignee":"octocat"}"#;
const RAW_SAVED_FILTER_INSERT: &str = "INSERT INTO saved_pr_inbox_filter \
     (id, name, validated_filter_json, include_drafts, sort_order, updated_at) \
     VALUES ($1, $2, $3, 0, $4, 0)";
const ACCOUNT_SCOPE: &str = "github.com/4711";
const OTHER_ACCOUNT_SCOPE: &str = "github.com/4712";
const REQUEST_KEY: &str = "https://api.github.com/user/pulls";
const OTHER_REQUEST_KEY: &str = "https://api.github.com/user/issues";
const PAGED_REQUEST_KEY_PREFIX: &str = "https://api.github.com/search/issues?page=";
const FIRST_ETAG: &str = "\"etag-1\"";
const SECOND_ETAG: &str = "\"etag-2\"";
const LAST_MODIFIED: &str = "Wed, 16 Sep 2026 10:00:00 GMT";
const EVICTION_OVERFLOW: usize = 1;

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

fn saved_ids(connection: &mut SqliteConnection) -> Vec<RecordId> {
    store::load_saved_pr_inbox_filters(connection)
        .expect("saved inbox filters loaded")
        .filters
        .into_iter()
        .map(|record| record.id)
        .collect()
}

fn insert_raw_saved_filter(
    connection: &mut SqliteConnection,
    id_seed: &str,
    json: &str,
    sort_order: i32,
) {
    diesel::sql_query(RAW_SAVED_FILTER_INSERT)
        .bind::<diesel::sql_types::Text, _>(seeded_id(id_seed).as_str())
        .bind::<diesel::sql_types::Text, _>(format!("raw {id_seed}"))
        .bind::<diesel::sql_types::Text, _>(json)
        .bind::<diesel::sql_types::Integer, _>(sort_order)
        .execute(connection)
        .expect("raw saved inbox filter inserted");
}

fn validator(scope: &str, key: &str, etag: &str, stored_at: i64) -> ConditionalValidatorRecord {
    ConditionalValidatorRecord::new(
        scope.to_string(),
        key.to_string(),
        Some(etag.to_string()),
        None,
        stored_at,
    )
    .expect("conditional validator record")
}

#[test]
fn saved_inbox_filters_round_trip_update_and_delete() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first = needle_filter(FIRST_FILTER_SEED, FIRST_FILTER_NAME, 0);
    let second = unfiltered(SECOND_FILTER_SEED, SECOND_FILTER_NAME, 1);

    store::upsert_saved_pr_inbox_filter(&mut connection, &first).expect("first saved");
    store::upsert_saved_pr_inbox_filter(&mut connection, &second).expect("second saved");
    let loaded = store::load_saved_pr_inbox_filters(&mut connection).expect("loaded");
    assert_eq!(loaded.filters.len(), 2);
    assert!(loaded.rejected.is_empty());
    assert!(!loaded.truncated);
    assert_eq!(loaded.filters, vec![first.clone(), second.clone()]);

    let renamed = SavedPrInboxFilterRecord {
        name: RENAMED_FILTER_NAME.to_string(),
        updated_at: BASE_TIMESTAMP + 1,
        ..first.clone()
    };
    store::upsert_saved_pr_inbox_filter(&mut connection, &renamed).expect("renamed");
    let reloaded = store::load_saved_pr_inbox_filters(&mut connection).expect("reloaded");
    assert_eq!(reloaded.filters.len(), 2);
    assert_eq!(reloaded.filters[0], renamed);

    let conflicting = unfiltered(THIRD_FILTER_SEED, SECOND_FILTER_NAME, 2);
    assert!(matches!(
        store::upsert_saved_pr_inbox_filter(&mut connection, &conflicting),
        Err(Error::Validation { .. })
    ));
    let negative = SavedPrInboxFilterRecord { updated_at: -1, ..first.clone() };
    assert!(store::upsert_saved_pr_inbox_filter(&mut connection, &negative).is_err());
    let unsupported = SavedPrInboxFilterRecord {
        filter: PrInboxFilter {
            query: Some(PrQuery::Assignee("octocat".to_string())),
            include_drafts: false,
        },
        ..unfiltered(THIRD_FILTER_SEED, RENAMED_FILTER_NAME, 2)
    };
    assert!(store::upsert_saved_pr_inbox_filter(&mut connection, &unsupported).is_err());
    assert_eq!(saved_ids(&mut connection).len(), 2);

    store::delete_saved_pr_inbox_filter(&mut connection, &first.id).expect("first deleted");
    let remaining = saved_ids(&mut connection);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining, vec![second.id.clone()]);
    assert!(store::delete_saved_pr_inbox_filter(&mut connection, &first.id).is_err());
}

#[test]
fn undecodable_or_unsupported_saved_inbox_filters_are_reported_not_dropped() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    store::upsert_saved_pr_inbox_filter(
        &mut connection,
        &needle_filter(FIRST_FILTER_SEED, FIRST_FILTER_NAME, 0),
    )
    .expect("valid filter saved");
    insert_raw_saved_filter(&mut connection, UNDECODABLE_FILTER_SEED, UNDECODABLE_JSON, 1);
    insert_raw_saved_filter(&mut connection, UNSUPPORTED_FILTER_SEED, UNSUPPORTED_JSON, 2);

    let loaded = store::load_saved_pr_inbox_filters(&mut connection).expect("loaded");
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
fn reordering_saved_inbox_filters_requires_every_distinct_id() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first = needle_filter(FIRST_FILTER_SEED, FIRST_FILTER_NAME, 0);
    let second = unfiltered(SECOND_FILTER_SEED, SECOND_FILTER_NAME, 1);
    store::upsert_saved_pr_inbox_filter(&mut connection, &first).expect("first saved");
    store::upsert_saved_pr_inbox_filter(&mut connection, &second).expect("second saved");
    assert_eq!(saved_ids(&mut connection), vec![first.id.clone(), second.id.clone()]);

    store::reorder_saved_pr_inbox_filters(
        &mut connection,
        &[second.id.clone(), first.id.clone()],
        BASE_TIMESTAMP + 1,
    )
    .expect("reordered");
    let reordered = saved_ids(&mut connection);
    assert_eq!(reordered.len(), 2);
    assert_eq!(reordered, vec![second.id.clone(), first.id.clone()]);

    assert!(matches!(
        store::reorder_saved_pr_inbox_filters(
            &mut connection,
            &[first.id.clone(), first.id.clone()],
            BASE_TIMESTAMP
        ),
        Err(Error::SavedPrView { reason: SavedPrViewRejection::DuplicateInOrder { .. } })
    ));
    assert!(matches!(
        store::reorder_saved_pr_inbox_filters(
            &mut connection,
            std::slice::from_ref(&first.id),
            BASE_TIMESTAMP,
        ),
        Err(Error::SavedPrView { reason: SavedPrViewRejection::OrderIncomplete { .. } })
    ));
    assert!(store::reorder_saved_pr_inbox_filters(
        &mut connection,
        &[first.id.clone(), seeded_id(MISSING_FILTER_SEED)],
        BASE_TIMESTAMP
    )
    .is_err());
    assert_eq!(saved_ids(&mut connection), vec![second.id, first.id]);
}

#[test]
fn the_last_used_inbox_filter_is_absent_then_replaced_and_survives_its_saved_filter() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    assert_eq!(store::get_pr_inbox_last_used_filter(&mut connection).expect("empty get"), None);

    let saved = needle_filter(FIRST_FILTER_SEED, FIRST_FILTER_NAME, 0);
    store::upsert_saved_pr_inbox_filter(&mut connection, &saved).expect("saved");
    let first = PrInboxLastUsedFilterRecord {
        bucket: PullRequestInboxBucket::Authored,
        filter: saved.filter.clone(),
        saved_filter_id: Some(saved.id.clone()),
        updated_at: BASE_TIMESTAMP,
    };
    store::set_pr_inbox_last_used_filter(&mut connection, &first).expect("first set");
    assert_eq!(
        store::get_pr_inbox_last_used_filter(&mut connection).expect("first get"),
        Some(first.clone())
    );

    let replaced = PrInboxLastUsedFilterRecord {
        bucket: PullRequestInboxBucket::ReviewRequested,
        filter: PrInboxFilter { query: None, include_drafts: true },
        saved_filter_id: None,
        updated_at: BASE_TIMESTAMP + 1,
    };
    store::set_pr_inbox_last_used_filter(&mut connection, &replaced).expect("replaced");
    assert_eq!(
        store::get_pr_inbox_last_used_filter(&mut connection).expect("replaced get"),
        Some(replaced.clone())
    );

    let dangling = PrInboxLastUsedFilterRecord {
        saved_filter_id: Some(seeded_id(MISSING_FILTER_SEED)),
        ..first.clone()
    };
    assert!(store::set_pr_inbox_last_used_filter(&mut connection, &dangling).is_err());
    assert_eq!(
        store::get_pr_inbox_last_used_filter(&mut connection).expect("unchanged get"),
        Some(replaced)
    );

    store::set_pr_inbox_last_used_filter(&mut connection, &first).expect("re-linked");
    store::delete_saved_pr_inbox_filter(&mut connection, &saved.id).expect("saved deleted");
    let unlinked = store::get_pr_inbox_last_used_filter(&mut connection)
        .expect("unlinked get")
        .expect("last used survives its saved filter");
    assert_eq!(unlinked.saved_filter_id, None);
    assert_eq!(unlinked.filter, saved.filter);
}

#[test]
fn a_conditional_validator_keeps_only_the_latest_value_per_scope_and_key() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    assert!(store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE)
        .expect("empty load")
        .is_empty());

    let first = validator(ACCOUNT_SCOPE, REQUEST_KEY, FIRST_ETAG, BASE_TIMESTAMP);
    let other = ConditionalValidatorRecord::new(
        OTHER_ACCOUNT_SCOPE.to_string(),
        REQUEST_KEY.to_string(),
        None,
        Some(LAST_MODIFIED.to_string()),
        BASE_TIMESTAMP,
    )
    .expect("last-modified validator");
    assert_eq!(store::upsert_conditional_validator(&mut connection, &first).expect("first"), 0);
    assert_eq!(store::upsert_conditional_validator(&mut connection, &other).expect("other"), 0);

    let second = validator(ACCOUNT_SCOPE, REQUEST_KEY, SECOND_ETAG, BASE_TIMESTAMP + 1);
    assert_eq!(store::upsert_conditional_validator(&mut connection, &second).expect("second"), 0);

    let loaded =
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE).expect("loaded");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded, vec![second]);
    let foreign =
        store::load_conditional_validators(&mut connection, OTHER_ACCOUNT_SCOPE).expect("foreign");
    assert_eq!(foreign.len(), 1);
    assert_eq!(foreign, vec![other]);

    let negative = validator(ACCOUNT_SCOPE, REQUEST_KEY, FIRST_ETAG, -1);
    assert!(store::upsert_conditional_validator(&mut connection, &negative).is_err());
    assert_eq!(
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE)
            .expect("unchanged")
            .len(),
        1
    );
    assert!(store::load_conditional_validators(&mut connection, "").is_err());
}

#[test]
fn conditional_validators_are_deleted_by_key_and_by_scope() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let kept = validator(ACCOUNT_SCOPE, OTHER_REQUEST_KEY, FIRST_ETAG, BASE_TIMESTAMP);
    let removed = validator(ACCOUNT_SCOPE, REQUEST_KEY, FIRST_ETAG, BASE_TIMESTAMP + 1);
    let foreign = validator(OTHER_ACCOUNT_SCOPE, REQUEST_KEY, SECOND_ETAG, BASE_TIMESTAMP);
    for record in [&kept, &removed, &foreign] {
        store::upsert_conditional_validator(&mut connection, record).expect("seeded");
    }
    assert_eq!(
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE).expect("seeded").len(),
        2
    );

    assert_eq!(
        store::delete_conditional_validator(&mut connection, ACCOUNT_SCOPE, REQUEST_KEY)
            .expect("deleted"),
        1
    );
    assert_eq!(
        store::delete_conditional_validator(&mut connection, ACCOUNT_SCOPE, REQUEST_KEY)
            .expect("already absent"),
        0
    );
    let remaining =
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE).expect("remaining");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining, vec![kept]);

    assert_eq!(
        store::delete_conditional_validators_for_scope(&mut connection, ACCOUNT_SCOPE)
            .expect("scope deleted"),
        1
    );
    assert!(store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE)
        .expect("scope emptied")
        .is_empty());
    let untouched =
        store::load_conditional_validators(&mut connection, OTHER_ACCOUNT_SCOPE).expect("foreign");
    assert_eq!(untouched.len(), 1);
    assert_eq!(untouched, vec![foreign]);
    assert!(store::delete_conditional_validators_for_scope(&mut connection, "").is_err());
}

#[test]
fn conditional_validators_beyond_capacity_evict_the_oldest_of_their_own_scope() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let foreign = validator(OTHER_ACCOUNT_SCOPE, REQUEST_KEY, SECOND_ETAG, 0);
    store::upsert_conditional_validator(&mut connection, &foreign).expect("foreign seeded");
    let total = MAX_CONDITIONAL_VALIDATORS + EVICTION_OVERFLOW;
    let mut evicted = 0usize;
    for index in 0..total {
        let stored_at = BASE_TIMESTAMP + i64::try_from(index).expect("index fits i64");
        let record = validator(
            ACCOUNT_SCOPE,
            &format!("{PAGED_REQUEST_KEY_PREFIX}{index}"),
            FIRST_ETAG,
            stored_at,
        );
        evicted += store::upsert_conditional_validator(&mut connection, &record).expect("upserted");
    }
    assert_eq!(evicted, EVICTION_OVERFLOW);

    let loaded =
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE).expect("loaded");
    assert_eq!(loaded.len(), MAX_CONDITIONAL_VALIDATORS);
    assert!(loaded
        .iter()
        .all(|record| record.request_key() != format!("{PAGED_REQUEST_KEY_PREFIX}0")));
    assert_eq!(loaded[0].request_key(), format!("{PAGED_REQUEST_KEY_PREFIX}{}", total - 1));
    let survivors =
        store::load_conditional_validators(&mut connection, OTHER_ACCOUNT_SCOPE).expect("foreign");
    assert_eq!(survivors.len(), 1);
    assert_eq!(survivors, vec![foreign]);
}

#[test]
fn conditional_validators_with_equal_timestamps_use_request_key_for_load_and_eviction() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let tied_keys = [
        format!("{PAGED_REQUEST_KEY_PREFIX}c"),
        format!("{PAGED_REQUEST_KEY_PREFIX}a"),
        format!("{PAGED_REQUEST_KEY_PREFIX}b"),
    ];
    for request_key in &tied_keys {
        let record = validator(ACCOUNT_SCOPE, request_key, FIRST_ETAG, BASE_TIMESTAMP);
        assert_eq!(
            store::upsert_conditional_validator(&mut connection, &record).expect("seeded"),
            0
        );
    }
    let loaded =
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE).expect("loaded");
    assert!(!loaded.is_empty());
    assert_eq!(loaded.len(), tied_keys.len());
    let loaded_keys: Vec<_> = loaded.iter().map(|record| record.request_key()).collect();
    assert_eq!(loaded_keys, [tied_keys[1].as_str(), tied_keys[2].as_str(), tied_keys[0].as_str()]);

    for index in tied_keys.len()..MAX_CONDITIONAL_VALIDATORS {
        let record = validator(
            ACCOUNT_SCOPE,
            &format!("{PAGED_REQUEST_KEY_PREFIX}{index}"),
            FIRST_ETAG,
            BASE_TIMESTAMP + 1,
        );
        assert_eq!(
            store::upsert_conditional_validator(&mut connection, &record).expect("filled"),
            0
        );
    }
    let overflow = validator(
        ACCOUNT_SCOPE,
        &format!("{PAGED_REQUEST_KEY_PREFIX}overflow"),
        FIRST_ETAG,
        BASE_TIMESTAMP + 2,
    );
    assert_eq!(
        store::upsert_conditional_validator(&mut connection, &overflow).expect("evicted"),
        1
    );
    let survivors =
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE).expect("survivors");
    assert_eq!(survivors.len(), MAX_CONDITIONAL_VALIDATORS);
    let survivor_keys: Vec<_> = survivors.iter().map(|record| record.request_key()).collect();
    assert!(!survivor_keys.contains(&tied_keys[1].as_str()));
    assert!(survivor_keys.contains(&tied_keys[2].as_str()));
    assert!(survivor_keys.contains(&tied_keys[0].as_str()));
}
