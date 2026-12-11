use shared_errors::{Error, Result};

use crate::engine::{RecordKey, Snapshot, WORKTREES, WORKTREES_BY_REPOSITORY, WriteSet};
use crate::sql::limits::WORKTREE_LIST_LIMIT;
use crate::sql::records::WorktreeRecord;
use crate::sql::repositories::engine_limits::within_limit;
use crate::sql::repositories::repository;
use crate::sql::subjects::{REPOSITORY_TABLE, WORKTREE_TABLE};
use crate::sql::types::RecordId;

const LIST_OPERATION: &str = "worktree_list";
const REPOSITORY_NOT_RECORDED: &str = "worktree repository is not recorded";

fn worktree_key(id: &RecordId) -> RecordKey {
    RecordKey::new().text(id.as_str())
}

fn index_key(repository_id: &RecordId, id: &RecordId) -> RecordKey {
    RecordKey::new().text(repository_id.as_str()).text(id.as_str())
}

pub(crate) fn stage_upsert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &WorktreeRecord,
) -> Result<()> {
    if repository::find(snapshot, &record.repository_id)?.is_none() {
        return Err(Error::RecordNotFound {
            table: REPOSITORY_TABLE,
            detail: REPOSITORY_NOT_RECORDED.to_owned(),
        });
    }
    if let Some(prior) = find(snapshot, &record.id)?
        && prior.repository_id != record.repository_id
    {
        writes.delete(&WORKTREES_BY_REPOSITORY, &index_key(&prior.repository_id, &prior.id))?;
    }
    writes.put(&WORKTREES, &worktree_key(&record.id), record)?;
    writes.put(&WORKTREES_BY_REPOSITORY, &index_key(&record.repository_id, &record.id), &record.id)
}

pub(crate) fn list_for_repository(
    snapshot: &Snapshot,
    repository_id: &RecordId,
) -> Result<Vec<WorktreeRecord>> {
    let entries = snapshot
        .scan_prefix(&WORKTREES_BY_REPOSITORY, &RecordKey::new().text(repository_id.as_str()))?;
    within_limit(entries.len(), WORKTREE_LIST_LIMIT, LIST_OPERATION, WORKTREE_TABLE)?;
    let mut records = Vec::with_capacity(entries.len());
    for (_, entry) in entries {
        records.extend(find(snapshot, &entry.value)?);
    }
    records.sort_by(|left, right| {
        right.last_seen_at.cmp(&left.last_seen_at).then_with(|| left.id.cmp(&right.id))
    });
    Ok(records)
}

pub(crate) fn find(snapshot: &Snapshot, id: &RecordId) -> Result<Option<WorktreeRecord>> {
    Ok(snapshot.get(&WORKTREES, &worktree_key(id))?.map(|record| record.value))
}
