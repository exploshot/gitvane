use shared_errors::Error;

use super::{
    registry::{PULL_REQUEST_REFRESH_FACTS, PULL_REQUESTS},
    table::{EngineTable, backfill_index},
};
use crate::sql::PullRequestRefreshFacts;

pub(super) fn backfill_pull_request_refresh_facts(
    table: &mut EngineTable<'_>,
) -> Result<(), Error> {
    backfill_index(table, &PULL_REQUESTS, &PULL_REQUEST_REFRESH_FACTS, |pull_request| {
        let facts = PullRequestRefreshFacts::from(pull_request);
        (facts.key(), facts)
    })
}
