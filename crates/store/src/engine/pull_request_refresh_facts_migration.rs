use redb::ReadableTable;
use shared_errors::Error;

use super::{
    keyspace::stored_record,
    registry::{PULL_REQUEST_REFRESH_FACTS, PULL_REQUESTS},
    table::EngineTable,
};
use crate::{error::store_err, sql::PullRequestRefreshFacts};

pub(super) fn backfill_pull_request_refresh_facts(
    table: &mut EngineTable<'_>,
) -> Result<(), Error> {
    let prefix = PULL_REQUESTS.prefix().bytes;
    let mut derived = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", PULL_REQUESTS.name()))? {
        let (key, stored) = entry.map_err(store_err("iter", PULL_REQUESTS.name()))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        let record = PULL_REQUESTS.decode_record(stored.value())?;
        let facts = PullRequestRefreshFacts::from(&record.value);
        derived.push((
            PULL_REQUEST_REFRESH_FACTS.physical_key(&facts.key()),
            stored_record(record.version, &PULL_REQUEST_REFRESH_FACTS.encode_value(&facts)?),
        ));
    }
    for (key, record) in derived {
        table
            .insert(key.as_slice(), record.as_slice())
            .map_err(store_err("insert", PULL_REQUEST_REFRESH_FACTS.name()))?;
    }
    Ok(())
}
