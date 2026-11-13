use shared_errors::{Error, Result};

use crate::engine::{
    PROVIDER_ACCOUNTS, PROVIDER_REPOSITORIES, PROVIDER_REPOSITORIES_BY_FULL_PATH,
    PROVIDER_REPOSITORIES_BY_REMOTE_ID, PULL_REQUEST_CACHE_REVISIONS, RecordKey, Snapshot,
    WriteSet,
};
use crate::sql::error::bounded_value;
use crate::sql::limits::PROVIDER_REPOSITORY_LIST_LIMIT;
use crate::sql::records::{
    ProviderRepositoryHistoryRecord, ProviderRepositoryListing, ProviderRepositoryRecord,
};
use crate::sql::repositories::pull_request::REGISTERED_CACHE_REVISION;
use crate::sql::subjects::{PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE};
use crate::sql::types::RecordId;

const RENAME_TARGET_NOT_FOUND: &str = "provider repository to rename is not recorded";
const SUPERSEDE_TARGET_NOT_FOUND: &str = "provider repository to supersede is not active";
const ACCOUNT_NOT_RECORDED: &str = "provider repository account is not recorded";
const KEY_OWNED_ELSEWHERE: &str =
    "provider repository natural key is already recorded against another record";
const FULL_PATH_OWNED_ELSEWHERE: &str =
    "provider repository full path is already recorded against another record";
const PAGE_LIMIT_UNREPRESENTABLE: &str = "provider repository page limit is unrepresentable";

fn repository_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

fn remote_key(account_id: &RecordId, remote_repository_id: &str) -> RecordKey {
    RecordKey::new().text(account_id.as_str()).text(remote_repository_id)
}

fn path_key(account_id: &RecordId, full_path: &str) -> RecordKey {
    RecordKey::new().text(account_id.as_str()).text(&full_path.to_ascii_lowercase())
}

fn stage_release(writes: &mut WriteSet, record: &ProviderRepositoryRecord) -> Result<()> {
    writes.delete(
        &PROVIDER_REPOSITORIES_BY_REMOTE_ID,
        &remote_key(&record.provider_account_id, &record.remote_repository_id),
    )?;
    writes.delete(
        &PROVIDER_REPOSITORIES_BY_FULL_PATH,
        &path_key(&record.provider_account_id, &record.full_path),
    )
}

pub(crate) fn stage_upsert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &ProviderRepositoryRecord,
    released: Option<&RecordId>,
) -> Result<()> {
    record.validated()?;
    let account_key = RecordKey::new().text(record.provider_account_id.as_str());
    let committed = snapshot.get(&PROVIDER_ACCOUNTS, &account_key)?.is_some();
    let account_recorded = writes.stages_put(&PROVIDER_ACCOUNTS, &account_key)
        || (committed && !writes.stages_delete(&PROVIDER_ACCOUNTS, &account_key));
    if !account_recorded {
        return Err(Error::RecordNotFound {
            table: PROVIDER_ACCOUNT_TABLE,
            detail: ACCOUNT_NOT_RECORDED.to_owned(),
        });
    }
    let prior = find_history(snapshot, &record.id)?;
    if prior.as_ref().is_some_and(|prior| prior.superseded) {
        return Err(Error::ProviderRepositoryIdentityChanged {
            full_path: record.full_path.clone(),
        });
    }
    let owned_elsewhere = |owner: Option<crate::engine::Record<RecordId>>| {
        owner.is_some_and(|owner| owner.value != record.id && Some(&owner.value) != released)
    };
    if owned_elsewhere(snapshot.get(
        &PROVIDER_REPOSITORIES_BY_REMOTE_ID,
        &remote_key(&record.provider_account_id, &record.remote_repository_id),
    )?) {
        return Err(Error::Validation {
            reason: format!(
                "{KEY_OWNED_ELSEWHERE}: {}",
                bounded_value(&record.remote_repository_id)
            ),
        });
    }
    if owned_elsewhere(snapshot.get(
        &PROVIDER_REPOSITORIES_BY_FULL_PATH,
        &path_key(&record.provider_account_id, &record.full_path),
    )?) {
        return Err(Error::Validation {
            reason: format!("{FULL_PATH_OWNED_ELSEWHERE}: {}", bounded_value(&record.full_path)),
        });
    }
    match prior {
        Some(prior) => stage_release(writes, &prior.repository)?,
        None => writes.put(
            &PULL_REQUEST_CACHE_REVISIONS,
            &repository_key(&record.id),
            &REGISTERED_CACHE_REVISION,
        )?,
    }
    writes.put(
        &PROVIDER_REPOSITORIES,
        &repository_key(&record.id),
        &ProviderRepositoryHistoryRecord { repository: record.clone(), superseded: false },
    )?;
    writes.put(
        &PROVIDER_REPOSITORIES_BY_REMOTE_ID,
        &remote_key(&record.provider_account_id, &record.remote_repository_id),
        &record.id,
    )?;
    writes.put(
        &PROVIDER_REPOSITORIES_BY_FULL_PATH,
        &path_key(&record.provider_account_id, &record.full_path),
        &record.id,
    )
}

