use shared_errors::Error;

use super::table::{EngineTable, clear_prefix};

const RETIRED_JIRA_ISSUES_PREFIX: &[u8] = &[0x31, 0x04];
const RETIRED_ISSUE_PAGES_PREFIX: &[u8] = &[0x31, 0x07];
const RETIRED_SUBJECT: &str = "durable.issue_cache_retired";

pub(super) fn clear_retired_issue_caches(table: &mut EngineTable<'_>) -> Result<(), Error> {
    [RETIRED_JIRA_ISSUES_PREFIX, RETIRED_ISSUE_PAGES_PREFIX]
        .into_iter()
        .try_for_each(|prefix| clear_prefix(table, prefix, RETIRED_SUBJECT))
}
