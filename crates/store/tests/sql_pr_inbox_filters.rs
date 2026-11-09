// see NGG-329

use shared_types::{ConditionalValidatorRecord, MAX_CONDITIONAL_VALIDATORS};

use crate::sql_support::{BASE_TIMESTAMP, open_in, scratch};

const ACCOUNT_SCOPE: &str = "github.com/4711";
const OTHER_ACCOUNT_SCOPE: &str = "github.com/4712";
const REQUEST_KEY: &str = "https://api.github.com/user/pulls";
const OTHER_REQUEST_KEY: &str = "https://api.github.com/user/issues";
const PAGED_REQUEST_KEY_PREFIX: &str = "https://api.github.com/search/issues?page=";
const FIRST_ETAG: &str = "\"etag-1\"";
const SECOND_ETAG: &str = "\"etag-2\"";
const LAST_MODIFIED: &str = "Wed, 16 Sep 2026 10:00:00 GMT";
const EVICTION_OVERFLOW: usize = 1;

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
fn a_conditional_validator_keeps_only_the_latest_value_per_scope_and_key() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    assert!(
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE)
            .expect("empty load")
            .is_empty()
    );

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
    assert!(
        store::load_conditional_validators(&mut connection, ACCOUNT_SCOPE)
            .expect("scope emptied")
            .is_empty()
    );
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
    assert!(
        loaded.iter().all(|record| record.request_key() != format!("{PAGED_REQUEST_KEY_PREFIX}0"))
    );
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
