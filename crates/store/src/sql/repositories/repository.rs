use shared_errors::{Error, Result};

use crate::engine::{REPOSITORIES, REPOSITORY_BY_GIT_DIR, RecordKey, Snapshot, WriteSet};
use crate::sql::error::bounded_value;
use crate::sql::limits::REPOSITORY_LIST_LIMIT;
use crate::sql::records::RepositoryRecord;
use crate::sql::repositories::engine_limits::within_limit;
use crate::sql::subjects::REPOSITORY_TABLE;
use crate::sql::types::{LocalDirectoryPath, RecordId};

const LIST_OPERATION: &str = "repository_list";
const KEY_OWNED_ELSEWHERE: &str =
    "canonical git dir is already recorded against another repository";

pub(crate) fn repository_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

fn git_dir_key(canonical_git_dir: &LocalDirectoryPath) -> RecordKey {
    RecordKey::new().text(canonical_git_dir.as_str())
}

pub(crate) fn stage_upsert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &RepositoryRecord,
) -> Result<()> {
    record.validated()?;
    if let Some(owner) =
        snapshot.get(&REPOSITORY_BY_GIT_DIR, &git_dir_key(&record.canonical_git_dir))?
        && owner.value != record.id
    {
        return Err(Error::Validation {
            reason: format!(
                "{KEY_OWNED_ELSEWHERE}: {}",
                bounded_value(record.canonical_git_dir.as_str())
            ),
        });
    }
    if let Some(prior) = find(snapshot, &record.id)?
        && prior.canonical_git_dir != record.canonical_git_dir
    {
        writes.delete(&REPOSITORY_BY_GIT_DIR, &git_dir_key(&prior.canonical_git_dir))?;
    }
    writes.put(&REPOSITORIES, &repository_key(&record.id), record)?;
    writes.put(&REPOSITORY_BY_GIT_DIR, &git_dir_key(&record.canonical_git_dir), &record.id)
}

pub(crate) fn list(snapshot: &Snapshot) -> Result<Vec<RepositoryRecord>> {
    let mut records: Vec<RepositoryRecord> = snapshot
        .scan_prefix(&REPOSITORIES, &RecordKey::new())?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect();
    within_limit(records.len(), REPOSITORY_LIST_LIMIT, LIST_OPERATION, REPOSITORY_TABLE)?;
    records.sort_by(|left, right| {
        right.last_opened_at.cmp(&left.last_opened_at).then_with(|| left.id.cmp(&right.id))
    });
    Ok(records)
}

pub(crate) fn find(snapshot: &Snapshot, id: &RecordId) -> Result<Option<RepositoryRecord>> {
    Ok(snapshot.get(&REPOSITORIES, &repository_key(id))?.map(|record| record.value))
}

pub(crate) fn find_by_canonical_git_dir(
    snapshot: &Snapshot,
    canonical_git_dir: &LocalDirectoryPath,
) -> Result<Option<RepositoryRecord>> {
    match snapshot.get(&REPOSITORY_BY_GIT_DIR, &git_dir_key(canonical_git_dir))? {
        Some(owner) => find(snapshot, &owner.value),
        None => Ok(None),
    }
}
