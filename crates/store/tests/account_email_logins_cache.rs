use std::collections::HashMap;

use store::{CachedEmailLogins, get_account_email_logins, put_account_email_logins};

const CONNECTION: &str = "connection";
const REPOSITORY: &str = "repository";
const TTL_SECONDS: u64 = 100;

#[test]
fn cached_pairs_persist_and_age_out_of_freshness() {
    let database = store::open_in_memory().expect("open");
    assert!(get_account_email_logins(&database, CONNECTION, REPOSITORY).expect("read").is_none());
    let logins = HashMap::from([("a@example.com".to_owned(), "alice".to_owned())]);
    let cached = CachedEmailLogins { fetched_at_unix: 1_000, logins: logins.clone() };
    put_account_email_logins(&database, CONNECTION, REPOSITORY, &cached).expect("write");
    let read = get_account_email_logins(&database, CONNECTION, REPOSITORY)
        .expect("read")
        .expect("present");
    assert_eq!(read.logins, logins);
    assert!(read.is_fresh(1_000 + TTL_SECONDS, TTL_SECONDS));
    assert!(!read.is_fresh(1_000 + TTL_SECONDS + 1, TTL_SECONDS));
    assert!(get_account_email_logins(&database, CONNECTION, "other").expect("read").is_none());
}
