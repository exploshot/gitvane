use shared_errors::{Error, Result};

use crate::engine::{
    PROVIDER_ACCOUNTS, PROVIDER_ACCOUNTS_BY_HOST, PROVIDER_ACCOUNTS_BY_NATURAL_KEY, RecordKey,
    Snapshot, WriteSet,
};
use crate::sql::error::bounded_value;
use crate::sql::limits::{PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_PER_HOST_LIMIT};
use crate::sql::records::{ProviderAccountRecord, fold_login};
use crate::sql::repositories::engine_limits::within_limit;
use crate::sql::subjects::PROVIDER_ACCOUNT_TABLE;
use crate::sql::types::{ProviderHost, RecordId, StoredProviderKind};

const UPSERT_OPERATION: &str = "provider_account_upsert";
const LIST_OPERATION: &str = "provider_account_list";
const FIND_OPERATION: &str = "provider_account_find";
const KEY_OWNED_ELSEWHERE: &str =
    "provider account natural key is already recorded against another record";
const ACCOUNT_LIMIT_EXCEEDED: &str = "provider account count exceeds configured limit";

fn account_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

fn natural_key(
    provider_kind: StoredProviderKind,
    host: &ProviderHost,
    origin: &str,
    remote_account_id: &str,
) -> RecordKey {
    RecordKey::new()
        .text(provider_kind.as_str())
        .text(host.as_str())
        .text(origin)
        .text(remote_account_id)
}

fn record_natural_key(record: &ProviderAccountRecord) -> RecordKey {
    natural_key(record.provider_kind, &record.host, &record.origin, &record.remote_account_id)
}

fn host_key(host: &ProviderHost, id: &RecordId) -> RecordKey {
    RecordKey::new().text(host.as_str()).text(id.as_str())
}

fn all_accounts(snapshot: &Snapshot) -> Result<Vec<ProviderAccountRecord>> {
    Ok(snapshot
        .scan_prefix(&PROVIDER_ACCOUNTS, &RecordKey::new())?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect())
}

pub(crate) fn stage_upsert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &ProviderAccountRecord,
) -> Result<()> {
    record.validated()?;
    let record =
        ProviderAccountRecord { login: record.login.as_deref().map(fold_login), ..record.clone() };
    let key = record_natural_key(&record);
    if let Some(owner) = snapshot.get(&PROVIDER_ACCOUNTS_BY_NATURAL_KEY, &key)?
        && owner.value != record.id
    {
        return Err(Error::Validation {
            reason: format!("{KEY_OWNED_ELSEWHERE}: {}", bounded_value(record.host.as_str())),
        });
    }
    match find(snapshot, &record.id)? {
        Some(prior) => {
            writes.delete(&PROVIDER_ACCOUNTS_BY_NATURAL_KEY, &record_natural_key(&prior))?;
            writes.delete(&PROVIDER_ACCOUNTS_BY_HOST, &host_key(&prior.host, &prior.id))?;
        }
        None => {
            let capacity = usize::try_from(PROVIDER_ACCOUNT_LIST_LIMIT)
                .map_err(|_| Error::Validation { reason: ACCOUNT_LIMIT_EXCEEDED.to_owned() })?;
            if all_accounts(snapshot)?.len() >= capacity {
                return Err(Error::Store {
                    operation: UPSERT_OPERATION,
                    table: PROVIDER_ACCOUNT_TABLE.to_string(),
                    detail: ACCOUNT_LIMIT_EXCEEDED.to_string(),
                });
            }
        }
    }
    writes.put(&PROVIDER_ACCOUNTS, &account_key(&record.id), &record)?;
    writes.put(&PROVIDER_ACCOUNTS_BY_NATURAL_KEY, &key, &record.id)?;
    writes.put(&PROVIDER_ACCOUNTS_BY_HOST, &host_key(&record.host, &record.id), &record.id)
}

pub(crate) fn list(snapshot: &Snapshot) -> Result<Vec<ProviderAccountRecord>> {
    let mut records = all_accounts(snapshot)?;
    within_limit(
        records.len(),
        PROVIDER_ACCOUNT_LIST_LIMIT,
        LIST_OPERATION,
        PROVIDER_ACCOUNT_TABLE,
    )?;
    records.sort_by(|left, right| (&left.host, &left.id).cmp(&(&right.host, &right.id)));
    Ok(records)
}

pub(crate) fn find(snapshot: &Snapshot, id: &RecordId) -> Result<Option<ProviderAccountRecord>> {
    Ok(snapshot.get(&PROVIDER_ACCOUNTS, &account_key(id))?.map(|record| record.value))
}

pub(crate) fn find_all_by_host(
    snapshot: &Snapshot,
    host: &ProviderHost,
) -> Result<Vec<ProviderAccountRecord>> {
    let entries =
        snapshot.scan_prefix(&PROVIDER_ACCOUNTS_BY_HOST, &RecordKey::new().text(host.as_str()))?;
    within_limit(
        entries.len(),
        PROVIDER_ACCOUNT_PER_HOST_LIMIT,
        FIND_OPERATION,
        PROVIDER_ACCOUNT_TABLE,
    )?;
    let mut records = Vec::with_capacity(entries.len());
    for (_, entry) in entries {
        records.extend(find(snapshot, &entry.value)?);
    }
    records.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(records)
}

pub(crate) fn find_by_natural_key(
    snapshot: &Snapshot,
    provider_kind: StoredProviderKind,
    host: &ProviderHost,
    origin: &str,
    remote_account_id: &str,
) -> Result<Option<ProviderAccountRecord>> {
    match snapshot.get(
        &PROVIDER_ACCOUNTS_BY_NATURAL_KEY,
        &natural_key(provider_kind, host, origin, remote_account_id),
    )? {
        Some(owner) => find(snapshot, &owner.value),
        None => Ok(None),
    }
}
