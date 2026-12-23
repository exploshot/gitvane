use std::collections::HashSet;

use redb::ReadableTable;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::pull_request_snapshot::{SnapshotResource, SnapshotResourceState};

use super::{
    keyspace::{Keyspace, stored_record},
    pull_request_snapshot_body_bytes_migration::backfill_pull_request_snapshot_body_bytes,
    registry::{
        PROVIDER_ACCOUNTS, PROVIDER_REPOSITORIES, PULL_REQUEST_SNAPSHOT_CHECKS,
        PULL_REQUEST_SNAPSHOT_MANIFESTS, PULL_REQUESTS,
    },
    table::{EngineTable, clear_prefix, rewrite_keyspace},
};
use crate::error::store_err;
use crate::sql::{
    StoredProviderKind, deserialize_pull_request_display, serialize_pull_request_display,
};

pub(super) fn clear_pull_request_checks(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &PULL_REQUEST_SNAPSHOT_MANIFESTS, without_synced_checks)?;
    clear_prefix(
        table,
        PULL_REQUEST_SNAPSHOT_CHECKS.prefix().bytes,
        PULL_REQUEST_SNAPSHOT_CHECKS.name(),
    )?;
    clear_gitlab_list_checks(table)?;
    backfill_pull_request_snapshot_body_bytes(table)
}

fn clear_gitlab_list_checks(table: &mut EngineTable<'_>) -> Result<(), Error> {
    let accounts: HashSet<_> = values(table, &PROVIDER_ACCOUNTS)?
        .into_iter()
        .filter(|account| account.provider_kind == StoredProviderKind::GitLab)
        .map(|account| account.id)
        .collect();
    let repositories: HashSet<_> = values(table, &PROVIDER_REPOSITORIES)?
        .into_iter()
        .filter(|known| accounts.contains(&known.repository.provider_account_id))
        .map(|known| known.repository.id)
        .collect();
    rewrite_keyspace(table, &PULL_REQUESTS, |stored| {
        let mut record = PULL_REQUESTS.decode_record(stored)?;
        if !repositories.contains(&record.value.view.provider_repository_id) {
            return Ok(stored.to_vec());
        }
        record.value.view.ci_status = None;
        if let Some(raw) = &record.value.display_json {
            let mut display = deserialize_pull_request_display(raw)?;
            display.ci_rollup = None;
            record.value.display_json = Some(serialize_pull_request_display(&display)?);
        }
        Ok(stored_record(record.version, &PULL_REQUESTS.encode_value(&record.value)?))
    })
}

fn values<V: DeserializeOwned>(
    table: &EngineTable<'_>,
    keyspace: &Keyspace<V>,
) -> Result<Vec<V>, Error> {
    let prefix = keyspace.prefix().bytes;
    let mut values = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", keyspace.name()))? {
        let (key, stored) = entry.map_err(store_err("iter", keyspace.name()))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        values.push(keyspace.decode_record(stored.value())?.value);
    }
    Ok(values)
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
