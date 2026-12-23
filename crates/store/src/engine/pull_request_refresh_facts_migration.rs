use serde::de::DeserializeOwned;
use shared_errors::Error;

use super::{
    registry::{PULL_REQUEST_REFRESH_FACTS, PULL_REQUESTS},
    table::{EngineTable, backfill_index},
};
use crate::sql::PullRequestRefreshFacts;

pub(super) fn backfill_pull_request_refresh_facts<P>(
    table: &mut EngineTable<'_>,
) -> Result<(), Error>
where
    P: DeserializeOwned,
    PullRequestRefreshFacts: for<'a> From<&'a P>,
{
    backfill_index(table, &PULL_REQUESTS, &PULL_REQUEST_REFRESH_FACTS, |stored: &P| {
        let facts = PullRequestRefreshFacts::from(stored);
        (facts.key(), facts)
    })
}
