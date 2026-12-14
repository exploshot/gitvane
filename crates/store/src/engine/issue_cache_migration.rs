use redb::ReadableTable;
use shared_errors::Error;

use super::table::EngineTable;
use crate::error::store_err;

const RETIRED_JIRA_ISSUES_PREFIX: &[u8] = &[0x31, 0x04];
const RETIRED_ISSUE_PAGES_PREFIX: &[u8] = &[0x31, 0x07];
const RETIRED_SUBJECT: &str = "durable.issue_cache_retired";

pub(super) fn clear_retired_issue_caches(table: &mut EngineTable<'_>) -> Result<(), Error> {
    for prefix in [RETIRED_JIRA_ISSUES_PREFIX, RETIRED_ISSUE_PAGES_PREFIX] {
        let mut stale = Vec::new();
        for entry in table.range(prefix..).map_err(store_err("range", RETIRED_SUBJECT))? {
            let (key, _) = entry.map_err(store_err("iter", RETIRED_SUBJECT))?;
            if !key.value().starts_with(prefix) {
                break;
            }
            stale.push(key.value().to_vec());
        }
        for key in stale {
            table.remove(key.as_slice()).map_err(store_err("remove", RETIRED_SUBJECT))?;
        }
    }
    Ok(())
}
