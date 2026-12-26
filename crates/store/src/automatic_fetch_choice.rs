use std::collections::BTreeMap;
use std::path::Path;

use shared_errors::Result;
use shared_types::automatic_fetch::AutomaticFetchChoice;

use crate::SqlStore;
use crate::engine::{AUTOMATIC_FETCH_CHOICES, RecordKey};
use crate::error::store_failure;
use crate::sql::payload_bytes_of;

fn repository_key(common: &Path) -> Result<RecordKey> {
    let common = common.to_str().ok_or_else(|| {
        store_failure("validate", AUTOMATIC_FETCH_CHOICES.name(), "repository path is not UTF-8")
    })?;
    Ok(RecordKey::new().text(common))
}

pub fn automatic_fetch_choices(
    store: &SqlStore,
    common: &Path,
) -> Result<BTreeMap<String, AutomaticFetchChoice>> {
    let snapshot = store.durable_handle().snapshot()?;
    snapshot
        .scan_prefix(&AUTOMATIC_FETCH_CHOICES, &repository_key(common)?)?
        .into_iter()
        .map(|(key, record)| {
            let remote = key.texts()?.pop().ok_or_else(|| {
                store_failure("read", AUTOMATIC_FETCH_CHOICES.name(), "key names no remote")
            })?;
            Ok((remote, record.value))
        })
        .collect()
}

pub fn set_automatic_fetch_choice(
    store: &SqlStore,
    common: &Path,
    remote_name: &str,
    choice: Option<AutomaticFetchChoice>,
) -> Result<()> {
    let key = repository_key(common)?.text(remote_name);
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&(remote_name, &choice))?, move || match &choice {
        Some(choice) => durable.put(&AUTOMATIC_FETCH_CHOICES, &key, choice),
        None => durable.delete_if_present(&AUTOMATIC_FETCH_CHOICES, &key).map(drop),
    })
}
