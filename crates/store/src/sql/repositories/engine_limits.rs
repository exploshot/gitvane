use shared_errors::{Error, Result};

use crate::sql::error::list_limit_exceeded;

const LIMIT_UNREPRESENTABLE: &str = "list limit is unrepresentable";

pub(crate) fn within_limit(
    count: usize,
    limit: i64,
    operation: &'static str,
    table: &'static str,
) -> Result<()> {
    let capacity = usize::try_from(limit)
        .map_err(|_| Error::Validation { reason: LIMIT_UNREPRESENTABLE.to_owned() })?;
    if count > capacity {
        return Err(list_limit_exceeded(operation, table, limit));
    }
    Ok(())
}
