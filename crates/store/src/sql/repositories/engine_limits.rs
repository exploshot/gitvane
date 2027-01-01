use shared_errors::{Error, Result};
use text_sources::copy;

use crate::sql::error::list_limit_exceeded;

pub(crate) fn within_limit(
    count: usize,
    limit: i64,
    operation: &'static str,
    table: &'static str,
) -> Result<()> {
    let capacity = usize::try_from(limit)
        .map_err(|_| Error::Validation { reason: copy::LIMIT_UNREPRESENTABLE_STORE.to_owned() })?;
    if count > capacity {
        return Err(list_limit_exceeded(operation, table, limit));
    }
    Ok(())
}
