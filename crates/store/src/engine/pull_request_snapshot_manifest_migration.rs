use serde::Deserialize;
use shared_errors::Error;
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotResource, SnapshotResourceState,
};

use super::{
    keyspace::{split_record, stored_record},
    registry::PULL_REQUEST_SNAPSHOT_MANIFESTS,
    table::{EngineTable, rewrite_keyspace},
};
use crate::error::{store_err, store_failure};

const LEGACY_VALUE_FORMAT: u8 = 1;

#[derive(Deserialize)]
struct LegacyResourceState {
    resource: SnapshotResource,
    cursor: Option<String>,
    validator: Option<String>,
    fetched_at: Option<i64>,
    complete: bool,
}

#[derive(Deserialize)]
struct LegacyManifest {
    key: PullRequestSnapshotKey,
    provider_account_id: String,
    head_oid: String,
    base_oid: Option<String>,
    pinned_at: i64,
    resources: Vec<LegacyResourceState>,
}

pub(super) fn upgrade_pull_request_snapshot_manifests(
    table: &mut EngineTable<'_>,
) -> Result<(), Error> {
    rewrite_keyspace(table, &PULL_REQUEST_SNAPSHOT_MANIFESTS, upgraded_record)
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let name = PULL_REQUEST_SNAPSHOT_MANIFESTS.name();
    let (version, value) = split_record(stored, name)?;
    let (format, payload) = value
        .split_first()
        .ok_or_else(|| store_failure("migrate", name, "value format byte missing"))?;
    if *format != LEGACY_VALUE_FORMAT {
        return Err(Error::Migration {
            version_found: u32::from(*format),
            version_expected: u32::from(LEGACY_VALUE_FORMAT),
        });
    }
    let legacy: LegacyManifest =
        postcard::from_bytes(payload).map_err(store_err("decode", name))?;
    let encoded = PULL_REQUEST_SNAPSHOT_MANIFESTS.encode_value(&upgraded(legacy))?;
    Ok(stored_record(version, &encoded))
}

fn upgraded(legacy: LegacyManifest) -> PullRequestSnapshotManifest {
    let resources = legacy
        .resources
        .into_iter()
        .map(|state| SnapshotResourceState {
            resource: state.resource,
            cursor: state.cursor,
            validator: state.validator,
            fetched_at: state.fetched_at,
            complete: state.complete,
            synced_head: state.complete.then(|| legacy.head_oid.clone()),
            server_cursor_at: None,
            swept_at: None,
        })
        .collect();
    PullRequestSnapshotManifest {
        key: legacy.key,
        provider_account_id: legacy.provider_account_id,
        head_oid: legacy.head_oid,
        base_oid: legacy.base_oid,
        pinned_at: legacy.pinned_at,
        resources,
        pinned: true,
        opened_at: legacy.pinned_at,
    }
}
