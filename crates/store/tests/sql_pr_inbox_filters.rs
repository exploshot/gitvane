// see NGG-329

use shared_types::ConditionalValidatorRecord;

use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};

use crate::sql_support::{BASE_TIMESTAMP, scratch};

const ENGINE_FILE: &str = "engine.redb";
const ACCOUNT_SCOPE: &str = "github.com/4711";
const OTHER_ACCOUNT_SCOPE: &str = "github.com/4712";
const REQUEST_KEY: &str = "https://api.github.com/user/pulls";
const FIRST_ETAG: &str = "\"etag-1\"";
const SECOND_ETAG: &str = "\"etag-2\"";
const LAST_MODIFIED: &str = "Wed, 16 Sep 2026 10:00:00 GMT";

fn open_in(directory: &std::path::Path) -> Engine {
    Engine::open(&directory.join(ENGINE_FILE), DEFAULT_COMMIT_LIMITS).expect("open engine")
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
fn a_conditional_validator_keeps_only_the_latest_value_per_scope_and_key() {
    let directory = scratch();
    let connection = open_in(directory.path());
    assert!(
        store::load_conditional_validators(&connection, ACCOUNT_SCOPE)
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
    assert_eq!(store::upsert_conditional_validator(&connection, &first).expect("first"), 0);
    assert_eq!(store::upsert_conditional_validator(&connection, &other).expect("other"), 0);

    let second = validator(ACCOUNT_SCOPE, REQUEST_KEY, SECOND_ETAG, BASE_TIMESTAMP + 1);
    assert_eq!(store::upsert_conditional_validator(&connection, &second).expect("second"), 0);

    let loaded = store::load_conditional_validators(&connection, ACCOUNT_SCOPE).expect("loaded");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded, vec![second]);
    let foreign =
        store::load_conditional_validators(&connection, OTHER_ACCOUNT_SCOPE).expect("foreign");
    assert_eq!(foreign.len(), 1);
    assert_eq!(foreign, vec![other]);

    let negative = validator(ACCOUNT_SCOPE, REQUEST_KEY, FIRST_ETAG, -1);
    assert!(store::upsert_conditional_validator(&connection, &negative).is_err());
    assert_eq!(
        store::load_conditional_validators(&connection, ACCOUNT_SCOPE).expect("unchanged").len(),
        1
    );
    assert!(store::load_conditional_validators(&connection, "").is_err());
}
