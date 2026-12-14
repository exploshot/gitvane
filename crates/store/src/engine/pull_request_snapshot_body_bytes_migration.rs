use redb::ReadableTable;
use shared_errors::Error;

use super::{
    keyspace::{Keyspace, RecordVersion, stored_record},
    registry::{
        PULL_REQUEST_SNAPSHOT_BODY_BYTES, PULL_REQUEST_SNAPSHOT_CHECKS,
        PULL_REQUEST_SNAPSHOT_COMMENTS, PULL_REQUEST_SNAPSHOT_COMMITS, PULL_REQUEST_SNAPSHOT_FILES,
        PULL_REQUEST_SNAPSHOT_MANIFESTS,
    },
    table::EngineTable,
};
use crate::error::{store_err, store_failure};

const TOTAL_OVERFLOW: &str = "snapshot body bytes overflow";

pub(super) fn backfill_pull_request_snapshot_body_bytes(
    table: &mut EngineTable<'_>,
) -> Result<(), Error> {
    let manifests = manifest_keys(table)?;
    let mut totals = Vec::with_capacity(manifests.len());
    for manifest in manifests {
        let mut total = 0u64;
        for keyspace in [
            &PULL_REQUEST_SNAPSHOT_COMMENTS,
            &PULL_REQUEST_SNAPSHOT_CHECKS,
            &PULL_REQUEST_SNAPSHOT_FILES,
            &PULL_REQUEST_SNAPSHOT_COMMITS,
        ] {
            total = total
                .checked_add(keyspace_bytes(table, keyspace, &manifest)?)
                .ok_or_else(|| store_failure("migrate", keyspace.name(), TOTAL_OVERFLOW))?;
        }
        totals.push((manifest, total));
    }
    for (manifest, total) in totals {
        let name = PULL_REQUEST_SNAPSHOT_BODY_BYTES.name();
        let encoded = PULL_REQUEST_SNAPSHOT_BODY_BYTES.encode_value(&total)?;
        let physical =
            [PULL_REQUEST_SNAPSHOT_BODY_BYTES.prefix().bytes, manifest.as_slice()].concat();
        table
            .insert(physical.as_slice(), stored_record(RecordVersion::ABSENT, &encoded).as_slice())
            .map_err(store_err("insert", name))?;
    }
    Ok(())
}

fn manifest_keys(table: &EngineTable<'_>) -> Result<Vec<Vec<u8>>, Error> {
    let prefix = PULL_REQUEST_SNAPSHOT_MANIFESTS.prefix().bytes;
    let name = PULL_REQUEST_SNAPSHOT_MANIFESTS.name();
    let mut keys = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", name))? {
        let (key, _) = entry.map_err(store_err("iter", name))?;
        let Some(logical) = key.value().strip_prefix(prefix) else {
            break;
        };
        keys.push(logical.to_vec());
    }
    Ok(keys)
}

fn keyspace_bytes(
    table: &EngineTable<'_>,
    keyspace: &Keyspace<String>,
    manifest: &[u8],
) -> Result<u64, Error> {
    let start = [keyspace.prefix().bytes, manifest].concat();
    let name = keyspace.name();
    let mut total = 0u64;
    for entry in table.range(start.as_slice()..).map_err(store_err("range", name))? {
        let (key, stored) = entry.map_err(store_err("iter", name))?;
        if !key.value().starts_with(&start) {
            break;
        }
        let decoded = keyspace.decode_record(stored.value())?.value;
        let logical = key.value().len() - keyspace.prefix().bytes.len();
        total = total
            .checked_add((logical + decoded.len()) as u64)
            .ok_or_else(|| store_failure("migrate", name, TOTAL_OVERFLOW))?;
    }
    Ok(total)
}
