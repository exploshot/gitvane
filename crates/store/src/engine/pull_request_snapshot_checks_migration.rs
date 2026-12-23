use shared_errors::Error;
use shared_types::pull_request_snapshot::{SnapshotResource, SnapshotResourceState};

use super::{
    keyspace::stored_record,
    pull_request_snapshot_body_bytes_migration::backfill_pull_request_snapshot_body_bytes,
    registry::{PULL_REQUEST_SNAPSHOT_CHECKS, PULL_REQUEST_SNAPSHOT_MANIFESTS},
    table::{EngineTable, clear_prefix, rewrite_keyspace},
};

pub(super) fn clear_pull_request_snapshot_checks(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &PULL_REQUEST_SNAPSHOT_MANIFESTS, without_synced_checks)?;
    clear_prefix(
        table,
        PULL_REQUEST_SNAPSHOT_CHECKS.prefix().bytes,
        PULL_REQUEST_SNAPSHOT_CHECKS.name(),
    )?;
    backfill_pull_request_snapshot_body_bytes(table)
}

fn without_synced_checks(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let mut record = PULL_REQUEST_SNAPSHOT_MANIFESTS.decode_record(stored)?;
    for state in &mut record.value.resources {
        if state.resource == SnapshotResource::CiChecks {
            *state = SnapshotResourceState::pending(SnapshotResource::CiChecks);
        }
    }
    let encoded = PULL_REQUEST_SNAPSHOT_MANIFESTS.encode_value(&record.value)?;
    Ok(stored_record(record.version, &encoded))
}
