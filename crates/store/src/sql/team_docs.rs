use shared_errors::{Error, Result, TeamDocumentRejection};

use crate::engine::{RecordKey, TEAM_CHANGE_LOG, TEAM_TRUSTED_DEVICES, WriteSet};
use crate::sql::worker::SqlStore;

const MAX_IDENTIFIER_BYTES: usize = 256;
const TEAM_SNAPSHOT_ID: &str = "snapshot";

fn identifier(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > MAX_IDENTIFIER_BYTES {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::InvalidIdentifier });
    }
    Ok(())
}

pub fn trust_device(store: &SqlStore, device: &str) -> Result<()> {
    identifier(device)?;
    store.durable().put(&TEAM_TRUSTED_DEVICES, &RecordKey::new().text(device), &())
}

pub fn untrust_device(store: &SqlStore, device: &str) -> Result<bool> {
    identifier(device)?;
    store.durable().delete_if_present(&TEAM_TRUSTED_DEVICES, &RecordKey::new().text(device))
}

pub fn list_trusted_devices(store: &SqlStore) -> Result<Vec<String>> {
    store
        .durable()
        .scan(&TEAM_TRUSTED_DEVICES)?
        .into_iter()
        .map(|(key, _)| {
            key.texts()?
                .into_iter()
                .next()
                .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::Decode })
        })
        .collect()
}

pub fn append_team_change(
    store: &SqlStore,
    document: &str,
    change_id: &str,
    change: &[u8],
) -> Result<()> {
    identifier(document)?;
    identifier(change_id)?;
    let key = RecordKey::new().text(document).text(change_id);
    let value = change.to_vec();
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if snapshot.get(&TEAM_CHANGE_LOG, &key)?.is_none() {
            writes.put(&TEAM_CHANGE_LOG, &key, &value)?;
        }
        Ok((writes, ()))
    })
}

pub fn replace_team_snapshot(store: &SqlStore, document: &str, snapshot: &[u8]) -> Result<()> {
    identifier(document)?;
    store.durable().put(
        &TEAM_CHANGE_LOG,
        &RecordKey::new().text(document).text(TEAM_SNAPSHOT_ID),
        &snapshot.to_vec(),
    )
}

pub fn list_team_changes(store: &SqlStore, document: &str) -> Result<Vec<Vec<u8>>> {
    identifier(document)?;
    let mut records = store
        .durable()
        .snapshot()?
        .scan_prefix(&TEAM_CHANGE_LOG, &RecordKey::new().text(document))?
        .into_iter()
        .map(|(_, record)| record)
        .collect::<Vec<_>>();
    records.sort_by_key(|record| record.version);
    Ok(records.into_iter().map(|record| record.value).collect())
}
