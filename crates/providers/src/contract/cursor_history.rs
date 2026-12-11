use std::collections::BTreeSet;

use shared_errors::Result;

use crate::wire::invalid;

pub fn advance_cursor_history(
    seen_cursors: &BTreeSet<String>,
    next_cursor: &str,
    limit: usize,
    repeated_cursor_error: &str,
    history_limit_error: &str,
) -> Result<BTreeSet<String>> {
    if seen_cursors.contains(next_cursor) {
        return Err(invalid(repeated_cursor_error));
    }
    if seen_cursors.len() >= limit {
        return Err(invalid(history_limit_error));
    }
    let mut history = seen_cursors.clone();
    history.insert(next_cursor.to_owned());
    Ok(history)
}
