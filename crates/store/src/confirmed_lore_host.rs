use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::SqlStore;
use crate::engine::{CONFIRMED_LORE_HOSTS, RecordKey};
use crate::error::{current_unix_seconds, store_failure};
use crate::sql::payload_bytes_of;

const SUBJECT: &str = CONFIRMED_LORE_HOSTS.name();
const MAX_HOST_BYTES: usize = 255;
const MAX_HOSTS: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedLoreHost {
    pub host: String,
    pub confirmed_at: i64,
}

fn invalid(detail: &str) -> Error {
    store_failure("validate", SUBJECT, detail)
}

pub fn confirmed_lore_hosts(store: &SqlStore) -> Result<Vec<String>> {
    let snapshot = store.durable_handle().snapshot()?;
    let known = snapshot.scan_prefix(&CONFIRMED_LORE_HOSTS, &RecordKey::new())?;
    Ok(known.into_iter().map(|(_, record)| record.value.host).collect())
}

pub fn confirm_lore_host(store: &SqlStore, host: &str) -> Result<()> {
    if host.is_empty() || host.len() > MAX_HOST_BYTES {
        return Err(invalid("the confirmed host has an invalid length"));
    }
    let confirmed =
        ConfirmedLoreHost { host: host.to_owned(), confirmed_at: current_unix_seconds(SUBJECT)? };
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&confirmed)?, move || {
        let key = RecordKey::new().text(&confirmed.host);
        durable.update(|snapshot, writes| {
            let known = snapshot.scan_prefix(&CONFIRMED_LORE_HOSTS, &RecordKey::new())?;
            if known.len() >= MAX_HOSTS {
                return Err(invalid("too many Lore hosts are confirmed"));
            }
            writes.put(&CONFIRMED_LORE_HOSTS, &key, &confirmed)
        })
    })
}

pub fn forget_lore_host(store: &SqlStore, host: &str) -> Result<bool> {
    let key = RecordKey::new().text(host);
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&host)?, move || {
        durable.delete_if_present(&CONFIRMED_LORE_HOSTS, &key)
    })
}
