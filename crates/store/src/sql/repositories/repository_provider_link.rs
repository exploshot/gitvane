use shared_errors::{Error, Result};

use crate::engine::{
    REPOSITORY_PROVIDER_LINKS, REPOSITORY_PROVIDER_LINKS_BY_LOCAL,
    REPOSITORY_PROVIDER_LINKS_BY_PROVIDER, RecordKey, Snapshot, WriteSet,
};
use crate::sql::error::bounded_value;
use crate::sql::records::RepositoryProviderLinkRecord;
use crate::sql::types::RecordId;

const LOCAL_KEY_OWNED_ELSEWHERE: &str =
    "local repository is already linked to a different provider repository";
const PROVIDER_KEY_OWNED_ELSEWHERE: &str =
    "provider repository is already linked to a different local repository";

fn link_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

fn side_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

pub(crate) fn stage_delete(
    writes: &mut WriteSet,
    record: &RepositoryProviderLinkRecord,
) -> Result<()> {
    writes.delete(&REPOSITORY_PROVIDER_LINKS, &link_key(&record.id))?;
    writes.delete(&REPOSITORY_PROVIDER_LINKS_BY_LOCAL, &side_key(&record.local_repository_id))?;
    writes.delete(&REPOSITORY_PROVIDER_LINKS_BY_PROVIDER, &side_key(&record.provider_repository_id))
}

pub(crate) fn stage_delete_exact(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    provider_repository_id: &RecordId,
    link_id: &RecordId,
    local_repository_id: &RecordId,
) -> Result<usize> {
    match find_by_provider_repository(snapshot, provider_repository_id)? {
        Some(record)
            if &record.id == link_id && &record.local_repository_id == local_repository_id =>
        {
            stage_delete(writes, &record)?;
            Ok(1)
        }
        Some(_) | None => Ok(0),
    }
}

pub(crate) fn stage_delete_by_local_repository(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    local_repository_id: &RecordId,
) -> Result<usize> {
    match find_by_local_repository(snapshot, local_repository_id)? {
        Some(record) => {
            stage_delete(writes, &record)?;
            Ok(1)
        }
        None => Ok(0),
    }
}

pub(crate) fn stage_upsert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &RepositoryProviderLinkRecord,
) -> Result<()> {
    record.validated()?;
    if let Some(owner) = find_by_local_repository(snapshot, &record.local_repository_id)?
        && owner.id != record.id
    {
        return Err(Error::Validation {
            reason: format!(
                "{LOCAL_KEY_OWNED_ELSEWHERE}: {}",
                bounded_value(record.local_repository_id.as_str())
            ),
        });
    }
    if let Some(owner) = find_by_provider_repository(snapshot, &record.provider_repository_id)?
        && owner.id != record.id
    {
        return Err(Error::Validation {
            reason: format!(
                "{PROVIDER_KEY_OWNED_ELSEWHERE}: {}",
                bounded_value(record.provider_repository_id.as_str())
            ),
        });
    }
    if let Some(prior) = snapshot.get(&REPOSITORY_PROVIDER_LINKS, &link_key(&record.id))? {
        stage_delete(writes, &prior.value)?;
    }
    writes.put(&REPOSITORY_PROVIDER_LINKS, &link_key(&record.id), record)?;
    writes.put(
        &REPOSITORY_PROVIDER_LINKS_BY_LOCAL,
        &side_key(&record.local_repository_id),
        &record.id,
    )?;
    writes.put(
        &REPOSITORY_PROVIDER_LINKS_BY_PROVIDER,
        &side_key(&record.provider_repository_id),
        &record.id,
    )
}

fn resolve(
    snapshot: &Snapshot,
    index: &crate::engine::Keyspace<RecordId>,
    id: &RecordId,
) -> Result<Option<RepositoryProviderLinkRecord>> {
    match snapshot.get(index, &side_key(id))? {
        Some(owner) => {
            Ok(snapshot.get(&REPOSITORY_PROVIDER_LINKS, &link_key(&owner.value))?.map(|r| r.value))
        }
        None => Ok(None),
    }
}

pub(crate) fn find_by_local_repository(
    snapshot: &Snapshot,
    local_repository_id: &RecordId,
) -> Result<Option<RepositoryProviderLinkRecord>> {
    resolve(snapshot, &REPOSITORY_PROVIDER_LINKS_BY_LOCAL, local_repository_id)
}

pub(crate) fn find_by_provider_repository(
    snapshot: &Snapshot,
    provider_repository_id: &RecordId,
) -> Result<Option<RepositoryProviderLinkRecord>> {
    resolve(snapshot, &REPOSITORY_PROVIDER_LINKS_BY_PROVIDER, provider_repository_id)
}
