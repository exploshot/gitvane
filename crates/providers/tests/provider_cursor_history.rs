use std::collections::BTreeSet;

use providers::contract::cursor_history::advance_cursor_history;
use shared_errors::Error;

const HISTORY_LIMIT: &str = "history limit";
const REPEATED_CURSOR: &str = "repeated cursor";

#[test]
fn cursor_history_advances_and_rejects_repeats_or_the_limit() {
    let seen = BTreeSet::from(["first".to_owned(), "second".to_owned()]);
    const EXPECTED_SEEN: usize = 2;
    assert_eq!(seen.len(), EXPECTED_SEEN);

    let advanced =
        advance_cursor_history(&seen, "third", 3, REPEATED_CURSOR, HISTORY_LIMIT).unwrap();
    const EXPECTED_ADVANCED: usize = 3;
    assert_eq!(advanced.len(), EXPECTED_ADVANCED);
    assert!(advanced.contains("first"));
    assert!(advanced.contains("second"));
    assert!(advanced.contains("third"));

    let repeated = advance_cursor_history(&seen, "first", 3, REPEATED_CURSOR, HISTORY_LIMIT);
    assert!(matches!(repeated, Err(Error::Validation { reason }) if reason == REPEATED_CURSOR));

    let bounded = advance_cursor_history(&seen, "third", 2, REPEATED_CURSOR, HISTORY_LIMIT);
    assert!(matches!(bounded, Err(Error::Validation { reason }) if reason == HISTORY_LIMIT));
}
