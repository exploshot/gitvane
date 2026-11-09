use shared_errors::Result;

use crate::engine::{RecordKey, SAVED_PR_VIEW_PRESET_SEEDS, Snapshot, WriteSet};
use crate::sql::types::RecordId;

fn seed_key(account_id: &RecordId) -> RecordKey {
    RecordKey::new().text(account_id.as_str())
}

pub(crate) fn is_recorded(snapshot: &Snapshot, account_id: &RecordId) -> Result<bool> {
    Ok(snapshot.get(&SAVED_PR_VIEW_PRESET_SEEDS, &seed_key(account_id))?.is_some())
}

pub(crate) fn stage_record(
    writes: &mut WriteSet,
    account_id: &RecordId,
    seeded_at: i64,
) -> Result<()> {
    writes.put(&SAVED_PR_VIEW_PRESET_SEEDS, &seed_key(account_id), &seeded_at)?;
    Ok(())
}
