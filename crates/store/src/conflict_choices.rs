use shared_errors::Result;

use crate::SqlStore;
use crate::engine::{CONFLICT_CHOICES, RecordKey};

pub fn get_conflict_choices(store: &SqlStore, worktree_path: &str) -> Result<Option<String>> {
    let key = RecordKey::new().text(worktree_path);
    Ok(store.durable().get(&CONFLICT_CHOICES, &key)?.map(|record| record.value))
}

pub fn put_conflict_choices(
    store: &SqlStore,
    worktree_path: &str,
    kept: Option<String>,
) -> Result<()> {
    let key = RecordKey::new().text(worktree_path);
    match kept {
        Some(kept) => store.durable().put(&CONFLICT_CHOICES, &key, &kept),
        None => store.durable().delete_if_present(&CONFLICT_CHOICES, &key).map(drop),
    }
}