pub(crate) fn stage_rename(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
    full_path: &str,
) -> Result<ProviderRepositoryRecord> {
    let recorded = find_by_account_and_remote_repository_id(
        snapshot,
        provider_account_id,
        remote_repository_id,
    )?
    .ok_or_else(|| Error::RecordNotFound {
        table: PROVIDER_REPOSITORY_TABLE,
        detail: format!("{RENAME_TARGET_NOT_FOUND}: {}", bounded_value(remote_repository_id)),
    })?;
    let renamed = ProviderRepositoryRecord {
        display_name: full_path.to_owned(),
        full_path: full_path.to_owned(),
        ..recorded
    };
    stage_upsert(snapshot, writes, &renamed, None)?;
    Ok(renamed)
}

pub(crate) fn stage_supersede(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    id: &RecordId,
) -> Result<()> {
    let active =
        find_history(snapshot, id)?.filter(|history| !history.superseded).ok_or_else(|| {
            Error::RecordNotFound {
                table: PROVIDER_REPOSITORY_TABLE,
                detail: SUPERSEDE_TARGET_NOT_FOUND.to_owned(),
            }
        })?;
    stage_release(writes, &active.repository)?;
    writes.put(
        &PROVIDER_REPOSITORIES,
        &repository_key(id),
        &ProviderRepositoryHistoryRecord { repository: active.repository, superseded: true },
    )
}

pub(crate) fn all_for_account(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
) -> Result<Vec<ProviderRepositoryRecord>> {
    let mut repositories = Vec::new();
    for (_, entry) in snapshot.scan_prefix(
        &PROVIDER_REPOSITORIES_BY_REMOTE_ID,
        &RecordKey::new().text(provider_account_id.as_str()),
    )? {
        repositories.extend(find(snapshot, &entry.value)?);
    }
    Ok(repositories)
}

pub(crate) fn list_active(snapshot: &Snapshot) -> Result<Vec<ProviderRepositoryRecord>> {
    Ok(snapshot
        .scan_prefix(&PROVIDER_REPOSITORIES, &RecordKey::new())?
        .into_iter()
        .map(|(_, entry)| entry.value)
        .filter(|history| !history.superseded)
        .map(|history| history.repository)
        .collect())
}

pub(crate) fn list_for_account(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
) -> Result<ProviderRepositoryListing> {
    let page_rows = usize::try_from(PROVIDER_REPOSITORY_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_owned() })?;
    let mut repositories = all_for_account(snapshot, provider_account_id)?;
    repositories.sort_by(|left, right| {
        (&left.display_name, &left.id).cmp(&(&right.display_name, &right.id))
    });
    let has_more = repositories.len() > page_rows;
    repositories.truncate(page_rows);
    Ok(ProviderRepositoryListing { repositories, has_more })
}

pub(crate) fn find_by_account_and_full_path(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
    full_path: &str,
) -> Result<Option<ProviderRepositoryRecord>> {
    match snapshot
        .get(&PROVIDER_REPOSITORIES_BY_FULL_PATH, &path_key(provider_account_id, full_path))?
    {
        Some(owner) => find(snapshot, &owner.value),
        None => Ok(None),
    }
}

pub(crate) fn find_by_accounts_and_full_path(
    snapshot: &Snapshot,
    provider_account_ids: &[RecordId],
    full_path: &str,
) -> Result<Vec<ProviderRepositoryRecord>> {
    let mut found = Vec::new();
    for account_id in provider_account_ids {
        found.extend(find_by_account_and_full_path(snapshot, account_id, full_path)?);
    }
    Ok(found)
}

pub(crate) fn find_history(
    snapshot: &Snapshot,
    id: &RecordId,
) -> Result<Option<ProviderRepositoryHistoryRecord>> {
    Ok(snapshot.get(&PROVIDER_REPOSITORIES, &repository_key(id))?.map(|record| record.value))
}

pub(crate) fn find(snapshot: &Snapshot, id: &RecordId) -> Result<Option<ProviderRepositoryRecord>> {
    Ok(find_history(snapshot, id)?
        .filter(|history| !history.superseded)
        .map(|history| history.repository))
}

pub(crate) fn find_by_account_and_remote_repository_id(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
    remote_repository_id: &str,
) -> Result<Option<ProviderRepositoryRecord>> {
    match snapshot.get(
        &PROVIDER_REPOSITORIES_BY_REMOTE_ID,
        &remote_key(provider_account_id, remote_repository_id),
    )? {
        Some(owner) => find(snapshot, &owner.value),
        None => Ok(None),
    }
}

pub(crate) fn stage_register(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    account_id: &RecordId,
    remote_repository_id: &str,
    display_name: &str,
    full_path: &str,
    released: Option<&RecordId>,
) -> Result<ProviderRepositoryRecord> {
    let id =
        match find_by_account_and_remote_repository_id(snapshot, account_id, remote_repository_id)?
        {
            Some(recorded) => recorded.id,
            None => RecordId::generate()?,
        };
    let repository = ProviderRepositoryRecord {
        id,
        provider_account_id: account_id.clone(),
        remote_repository_id: remote_repository_id.to_owned(),
        display_name: display_name.to_owned(),
        full_path: full_path.to_owned(),
    };
    stage_upsert(snapshot, writes, &repository, released)?;
    Ok(repository)
}

#[cfg(feature = "test-fixtures")]
pub fn stage_upsert_for_test(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &ProviderRepositoryRecord,
) -> Result<()> {
    stage_upsert(snapshot, writes, record, None)
}
